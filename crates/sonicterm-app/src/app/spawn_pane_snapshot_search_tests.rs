//! Exercise the actual display producer, its single credit and its existing VT wake.

use super::*;
use crate::app::spawn_pane::spawn_pane_tests::pane_and_worker_handles;
use sonicterm_ui::search::{find_in_grid, SearchState};

fn setup(depth: usize) -> (PaneState, PaneVtHandles, SnapshotWorker, SearchState) {
    let (mut pane, handles) = pane_and_worker_handles();
    pane.activate_display();
    let mut field = SearchState::new();
    field.bind_pane(7);
    field.set_query("hit", pane.parser.lock().grid());
    // Rebinding makes this an initial scan, not a suffix update of the empty screen.
    field.invalidate_for_new_grid();
    {
        let mut parser = pane.parser.lock();
        parser.grid_mut().set_scrollback_limit(depth);
        parser.advance(&b"hit\r\n".repeat(depth));
    }
    let worker = SnapshotWorker::start(&pane);
    pane.request_overlay_view(pane.display_key(), 7, Some(&mut field), 0, None, None);
    (pane, handles.with_pane_id(7), worker, field)
}

// Expose only the field this exact publication owns; no live grid may correct it on adoption.
fn adopt(pane: &mut PaneState, field: &mut SearchState) {
    assert!(pane.adopt_display_view());
    let view = &pane.display_view().unwrap().payload;
    assert!(view.overlay.as_ref().unwrap().apply_search(field, view.grid.view_top_abs()));
}

/// A complete viewport is published before history. Stop at each actual matcher boundary to
/// probe the parser and count the borrowed rows; changing depth must not lengthen a guard.
#[test]
fn history_search_worker_publishes_visible_rows_then_yields_between_bounded_segments() {
    for depth in [2048, 8192] {
        let (mut pane, handles, mut worker, mut field) = setup(depth);
        let parser = Arc::clone(&pane.parser);
        let mut notifications = 0;
        let inspected = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = Arc::clone(&inspected);
        let check = Arc::clone(&parser);
        pane.search_jobs.inspect_segments(move |count| {
            assert!(check.try_lock().is_some(), "segment scan holds no parser");
            assert!((1..=64).contains(&count));
            observed.fetch_add(count, Ordering::Relaxed);
        });
        worker.service(&handles, || notifications += 1);
        assert_eq!(notifications, 1);
        adopt(&mut pane, &mut field);
        let grid = parser.lock();
        let full = find_in_grid(grid.grid(), "hit", false);
        let top = grid.grid().scrollback_len() as u32;
        assert_eq!(field.matches, &full[full.partition_point(|hit| hit.row < top)..]);
        assert!(field.history_pending());
        drop(grid);
        let scan_start = field.work().rows_scanned;
        let mut steps = 0;
        while !worker.wakeups().is_empty() {
            steps += 1;
            assert!(steps <= depth + 2, "no self-wake after completion");
            worker.service(&handles, || notifications += 1);
            if pane.publication.has_ready() {
                adopt(&mut pane, &mut field);
            }
        }
        assert!(steps >= depth / 64);
        assert_eq!(notifications, 2);
        assert!(!field.history_pending());
        assert_eq!(field.matches, full);
        assert_eq!(field.work().rows_scanned - scan_start, u64::from(top));
        assert_eq!(inspected.load(Ordering::Relaxed), top as usize);
        assert_eq!(field.last_revision, parser.lock().grid().revision());
        worker.finish();
    }
}

/// Release of the first credit arms a continuation. A replacement query or close must revoke
/// that work even while a reader pins the old view and its request. No further bytes are needed.
#[test]
fn history_search_worker_withdraws_on_query_hide_transfer_and_close() {
    for action in ["query", "hide", "detach", "close"] {
        let (mut pane, handles, mut worker, mut field) = setup(2048);
        worker.service(&handles, || {});
        adopt(&mut pane, &mut field);
        assert!(field.history_pending());
        let old = Arc::clone(pane.display_view().unwrap());
        worker.service(&handles, || panic!("one segment cannot finish history"));
        assert!(!worker.wakeups().is_empty());
        match action {
            "query" => {
                field.set_query("other", pane.parser.lock().grid());
                pane.request_overlay_view(pane.display_key(), 7, Some(&mut field), 0, None, None);
                assert!(!old.payload.overlay.as_ref().unwrap().apply_search(&mut field, 0));
            }
            "hide" => pane.hide_display(),
            "detach" => pane.detach_display(),
            _ => pane.retire_display(),
        }
        assert!(pane.display_view().is_none());
        worker.service(&handles, || assert_eq!(action, "query"));
        assert_eq!(pane.publication.has_ready(), action == "query");
        if action != "query" {
            assert!(worker.wakeups().is_empty());
        }
        worker.finish();
    }
}

