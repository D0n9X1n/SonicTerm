//! Delayed thumb demand and revocation at the frozen frame boundary.

use super::*;
use crate::app::{output_event::OutputEvent, spawn_pane::publish_grid_change};
use sonicterm_mcp_server::test_support::SignalProbe;

// Seed the actual press history into the projection before withholding the sole producer.
fn frozen_thumb(child: bool) -> (App, WindowId, u64) {
    let (mut app, owner, pane_id) = thumb_fixture(child);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.panes[&pane_id].display_changed();
    window.reconcile_display_views();
    assert_eq!(window.panes[&pane_id].display_view().unwrap().payload.grid.scrollback_len(), 100);
    (app, owner, pane_id)
}

// The button-up is not a cancellation. Only the last missed target may reach a producer.
fn release_frozen_thumb(window: &mut WindowState, target: u16) {
    move_thumb_to(window, 15);
    move_thumb_to(window, target);
    assert!(window.end_scrollbar_drag(sonicterm_cfg::config::ScrollbarMode::Auto, Instant::now()));
    window.mouse_down = false;
    assert!(window.thumb_binding.as_ref().unwrap().pending());
}

fn thumb_release_ticket(pane: &crate::app::PaneState) -> u64 {
    let (send, event) = std::sync::mpsc::channel();
    pane.change_signal.reader_released(|ticket| send.send(ticket).is_ok());
    event.try_recv().expect("idle thumb must arm local service before the failed probe")
}

// An off-loop reader releases once. No byte, redraw collection or polling may be needed
// to commit the last move. While held, the sibling still lends its newest projection.
#[test]
fn frozen_thumb_reader_release_converges_without_output_or_a_guarded_frame() {
    use crate::app::frame_counters::{DispatchScope, DispatchTotals};
    use crate::app::redraw::redraw_dispatch_tests::{fake_now, set_fake_now, test_base};
    use crate::app::redraw::RedrawCause;
    use crate::app::window_state::window_redraw_requests_for as requests;
    use sonicterm_gpu::core::{FrameOutcome, PresentOutcome};
    use sonicterm_render_model::SnapshotSource;
    use std::sync::{atomic::Ordering, mpsc};
    for (child, serviced) in [(false, false), (false, true), (true, false), (true, true)] {
        let (mut app, owner, pane_id) = frozen_thumb(child);
        set_fake_now(test_base());
        app.__test_set_dispatch_clock(fake_now);
        let pane = &app.registry.windows[&owner].panes[&pane_id];
        let initial = pane.display_view().unwrap().clone();
        let sequence = pane.change_signal.sequence();
        let parser = pane.parser.clone();
        let (ready, acquired) = mpsc::channel();
        let (release, done) = mpsc::channel::<()>();
        let timeout = Duration::from_secs(5);
        std::thread::scope(|scope| {
            let holder = scope.spawn(move || {
                let _guard = parser.lock();
                ready.send(()).unwrap();
                done.recv_timeout(timeout).is_ok()
            });
            acquired.recv_timeout(timeout).unwrap();
            let window = app.registry.windows.get_mut(&owner).unwrap();
            release_frozen_thumb(window, 40);
            assert!(window.redraw.request_in_flight);
            assert!(window.redraw.cause_pending(RedrawCause::Scrollbar));
            let sibling = window.tab_states[0].tree.leaves()[0];
            let peer = window.panes.get_mut(&sibling).unwrap();
            peer.parser.lock().advance(b"S");
            publish_grid_change(&peer.output_generation, &peer.change_signal);
            assert!(peer.adopt_display_view());
            let totals = Arc::new(DispatchTotals::default());
            let dispatch = DispatchScope::enter(Some(Arc::clone(&totals)));
            let frame =
                DisplayFrame::capture(window, Rect::new(0., 0., 400., 120.)).unwrap().unwrap();
            assert_eq!(frame.entries[0].view.payload.grid.row_at_abs(0).unwrap()[0].ch, 'S');
            assert!(Arc::ptr_eq(&frame.entries[1].view, &initial));
            // A fade can finish on the old commit before the reader releases. A chrome-only
            // presentation earns no row receipts, so it cannot queue a competing clearance.
            if serviced {
                assert!(app.admit_published_redraw(owner, pane_id, initial.key()));
                let outcome = app
                    .present_projected(
                        owner,
                        &frame,
                        &Default::default(),
                        &Default::default(),
                        |_, source| {
                            source.lend(|panes| assert_eq!(panes.len(), 2));
                            FrameOutcome {
                                outcome: PresentOutcome::Presented,
                                receipts: Vec::new(),
                            }
                        },
                        |_, _| panic!("no row receipts"),
                    )
                    .unwrap();
                assert!(matches!(outcome, Some(PresentOutcome::Presented)));
            } else {
                assert_eq!(frame.project(window).unwrap().len(), 2);
            }
            drop(dispatch);
            assert_eq!(totals.locks.load(Ordering::Relaxed), 0);
            let _ = release.send(());
            assert!(holder.join().unwrap(), "motion or projection waited on the parser");
        });
        let window = &app.registry.windows[&owner];
        assert_eq!(window.redraw.request_in_flight, !serviced);
        assert_eq!(window.redraw.cause_pending(RedrawCause::Scrollbar), !serviced);
        let ticket = thumb_release_ticket(&window.panes[&pane_id]);
        let pending = requests(window);
        let expose = window.redraw.cause_generation(RedrawCause::Expose);
        app.handle_local_view_released(pane_id, ticket);
        let window = &app.registry.windows[&owner];
        let pane = &window.panes[&pane_id];
        let view = pane.display_view().unwrap();
        assert_eq!(view.payload.viewport_top_abs, Some(40));
        assert_eq!(view.payload.grid.view_top_abs(), 40);
        assert_eq!(pane.viewport_top_abs, Some(40));
        assert_eq!(view.key().viewport_write, initial.key().viewport_write + 1);
        assert_eq!(view.output_generation, initial.output_generation);
        assert_eq!(pane.change_signal.sequence(), sequence);
        assert!(window.thumb_binding.is_none());
        pane.change_signal.reader_released(|_| panic!("no repeat after adoption"));
        // A pending fade carries the Expose itself; only a serviced fade needs a new ask.
        let expected = if serviced { pending + 1 } else { pending };
        assert!(window.redraw.request_in_flight);
        assert_eq!(requests(window), expected);
        assert_eq!(window.redraw.cause_generation(RedrawCause::Expose), expose + 1);
        app.handle_local_view_released(pane_id, ticket);
        let window = &app.registry.windows[&owner];
        assert_eq!(requests(window), expected);
        assert_eq!(window.redraw.cause_generation(RedrawCause::Expose), expose + 1);
        assert!(!app.registry.pane_mut(pane_id).unwrap().service_local_view());
    }
}

