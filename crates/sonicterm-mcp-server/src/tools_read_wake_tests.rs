//! Pins `wait_for`'s wakeups on a pane no host owns: an idle wait checks at most every
//! [`WAIT_RECHECK`], a busy parser that frees, a close, a stop and a closed connection each end a
//! wait well before a lengthened recheck could. Waits here use a 10 s recheck, so a wake that
//! depended on the recheck instead of the pane's change signal misses its 5 s bound.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use sonicterm_cfg::config::McpControl;

use super::*;
use crate::test_support::{
    regex_wait, spawn_wait, spawn_wait_on, test_entry, SpawnedWait, LONG_RECHECK, WAKE_BOUND,
};

/// A call admitted now on `shared`, for a connection that stays open.
fn scope(shared: &McpShared) -> CallScope {
    CallScope::admit(shared, &Arc::new(AtomicBool::new(false)))
}

/// An idle 1 s wait sleeps on the signal: it checks about once per 250 ms recheck, not once
/// per 50 ms poll as a polling wait would (about 20 checks).
#[test]
fn an_idle_wait_checks_at_most_every_recheck() {
    let shared = McpShared::new(McpControl::Agent, None);
    let entry = test_entry(20, 4, 100);
    let mut condition = regex_wait("never", WAIT_RECHECK);
    condition.timeout = Duration::from_secs(1);
    WAIT_CHECKS.with(|checks| checks.set(0));
    let outcome = wait_until(&shared, &entry, &condition, &scope(&shared));
    let checks = WAIT_CHECKS.with(std::cell::Cell::get);
    assert_eq!(outcome.reason, WaitReason::Timeout);
    // One check at the start, one per recheck, one at the timeout; scheduling may add one.
    assert!(checks <= 7, "an idle 1 s wait checked {checks} times");
}

/// A wait that found the parser held retries on the short poll, not the recheck, so it matches
/// soon after the holder lets go even though nothing new is announced then.
#[test]
fn a_busy_parser_is_retried_on_the_short_poll() {
    let entry = test_entry(20, 4, 100);
    let held = Arc::clone(&entry.parser);
    let mut guard = held.lock();
    guard.advance(b"READY\r\n");
    entry.output_generation.fetch_add(1, Ordering::Release);
    entry.change_signal.notify();
    let waiter = spawn_wait(&entry, regex_wait("READY", LONG_RECHECK));
    // Released only once a check met the held parser, so the retry, not a first look, matches.
    waiter.until(WaitEvent::Busy);
    drop(guard);
    let (reason, elapsed) = waiter.join();
    assert_eq!(reason, WaitReason::Matched);
    assert!(elapsed < WAKE_BOUND, "the busy wait recovered after {elapsed:?}");
}

/// Synthetic measurement: four idle 1 s waits, the most the server runs at once (4 connections,
/// one call each), check about 5 times each on the signal instead of 20 times on a 50 ms poll.
#[test]
fn four_concurrent_idle_waits_check_on_the_recheck_cadence() {
    let entry = test_entry(20, 4, 100);
    let waiters: Vec<_> = (0..4)
        .map(|_| {
            let entry = entry.clone();
            std::thread::spawn(move || {
                let shared = McpShared::new(McpControl::Agent, None);
                let mut condition = regex_wait("never", WAIT_RECHECK);
                condition.timeout = Duration::from_secs(1);
                WAIT_CHECKS.with(|checks| checks.set(0));
                wait_until(&shared, &entry, &condition, &scope(&shared));
                WAIT_CHECKS.with(std::cell::Cell::get)
            })
        })
        .collect();
    let total: u64 = waiters.into_iter().map(|waiter| waiter.join().unwrap()).sum();
    // A 50 ms poll would check about 4 × 21 = 84 times; the signal-driven wait about 4 × 6.
    assert!(total <= 28, "four idle waits checked {total} times in 1 s");
}