/// Continuous output must produce usable visible results rather than restarting an invisible
/// full pass forever. Once writes stop the final set must describe only the last revision.
#[test]
fn history_search_churn_keeps_visible_progress_and_catches_up_after_quiescence() {
    let (mut pane, handles, mut worker, mut field) = setup(2048);
    for turn in 0..12 {
        let text = if turn % 2 == 0 { b"hit" } else { b"---" };
        let mut parser = pane.parser.lock();
        parser.grid_mut().goto(0, 0);
        parser.advance(text);
        let revision = parser.grid().revision();
        let top = parser.grid().scrollback_len() as u32;
        drop(parser);
        pane.output_generation.fetch_add(1, Ordering::Release);
        worker.service(&handles, || {});
        adopt(&mut pane, &mut field);
        assert!(field.history_pending());
        assert_eq!(pane.display_view().unwrap().payload.grid.revision(), revision);
        assert_eq!(field.matches.iter().any(|hit| hit.row == top), turn % 2 == 0);
        worker.service(&handles, || panic!("a single continuation is not final"));
    }
    for _ in 0..2048 {
        assert!(!worker.wakeups().is_empty());
        worker.service(&handles, || {});
        if pane.publication.has_ready() {
            adopt(&mut pane, &mut field);
            break;
        }
    }
    assert!(!field.history_pending());
    let parser = pane.parser.lock();
    assert_eq!(field.matches, find_in_grid(parser.grid(), "hit", false));
    assert_eq!(field.last_revision, parser.grid().revision());
    worker.finish();
}

#[cfg(any(windows, unix))]
// The VT producer never needs to receive another byte to finish a scan after a reset or resize.
fn finish_history(
    pane: &mut PaneState,
    handles: &PaneVtHandles,
    worker: &mut SnapshotWorker,
    field: &mut SearchState,
) {
    for _ in 0..2048 {
        if !field.history_pending() {
            break;
        }
        assert!(!worker.wakeups().is_empty());
        worker.service(handles, || {});
        if pane.publication.has_ready() {
            adopt(pane, field);
        }
    }
    assert!(!field.history_pending());
    let parser = pane.parser.lock();
    assert_eq!(field.last_revision, parser.grid().revision());
    assert_eq!(field.matches, find_in_grid(parser.grid(), "hit", false));
}

/// A real parser resize changes the layout while a suffix is outstanding. Neither the
/// original segment nor its delayed publication may advance the resized field.
#[cfg(any(windows, unix))]
#[test]
fn history_search_resize_mid_scan_discards_old_geometry() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    let (mut pane, handles, mut worker, mut field) = setup(2048);
    worker.service(&handles, || {});
    adopt(&mut pane, &mut field);
    worker.service(&handles, || panic!("one loan cannot complete"));
    let held = pane.display_view().unwrap().clone();
    let mut parser = pane.parser.lock();
    parser.resize(48, 12);
    assert!(parser.grid_mut().freeze_search_rows(&held.payload.grid, 64, 128).is_none());
    drop(parser);
    pane.display_resized();
    assert!(!pane.adopt_display_view());
    worker.service(&handles, || {});
    adopt(&mut pane, &mut field);
    assert_eq!(field.visible_rows, 12);
    let current = pane.display_view().unwrap();
    assert_ne!(current.key(), held.key());
    assert_eq!(current.payload.grid.cols(), 48);
    assert_ne!(current.payload.grid.size_generation(), held.payload.grid.size_generation());
    finish_history(&mut pane, &handles, &mut worker, &mut field);
    worker.finish();
}

/// A continuation wake cannot publish a synchronized prefix or consume a held batch.
/// The real reset flush restarts visible matching on the complete revision.
#[cfg(any(windows, unix))]
#[test]
fn history_search_synchronized_output_holds_continuation_until_reset() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    use super::super::spawn_pane_tests::{test_base, worker_step};
    let (mut pane, handles, mut worker, mut field) = setup(2048);
    worker.service(&handles, || {});
    adopt(&mut pane, &mut field);
    let before = pane.display_view().unwrap().clone();
    let start = test_base() + Duration::from_secs(60);
    let mut flush = OutputFlush::new(7, &handles);
    let mut sends = Vec::new();
    worker_step(&handles, &mut flush, b"\x1b[?2026hhi", start, &mut sends);
    let (_output, receiver) = crossbeam_channel::bounded::<u8>(1);
    let (_policy, policy) = crossbeam_channel::bounded(1);
    assert_eq!(
        worker.wait_for_input(&receiver, &policy, flush.wait(start), &handles, &flush, || panic!(
            "no publication during synchronized output"
        )),
        None
    );
    assert!(sends.is_empty() && !pane.publication.has_ready());
    assert!(Arc::ptr_eq(&before, pane.display_view().unwrap()));
    let reset = start + Duration::from_millis(1);
    worker_step(&handles, &mut flush, b"t\x1b[?2026l", reset, &mut sends);
    assert_eq!(sends.len(), 1);
    worker.flush(&handles, || {});
    adopt(&mut pane, &mut field);
    assert!(!pane.display_view().unwrap().payload.facts.synchronized_output().set);
    finish_history(&mut pane, &handles, &mut worker, &mut field);
    assert_eq!(field.matches.len(), 2049);
    worker.finish();
}

