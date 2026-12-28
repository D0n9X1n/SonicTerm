//! Exercise the actual display producer, its single credit and its existing VT wake.

use super::*;
use crate::app::spawn_pane::spawn_pane_tests::pane_and_worker_handles;
use sonicterm_ui::search::{find_in_grid, SearchState};
use winit::keyboard::{Key, ModifiersState, NamedKey};

#[cfg(all(test, any(windows, unix)))]
#[path = "spawn_pane_snapshot_search_tests_revision_tests.rs"]
mod revision_tests;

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
    for depth in [4096, 8192] {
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
        // Include the first publication's bounded loans, then allow one loan per input turn.
        let initial_rows = inspected.load(Ordering::Relaxed);
        assert!(initial_rows <= 2048);
        let mut steps = 0;
        while !worker.wakeups().is_empty() {
            steps += 1;
            assert!(steps <= depth + 2, "no self-wake after completion");
            worker.service(&handles, || notifications += 1);
            if pane.publication.has_ready() {
                adopt(&mut pane, &mut field);
            }
        }
        assert!(steps >= (top as usize - initial_rows).div_ceil(64));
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
        let (mut pane, handles, mut worker, mut field) = setup(4096);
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
    let (mut pane, handles, mut worker, mut field) = setup(4096);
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
    let (mut pane, handles, mut worker, mut field) = setup(4096);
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
    let (mut pane, handles, mut worker, mut field) = setup(4096);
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
    assert_eq!(field.matches.len(), 4097);
    worker.finish();
}

