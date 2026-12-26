//! Pins the pane signal's handshake: a change announced after the waiter read the sequence is
//! never slept through, every waiter wakes, and an unannounced wait ends at its deadline.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::PaneSignal;

// A release racing a successful probe may have queued a notice, but cancellation disarms it.
// A rejected send must not prevent a later reader from delivering a fresh wake.
#[test]
fn local_view_release_coalesces_and_returns_refused_credit() {
    let signal = PaneSignal::default();
    let mut tickets = Vec::new();
    signal.reader_released(|_| panic!("no demand"));
    signal.arm_local_view();
    signal.reader_released(|ticket| {
        tickets.push(ticket);
        false
    });
    signal.reader_released(|ticket| {
        tickets.push(ticket);
        true
    });
    assert_eq!(tickets.len(), 2);
    assert_ne!(tickets[0], tickets[1]);
    for _ in 0..32 {
        signal.reader_released(|_| panic!("already queued"));
    }
    assert!(!signal.take_local_view_wake(tickets[0]));
    signal.cancel_local_view();
    assert!(!signal.take_local_view_wake(tickets[1]));
    assert_eq!(signal.sequence(), 0);
}

// A retired pane must not post a local retry or accept a queued wake, even when a reader
// finishes after the close and the numeric pane id has been reused.
#[test]
fn local_view_close_revokes_pending_and_queued_release() {
    for queued in [false, true] {
        let signal = PaneSignal::default();
        signal.arm_local_view();
        let mut sent = None;
        if queued {
            signal.reader_released(|ticket| {
                sent = Some(ticket);
                true
            });
        }
        signal.close();
        signal.reader_released(|_| panic!("release after retirement"));
        if let Some(ticket) = sent {
            assert!(!signal.take_local_view_wake(ticket));
        }
        assert_eq!(signal.sequence(), 1);
    }
}

// A successful parser probe can cancel only its own reason. A release already posted for
// the other reason still belongs to this pane, and terminal close forbids either rearm.
#[test]
fn local_receipt_and_capture_share_a_ticket_but_cancel_independently() {
    for capture_wins in [false, true] {
        let signal = PaneSignal::default();
        signal.arm_local_view();
        signal.arm_local_clearance();
        let mut pending = None;
        signal.reader_released(|ticket| {
            pending = Some(ticket);
            true
        });
        if capture_wins {
            signal.cancel_local_view();
        } else {
            signal.cancel_local_clearance();
        }
        signal.reader_released(|_| panic!("ticket still queued"));
        let ticket = pending.unwrap();
        assert!(signal.take_local_view_wake(ticket));
        assert!(!signal.take_local_view_wake(ticket));
        signal.reader_released(|_| panic!("ticket already drained"));
        signal.close();
        signal.arm_local_view();
        signal.arm_local_clearance();
        signal.reader_released(|_| panic!("closed pane cannot rearm"));
    }
}

/// A notification between the waiter's snapshot and its sleep returns at once.
#[test]
fn a_change_after_the_snapshot_is_not_slept_through() {
    let signal = PaneSignal::default();
    let seen = signal.sequence();
    signal.notify();
    let started = Instant::now();
    let sequence = signal.wait_past(seen, Instant::now() + Duration::from_secs(10));
    assert_eq!(sequence, seen + 1);
    assert!(started.elapsed() < Duration::from_secs(1), "the wait slept through the change");
}

/// One notification wakes every waiter sleeping on the same pane.
#[test]
fn every_waiter_wakes_on_one_change() {
    let signal = Arc::new(PaneSignal::default());
    let seen = signal.sequence();
    let waiters: Vec<_> = (0..4)
        .map(|_| {
            let signal = Arc::clone(&signal);
            std::thread::spawn(move || {
                let started = Instant::now();
                signal.wait_past(seen, Instant::now() + Duration::from_secs(10));
                started.elapsed()
            })
        })
        .collect();
    // The waiters are asleep before the change, so only the notification can wake them early.
    std::thread::sleep(Duration::from_millis(50));
    signal.notify();
    for waiter in waiters {
        assert!(waiter.join().unwrap() < Duration::from_secs(5), "a waiter missed the change");
    }
}

/// With no change the wait ends at its deadline and reports the unchanged sequence.
#[test]
fn an_unannounced_wait_ends_at_its_deadline() {
    let signal = PaneSignal::default();
    let started = Instant::now();
    assert_eq!(signal.wait_past(0, Instant::now() + Duration::from_millis(30)), 0);
    assert!(started.elapsed() >= Duration::from_millis(30));
}

/// Closing wakes every waiter and is remembered: a later wait past the close returns at once.
#[test]
fn closing_wakes_waiters_and_stays_closed() {
    let signal = Arc::new(PaneSignal::default());
    let seen = signal.sequence();
    let waiter = {
        let signal = Arc::clone(&signal);
        std::thread::spawn(move || signal.wait_past(seen, Instant::now() + Duration::from_secs(10)))
    };
    std::thread::sleep(Duration::from_millis(50));
    signal.close();
    assert_eq!(waiter.join().unwrap(), seen + 1);
    assert!(signal.is_closed());
    let started = Instant::now();
    signal.wait_past(seen, Instant::now() + Duration::from_secs(10));
    assert!(started.elapsed() < Duration::from_secs(1));
}

/// A waiter arriving after the close, holding the sequence read *after* it, never sleeps.
#[test]
fn a_wait_after_the_close_returns_at_once() {
    let signal = PaneSignal::default();
    signal.close();
    let seen = signal.sequence();
    let started = Instant::now();
    signal.wait_past(seen, Instant::now() + Duration::from_secs(10));
    assert!(started.elapsed() < Duration::from_secs(1), "a closed signal slept");
}