/// Output published before the close still matches: the close is reported only once the pane's
/// last output was scanned without a match.
#[test]
fn output_published_before_the_close_still_matches() {
    let entry = test_entry(20, 4, 100);
    entry.parser.lock().advance(b"READY\r\n");
    entry.output_generation.fetch_add(1, Ordering::Release);
    entry.change_signal.close();
    let shared = McpShared::new(McpControl::Agent, None);
    let outcome = wait_until(&shared, &entry, &regex_wait("READY", LONG_RECHECK), &scope(&shared));
    assert_eq!(outcome.reason, WaitReason::Matched);
}

/// Stopping the server wakes a sleeping wait at once, so it reports `revoked` without waiting for
/// its recheck.
#[test]
fn stopping_the_server_wakes_a_sleeping_wait() {
    let shared = McpShared::new(McpControl::Agent, None);
    let entry = test_entry(20, 4, 100);
    let waiter = spawn_wait_on(&shared, &entry, regex_wait("never", LONG_RECHECK));
    waiter.until(WaitEvent::Parked);
    shared.stop();
    let (reason, elapsed) = waiter.join();
    assert_eq!(reason, WaitReason::Revoked);
    assert!(elapsed < WAKE_BOUND, "the stopped wait ended after {elapsed:?}");
}

/// A finished wait leaves no registration behind, so later revocations wake nothing stale.
#[test]
fn a_finished_wait_unregisters() {
    let shared = McpShared::new(McpControl::Agent, None);
    let entry = test_entry(20, 4, 100);
    let mut condition = regex_wait("never", LONG_RECHECK);
    condition.timeout = Duration::from_millis(20);
    wait_until(&shared, &entry, &condition, &scope(&shared));
    let before = entry.change_signal.sequence();
    shared.wake_waiters();
    assert_eq!(entry.change_signal.sequence(), before, "a finished wait was still registered");
}

/// A close lands after more output than one scan may read: the wait keeps scanning the backlog
/// published before the close and reports the match beyond the first budget, not `pane_closed`.
#[test]
fn a_close_after_a_large_backlog_still_finds_a_late_match() {
    // 100 columns × 4,000 rows of scrollback, so 1,000 full rows exceed one 32,768-cell scan.
    let entry = test_entry(100, 4, 4_000);
    // Scanning starts after a marker row, so the forward scan, not a tail read, must reach the match.
    entry.parser.lock().advance(b"START\r\n");
    let mut condition = regex_wait("LATE", LONG_RECHECK);
    let start = read_pane(&entry, ReadMode::Tail, ReadLimits::clamped(None, None));
    condition.after = Some(start.lines.last().expect("the marker row").row);
    let mut bytes = Vec::new();
    for row in 0..1_000 {
        bytes.extend_from_slice(format!("{row:0>99}\r\n").as_bytes());
    }
    bytes.extend_from_slice(b"LATE\r\n");
    entry.parser.lock().advance(&bytes);
    entry.output_generation.fetch_add(1, Ordering::Release);
    entry.change_signal.close();
    let shared = McpShared::new(McpControl::Agent, None);
    let outcome = wait_until(&shared, &entry, &condition, &scope(&shared));
    assert_eq!(outcome.reason, WaitReason::Matched);
}

/// Ending a connection wakes a wait its worker is running, so the call sees the close at once.
#[test]
fn closing_the_connection_wakes_its_running_wait() {
    let shared = McpShared::new(McpControl::Agent, None);
    let entry = test_entry(20, 4, 100);
    let closed = Arc::new(AtomicBool::new(false));
    let (sender, events) = std::sync::mpsc::channel();
    let handle = {
        let (shared, entry, closed) = (Arc::clone(&shared), entry.clone(), Arc::clone(&closed));
        std::thread::spawn(move || {
            let parked = sender.clone();
            crate::pane_signal::PARK_HOOK.with_borrow_mut(|hook| {
                *hook = Some(Box::new(move || {
                    let _ = parked.send(WaitEvent::Parked);
                }));
            });
            let started = Instant::now();
            let call = CallScope::admit(&shared, &closed);
            let outcome = wait_until(&shared, &entry, &regex_wait("never", LONG_RECHECK), &call);
            (outcome.reason, started.elapsed())
        })
    };
    let waiter = SpawnedWait { handle, events };
    waiter.until(WaitEvent::Parked);
    crate::server::close_connection(&shared, &closed);
    let (reason, elapsed) = waiter.join();
    assert_eq!(reason, WaitReason::Revoked);
    assert!(elapsed < WAKE_BOUND, "the closed connection's wait ended after {elapsed:?}");
}

