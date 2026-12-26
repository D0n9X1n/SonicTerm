//! Pins what wakes `wait_for` from the App: output the VT worker publishes, an exit the event loop
//! records, the exit status line, and a retired pane each end a wait well before a lengthened
//! recheck could, and a transfer leaves the pane's signal open. Waits here use a 10 s recheck, so
//! a wake that depended on it instead of the change signal misses its 5 s bound.

use sonicterm_mcp_server::test_support::SignalProbe;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use sonicterm_cfg::config::{Config, McpControl};
use sonicterm_cfg::keymap::Keymap;
use sonicterm_cfg::theme::Theme;
use sonicterm_mcp_server::test_support::tools_read::{
    wait_until, wait_until_observed, WaitEvent, WaitReason,
};
use sonicterm_mcp_server::test_support::CallScope;
use sonicterm_mcp_server::test_support::{
    regex_wait, spawn_wait, test_entry, LONG_RECHECK, WAKE_BOUND,
};
use sonicterm_mcp_server::{McpShared, PaneEntry};
use sonicterm_types::PaneExitStatus;

use crate::app::App;

/// A call admitted now on `shared`, for a connection that stays open.
fn scope(shared: &McpShared) -> CallScope {
    CallScope::admit(shared, &Arc::new(AtomicBool::new(false)))
}

/// An App with one seeded pane, and its MCP entry as the loop resolves it.
fn app_pane() -> (App, u64, PaneEntry) {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane_id = app.__test_seed_tab("wait");
    let entry = app.mcp_resolve_pane(pane_id).expect("the seeded pane resolves");
    (app, pane_id, entry)
}

/// Publish `bytes` through the production VT batch publisher of `pane_id`.
fn publish(handles: &crate::app::spawn_pane::PaneVtHandles, bytes: &[u8]) {
    crate::app::spawn_pane::publish_pane_vt_batch_with(
        handles,
        bytes,
        None,
        &mut None,
        &mut crate::app::spawn_pane::SyncLatch::default(),
        |_| Err(crate::app::media::KittyError::Invalid),
        |_| {},
        Instant::now,
        |_| {},
    );
}

/// The VT worker handles of `pane_id` in the App's main window.
fn worker(app: &App, pane_id: u64) -> crate::app::spawn_pane::PaneVtHandles {
    let window = app.registry.main_window_id.expect("main window");
    crate::app::spawn_pane::PaneVtHandles::from_pane_state(
        &app.registry.windows[&window].panes[&pane_id],
    )
    .with_pane_id(pane_id)
}

/// Output the VT worker publishes wakes a sleeping waiter at once.
#[test]
fn published_output_wakes_a_sleeping_wait() {
    let (app, pane_id, entry) = app_pane();
    let waiter = spawn_wait(&entry, regex_wait("READY", LONG_RECHECK));
    // Published only once the wait has inspected and is sleeping, so only the signal can wake it.
    waiter.until(WaitEvent::Parked);
    publish(&worker(&app, pane_id), b"READY\r\n");
    let (reason, elapsed) = waiter.join();
    assert_eq!(reason, WaitReason::Matched);
    assert!(elapsed < WAKE_BOUND, "the wait woke after {elapsed:?}");
}

/// Output published right after the wait's first look, before it sleeps, is not slept through.
#[test]
fn output_between_the_first_look_and_the_sleep_is_not_lost() {
    let (app, pane_id, entry) = app_pane();
    let handles = worker(&app, pane_id);
    let shared = McpShared::new(McpControl::Agent, None);
    let started = Instant::now();
    let outcome = wait_until_observed(
        &shared,
        &entry,
        &regex_wait("READY", LONG_RECHECK),
        &scope(&shared),
        || publish(&handles, b"READY\r\n"),
    );
    assert_eq!(outcome.reason, WaitReason::Matched);
    assert!(started.elapsed() < WAKE_BOUND, "the wait slept through the output");
}

/// A process that exits without printing wakes an exit wait when the event loop records it.
#[test]
fn a_silent_exit_wakes_a_sleeping_wait() {
    let (mut app, pane_id, entry) = app_pane();
    let mut condition = regex_wait("never", LONG_RECHECK);
    condition.regex = None;
    condition.watch_exit = true;
    let waiter = spawn_wait(&entry, condition);
    waiter.until(WaitEvent::Parked);
    app.handle_pane_process_exited(pane_id, PaneExitStatus::Code(3));
    let (reason, elapsed) = waiter.join();
    assert_eq!(reason, WaitReason::Exited);
    assert!(elapsed < WAKE_BOUND, "the wait woke after {elapsed:?}");
}

