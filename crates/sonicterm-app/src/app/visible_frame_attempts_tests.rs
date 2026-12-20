//! Projected acquisition attempts are forbidden even when the live parser is busy and counters are off.

use super::*;
use crate::app::{
    frame_counters::{lock_counted, try_lock_counted, AppFrameCounters},
    redraw::{
        redraw_dispatch_tests::{fake_now, set_fake_now, test_base},
        RedrawCause,
    },
};
use sonicterm_gpu::core::{FrameOutcome, PresentOutcome};
use sonicterm_render_model::{AckRows, GridRead, SnapshotSource};
use std::panic::{catch_unwind, AssertUnwindSafe};

fn split(child: bool, counted: bool) -> (App, WindowId, u64, u64, Rect) {
    let (mut app, owner, back, front, _) = visible_frame_tests::fixture(child, false);
    let main = app.registry.main_window_id.unwrap();
    let mut counters = counted.then(AppFrameCounters::new);
    for (id, window) in app.registry.windows.iter_mut() {
        window.redraw.frame_counters =
            counters.as_mut().map(|totals| totals.window_counters(*id == main));
    }
    app.frame_counters = counters;
    set_fake_now(test_base());
    app.__test_set_dispatch_clock(fake_now);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.reconcile_display_views();
    for id in [back, front] {
        let pane = window.panes.get_mut(&id).unwrap();
        pane.parser.lock().advance(b"frozen");
        crate::app::spawn_pane::publish_grid_change(&pane.output_generation, &pane.change_signal);
        assert!(pane.adopt_display_view());
    }
    window.mark_redraw(RedrawCause::Expose);
    (app, owner, back, front, Rect::new(0.0, 0.0, 400.0, 120.0))
}

// Hold both parsers across capture and settlement, then both writers across the lend. A bounded child turns
// any accidental blocking acquisition on the test thread into a failure instead of a hang.
#[cfg(any(windows, unix))]
#[test]
fn projected_attempts_frozen_lend_settles_with_busy_stores() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    for child in [false, true] {
        for counted in [false, true] {
            let (mut app, owner, back, front, outer) = split(child, counted);
            let window = &app.registry.windows[&owner];
            let parsers = [back, front].map(|id| Arc::clone(&window.panes[&id].parser));
            let images = [back, front].map(|id| Arc::clone(&window.panes[&id].inline_images));
            // Lock order: all parsers in layout order, then image writers inside the render callback.
            let mut live = parsers.each_ref().map(|parser| parser.lock());
            for parser in &mut live {
                parser.advance(b"\rlive");
            }
            let dispatch = app.frame_dispatch_scope();
            let frame = app.capture_display_frame(owner, outer).unwrap().unwrap();
            assert!(app.admit_published_redraw(owner, front, frame.entries[1].view.key()));
            let mut posts = Vec::new();
            let returned = app
                .present_projected(
                    owner,
                    &frame,
                    &BTreeSet::new(),
                    &HashMap::new(),
                    |_, source| {
                        let mut media = images.each_ref().map(|store| store.try_lock().unwrap());
                        for store in &mut media {
                            store.clear();
                        }
                        let receipts = source.lend(|panes| {
                            assert_eq!(panes.len(), 2);
                            panes
                                .iter()
                                .enumerate()
                                .map(|(index, pane)| {
                                    assert_eq!(pane.id, [back, front][index]);
                                    assert_eq!(pane.is_active, pane.id == front);
                                    assert!(matches!(pane.grid, GridRead::Frozen(_)));
                                    assert_eq!(pane.grid.row_at_abs(0).unwrap()[0].ch, 'f');
                                    assert_eq!(pane.inline_images[0].id, pane.id);
                                    AckReceipt::from_read(index, pane.id, pane.grid, AckRows::All)
                                })
                                .collect()
                        });
                        FrameOutcome { outcome: PresentOutcome::Presented, receipts }
                    },
                    |id, _| {
                        posts.push(id);
                        true
                    },
                )
                .unwrap();
            drop(dispatch);
            assert!(matches!(returned, Some(PresentOutcome::Presented)));
            assert_eq!(posts, [back, front]);
            let window = &app.registry.windows[&owner];
            assert!(window.redraw.attempt_started.is_none());
            for entry in &frame.entries {
                let pane = &window.panes[&entry.id];
                assert_eq!(pane.observed_output_generation, entry.view.output_generation);
                assert!(pane.publication.has_pending_clearance());
            }
            let snapshot = app.frame_counters_snapshot();
            assert_eq!(snapshot.is_some(), counted);
            if let Some(snapshot) = snapshot {
                assert_eq!(snapshot.app.count("ui_parser_locks"), Some(0));
                assert_eq!(snapshot.app.histogram_count("ui_parser_wait"), Some(0));
            }
            drop(live);
            assert!(TimedParserAcquire.probe(back, &parsers[0]).is_some());
        }
    }
}