#[cfg(any(windows, unix))]
// Start the real worker before the edit. The private event channel stands in for the native
// proxy; a flush must instead deliver its matching publication through the PTY token.
fn live_search(depth: usize) -> (App, WindowId, u64, PaneVtHandles, SnapshotWorker) {
    let mut app =
        App::__test_new_projected_app(Default::default(), Default::default(), Default::default());
    let id = app.__test_seed_tab("live");
    let owner = app.__test_main_window_id().unwrap();
    let pane = app.registry.pane(id).unwrap();
    *pane.redraw_target.lock() = Some(owner);
    pane.parser.lock().grid_mut().set_scrollback_limit(depth);
    pane.parser.lock().advance(&b"hit\r\n".repeat(depth));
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
    let (mut app, owner, id, handles, mut worker) = live_search(4096);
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
    let (mut app, owner, id, handles, mut worker) = live_search(4096);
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
    assert_eq!(field.work().rows_scanned, 4097);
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

// Deliver one possible native redraw per publication. A held parser ensures that only the
// installed viewport can supply the frame. Record the field actually passed to the renderer,
// not whether a search event or a partial publication happened to reach the event loop.
#[cfg(any(windows, unix))]
fn record_search_present(
    app: &mut App,
    owner: WindowId,
    handles: &PaneVtHandles,
    presented: &mut Vec<SearchState>,
) {
    use crate::app::redraw::redraw_dispatch_tests::{at_ms, fake_now, set_fake_now};
    set_fake_now(at_ms(fake_now(), 100));
    record_search_present_now(app, owner, handles, presented);
}

// Keep the caller's virtual clock unchanged so a test can drive a redraw inside a pacing period.
#[cfg(any(windows, unix))]
fn record_search_present_now(
    app: &mut App,
    owner: WindowId,
    handles: &PaneVtHandles,
    presented: &mut Vec<SearchState>,
) {
    use sonicterm_gpu::core::{FrameOutcome, PresentOutcome};
    use sonicterm_render_model::{AckReceipt, AckRows, SnapshotSource};
    let _guard = handles.parser.lock();
    assert!(app.admit_installed_redraw(owner));
    let outer = sonicterm_ui::pane::Rect::new(0.0, 0.0, 800.0, 480.0);
    let Some(frame) = app.capture_display_frame(owner, outer).unwrap() else {
        return;
    };
    app.present_projected(
        owner,
        &frame,
        &Default::default(),
        &Default::default(),
        |app, source| {
            source.lend(|panes| {
                let pane = &panes[frame.active_pos];
                let tab = &app.registry.windows[&owner].tab_states[frame.tab_index];
                presented.push(tab.search.as_ref().unwrap().clone());
                FrameOutcome {
                    outcome: PresentOutcome::Presented,
                    receipts: vec![AckReceipt::from_read(
                        frame.active_pos,
                        pane.id,
                        pane.grid,
                        AckRows::All,
                    )],
                }
            })
        },
        |_, _| true,
    )
    .unwrap();
}

// Drain real publication credits; a flush owns delivery independently of a search wake.
#[cfg(any(windows, unix))]
fn drive_search_publications(
    app: &mut App,
    owner: WindowId,
    handles: &PaneVtHandles,
    worker: &mut SnapshotWorker,
    revision: bool,
) -> Vec<SearchState> {
    use crate::app::output_event::OutputEvent;
    let mut presented = Vec::new();
    if revision {
        let mut event = None;
        worker.flush(handles, || {
            handles.send_output_with(|window_id| {
                event = Some(OutputEvent::Pane { window_id, pane_id: handles.pane_id });
                true
            })
        });
        app.service_output_event(event.unwrap(), None);
        record_search_present(app, owner, handles, &mut presented);
    }
    for _ in 0..256 {
        if worker.wakeups().is_empty() {
            break;
        }
        let mut notified = false;
        worker.service(handles, || notified = true);
        if notified {
            app.history_search_ready(handles.pane_id);
            record_search_present(app, owner, handles, &mut presented);
        }
    }
    assert!(worker.wakeups().is_empty() && worker.search.is_none());
    presented
}

// The first and second edits share a literal prefix. The revision changes just one live row,
// so the worker also exercises the retained-hit merge without requiring a new query epoch.
#[cfg(any(windows, unix))]
fn check_single_correct_present(revision: bool) {
    use crate::app::redraw::redraw_dispatch_tests::{fake_now, set_fake_now, test_base};
    let (mut app, owner, pane_id, handles, mut worker) = live_search(1024);
    set_fake_now(test_base());
    app.__test_set_dispatch_clock(fake_now);
    assert!(app.search_handle_ime_commit(owner, "hi"));
    let prime = drive_search_publications(&mut app, owner, &handles, &mut worker, false);
    assert!(!prime.last().unwrap().history_pending());
    let before = prime.last().unwrap().work();
    let query = if revision {
        process_pane_vt_batch_and_publish(
            &handles,
            b"hit",
            None,
            &mut None,
            &mut SyncLatch::default(),
            None,
            |_| {},
        );
        "hi"
    } else {
        assert!(app.search_handle_ime_commit(owner, "t"));
        "hit"
    };
    let frames = drive_search_publications(&mut app, owner, &handles, &mut worker, revision);
    let parser = handles.parser.lock();
    let expected = find_in_grid(parser.grid(), query, false);
    let states: Vec<_> =
        frames.iter().map(|field| (field.history_pending(), field.matches.len())).collect();
    assert_eq!(states, [(false, expected.len())], "one complete frame, no provisional present");
    let field = &frames[0];
    assert_eq!(field.query, query);
    assert_eq!(field.matches, expected);
    assert_eq!(field.last_revision, parser.grid().revision());
    assert_eq!(field.current_match().unwrap().row, parser.grid().scrollback_len() as u32);
    assert_eq!(field.work().full_scans, before.full_scans);
    assert_eq!(field.work().rows_scanned - before.rows_scanned, if revision { 1 } else { 1024 });
    assert_eq!(prime.len(), 1);
    assert_eq!(app.registry.pane(pane_id).unwrap().observed_output_generation, u64::from(revision));
    drop(parser);
    worker.finish();
}

/// A literal extension within the worker budget must present only its complete result.
#[cfg(any(windows, unix))]
#[test]
fn history_search_single_correct_present_for_literal_edit() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    check_single_correct_present(false);
}

