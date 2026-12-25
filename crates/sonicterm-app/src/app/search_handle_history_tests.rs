//! Off-loop history work, including held panes with no remaining VT thread.

use super::*;
use crate::app::history_search::LocalExecutor;
use sonicterm_ui::search::find_in_grid;

// A private executor and event channel let a test hold exactly one segment without sleeping.
fn fixture() -> (App, WindowId, u64) {
    let mut app =
        App::__test_new_projected_app(Default::default(), Default::default(), Default::default());
    app.force_frame_counters_on().unwrap();
    let pane = app.__test_seed_tab("search");
    let owner = app.__test_main_window_id().unwrap();
    let parser = &app.registry.pane(pane).unwrap().parser;
    parser.lock().grid_mut().set_scrollback_limit(4096);
    parser.lock().advance(&b"hit\r\n".repeat(3072));
    app.open_search();
    (app, owner, pane)
}

/// Deep IME edits must not visit history in the event loop or mark a provisional result
/// presented. The first complete result comes back through an owner-checked event.
#[test]
fn history_search_local_wakes_after_unlock_and_exits_when_drained() {
    let (mut app, owner, id) = fixture();
    let executor = LocalExecutor::default();
    assert!(executor.idle());
    let (send, received) = crossbeam_channel::unbounded();
    let (released, resume) = crossbeam_channel::bounded(1);
    let parser = Arc::clone(&app.registry.pane(id).unwrap().parser);
    let ui = std::thread::current().id();
    let check = Arc::clone(&parser);
    let (started, first) = crossbeam_channel::bounded(1);
    app.registry.pane_mut(id).unwrap().search_jobs.install_test_executor(
        executor.clone(),
        move || {
            assert_ne!(std::thread::current().id(), ui);
            assert!(check.try_lock().is_some(), "matcher must not hold the parser");
            started.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(10)).unwrap();
        },
        move |pane| send.send(pane).is_ok(),
    );
    assert!(app.search_handle_ime_commit(owner, "hit"));
    let record = app.frame_counters_snapshot().unwrap().app;
    assert_eq!(record.count("search_edit_apply_rows_scanned"), Some(0));
    first.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(!executor.idle());
    let tab = &app.registry.windows[&owner].tab_states[0];
    assert!(tab.search.as_ref().unwrap().history_pending());
    assert!(tab.pending_search_edit.is_some());
    released.send(()).unwrap();
    let mut phases = Vec::new();
    for _ in 0..2 {
        assert_eq!(received.recv_timeout(Duration::from_secs(10)).unwrap(), id);
        app.history_search_ready(id);
        let field = app.registry.windows[&owner].tab_states[0].search.as_ref().unwrap();
        phases.push(field.history_pending());
        if !field.history_pending() {
            break;
        }
    }
    executor.wait_idle();
    assert!(executor.idle());
    assert!(received.is_empty());
    assert_eq!(phases.last(), Some(&false));
    let field = app.registry.windows[&owner].tab_states[0].search.as_ref().unwrap();
    assert_eq!(field.matches, find_in_grid(parser.lock().grid(), "hit", false));
    assert_eq!(field.work().rows_scanned, 3073);
    assert_eq!(field.work().full_scans, 1);
}

/// Cancellation must not need a worker join or the parser. A held old demand cannot keep
/// a pane or mailbox alive, and superseded queued edits must use one pending slot at most.
#[test]
fn history_search_local_replacement_and_shutdown_do_not_retain_the_mailbox() {
    let (mut app, owner, id) = fixture();
    let executor = LocalExecutor::default();
    let (released, resume) = crossbeam_channel::bounded(1);
    let (started, first) = crossbeam_channel::bounded(1);
    let (send, received) = crossbeam_channel::unbounded();
    app.registry.pane_mut(id).unwrap().search_jobs.install_test_executor(
        executor.clone(),
        move || {
            started.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(10)).unwrap();
        },
        move |pane| send.send(pane).is_ok(),
    );
    assert!(app.search_handle_ime_commit(owner, "h"));
    first.recv_timeout(Duration::from_secs(10)).unwrap();
    let old = app.registry.pane(id).unwrap().publication.requested_view().unwrap();
    for text in ["i", "t", "s"] {
        assert!(app.search_handle_ime_commit(owner, text));
        assert!(executor.queued() <= 1);
    }
    assert!(old.upgrade().is_none());
    let parser = Arc::downgrade(&app.registry.pane(id).unwrap().parser);
    let last = app.registry.pane(id).unwrap().publication.requested_view().unwrap();
    assert!(app.__test_detach_main_pane(id));
    assert!(last.upgrade().is_none());
    released.send(()).unwrap();
    executor.wait_idle();
    assert!(executor.idle() && received.is_empty());
    assert!(parser.upgrade().is_none());
}