#[cfg(any(windows, unix))]
// Start the real worker before the edit. The private event channel stands in for the native
// proxy; a flush must instead deliver its matching publication through the PTY token.
fn live_search() -> (App, WindowId, u64, PaneVtHandles, SnapshotWorker) {
    let mut app =
        App::__test_new_projected_app(Default::default(), Default::default(), Default::default());
    let id = app.__test_seed_tab("live");
    let owner = app.__test_main_window_id().unwrap();
    let pane = app.registry.pane(id).unwrap();
    *pane.redraw_target.lock() = Some(owner);
    pane.parser.lock().grid_mut().set_scrollback_limit(2048);
    pane.parser.lock().advance(&b"hit\r\n".repeat(1024));
    let handles = PaneVtHandles::from_pane_state(pane).with_pane_id(id);
    let worker = SnapshotWorker::start(pane);
    app.open_search();
    (app, owner, id, handles, worker)
}

/// Flush can complete a visible-only candidate extension in the viewport alone. The projected
/// overlay must replay postponed navigation exactly once even without a SearchReady event.
#[cfg(any(windows, unix))]
#[test]
fn history_search_flush_adoption_consumes_navigation_without_a_followup_key() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    use crate::app::{output_event::OutputEvent, visible_frame::DisplayFrame};
    use sonicterm_ui::pane::Rect;
    let (mut app, owner, id, handles, mut worker) = live_search();
    handles.parser.lock().advance(b"needle needle");
    assert!(app.search_handle_ime_commit(owner, "need"));
    worker.service(&handles, || {});
    app.history_search_ready(id);
    for _ in 0..1024 {
        worker.service(&handles, || {});
        if app.registry.pane(id).unwrap().publication.has_ready() {
            break;
        }
    }
    assert!(app.registry.pane(id).unwrap().publication.has_ready());
    app.history_search_ready(id);
    let count = app.counts_selection();
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let frame = DisplayFrame::capture(window, Rect::new(0.0, 0.0, 640.0, 480.0)).unwrap().unwrap();
    assert!(frame.apply_draw_overlay(window, count));
    assert_eq!(window.tab_states[0].search.as_ref().unwrap().matches.len(), 2);
    drop(frame);
    assert!(app.search_handle_ime_commit(owner, "le"));
    assert!(app.search_handle_key_parts(
        owner,
        &Key::Named(NamedKey::Enter),
        ModifiersState::empty(),
        None,
        None
    ));
    assert!(app.registry.windows[&owner].tab_states[0]
        .search
        .as_ref()
        .unwrap()
        .navigation_waiting());
    let mut event = None;
    worker.flush(&handles, || {
        handles.send_output_with(|window_id| {
            event = Some(OutputEvent::Pane { window_id, pane_id: id });
            true
        })
    });
    app.service_output_event(event.unwrap(), None);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let frame = DisplayFrame::capture(window, Rect::new(0.0, 0.0, 640.0, 480.0)).unwrap().unwrap();
    let _held = handles.parser.lock();
    let _projection = crate::app::invariants::projecting();
    for _ in 0..2 {
        assert!(frame.apply_draw_overlay(window, count));
        let field = window.tab_states[0].search.as_ref().unwrap();
        assert!(!field.history_pending() && !field.navigation_waiting());
        assert_eq!(field.current, Some(1));
        assert_eq!(field.current_match().unwrap().col_start, 7);
    }
    worker.finish();
}