/// A PTY flush can deliver the first search view independently of the completion event.
/// A short refresh must present the full result and acknowledge its generation together.
#[cfg(any(windows, unix))]
#[test]
fn history_search_single_correct_present_for_output_revision() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    check_single_correct_present(true);
}

/// An interrupted suffix cannot withhold coherent viewport progress indefinitely. Repeated
/// revisions must reach the renderer before quiescence, each with its own visible hits.
#[cfg(any(windows, unix))]
#[test]
fn history_search_single_correct_present_preserves_churn_progress() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    use crate::app::redraw::redraw_dispatch_tests::{fake_now, set_fake_now, test_base};
    let (mut app, owner, pane_id, handles, mut worker) = live_search(4096);
    set_fake_now(test_base());
    app.__test_set_dispatch_clock(fake_now);
    assert!(app.search_handle_ime_commit(owner, "hit"));
    let mut presented = Vec::new();
    for turn in 0..8 {
        let mut parser = handles.parser.lock();
        parser.grid_mut().goto(0, 0);
        parser.advance(if turn % 2 == 0 { b"hit" } else { b"---" });
        let revision = parser.grid().revision();
        drop(parser);
        handles.output_generation.fetch_add(1, Ordering::Release);
        worker.service(&handles, || {});
        app.history_search_ready(pane_id);
        let before = presented.len();
        record_search_present(&mut app, owner, &handles, &mut presented);
        if presented.len() > before {
            let field = presented.last().unwrap();
            assert!(field.history_pending());
            assert_eq!(field.last_revision, revision);
            assert_eq!(
                field.matches.iter().any(|hit| hit.row == field.scrollback_len),
                turn % 2 == 0
            );
        }
    }
    assert!(presented.len() >= 4, "continued output must show bounded progress");
    let finished = drive_search_publications(&mut app, owner, &handles, &mut worker, false);
    assert_eq!(finished.len(), 1);
    assert!(!finished[0].history_pending());
    assert_eq!(finished[0].matches, find_in_grid(handles.parser.lock().grid(), "hit", false));
    worker.finish();
}

/// At the upper end of a short scan, an eager consumer must not leave a second publication
/// queued for the very same edit, even if it delays drawing until the worker drains.
#[cfg(any(windows, unix))]
#[test]
fn history_search_single_correct_present_when_completion_is_queued() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    use crate::app::redraw::redraw_dispatch_tests::{fake_now, set_fake_now, test_base};
    let (mut app, owner, pane_id, handles, mut worker) = live_search(2048);
    set_fake_now(test_base());
    app.__test_set_dispatch_clock(fake_now);
    assert!(app.search_handle_ime_commit(owner, "hit"));
    worker.service(&handles, || {});
    app.history_search_ready(pane_id);
    let mut notifications = 0;
    for _ in 0..256 {
        if worker.wakeups().is_empty() {
            break;
        }
        worker.service(&handles, || notifications += 1);
    }
    assert_eq!(notifications, 0, "a short scan needs no replacement publication");
    assert!(!app.registry.pane(pane_id).unwrap().publication.has_ready());
    let mut presented = Vec::new();
    record_search_present(&mut app, owner, &handles, &mut presented);
    assert_eq!(presented.len(), 1);
    assert!(!presented[0].history_pending());
    assert_eq!(presented[0].matches.len(), 2048);
    worker.finish();
}