// Capture after ten evictions. Only later evictions rebase the pin; a target past the
// new tail follows it. Withhold the producer during motion and again during adoption.
#[test]
fn frozen_thumb_wakes_one_producer_and_resolves_once_at_its_eviction_baseline() {
    for child in [false, true] {
        for (target, expected, later) in [(75, Some(75), Some(65)), (95, None, None)] {
            let (mut app, owner, pane_id) = frozen_thumb(child);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let pane = &window.panes[&pane_id];
            let initial = pane.display_view().unwrap().clone();
            let producer = pane.view_producer.try_recv().unwrap();
            let _ = producer.wakeups().try_recv();
            let parser = pane.parser.clone();
            let mut held = parser.lock();
            release_frozen_thumb(window, target);
            held.grid_mut().set_scrollback_limit(90);
            assert_eq!(held.grid().scrollback_evicted(), 10);
            drop(held);
            assert_eq!(producer.wakeups().len(), 1, "quiet worker needs one coalesced demand");
            let pane = window.panes.get_mut(&pane_id).unwrap();
            assert!(Arc::ptr_eq(pane.display_view().unwrap(), &initial));
            pane.change_signal.reader_released(|_| panic!("worker owns this capture"));
            // Return custody only for capture so adoption cannot rebuild a discarded ready slot.
            pane.return_producer.try_send(producer).unwrap();
            assert!(pane.service_local_view());
            let producer = pane.view_producer.try_recv().unwrap();
            assert!(pane.publication.has_ready());
            let event = OutputEvent::Pane { window_id: owner, pane_id };
            let now = crate::app::sync_clock::origin() + Duration::from_secs(10);
            // The bracket adds two batches behind one ready view; the quiet control adds none.
            let bracket = target == 95;
            if bracket {
                let mut worker = app.__test_pane_worker(owner, pane_id).unwrap();
                assert!(worker.batch(b"\x1b[?2026h", now).is_empty());
                app.service_output_event(event, now);
                let pane = app.registry.pane(pane_id).unwrap();
                assert!(pane.publication.has_ready());
                assert!(Arc::ptr_eq(pane.display_view().unwrap(), &initial));
                assert!(producer.wakeups().is_empty());
                assert_eq!(worker.batch(b"\x1b[?2026l", now), [owner]);
            }
            app.service_output_event(event, now);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            assert!(window.thumb_binding.is_none());
            let pane = window.panes.get_mut(&pane_id).unwrap();
            let first = pane.display_view().unwrap().clone();
            assert_eq!(pane.viewport_top_abs, expected);
            assert_eq!(first.payload.viewport_top_abs, expected);
            assert_eq!(first.payload.grid.view_top_abs(), expected.unwrap_or(90));
            assert_eq!(first.payload.grid.scrollback_evicted(), 10);
            assert_eq!(first.key().viewport_write, initial.key().viewport_write + 1);
            assert_eq!(first.output_generation, initial.output_generation);
            assert_eq!(first.key(), pane.display_key());
            assert_eq!(pane.presented_sync_resets, 0);
            pane.return_producer.try_send(producer).unwrap();
            assert_eq!(pane.adopt_display_view(), bracket, "only newer output needs a catch-up");
            let caught = pane.display_view().unwrap();
            assert_eq!(caught.output_generation, first.output_generation + 2 * u64::from(bracket));
            assert_eq!(caught.key(), first.key());
            assert!(!pane.service_local_view(), "no duplicate publication");
            parser.lock().grid_mut().set_scrollback_limit(80);
            publish_grid_change(&pane.output_generation, &pane.change_signal);
            assert!(pane.adopt_display_view());
            let latest = pane.display_view().unwrap();
            assert_eq!(latest.key(), first.key());
            assert_eq!(latest.payload.viewport_top_abs, later);
            assert_eq!(latest.payload.grid.view_top_abs(), later.unwrap_or(80));
        }
    }
}