// A failed live hover probe is invisible to lock totals. Each attempt runs inside a fresh
// admitted callback, after a nested capture, and repeats outside it to check unwind cleanup.
#[cfg(any(windows, unix))]
#[test]
fn projected_attempts_reject_acquisition_before_even_a_failed_probe() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    let mut missed = Vec::new();
    for child in [false, true] {
        for counted in [false, true] {
            for site in ["lock", "bounded", "probe", "deadline", "hover"] {
                let (mut app, owner, back, front, outer) = split(child, counted);
                let window = &app.registry.windows[&owner];
                let parser = Arc::clone(&window.panes[&back].parser);
                let free = Arc::clone(&window.panes[&front].parser);
                let _busy = parser.lock();
                assert!(free.try_lock().is_some());
                let dispatch = app.frame_dispatch_scope();
                let frame = app.capture_display_frame(owner, outer).unwrap().unwrap();
                assert!(app.admit_published_redraw(owner, front, frame.entries[1].view.key()));
                // Only the free sibling uses the blocking API. No timed call has a wait budget.
                let expired = Instant::now();
                let clock_reads = std::cell::Cell::new(0);
                let mut clock = || {
                    clock_reads.set(clock_reads.get() + 1);
                    fake_now()
                };
                let mut attempt = |app: &mut App| match site {
                    "lock" => drop(lock_counted(free.as_ref(), &mut clock, None)),
                    "bounded" => {
                        assert!(
                            try_lock_counted(parser.as_ref(), Duration::ZERO, &mut clock).is_none()
                        )
                    }
                    "probe" => assert!(TimedParserAcquire.probe(back, &parser).is_none()),
                    "deadline" => {
                        assert!(TimedParserAcquire.wait_until(back, &parser, expired).is_none())
                    }
                    "hover" => assert!(app.hover_lookup(owner, back, 0, 0).is_err()),
                    _ => unreachable!(),
                };
                let mut reached = false;
                let result = catch_unwind(AssertUnwindSafe(|| {
                    app.present_projected(
                        owner,
                        &frame,
                        &BTreeSet::new(),
                        &HashMap::new(),
                        |app, _| {
                            assert!(app.capture_display_frame(owner, outer).unwrap().is_some());
                            reached = true;
                            attempt(app);
                            FrameOutcome {
                                outcome: PresentOutcome::Presented,
                                receipts: Vec::new(),
                            }
                        },
                        |_, _| panic!("no receipt to post"),
                    )
                    .unwrap()
                }));
                assert!(reached, "callback did not reach {site}");
                match result {
                    Ok(_) => missed.push((child, counted, site)),
                    Err(payload) => {
                        assert_eq!(clock_reads.get(), 0, "{site} reached the counter clock");
                        let message = payload
                            .downcast_ref::<&str>()
                            .copied()
                            .or_else(|| payload.downcast_ref::<String>().map(String::as_str));
                        assert_eq!(message, Some("parser acquisition during projection"), "{site}");
                    }
                }
                // The enclosing dispatch must still honor its original counter gate.
                clock_reads.set(0);
                attempt(&mut app);
                assert_eq!(
                    clock_reads.get(),
                    if counted && matches!(site, "lock" | "bounded") { 2 } else { 0 }
                );
                drop(dispatch);
            }
        }
    }
    assert!(missed.is_empty(), "unnoticed (child, counted, site): {missed:?}");
}