/// A quiet, over-budget scan must paint the viewport before the suffix finishes. The same
/// continuation resumes without further output and accounts for each row exactly once.
#[cfg(any(windows, unix))]
#[test]
fn history_search_single_correct_present_preserves_quiet_progress() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    use crate::app::redraw::redraw_dispatch_tests::{fake_now, set_fake_now, test_base};
    let (mut app, owner, pane_id, handles, mut worker) = live_search(8192);
    set_fake_now(test_base());
    app.__test_set_dispatch_clock(fake_now);
    let loans = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = Arc::clone(&loans);
    app.registry.pane(pane_id).unwrap().search_jobs.inspect_segments(move |_| {
        observed.fetch_add(1, Ordering::Relaxed);
    });
    assert!(app.search_handle_ime_commit(owner, "hit"));
    worker.service(&handles, || {});
    assert!(worker.search.is_some());
    let first = loans.load(Ordering::Relaxed);
    assert!(first <= 32);
    app.history_search_ready(pane_id);
    let mut presented = Vec::new();
    record_search_present(&mut app, owner, &handles, &mut presented);
    assert_eq!(presented.len(), 1);
    assert!(presented[0].history_pending());
    assert_eq!(presented[0].count_label(), "…");
    assert_eq!(presented[0].matches.len(), 23);
    worker.service(&handles, || panic!("the suffix still exceeds one loan"));
    assert_eq!(loans.load(Ordering::Relaxed), first + 1);
    let finished = drive_search_publications(&mut app, owner, &handles, &mut worker, false);
    assert_eq!(finished.len(), 1);
    assert!(!finished[0].history_pending());
    assert_eq!(finished[0].matches, find_in_grid(handles.parser.lock().grid(), "hit", false));
    assert_eq!(finished[0].work().rows_scanned, 8193);
    worker.finish();
}

/// A forced geometry capture during synchronized output gets only its viewport. The held
/// batch must not grant a history turn even when the entire suffix would fit inline.
#[cfg(any(windows, unix))]
#[test]
fn history_search_single_correct_present_refit_does_not_scan_held_history() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    let (mut pane, handles, mut worker, mut field) = setup(1024);
    let key = pane.display_key();
    pane.stage_view(key, pane.publication.overlay_for(key), true);
    pane.search_jobs.inspect_segments(|_| panic!("refit cannot scan held history"));
    use super::super::spawn_pane_tests::{test_base, worker_step};
    let mut flush = OutputFlush::new(7, &handles);
    let mut sends = Vec::new();
    worker_step(&handles, &mut flush, b"\x1b[?2026hhi", test_base(), &mut sends);
    assert!(flush.held.is_some() && sends.is_empty());
    let (_writer, output) = crossbeam_channel::bounded::<u8>(1);
    let (_updates, policy) = crossbeam_channel::bounded(1);
    let mut notices = 0;
    let mut wake = || {
        assert!(!worker.wakeups().is_empty());
        assert!(worker
            .wait_for_input(&output, &policy, Duration::ZERO, &handles, &flush, || notices += 1)
            .is_none());
    };
    wake();
    adopt(&mut pane, &mut field);
    assert!(field.history_pending());
    wake();
    assert_eq!(notices, 1);
    assert!(!pane.publication.has_ready());
    worker.finish();
}

/// Output arriving during the first offscreen loan must keep its place in the PTY channel
/// and stop further inline loans. The visible result still belongs to the captured revision.
#[cfg(any(windows, unix))]
#[test]
fn history_search_single_correct_present_yields_to_new_input() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    let (mut pane, handles, mut worker, mut field) = setup(1024);
    let (writer, output) = crossbeam_channel::bounded::<u8>(1);
    let (_updates, policy) = crossbeam_channel::bounded(1);
    pane.search_jobs.inspect_segments(move |_| writer.try_send(42).expect("only one loan"));
    let flush = OutputFlush::new(7, &handles);
    assert!(worker
        .wait_for_input(&output, &policy, Duration::ZERO, &handles, &flush, || {})
        .is_none());
    adopt(&mut pane, &mut field);
    assert!(field.history_pending());
    assert_eq!(output.try_recv(), Ok(42));
    assert!(worker.search.is_some());
    worker.finish();
}