// A cancelled motion does not own an earlier style refresh. The reader's one release must
// serve that refresh without a manual adoption, redraw pass or subsequent output event.
#[test]
fn frozen_thumb_cancel_keeps_a_pending_style_capture() {
    for child in [false, true] {
        for drag in [false, true] {
            let (mut app, owner, pane_id) = frozen_thumb(child);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let parser = window.panes[&pane_id].parser.clone();
            let held = parser.lock();
            window.display_style_changed();
            let pane = &window.panes[&pane_id];
            let key = pane.display_key();
            assert_ne!(pane.display_view().unwrap().key(), key);
            if drag {
                move_thumb_to(window, 40);
                assert!(window.panes[&pane_id].publication.pending_thumb().is_some());
            }
            window.cancel_thumb();
            drop(held);
            let ticket = thumb_release_ticket(&window.panes[&pane_id]);
            assert_local_refresh(&mut app, owner, pane_id, ticket, None);
        }
    }
}

// No manual adoption is allowed here: it would hide the missing release wake. A duplicate
// ticket cannot authorize another frame or settle a different viewport write.
fn assert_local_refresh(
    app: &mut App,
    owner: WindowId,
    pane_id: u64,
    ticket: u64,
    top: Option<u64>,
) {
    use crate::app::redraw::RedrawCause;
    let before = app.registry.windows[&owner].redraw.cause_generation(RedrawCause::Expose);
    for _ in 0..2 {
        app.handle_local_view_released(pane_id, ticket);
        let window = &app.registry.windows[&owner];
        let pane = &window.panes[&pane_id];
        let view = pane.display_view().unwrap();
        assert_eq!(view.key(), pane.display_key());
        assert_eq!(view.payload.viewport_top_abs, top);
        assert_eq!(pane.viewport_top_abs, top);
        assert_eq!(window.redraw.cause_generation(RedrawCause::Expose), before + 1);
        assert!(window.thumb_binding.is_none());
        pane.change_signal.reader_released(|_| panic!("refresh must settle on the first wake"));
    }
}