// Neither a failed capture nor a rejected lease may leave the event thread inside projection.
#[test]
fn projected_attempts_restore_after_early_returns() {
    for child in [false, true] {
        for counted in [false, true] {
            let (mut app, owner, back, front, outer) = split(child, counted);
            let _dispatch = app.frame_dispatch_scope();
            let parser = Arc::clone(&app.registry.windows[&owner].panes[&back].parser);
            let absent = WindowId::from(987654321_u64);
            assert_eq!(
                app.capture_display_frame(absent, outer).err(),
                Some(FrameUnavailable::NoLayout)
            );
            assert!(TimedParserAcquire.probe(back, &parser).is_some());
            let frame = app.capture_display_frame(owner, outer).unwrap().unwrap();
            // A valid frame cannot substitute its owner for a missing presentation target.
            let missing = app
                .present_projected(
                    absent,
                    &frame,
                    &BTreeSet::new(),
                    &HashMap::new(),
                    |_, _| panic!("missing owner reached renderer"),
                    |_, _| panic!("missing owner posted clearance"),
                )
                .unwrap();
            assert!(missing.is_none());
            assert!(TimedParserAcquire.probe(back, &parser).is_some());
            assert!(app.admit_published_redraw(owner, front, frame.entries[1].view.key()));
            app.registry.windows[&owner].panes[&back].display_changed();
            assert!(app.capture_display_frame(owner, outer).unwrap().is_none());
            assert!(TimedParserAcquire.probe(back, &parser).is_some());
            let rejected = app
                .present_projected(
                    owner,
                    &frame,
                    &BTreeSet::new(),
                    &HashMap::new(),
                    |_, _| panic!("stale projection reached renderer"),
                    |_, _| panic!("stale projection posted clearance"),
                )
                .unwrap();
            assert!(rejected.is_none());
            assert!(TimedParserAcquire.probe(back, &parser).is_some());
        }
    }
}

// Bare code preserves scope boundaries without matching comments, strings or CRLF differences.
fn body(source: &str, signature: &str, end: &str) -> String {
    let method = source.split_once(signature).unwrap().1.split_once('{').unwrap().1;
    method.split_once(end).unwrap().0.split_whitespace().collect()
}

// Guard both real entry points before any lookup, including a missing owner or stale lease.
#[test]
fn projected_attempts_scope_capture_and_presentation_from_entry() {
    let (_, bridge) = crate::app::source_scan_support::code_views(include_str!("visible_frame.rs"));
    for signature in ["fn capture_display_frame(", "fn present_projected("] {
        let method = body(&bridge, signature, "\n    }");
        let first = method.split(';').find(|item| !item.starts_with("use")).unwrap();
        assert!(
            first.starts_with("#[cfg(test)]let")
                && !first.contains("let_=")
                && first.ends_with("invariants::projecting()"),
            "unscoped {signature}"
        );
    }
}

// Both native routes must reach the installed adapter under the same dispatch-wide scope,
// even without counters. A test-only direct draw cannot establish the native call path.
#[test]
fn projected_attempts_native_redraw_scope_covers_both_installed_routes() {
    use crate::app::source_scan_support::code_views;
    let (source, _) = code_views(include_str!("application_handler.rs"));
    let dispatch = body(&source, "fn window_event(", "\n    }");
    assert!(dispatch.starts_with(concat!(
        "#[cfg(any(test,feature=\"test-support\"))]let_projection=matches!(event,WindowEvent::RedrawRequested)",
        ".then(invariants::projecting);"
    )), "unscoped native redraw: {dispatch}");
    assert!(!dispatch.contains("drop(_projection)"));
    for (file, signature) in [
        (include_str!("window_event.rs"), "fn handle_main_redraw_requested("),
        (include_str!("child_window.rs"), "fn handle_child_window_event("),
    ] {
        let route = body(&code_views(file).1, signature, "\n    }");
        assert_eq!(route.matches(".admit_installed_redraw(win_id)").count(), 1, "{signature}");
        assert!(!route.contains(".admit_window_redraw("));
    }
    for file in [include_str!("window_event.rs"), include_str!("child_window_redraw.rs")] {
        let redraw = code_views(file).1;
        assert_eq!(redraw.matches(".draw_projected(").count(), 1);
        for forbidden in
            [".try_collect(", "HeldFrameSource", ".render_releasing(", "lock_parser(", ".try_lock("]
        {
            assert!(!redraw.contains(forbidden), "native draw bypasses projection: {forbidden}");
        }
    }
}