// A short document would fit in one inline turn. Count actual loans, not just notifications,
// so the first history row must wait for viewport credit and the next input turn.
#[cfg(any(windows, unix))]
fn check_cooperative_query(query: &str, mode: sonicterm_ui::search::SearchMode) {
    use sonicterm_ui::search::{find_regex_in_grid, SearchMode};
    let (mut pane, handles, mut worker, mut field) = setup(1024);
    field.defer_history(true);
    field.mode = mode;
    field.set_query(query, pane.parser.lock().grid());
    pane.request_overlay_view(pane.display_key(), 7, Some(&mut field), 0, None, None);
    let loans = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = Arc::clone(&loans);
    pane.search_jobs.inspect_segments(move |_| {
        observed.fetch_add(1, Ordering::Relaxed);
    });
    worker.service(&handles, || {});
    assert_eq!(loans.load(Ordering::Relaxed), 0, "first publication is viewport only");
    adopt(&mut pane, &mut field);
    assert!(field.history_pending());
    assert_eq!(field.mode, mode);
    for turn in 1..=32 {
        assert!(!worker.wakeups().is_empty());
        worker.service(&handles, || {});
        assert_eq!(loans.load(Ordering::Relaxed), turn, "one loan per continuation");
        if pane.publication.has_ready() {
            adopt(&mut pane, &mut field);
            break;
        }
    }
    assert!(!field.history_pending());
    let parser = pane.parser.lock();
    let expected = match mode {
        SearchMode::Regex => find_regex_in_grid(parser.grid(), query, false).unwrap(),
        SearchMode::Substring => find_in_grid(parser.grid(), query, false),
    };
    assert_eq!(field.matches, expected);
    assert_eq!(field.last_revision, parser.grid().revision());
    drop(parser);
    worker.finish();
}

/// A short regular expression must still yield before borrowing any offscreen row.
#[cfg(any(windows, unix))]
#[test]
fn history_search_inline_regex_stays_cooperative() {
    if !crate::app::pty_test_support::isolated() {
        check_cooperative_query("h.t", sonicterm_ui::search::SearchMode::Regex);
    }
}

/// The literal limit counts UTF-8 bytes rather than characters, even on a no-hit document.
#[cfg(any(windows, unix))]
#[test]
fn history_search_inline_long_literal_stays_cooperative() {
    if !crate::app::pty_test_support::isolated() {
        let query = "é".repeat(128) + "t";
        assert_eq!(query.len(), 257);
        check_cooperative_query(&query, sonicterm_ui::search::SearchMode::Substring);
    }
}

/// A policy wake delivered after the first loan stops both explicit demand and a real flush
/// before a second loan. Neither path consumes the policy message on behalf of the VT select.
#[cfg(any(windows, unix))]
#[test]
fn history_search_inline_policy_preempts_demand_and_flush() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    for flushing in [false, true] {
        let (mut pane, handles, mut worker, mut field) = setup(1024);
        // The seed query already visited the empty screen. Count only this document's work.
        let before = field.work().rows_scanned;
        let (_writer, output) = crossbeam_channel::bounded::<u8>(1);
        let (updates, policy) = crossbeam_channel::bounded(1);
        pane.search_jobs.inspect_segments(move |_| {
            updates.try_send(42_u64).expect("policy must preempt the second loan");
        });
        let mut notices = 0;
        if flushing {
            worker.flush_with_input(&handles, || !policy.is_empty(), || notices += 1);
        } else {
            let flush = OutputFlush::new(7, &handles);
            assert!(worker
                .wait_for_input(&output, &policy, Duration::ZERO, &handles, &flush, || notices += 1)
                .is_none());
        }
        assert_eq!(notices, 1);
        assert_eq!(policy.try_recv(), Ok(42));
        assert!(worker.search.is_some());
        adopt(&mut pane, &mut field);
        assert!(field.history_pending());
        assert_eq!(field.matches.len(), 23);
        pane.search_jobs.inspect_segments(|_| {});
        finish_history(&mut pane, &handles, &mut worker, &mut field);
        assert_eq!(field.work().rows_scanned - before, 1025);
        worker.finish();
    }
}