// Output can advance without changing the display key. Only a fully current commit may
// discard the gesture's capture wake; otherwise a held pane could miss its final output.
#[test]
fn frozen_thumb_cancel_checks_output_even_at_the_same_key() {
    for child in [false, true] {
        for changed in [false, true] {
            let (mut app, owner, pane_id) = frozen_thumb(child);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let pane = &window.panes[&pane_id];
            let first = pane.display_view().unwrap().clone();
            let parser = pane.parser.clone();
            let mut held = parser.lock();
            if changed {
                held.advance(b"Z");
                publish_grid_change(&pane.output_generation, &pane.change_signal);
            }
            move_thumb_to(window, 40);
            window.cancel_thumb();
            drop(held);
            let pane = &window.panes[&pane_id];
            assert_eq!(first.key(), pane.display_key());
            if changed {
                let ticket = thumb_release_ticket(pane);
                assert_local_refresh(&mut app, owner, pane_id, ticket, None);
                let view = app.registry.windows[&owner].panes[&pane_id].display_view().unwrap();
                assert_eq!(view.output_generation, first.output_generation + 1);
                assert_eq!(view.payload.grid.row_at_abs(100).unwrap()[0].ch, 'Z');
            } else {
                pane.change_signal.reader_released(|_| panic!("cancelled motion has no work"));
                assert!(Arc::ptr_eq(pane.display_view().unwrap(), &first));
            }
        }
    }
}

// A legacy assignment supersedes a queued drag before its release event is consumed.
#[test]
fn frozen_thumb_queued_release_serves_superseding_assignment() {
    for child in [false, true] {
        let (mut app, owner, pane_id) = frozen_thumb(child);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let parser = window.panes[&pane_id].parser.clone();
        let held = parser.lock();
        release_frozen_thumb(window, 40);
        drop(held);
        let ticket = thumb_release_ticket(&window.panes[&pane_id]);
        window.panes.get_mut(&pane_id).unwrap().viewport_top_abs = Some(30);
        assert_local_refresh(&mut app, owner, pane_id, ticket, Some(30));
    }
}

// A successful motion probe can still reject the press. It must not cancel the release
// already queued for a new screen's display demand.
#[test]
fn frozen_thumb_grid_mismatch_keeps_a_queued_refresh() {
    for child in [false, true] {
        let (mut app, owner, pane_id) = frozen_thumb(child);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let parser = window.panes[&pane_id].parser.clone();
        let mut held = parser.lock();
        held.grid_mut().enter_alt_screen();
        window.display_style_changed();
        drop(held);
        let ticket = thumb_release_ticket(&window.panes[&pane_id]);
        move_thumb_to(window, 40);
        assert!(window.thumb_binding.is_none());
        assert_local_refresh(&mut app, owner, pane_id, ticket, None);
        assert!(app.registry.windows[&owner].panes[&pane_id]
            .display_view()
            .unwrap()
            .payload
            .grid
            .is_alt());
    }
}

const REVOCATIONS: [&str; 10] =
    ["repin", "release", "legacy", "tabs", "transfer", "parser", "grid", "screen", "size", "blur"];

// After capture, the UI can only see published invalidation. Before capture the producer
// itself must check the real grid identity, screen epoch and size against the press.
fn revoke(app: &mut App, owner: WindowId, pane_id: u64, action: &str, after_ready: bool) {
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let pane = window.panes.get_mut(&pane_id).unwrap();
    match action {
        "repin" => pane.pin_viewport_top(Some(10)),
        "release" => assert!(pane.release_viewport()),
        "legacy" => pane.viewport_top_abs = Some(30),
        "tabs" => {
            window.tabs.activate(1);
            window.tabs.activate(0);
        }
        "transfer" => {
            let detached = window.panes.detach(pane_id).unwrap();
            assert!(window.panes.attach(detached).is_ok());
            window.reconcile_display_views();
        }
        "parser" | "grid" => {
            let mut grid = Grid::new(20, 3);
            for _ in 0..100 {
                grid.scroll_up(1);
            }
            if action == "parser" {
                pane.parser = Arc::new(Mutex::new(Parser::new(grid)));
            } else {
                let before = pane.parser.lock().grid().identity();
                assert_ne!(grid.identity(), before);
                *pane.parser.lock().grid_mut() = grid;
                if after_ready {
                    pane.display_changed();
                }
            }
        }
        "screen" => {
            let mut guard = pane.parser.lock();
            let before = guard.grid().screen_epoch();
            guard.grid_mut().enter_alt_screen();
            guard.grid_mut().leave_alt_screen();
            assert_ne!(guard.grid().screen_epoch(), before);
            drop(guard);
            if after_ready {
                pane.display_changed();
            }
        }
        "size" => {
            pane.parser.lock().resize(22, 3);
            if after_ready {
                pane.display_resized();
                pane.resize_pty(pane_id, 22, 3, (0, 0));
            }
        }
        "blur" => app.handle_window_focus_changed(owner, false),
        _ => unreachable!(),
    }
}