/// Job completion is an event, never another timed wake or a synthetic PTY publication.
#[test]
fn history_search_completion_is_driven_by_a_proxy_event() {
    let (_, events) = crate::app::source_scan_support::code_views(include_str!("event_loop.rs"));
    let (_, jobs) = crate::app::source_scan_support::code_views(include_str!("history_search.rs"));
    let events: String = events.split_whitespace().collect();
    let jobs: String = jobs.split_whitespace().collect();
    assert!(events.contains("UserEvent::SearchReady") && events.contains(".history_search_ready("));
    assert!(jobs.contains(".send_event(UserEvent::SearchReady"));
    for forbidden in
        ["thread::sleep(", "recv_timeout(", "yield_now(", ".join(", "send_pane_output("]
    {
        assert!(!jobs.contains(forbidden), "unexpected scheduling path: {forbidden}");
    }
}

// Run each local job to drain before delivering its queued notice. This models a slow event
// loop deterministically and makes a missing or duplicate coalesced wake observable.
fn observe_local(app: &App, id: u64) -> (LocalExecutor, crossbeam_channel::Receiver<u64>) {
    let executor = LocalExecutor::default();
    let (send, events) = crossbeam_channel::unbounded();
    app.registry.pane(id).unwrap().search_jobs.install_test_executor(
        executor.clone(),
        || {},
        move |pane| send.send(pane).is_ok(),
    );
    (executor, events)
}

/// Detaching a pane revokes its pending notice as well as its publication. The old event
/// is consumed without a window, then a new edit on the same pane needs its own wake.
#[test]
fn history_search_detached_wake_does_not_silence_reattached_pane() {
    let (mut app, owner, id) = fixture();
    let (executor, events) = observe_local(&app, id);
    assert!(app.search_handle_ime_commit(owner, "hi"));
    executor.wait_idle();
    let detached = app.registry.windows.get_mut(&owner).unwrap().remove_pane(id).unwrap();
    assert!(app.registry.window_of_pane(id).is_none());
    assert_eq!(events.try_recv(), Ok(id));
    app.history_search_ready(id);
    assert!(events.is_empty());
    let window = app.registry.windows.get_mut(&owner).unwrap();
    assert!(window.panes.attach(detached).is_ok());
    window.reconcile_display_views();
    assert!(app.search_handle_ime_commit(owner, "t"));
    executor.wait_idle();
    assert_eq!(events.try_recv(), Ok(id), "reattached search needs a fresh notice");
    app.history_search_ready(id);
    let field = app.registry.windows[&owner].tab_states[0].search.as_ref().unwrap();
    assert!(!field.history_pending());
    assert_eq!(field.query, "hit");
    assert_eq!(field.matches.len(), 3072);
}

/// A held pane has no subsequent output event. Neither caret motion nor navigation edits
/// the query, but each must replace a stale local capture even at the same output generation.
#[test]
fn history_search_stale_local_non_edit_refreshes_and_replays_once() {
    use sonicterm_ui::text_edit::TextEdit;
    for caret in [false, true] {
        let (mut app, owner, id) = fixture();
        let (executor, events) = observe_local(&app, id);
        assert!(app.search_handle_ime_commit(owner, "hit"));
        executor.wait_idle();
        assert_eq!(events.try_recv(), Ok(id));
        app.history_search_ready(id);
        let prior = app.registry.windows[&owner].tab_states[0].search.as_ref().unwrap();
        let epoch = prior.query_epoch();
        let first = prior.current_match().unwrap().row;
        let pane = app.registry.pane_mut(id).unwrap();
        pane.exit_reported = true;
        pane.parser.lock().advance(b"hit");
        let key = if caret { NamedKey::ArrowLeft } else { NamedKey::Enter };
        assert!(app.search_handle_key_parts(
            owner,
            &Key::Named(key),
            ModifiersState::empty(),
            caret.then_some(TextEdit::MoveBackward),
            None
        ));
        executor.wait_idle();
        assert_eq!(events.try_recv(), Ok(id), "no PTY output can finish this refresh");
        app.history_search_ready(id);
        let field = app.registry.windows[&owner].tab_states[0].search.as_ref().unwrap();
        assert_eq!(field.query_epoch(), epoch);
        assert!(!field.history_pending() && !field.navigation_waiting());
        assert_eq!(field.matches.len(), 3073);
        assert_eq!(field.current_match().unwrap().row, first + u32::from(!caret));
        assert_eq!(field.cursor(), if caret { 2 } else { 3 });
        assert!(events.is_empty());
    }
}