// A panic alone cannot prove the check preceded the counter gate or the raw acquisition.
#[test]
fn projected_attempts_check_before_counter_gates_and_raw_calls() {
    use crate::app::source_scan_support::code_views;

    let (bridge, _) = code_views(include_str!("visible_frame.rs"));
    let (counters, _) = code_views(include_str!("frame_counters.rs"));
    let timed = bridge.split_once("impl ParserAcquire for TimedParserAcquire {").unwrap().1;
    let (hover, _) = code_views(include_str!("path_target_hover.rs"));
    let (local, _) = code_views(include_str!("spawn_pane_snapshot.rs"));
    for (source, signature, end, boundary) in [
        (counters.as_str(), "fn lock_counted<", "\n}", "COUNTING"),
        (counters.as_str(), "fn try_lock_counted<", "\n}", "COUNTING"),
        (timed, "fn probe<", "\n    }", "parser.try_lock()"),
        (timed, "fn wait_until<", "\n    }", "parser.try_lock_until(deadline)"),
        (hover.as_str(), "fn hover_lookup(", "\n    }", "parser_handle.try_lock()"),
        (local.as_str(), "fn service_local_view(", "\n    }", "self.parser.try_lock()"),
        (local.as_str(), "fn service_local_clearance(", "\n    }", "self.parser.try_lock()"),
    ] {
        let method = body(source, signature, end);
        let prefix = method.split_once(boundary).unwrap().0;
        assert!(
            ["super::", "super::super::", "crate::app::"].iter().any(|path| prefix.contains(
                &format!(
                    "#[cfg(any(test,feature=\"test-support\"))]{path}invariants::parser_attempt();"
                )
            )),
            "unchecked {signature}"
        );
    }
}