/// Two waits on one pane register separately: when one ends, the other is still woken at once by
/// a revocation, rather than at its recheck.
#[test]
fn one_wait_ending_leaves_another_on_the_same_pane_registered() {
    let shared = McpShared::new(McpControl::Agent, None);
    let entry = test_entry(20, 4, 100);
    let long = spawn_wait_on(&shared, &entry, regex_wait("never", LONG_RECHECK));
    long.until(WaitEvent::Parked);
    // A second wait on the same pane comes and goes.
    let mut short = regex_wait("never", LONG_RECHECK);
    short.timeout = Duration::from_millis(20);
    wait_until(&shared, &entry, &short, &scope(&shared));
    shared.stop();
    let (reason, elapsed) = long.join();
    assert_eq!(reason, WaitReason::Revoked);
    assert!(elapsed < WAKE_BOUND, "the remaining wait ended after {elapsed:?}");
}

/// A wait that sees the pane closed while its parser stays busy reports `pane_closed` after the
/// bounded drain, with the rest marked unscanned, instead of holding until its timeout.
#[test]
fn a_closed_pane_with_a_busy_parser_ends_after_the_drain() {
    let entry = test_entry(20, 4, 100);
    entry.output_generation.fetch_add(1, Ordering::Release);
    entry.change_signal.close();
    let held = Arc::clone(&entry.parser);
    let (locked, ready) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        let _guard = held.lock();
        locked.send(()).unwrap();
        std::thread::sleep(CLOSE_DRAIN + Duration::from_secs(2));
    });
    ready.recv().unwrap();
    let shared = McpShared::new(McpControl::Agent, None);
    let started = Instant::now();
    let outcome = wait_until(&shared, &entry, &regex_wait("never", LONG_RECHECK), &scope(&shared));
    let elapsed = started.elapsed();
    holder.join().unwrap();
    assert_eq!(outcome.reason, WaitReason::PaneClosed);
    assert!(!outcome.scan_complete, "rows the busy parser hid are reported unscanned");
    assert!(
        elapsed >= CLOSE_DRAIN && elapsed < CLOSE_DRAIN + Duration::from_secs(2),
        "{elapsed:?}"
    );
}

/// Output published and the pane closed between a check's `unscanned` computation and its close
/// decision are not lost: the close is acted on only from the next check, which scans that output
/// first, so the late match wins over `pane_closed`.
#[test]
fn a_close_racing_the_close_decision_still_scans_the_last_output() {
    let entry = test_entry(20, 4, 100);
    let racing = entry.clone();
    let fired = std::cell::Cell::new(false);
    CLOSE_CHECK_HOOK.with_borrow_mut(|hook| {
        *hook = Some(Box::new(move || {
            if !fired.replace(true) {
                racing.parser.lock().advance(b"MATCH\r\n");
                racing.output_generation.fetch_add(1, Ordering::Release);
                racing.change_signal.notify();
                racing.change_signal.close();
            }
        }));
    });
    let shared = McpShared::new(McpControl::Agent, None);
    let outcome = wait_until(&shared, &entry, &regex_wait("MATCH", LONG_RECHECK), &scope(&shared));
    CLOSE_CHECK_HOOK.with_borrow_mut(|hook| *hook = None);
    assert_eq!(outcome.reason, WaitReason::Matched);
}