/// After the viewport has been taken, handing back sole producer custody must wake and
/// finish the same scan on the local executor without rescanning the visible rows.
#[cfg(any(windows, unix))]
#[test]
fn history_search_vt_exit_resumes_taken_view_on_local_executor() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    let (mut app, owner, id, handles, mut worker) = live_search();
    let executor = history_search::LocalExecutor::default();
    let (send, events) = crossbeam_channel::unbounded();
    app.registry.pane(id).unwrap().search_jobs.install_test_executor(
        executor.clone(),
        || {},
        move |pane| send.send(pane).is_ok(),
    );
    assert!(app.search_handle_ime_commit(owner, "hit"));
    worker.service(&handles, || panic!("search owns delivery"));
    assert_eq!(events.try_recv(), Ok(id));
    app.history_search_ready(id);
    worker.service(&handles, || panic!("one loan cannot complete"));
    assert!(worker.search.is_some());
    worker.finish();
    assert_eq!(events.try_recv(), Ok(id));
    app.history_search_ready(id);
    executor.wait_idle();
    assert_eq!(events.try_recv(), Ok(id));
    app.history_search_ready(id);
    let field = app.registry.windows[&owner].tab_states[0].search.as_ref().unwrap();
    assert!(!field.history_pending());
    assert_eq!(field.matches, find_in_grid(handles.parser.lock().grid(), "hit", false));
    assert_eq!(field.work().rows_scanned, 1025);
    assert!(events.is_empty() && executor.idle());
}

/// Measure the process-wide cap in an isolated child. Only three VT turns may enter;
/// releasing a permit wakes one waiter, while a revoked waiter receives no stale credit.
#[cfg(any(windows, unix))]
#[test]
fn history_search_live_capacity_wakes_only_a_current_waiter() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    let jobs: Vec<_> = (0..5).map(|_| history_search::SearchJobs::default()).collect();
    let (send, wakes) = crossbeam_channel::bounded(1);
    let (stale, dismissed) = crossbeam_channel::bounded(1);
    let mut permits: Vec<_> = jobs[..3].iter().map(|job| job.admit_live(&send).unwrap()).collect();
    assert!(jobs[3].admit_live(&stale).is_none());
    assert!(jobs[4].admit_live(&send).is_none());
    assert!(wakes.is_empty() && dismissed.is_empty());
    jobs[3].cancel();
    drop(permits.pop().unwrap());
    assert!(dismissed.is_empty());
    assert_eq!(wakes.try_recv(), Ok(()));
    let resumed = jobs[4].admit_live(&send).unwrap();
    assert!(jobs[3].admit_live(&stale).is_none());
    drop(resumed);
    assert_eq!(dismissed.try_recv(), Ok(()));
    drop(permits);
    assert!(wakes.is_empty() && dismissed.is_empty());
}

/// Hold the first local turn while 63 distinct panes queue. The next visible owner must
/// recover via the single capacity event, without a new keystroke or a resident thread.
#[test]
fn history_search_local_capacity_retries_overflow_on_credit_event() {
    let executor = history_search::LocalExecutor::default();
    let (resume, released) = crossbeam_channel::bounded(1);
    let (started, first) = crossbeam_channel::bounded(1);
    let mut panes = Vec::new();
    for index in 0..64_u64 {
        let (mut pane, _) = pane_and_worker_handles();
        pane.activate_display();
        let pause = released.clone();
        let ready = started.clone();
        pane.search_jobs.install_test_executor(
            executor.clone(),
            move || {
                if index == 0 {
                    ready.send(()).unwrap();
                    pause.recv_timeout(Duration::from_secs(10)).unwrap();
                }
            },
            |_| true,
        );
        let mut field = SearchState::new();
        field.bind_pane(index + 1);
        field.defer_history(true);
        field.mode = sonicterm_ui::search::SearchMode::Regex;
        field.set_query("hit", pane.parser.lock().grid());
        pane.request_overlay_view(pane.display_key(), index + 1, Some(&mut field), 0, None, None);
        assert!(pane.adopt_display_view());
        if index == 0 {
            first.recv_timeout(Duration::from_secs(10)).unwrap();
        }
        panes.push(pane);
    }
    assert_eq!(executor.queued(), 63);
    let mut app =
        App::__test_new_projected_app(Default::default(), Default::default(), Default::default());
    let id = app.__test_seed_tab("overflow");
    let owner = app.__test_main_window_id().unwrap();
    let pane = app.registry.pane(id).unwrap();
    pane.parser.lock().advance(&b"hit\r\n".repeat(600));
    let (send, events) = crossbeam_channel::unbounded();
    pane.search_jobs.install_test_executor(
        executor.clone(),
        || {},
        move |pane| send.send(pane).is_ok(),
    );
    app.open_search();
    assert!(app.search_handle_ime_commit(owner, "hit"));
    assert_eq!(executor.queued(), 63);
    assert!(events.is_empty());
    resume.send(()).unwrap();
    executor.wait_idle();
    assert_eq!(events.try_recv(), Ok(0));
    assert!(events.is_empty());
    app.history_search_ready(0);
    executor.wait_idle();
    assert_eq!(events.try_recv(), Ok(id));
    app.history_search_ready(id);
    let field = app.registry.windows[&owner].tab_states[0].search.as_ref().unwrap();
    assert_eq!(field.matches.len(), 600);
    assert!(!field.history_pending() && executor.idle() && events.is_empty());
    drop(panes);
}