// Losing even the last store must leave the earlier pane's existing ticket usable, release
// every partial list and keep the same text available for a paced retry without more output.
#[cfg(any(windows, unix))]
#[test]
fn draw_media_busy_visible_store_defers_only_this_frame() {
    use crate::app::redraw::FrameSettlement;
    if crate::app::pty_test_support::isolated() {
        return;
    }
    for child in [false, true] {
        for counted in [false, true] {
            for last in [false, true] {
                let (mut app, owner, back, front, outer) = split(child, counted);
                let frame = app.capture_display_frame(owner, outer).unwrap().unwrap();
                let window = app.registry.windows.get_mut(&owner).unwrap();
                let prior = frame.project(window).unwrap();
                let before = (window.last_render, window.stream_clock, window.redraw.last_present);
                let parsers = [back, front].map(|id| Arc::clone(&window.panes[&id].parser));
                let hidden = window.tab_states[1].active_pane;
                let hidden_images = Arc::clone(&window.panes[&hidden].inline_images);
                let busy = if last { front } else { back };
                let store = Arc::clone(&window.panes[&busy].inline_images);
                let first = window.panes[&back].inline_images.try_snapshot().unwrap().images;
                let owners = Arc::strong_count(&first);
                let _guards = parsers.each_ref().map(|parser| parser.lock());
                let _hidden = hidden_images.lock();
                let writing = store.lock();
                let _scope = app.frame_dispatch_scope();
                assert!(app.admit_installed_redraw(owner));
                let rejected = app.present_projected(
                    owner,
                    &frame,
                    &Default::default(),
                    &Default::default(),
                    |_, _| panic!("partial image collection reached the renderer"),
                    |_, _| panic!("image miss posted clearance"),
                );
                assert_eq!(
                    rejected.unwrap_err(),
                    FrameUnavailable::Contended { pane_id: busy, images: true }
                );
                drop(writing);
                assert_eq!(Arc::strong_count(&first), owners);
                let window = app.registry.windows.get_mut(&owner).unwrap();
                assert_eq!(
                    before,
                    (window.last_render, window.stream_clock, window.redraw.last_present)
                );
                assert!(
                    window.redraw.attempt_started.is_none()
                        && window.redraw.attempt_sync_resets.is_empty()
                );
                assert!(frame.entries.iter().all(|entry| {
                    let pane = &window.panes[&entry.id];
                    pane.observed_output_generation == 0
                        && !pane.publication.has_pending_clearance()
                }));
                let floor = window.retry_not_before.expect("missing retry floor");
                // Empty masks validate both pre-existing tickets without clearing any rows.
                let receipts = frame
                    .entries
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| {
                        AckReceipt::from_read(
                            index,
                            entry.id,
                            GridRead::Frozen(&entry.view.payload.grid),
                            AckRows::Rows(Default::default()),
                        )
                    })
                    .collect();
                assert!(frame.settle_projected(
                    window,
                    prior,
                    FrameSettlement::Presented,
                    receipts,
                    |_, _| panic!("empty mask cleared rows")
                ));
                for id in [back, front] {
                    assert!(window.panes[&id].display.damage.presented_layout_for_test().is_some());
                }
                set_fake_now(floor);
                assert!(app.admit_installed_redraw(owner));
                let again = app.capture_display_frame(owner, outer).unwrap().unwrap();
                let mut posts = Vec::new();
                let outcome = app
                    .present_projected(
                        owner,
                        &again,
                        &Default::default(),
                        &Default::default(),
                        |_, source| {
                            let receipts = source.lend(|panes| {
                                assert_eq!(panes.len(), 2);
                                panes
                                    .iter()
                                    .enumerate()
                                    .map(|(index, pane)| {
                                        assert_eq!(pane.inline_images[0].id, pane.id);
                                        AckReceipt::from_read(
                                            index,
                                            pane.id,
                                            pane.grid,
                                            AckRows::All,
                                        )
                                    })
                                    .collect()
                            });
                            FrameOutcome { outcome: PresentOutcome::Presented, receipts }
                        },
                        |pane, _| {
                            posts.push(pane);
                            true
                        },
                    )
                    .unwrap();
                assert!(matches!(outcome, Some(PresentOutcome::Presented)));
                assert_eq!(posts, [back, front]);
                assert!(app.registry.windows[&owner].retry_not_before.is_none());
                let totals = app.frame_counters_snapshot();
                assert_eq!(totals.is_some(), counted);
                if let Some(totals) = totals {
                    let record = &totals.windows.iter().find(|(id, _)| *id == owner).unwrap().1;
                    assert_eq!(record.count("snapshot_collections"), Some(2));
                    assert_eq!(record.count("snapshot_image_misses"), Some(1));
                    assert_eq!(record.count("contention_retry_armed"), Some(1));
                    assert_eq!(record.count("snapshot_pending"), Some(0));
                    assert_eq!(record.count("contention_images"), Some(0));
                    assert_eq!(record.histogram_count("parser_lock_wait"), Some(0));
                    assert_eq!(totals.app.count("ui_parser_locks"), Some(0));
                }
            }
        }
    }
}