/// One published batch wakes every wait on the pane.
#[test]
fn every_wait_on_a_pane_wakes() {
    let (app, pane_id, entry) = app_pane();
    let waiters: Vec<_> =
        (0..3).map(|_| spawn_wait(&entry, regex_wait("READY", LONG_RECHECK))).collect();
    // Every wait is asleep before the one publication that must wake them all.
    for waiter in &waiters {
        waiter.until(WaitEvent::Parked);
    }
    publish(&worker(&app, pane_id), b"READY\r\n");
    for waiter in waiters {
        let (reason, elapsed) = waiter.join();
        assert_eq!(reason, WaitReason::Matched);
        assert!(elapsed < WAKE_BOUND, "a wait woke after {elapsed:?}");
    }
}

/// Retiring a pane ends a wait sleeping on it with `pane_closed` at once, not at its timeout.
#[test]
fn closing_the_pane_ends_a_sleeping_wait() {
    let (mut app, pane_id, entry) = app_pane();
    let waiter = spawn_wait(&entry, regex_wait("never", LONG_RECHECK));
    waiter.until(WaitEvent::Parked);
    let window = app.registry.main_window_id.expect("main window");
    let pane = app.registry.windows.get_mut(&window).unwrap().panes.detach(pane_id).unwrap();
    app.retire_pane(pane);
    let (reason, elapsed) = waiter.join();
    assert_eq!(reason, WaitReason::PaneClosed);
    assert!(elapsed < WAKE_BOUND, "the wait ended after {elapsed:?}");
}

/// The status line the app writes into a held pane after an unclean exit is published like VT
/// output, so a wait for its text matches instead of skipping a generation that never moved.
#[test]
fn the_exit_status_line_is_published_to_a_waiting_regex() {
    let (mut app, pane_id, entry) = app_pane();
    let waiter = spawn_wait(&entry, regex_wait(r"process exited with code 3", LONG_RECHECK));
    waiter.until(WaitEvent::Parked);
    app.handle_pane_process_exited(pane_id, PaneExitStatus::Code(3));
    let (reason, elapsed) = waiter.join();
    assert_eq!(reason, WaitReason::Matched);
    assert!(elapsed < WAKE_BOUND, "the status line was seen after {elapsed:?}");
}

/// Moving a pane's tab to another window keeps its signal open: a transfer is not a close.
#[test]
fn a_transferred_pane_keeps_its_signal_open() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let child = app.__test_seed_child_window(&["moving"]);
    let pane_id = app.__test_child_pane_ids(child).expect("the child window")[0];
    let signal = Arc::clone(&app.registry.windows[&child].panes[&pane_id].change_signal);
    app.__test_seed_tab("main");
    app.__test_set_main_pane_viewport(
        sonicterm_ui::pane::Rect::new(0.0, 0.0, 800.0, 480.0),
        10.0,
        20.0,
    );
    app.transfer_tab(Some(child), 0, None, 1).expect("the tab moves to the main window");
    assert!(app.mcp_resolve_pane(pane_id).is_some(), "the pane lives on in the main window");
    assert!(!signal.is_closed(), "a transfer closed the pane's signal");
}

/// A wait without a regex inspects nothing, so it reports no inspected generation.
#[test]
fn a_regexless_wait_reports_no_inspected_generation() {
    let (mut app, pane_id, entry) = app_pane();
    entry.output_generation.fetch_add(1, Ordering::Release);
    let mut condition = regex_wait("never", LONG_RECHECK);
    condition.regex = None;
    condition.watch_exit = true;
    let waiter = spawn_wait(&entry, condition);
    waiter.until(WaitEvent::Parked);
    app.handle_pane_process_exited(pane_id, PaneExitStatus::Code(0));
    let (reason, _) = waiter.join();
    assert_eq!(reason, WaitReason::Exited);
    let exit_outcome_generation = {
        let shared = McpShared::new(McpControl::Agent, None);
        let mut exit_only = regex_wait("never", LONG_RECHECK);
        exit_only.regex = None;
        exit_only.watch_exit = true;
        wait_until(&shared, &entry, &exit_only, &scope(&shared)).inspected_generation
    };
    assert_eq!(exit_outcome_generation, None);
    // The clean exit closed that pane; a quiet-only wait runs on a fresh one.
    let fresh = test_entry(20, 4, 100);
    fresh.output_generation.fetch_add(1, Ordering::Release);
    let shared = McpShared::new(McpControl::Agent, None);
    let mut quiet = regex_wait("never", LONG_RECHECK);
    quiet.regex = None;
    quiet.quiet = Some(Duration::from_millis(20));
    let outcome = wait_until(&shared, &fresh, &quiet, &scope(&shared));
    assert_eq!(outcome.reason, WaitReason::Quiet);
    assert_eq!(outcome.inspected_generation, None);
}