// Check immediately after event delivery as well as after another producer turn: an
// incorrect intermediate commit must not be hidden by rebuilding the current projection.
fn assert_revoked(app: &mut App, owner: WindowId, pane_id: u64, action: &str) {
    let window = app.registry.windows.get_mut(&owner).unwrap();
    assert!(window.thumb_binding.is_none(), "{action}");
    let pane = window.panes.get_mut(&pane_id).unwrap();
    let expected = match action {
        "release" => None,
        "legacy" => Some(30),
        _ => Some(10),
    };
    assert_eq!(pane.viewport_top_abs, expected, "{action}");
    if let Some(view) = pane.display_view() {
        assert_ne!(view.payload.viewport_top_abs, Some(40), "{action}");
    }
    pane.adopt_display_view();
    let view = pane.display_view().unwrap();
    assert_eq!(pane.viewport_top_abs, expected, "{action}");
    assert_eq!(view.payload.viewport_top_abs, expected, "{action}");
    assert_eq!(view.key(), pane.display_key(), "{action}");
    assert!(!pane.service_local_view(), "duplicate publication: {action}");
}

// A queued local release carries no authority after revocation, even on duplicate delivery.
#[test]
fn frozen_thumb_late_release_cannot_override_a_newer_command_or_owner() {
    for child in [false, true] {
        for action in REVOCATIONS {
            let (mut app, owner, pane_id) = frozen_thumb(child);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            move_thumb_to(window, 10);
            let parser = window.panes[&pane_id].parser.clone();
            let held = parser.lock();
            release_frozen_thumb(window, 40);
            drop(held);
            let ticket = thumb_release_ticket(&window.panes[&pane_id]);
            revoke(&mut app, owner, pane_id, action, false);
            app.handle_local_view_released(pane_id, ticket);
            app.handle_local_view_released(pane_id, ticket);
            assert_revoked(&mut app, owner, pane_id, action);
        }
    }
}

// Keep the endpoint out of UI custody while invalidating and delivering the event. The
// sole producer may decline a revoked request or return a replacement, never revive it.
fn worker_revocation(after_ready: bool) {
    use crate::app::spawn_pane::PaneVtHandles;
    for child in [false, true] {
        for action in REVOCATIONS {
            let (mut app, owner, pane_id) = frozen_thumb(child);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            move_thumb_to(window, 10);
            let pane = &window.panes[&pane_id];
            let original_key = pane.display_key();
            let producer = pane.view_producer.try_recv().unwrap();
            let _ = producer.wakeups().try_recv();
            let parser = pane.parser.clone();
            let held = parser.lock();
            release_frozen_thumb(window, 40);
            drop(held);
            assert_eq!(producer.wakeups().len(), 1, "{action}");
            // A queued pane event can outlive a withdrawn slot. Use the real output token
            // even when the producer has nothing left to publish by the time it runs.
            let pane = &window.panes[&pane_id];
            *pane.redraw_target.lock() = Some(owner);
            let handles = PaneVtHandles::from_pane_state(pane).with_pane_id(pane_id);
            let mut queued = None;
            handles.send_output_with(|window_id| {
                queued = Some(OutputEvent::Pane { window_id, pane_id });
                true
            });
            if !after_ready {
                revoke(&mut app, owner, pane_id, action, false);
            }
            let pane = app.registry.pane_mut(pane_id).unwrap();
            pane.return_producer.try_send(producer).unwrap();
            let built = pane.service_local_view();
            let producer = pane.view_producer.try_recv().unwrap();
            if after_ready {
                assert!(built && pane.publication.has_ready(), "{action}");
                revoke(&mut app, owner, pane_id, action, true);
                if matches!(action, "grid" | "screen" | "size") {
                    let key = app.registry.pane(pane_id).unwrap().display_key();
                    assert_ne!(
                        (key.layout_epoch, key.style_epoch),
                        (original_key.layout_epoch, original_key.style_epoch)
                    );
                }
            }
            app.service_output_event(queued.unwrap(), Instant::now());
            let pane = app.registry.pane(pane_id).unwrap();
            assert!(!pane.publication.has_ready(), "stale credit: {action}");
            pane.return_producer.try_send(producer).unwrap();
            assert_revoked(&mut app, owner, pane_id, action);
        }
    }
}

// Revocation while the worker wake is queued must prevent a delayed thumb commit.
#[test]
fn frozen_thumb_worker_revocation_before_capture() {
    worker_revocation(false);
}

// Even an already-built replacement needs current owner and gesture authority at adoption.
#[test]
fn frozen_thumb_worker_revocation_after_ready_before_output_service() {
    worker_revocation(true);
}