// The writer can change a placement after text capture and again after collection. The
// descriptor must use the list and revision taken together at draw, even on a recovery draw.
#[test]
fn draw_media_revision_is_draw_local_and_stable_through_assembly() {
    for child in [false, true] {
        let (mut app, owner, back, front, outer) = split(child, false);
        let frame = app.capture_display_frame(owner, outer).unwrap().unwrap();
        let store = Arc::clone(&app.registry.windows[&owner].panes[&front].inline_images);
        let parser = Arc::clone(&app.registry.windows[&owner].panes[&back].parser);
        let _busy = parser.lock();
        for col in [2, 4] {
            store.lock()[0].col = col;
            let expected = store.try_snapshot().unwrap();
            let witness = Arc::downgrade(&expected.images);
            let revision = expected.revision;
            drop(expected);
            app.registry.windows.get_mut(&owner).unwrap().mark_redraw(RedrawCause::DeviceRecovered);
            set_fake_now(fake_now() + Duration::from_secs(1));
            assert!(app.admit_installed_redraw(owner));
            let result = app
                .present_projected(
                    owner,
                    &frame,
                    &Default::default(),
                    &Default::default(),
                    |_, source| {
                        let mut newer = store.try_lock().expect("draw held image lock");
                        newer[0].col = col + 1;
                        source.lend(|panes| {
                            assert_eq!(panes[1].inline_media_revision, revision);
                            assert_eq!(panes[1].inline_images[0].col, col);
                            assert_eq!(Arc::as_ptr(&panes[1].inline_images), witness.as_ptr());
                        });
                        assert!(witness.upgrade().is_none(), "list survived assembly");
                        FrameOutcome { outcome: PresentOutcome::Presented, receipts: Vec::new() }
                    },
                    |_, _| panic!("no receipts"),
                )
                .unwrap();
            assert!(matches!(result, Some(PresentOutcome::Presented)));
            assert_ne!(store.try_snapshot().unwrap().revision, revision);
        }
    }
}

// A VT section publishes its Sync word before applying images. A real store probe can see
// the new pixels beside the previous closed text. Even a forced draw must not lend that pair.
#[test]
fn draw_media_open_sync_does_not_escape_through_a_closed_text_view() {
    use crate::app::spawn_pane::{publish_pane_vt_batch_with, PaneVtHandles, SyncLatch};
    for child in [false, true] {
        let (mut app, owner, _, front, outer) = split(child, false);
        let frame = app.capture_display_frame(owner, outer).unwrap().unwrap();
        assert!(app.admit_installed_redraw(owner));
        let pane = &app.registry.windows[&owner].panes[&front];
        let handles = PaneVtHandles::from_pane_state(pane);
        let mut latch = SyncLatch::for_pane(&handles);
        let mut batch = |bytes: &[u8]| {
            publish_pane_vt_batch_with(
                &handles,
                bytes,
                None,
                &mut None,
                &mut latch,
                crate::app::media::decode_inline_image,
                |_| {},
                fake_now,
                |_| panic!("unexpected reply"),
            )
        };
        batch(b"\x1b[?2026h\rN\x1bPq#1~~-~~\x1b\\");
        assert!(pane.parser.lock().synchronized_output().set);
        assert!(!frame.entries[1].view.payload.facts.synchronized_output().set);
        let newer = pane.inline_images.try_snapshot().unwrap();
        assert_eq!(newer.len(), 2);
        let result = app
            .present_projected(
                owner,
                &frame,
                &Default::default(),
                &Default::default(),
                |_, source| {
                    source.lend(|panes| {
                        assert_eq!(panes[1].grid.row_at_abs(0).unwrap()[0].ch, 'f');
                        assert_ne!(
                            panes[1].inline_media_revision, newer.revision,
                            "synchronized pixels leaked"
                        );
                    });
                    FrameOutcome { outcome: PresentOutcome::Presented, receipts: Vec::new() }
                },
                |_, _| panic!("unexpected clearance"),
            )
            .unwrap();
        assert!(result.is_none() || matches!(result, Some(PresentOutcome::Presented)));
        batch(b"\x1b[?2026l");
        let pane = app.registry.pane_mut(front).unwrap();
        assert!(pane.adopt_display_view_at(fake_now()));
        let released = app.capture_display_frame(owner, outer).unwrap().unwrap();
        set_fake_now(fake_now() + Duration::from_secs(1));
        assert!(app.admit_installed_redraw(owner));
        let result = app
            .present_projected(
                owner,
                &released,
                &Default::default(),
                &Default::default(),
                |_, source| {
                    source.lend(|panes| {
                        assert_eq!(panes[1].grid.row_at_abs(0).unwrap()[0].ch, 'N');
                        assert_eq!(panes[1].inline_media_revision, newer.revision);
                    });
                    FrameOutcome { outcome: PresentOutcome::Presented, receipts: Vec::new() }
                },
                |_, _| panic!("unexpected clearance"),
            )
            .unwrap();
        assert!(matches!(result, Some(PresentOutcome::Presented)));
    }
}