/// The production flush closure lives inside the PTY loop. Pin both channel inputs there
/// in addition to exercising the injected predicate against actual matcher loans above.
#[test]
fn history_search_inline_flush_wires_output_and_policy() {
    let source = include_str!("spawn_pane_worker.rs");
    let compact: String = source.split_whitespace().collect();
    // A turn on the reader thread leaves the search at once, because the reader has its pipe to serve.
    let after_output = "input_ready=||inline||!output.is_empty()||!policy.is_empty();views.flush_with_input(handles,input_ready,notify)";
    let after_quiet = "input_ready=||!output.is_empty()||!policy.is_empty();views.flush_with_input(handles,input_ready,notify)";
    assert_eq!(
        (compact.matches(after_output).count(), compact.matches(after_quiet).count()),
        (1, 1)
    );
}

/// Revoke the exact active request while the first loan is off-lock. The worker cannot
/// continue or occupy the ready slot, and a replacement edit must retain its wake.
#[cfg(any(windows, unix))]
#[test]
fn history_search_inline_revocation_drops_inflight_loan() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    for action in ["edit", "hide", "detach", "close"] {
        let (mut pane, handles, mut worker, mut field) = setup(1024);
        let (started, first) = crossbeam_channel::bounded(1);
        let (resume, paused) = crossbeam_channel::bounded(1);
        pane.search_jobs.inspect_segments(move |_| {
            started.try_send(()).unwrap();
            paused.recv_timeout(Duration::from_secs(10)).unwrap();
        });
        let thread = std::thread::spawn(move || {
            worker.service(&handles, || panic!("revoked publication"));
            (worker, handles)
        });
        first.recv_timeout(Duration::from_secs(10)).unwrap();
        match action {
            "edit" => {
                field.defer_history(true);
                field.set_query("it", pane.parser.lock().grid());
                pane.request_overlay_view(pane.display_key(), 7, Some(&mut field), 0, None, None);
            }
            "hide" => pane.hide_display(),
            "detach" => pane.detach_display(),
            _ => pane.retire_display(),
        }
        resume.send(()).unwrap();
        let (mut worker, handles) = thread.join().unwrap();
        assert!(!pane.publication.has_ready() && worker.search.is_none());
        assert!(worker.producer.search_credit());
        assert!(!worker.wakeups().is_empty(), "{action} wake lost");
        pane.search_jobs.inspect_segments(|_| {});
        worker.service(&handles, || assert_eq!(action, "edit"));
        if action == "edit" {
            adopt(&mut pane, &mut field);
            assert_eq!(field.query, "it");
            assert!(!field.history_pending());
            assert_eq!(field.matches, find_in_grid(pane.parser.lock().grid(), "it", false));
        } else {
            assert!(!pane.publication.has_ready() && worker.wakeups().is_empty());
        }
        worker.finish();
    }
}

/// Resize the grid before staging layout demand. The mailbox still accepts the old key,
/// so only the next loan's document check can prevent a stale viewport publication.
#[cfg(any(windows, unix))]
#[test]
fn history_search_inline_lost_document_aborts_before_replacement() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    let (mut pane, handles, mut worker, mut field) = setup(1024);
    let parser = Arc::clone(&pane.parser);
    pane.search_jobs.inspect_segments(move |_| parser.lock().resize(48, 12));
    let mut notices = 0;
    worker.service(&handles, || notices += 1);
    assert_eq!(pane.parser.lock().grid().cols, 48);
    assert_eq!(notices, 0, "a lost document cannot publish its preview");
    assert!(worker.producer.search_credit() && worker.search.is_none());
    assert!(!pane.publication.has_ready());
    pane.search_jobs.inspect_segments(|_| {});
    pane.display_resized();
    assert!(!pane.adopt_display_view());
    assert!(!worker.wakeups().is_empty());
    worker.service(&handles, || notices += 1);
    assert_eq!(notices, 1);
    adopt(&mut pane, &mut field);
    assert_eq!(field.visible_rows, 12);
    finish_history(&mut pane, &handles, &mut worker, &mut field);
    worker.finish();
}