/// A navigation key received while the local runner is paused must move to the preceding
/// history hit and publish the centered viewport, without another edit or output event.
#[test]
fn history_search_deferred_backward_navigation_repins_local_view() {
    let (mut app, owner, id) = fixture();
    let executor = LocalExecutor::default();
    let (send, events) = crossbeam_channel::unbounded();
    let (started, first) = crossbeam_channel::bounded(1);
    let (resume, released) = crossbeam_channel::bounded(1);
    app.registry.pane(id).unwrap().search_jobs.install_test_executor(
        executor.clone(),
        move || {
            started.send(()).unwrap();
            released.recv_timeout(Duration::from_secs(10)).unwrap();
        },
        move |pane| send.send(pane).is_ok(),
    );
    assert!(app.search_handle_ime_commit(owner, "hit"));
    first.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(app.search_handle_key_parts(
        owner,
        &Key::Named(NamedKey::ArrowUp),
        ModifiersState::empty(),
        None,
        None
    ));
    assert_eq!(executor.queued(), 0, "navigation must not replace an in-flight current scan");
    resume.send(()).unwrap();
    executor.wait_idle();
    assert_eq!(events.try_recv(), Ok(id));
    app.history_search_ready(id);
    let window = &app.registry.windows[&owner];
    let field = window.tab_states[0].search.as_ref().unwrap();
    let expected = field.scrollback_len - 1;
    assert_eq!(field.current_match().unwrap().row, expected);
    assert!(!field.navigation_waiting());
    assert_eq!(
        window.panes[&id].display_view().unwrap().payload.grid.view_top_abs(),
        u64::from(expected - 12)
    );
}

/// A wrapped match is on screen when any of its rows is. Enter then moves on from it, and landing
/// on a match whose first row is above the view does not scroll away from the rows already shown.
#[test]
fn navigation_treats_a_partly_displayed_wrapped_match_as_visible() {
    let mut parser = Parser::new(Grid::new(4, 2));
    parser.advance(b"xaaaaaaaaaaaaay\r\nxay\r\n\r\nend");
    let grid = parser.grid();
    let mut search = SearchState::new();
    search.mode = sonicterm_ui::search::SearchMode::Regex;
    search.set_query("xa+y", grid);
    let rows = search.matches.iter().map(|hit| (hit.row, hit.end_row)).collect::<Vec<_>>();
    assert_eq!(rows, [(0, 3), (4, 4)]);
    let live_top = grid.scrollback_len() as u64;

    // Rows 1 and 2 show only the middle of the first match.
    search.anchor_to_viewport(1);
    assert_eq!(search.current, Some(0));
    navigate_search(&mut search, 1, 2, false);
    assert_eq!(search.current, Some(1), "the first match was already on screen");
    assert!(scroll_target(&mut search, 2, live_top, 1).is_some(), "the second one was not");

    navigate_search(&mut search, 3, 2, true);
    assert_eq!(search.current, Some(0));
    assert_eq!(scroll_target(&mut search, 2, live_top, 3), None, "its last row is on screen");

    // With no displayed row, the match is revealed before Enter moves past it.
    navigate_search(&mut search, 4, 2, false);
    assert_eq!((search.current, search.requested_scroll_row), (Some(0), Some(0)));
    assert!(scroll_target(&mut search, 2, live_top, 4).is_some());
}
