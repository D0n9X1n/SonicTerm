use super::*;
use crate::app::App;
use sonicterm_ui::copy_mode::CopyModeState;
use sonicterm_ui::cursor::{BLINK_PHASE, BLINK_REST_AFTER};
use std::time::Duration;
use winit::window::WindowId;

/// An app with a seeded main window and one child window, as the redraw tests build them.
fn owners() -> (App, WindowId, WindowId) {
    let mut app = App::new(
        sonicterm_cfg::theme::Theme::default(),
        sonicterm_cfg::config::Config::default(),
        sonicterm_cfg::keymap::Keymap::default(),
    );
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child"]);
    (app, main, child)
}

/// Keep the active frame lease independent of later parser writes and window mutations.
fn frozen_frame(window: &crate::app::WindowState) -> crate::app::visible_frame::DisplayFrame {
    let outer = sonicterm_ui::pane::Rect::new(0.0, 0.0, 800.0, 480.0);
    crate::app::visible_frame::DisplayFrame::capture(window, outer).unwrap().unwrap()
}

// Keep the other window frontmost and the second leaf active. Seed the previous collection
// from that leaf so one new publication, then a repeat, leave distinct history bits.
#[cfg(any(windows, unix))]
fn split_cursor_owner(child: bool) -> (App, WindowId, WindowId, u64, u64, Instant) {
    use crate::app::redraw::{redraw_dispatch_tests::paced_owners, RedrawCause};

    let base = crate::app::sync_clock::origin() + Duration::from_secs(3600);
    let prior = base - Duration::from_secs(1);
    let (mut app, main, detached) = paced_owners(prior);
    let (owner, peer) = if child { (detached, main) } else { (main, detached) };
    let left = app.__test_child_active_pane(owner).unwrap();
    assert!(app.__test_child_split_active_right(owner));
    app.__test_set_frontmost_window(Some(peer));
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.redraw.last_present = Some(prior);
    window.mark_redraw(RedrawCause::Expose);
    assert!(!window.sync_frame_forced());
    let seed = frozen_frame(window);
    assert_eq!((seed.entries[0].id, seed.active_pos), (left, 1));
    let active = &seed.entries[seed.active_pos];
    assert!(window.tab_states[seed.tab_index].search.is_none());
    assert!(window.selection.is_none() && window.copy_mode.is_none());
    assert_eq!(active.view.output_generation, 0);
    let cursor = active.view.payload.grid.cursor();
    let blink = &mut window.cursor_blink;
    *blink = CursorBlink::new(prior);
    assert!(!blink.sample(prior, (active.id, cursor.row, cursor.col), true));
    assert!(!blink.note_output(prior, active.id, active.view.output_generation));
    let _ = blink.glide_deadline(prior, prior, Duration::from_secs(2));
    (app, owner, peer, left, active.id, base)
}

// Compare all clock state, including the pending glide wake a collection would consume.
#[cfg(any(windows, unix))]
fn blink_state(blink: &CursorBlink) -> impl PartialEq + std::fmt::Debug {
    (
        blink.epoch,
        blink.last_cursor,
        blink.last_frame_off,
        blink.last_input,
        blink.last_output,
        blink.output_bits,
        blink.glide_deadline.get(),
    )
}

#[cfg(any(windows, unix))]
fn check_projected_cursor(child: bool) {
    use crate::app::{
        frame_counters::{DispatchScope, DispatchTotals},
        redraw::redraw_dispatch_tests::{at_ms, set_fake_now},
    };
    use sonicterm_gpu::core::{FrameOutcome, PresentOutcome};
    use std::sync::{atomic::Ordering, Arc};

    // Bound a regression that waits for either live resource instead of using the lease.
    if crate::app::pty_test_support::isolated() {
        return;
    }
    let (mut app, owner, peer, left, right, base) = split_cursor_owner(child);
    let other = blink_state(&app.registry.windows[&peer].cursor_blink);
    set_fake_now(base);
    let mut worker = app.__test_pane_worker(owner, right).unwrap();
    worker.batch(b"seed", base);
    worker.batch(b"\x1b[4;7H", base);
    worker.batch(b"\x1b[?25h\x1b[5 q", base);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    assert!(window.panes.get_mut(&right).unwrap().adopt_display_view_at(base));
    let frame = frozen_frame(window);
    assert_eq!((frame.entries[0].id, frame.entries[0].view.output_generation), (left, 0));
    let entry = &frame.entries[frame.active_pos];
    assert_eq!((frame.active_pos, entry.id, entry.view.output_generation), (1, right, 3));
    assert_ne!(entry.view.serial, entry.view.output_generation);
    assert!(entry.view.payload.overlay.is_none() && entry.view.payload.facts.cursor_visible());
    let cursor = entry.view.payload.grid.cursor();
    assert_eq!((cursor.row, cursor.col), (3, 6));

    // The producer moves again without UI adoption. The callback must see neither its
    // position nor its newer generation, even when this same frame is presented twice.
    worker.batch(b"\x1b[9;12H\x1b[?25l\x1b[6 q", at_ms(base, 1));
    let pane = &window.panes[&right];
    assert_eq!(pane.output_generation.load(Ordering::Acquire), 4);
    assert!(!pane.cursor_visible.load(Ordering::Relaxed));
    let parser = Arc::clone(&pane.parser);
    let images = Arc::clone(&pane.inline_images);
    let totals = Arc::new(DispatchTotals::default());
    let first_sample = at_ms(base, 5);
    for (offset, bits) in [(0, 0b01), (100, 0b10)] {
        let admission = at_ms(base, offset + 2);
        set_fake_now(admission);
        // A repeat must still collect the cursor, even though its cell and generation match.
        let window = &app.registry.windows[&owner];
        let _ = window.cursor_blink.glide_deadline(admission, window.last_render, BLINK_PHASE);
        assert!(app.admit_published_redraw(owner, right, entry.view.key()));
        set_fake_now(at_ms(first_sample, offset));
        let completed = at_ms(first_sample, offset + 1);
        let busy = parser.lock();
        let scope = DispatchScope::enter(Some(Arc::clone(&totals)));
        let outcome = app
            .present_projected(
                owner,
                &frame,
                &Default::default(),
                &Default::default(),
                |app, source| {
                    let writing = images.try_lock().unwrap();
                    assert_eq!((busy.grid().cursor.row, busy.grid().cursor.col), (8, 11));
                    assert!(writing.is_empty());
                    assert_eq!(source.active, right);
                    assert!(
                        source.cursor_visible,
                        "the live hide must not suppress the frozen cursor"
                    );
                    assert!(source.panes[frame.active_pos].belongs_to(entry));
                    let blink = &app.registry.windows[&owner].cursor_blink;
                    assert_eq!(blink.last_cursor, Some((right, cursor.row, cursor.col)));
                    assert_eq!(blink.last_output, Some((right, entry.view.output_generation)));
                    assert_eq!(blink.output_bits, bits);
                    assert_eq!(blink.epoch, first_sample);
                    assert_eq!(blink.glide_deadline.get(), None);
                    assert_eq!(blink_state(&app.registry.windows[&peer].cursor_blink), other);
                    set_fake_now(completed);
                    FrameOutcome { outcome: PresentOutcome::Presented, receipts: Vec::new() }
                },
                |_, _| panic!("no receipt to clear"),
            )
            .unwrap();
        drop(scope);
        drop(busy);
        assert!(matches!(outcome, Some(PresentOutcome::Presented)));
        assert_eq!(app.registry.windows[&owner].redraw.last_present, Some(completed));
        assert_eq!(blink_state(&app.registry.windows[&peer].cursor_blink), other);
    }
    assert_eq!((totals.locks.load(Ordering::Relaxed), totals.wait.snapshot().count()), (0, 0));
}

/// The main callback samples its active lease once per collection, not once per live batch.
#[cfg(any(windows, unix))]
#[test]
fn projected_cursor_main_samples_active_publication_before_render() {
    check_projected_cursor(false);
}

/// A detached owner must update its own clock even when the main window is frontmost.
#[cfg(any(windows, unix))]
#[test]
fn projected_cursor_child_samples_active_publication_before_render() {
    check_projected_cursor(true);
}

/// Repeated draws of one lease must apply the drawing owner's palette mask to the
/// second leaf's DECTCEM, not the opposite sibling or the newer live setting. A closed
/// child attachment still masks the glyph but does not own IME or reset the blink clock.
#[cfg(any(windows, unix))]
#[test]
fn projected_cursor_visibility_tracks_frozen_leaf_and_owner_palette() {
    use crate::app::redraw::redraw_dispatch_tests::{at_ms, set_fake_now};
    use sonicterm_gpu::core::{FrameOutcome, PresentOutcome};
    use sonicterm_ui::ime::ImeCursorArea;
    use std::sync::{atomic::Ordering, Arc};

    if crate::app::pty_test_support::isolated() {
        return;
    }
    for child in [false, true] {
        for visible in [false, true] {
            let (mut app, owner, peer, left, right, base) = split_cursor_owner(child);
            set_fake_now(base);
            let detached = if child { owner } else { peer };
            let foreign = app.__test_seed_child_window(&["foreign"]);
            let outer = sonicterm_ui::pane::Rect::new(0.0, 0.0, 800.0, 480.0);
            assert!(app.__test_set_child_pane_viewport(owner, outer, 5.0, 20.0));
            let show = b"\x1b[?25h";
            let hide = b"\x1b[?25l";
            let opposite = if visible { hide } else { show };
            let mut worker = app.__test_pane_worker(owner, right).unwrap();
            worker.batch(b"\x1b[4;7H", base);
            worker.batch(if visible { show } else { hide }, base);
            app.__test_pane_worker(owner, left).unwrap().batch(opposite, base);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            for pane in [left, right] {
                assert!(window.panes.get_mut(&pane).unwrap().adopt_display_view_at(base));
            }
            let frame = frozen_frame(window);
            assert_eq!(frame.active_pos, 1);
            let active = &frame.entries[1];
            assert_eq!(active.id, right);
            assert_eq!(active.view.payload.facts.cursor_visible(), visible);
            assert_ne!(frame.entries[0].view.payload.facts.cursor_visible(), visible);
            worker.batch(opposite, at_ms(base, 1));
            assert_ne!(window.panes[&right].cursor_visible.load(Ordering::Relaxed), visible);
            let parsers = [left, right].map(|id| Arc::clone(&window.panes[&id].parser));
            let images = [left, right].map(|id| Arc::clone(&window.panes[&id].inline_images));
            let terminal = ImeCursorArea { pane_id: right, position: (430, 60), size: (5, 20) };
            // The expected mask is independent of the palette's input-ownership predicate.
            let cases = [
                (false, None, false),
                (true, None, !child),
                (true, Some(detached), child),
                (false, Some(detached), child),
                (true, Some(foreign), false),
                (false, Some(foreign), false),
            ];
            for (pass, (open, attachment, masked)) in cases.into_iter().enumerate() {
                if open {
                    app.interaction.command_palette.open();
                } else {
                    app.interaction.command_palette.close();
                }
                app.interaction.palette_attached_window = attachment;
                set_fake_now(at_ms(base, 100 + pass as u64 * 100));
                assert!(app.admit_published_redraw(owner, right, active.view.key()));
                // Lock order: both parsers through IME; lock image stores only inside the draw.
                let live = parsers.each_ref().map(|parser| parser.lock());
                let result = app
                    .present_projected(
                        owner,
                        &frame,
                        &Default::default(),
                        &Default::default(),
                        |app, source| {
                            let _media = images.each_ref().map(|store| store.try_lock().unwrap());
                            assert_eq!(source.active, right);
                            assert!(source.panes[1].belongs_to(active));
                            assert_eq!(
                                source.cursor_visible,
                                visible && !masked,
                                "child={child} visible={visible} pass={pass}"
                            );
                            let blink = &app.registry.windows[&owner].cursor_blink;
                            assert_eq!(blink.last_cursor, Some((right, 3, 6)));
                            assert_eq!(
                                blink.last_output,
                                Some((right, active.view.output_generation))
                            );
                            assert_eq!(blink.epoch, at_ms(base, 100));
                            assert_eq!(blink.output_bits, 1 << pass);
                            assert_eq!(blink.glide_deadline.get(), None);
                            FrameOutcome {
                                outcome: PresentOutcome::Presented,
                                receipts: Vec::new(),
                            }
                        },
                        |_, _| panic!("no cursor receipt"),
                    )
                    .unwrap();
                drop(live);
                assert!(matches!(result, Some(PresentOutcome::Presented)));
                let area = app.registry.windows[&owner].ime_cursor_throttle.last();
                assert_eq!(area, (!(open && masked)).then_some(terminal));
            }
        }
    }
}

/// A stale sibling or an open synchronized publication after admission rejects the entire
/// frame before either window's cursor clock can consume a deadline or record output.
#[cfg(any(windows, unix))]
#[test]
fn projected_cursor_stale_and_sync_deferred_frames_preserve_both_clocks() {
    use crate::app::{
        frame_counters::DeferRule,
        redraw::redraw_dispatch_tests::{at_ms, set_fake_now},
    };
    use std::sync::Arc;

    if crate::app::pty_test_support::isolated() {
        return;
    }
    for child in [false, true] {
        for synchronized in [false, true] {
            let (mut app, owner, peer, left, right, base) = split_cursor_owner(child);
            let before = blink_state(&app.registry.windows[&owner].cursor_blink);
            let other = blink_state(&app.registry.windows[&peer].cursor_blink);
            set_fake_now(base);
            let key = app.registry.windows[&owner].panes[&right].display_key();
            assert!(app.admit_published_redraw(owner, right, key));
            let now = at_ms(base, 1);
            set_fake_now(now);
            let bytes: &[u8] = if synchronized { b"\x1b[?2026h\x1b[4;7H" } else { b"\x1b[4;7H" };
            app.__test_pane_worker(owner, right).unwrap().batch(bytes, now);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let pane = window.panes.get_mut(&right).unwrap();
            // Take the same-key worker slot directly: normal UI adoption would hold an open
            // update too early to exercise the final synchronized recheck.
            pane.service_overlay_on_worker(right);
            let view = pane.take_ready_view(key).unwrap();
            assert_eq!(view.output_generation, 1);
            assert!(view.payload.overlay.is_none());
            assert_eq!(view.payload.facts.synchronized_output().set, synchronized);
            let parser = Arc::clone(&pane.parser);
            let images = Arc::clone(&pane.inline_images);
            let frame = frozen_frame(window);
            if !synchronized {
                window.panes[&left].display_changed();
            }
            assert_eq!(frame.is_current(window), synchronized);
            assert_eq!(window.projected_sync_defers(&frame, now), synchronized);
            let busy = parser.lock();
            let writing = images.lock();
            let outcome = app
                .present_projected(
                    owner,
                    &frame,
                    &Default::default(),
                    &Default::default(),
                    |_, _| panic!("rejected cursor reached the renderer"),
                    |_, _| panic!("rejected frame posted clearance"),
                )
                .unwrap();
            drop((writing, busy));
            assert!(outcome.is_none());
            let window = &app.registry.windows[&owner];
            assert_eq!(window.redraw.deferred_rule == Some(DeferRule::Sync), synchronized);
            assert_eq!(blink_state(&window.cursor_blink), before);
            assert_eq!(blink_state(&app.registry.windows[&peer].cursor_blink), other);
        }
    }
}

/// A newer batch moves the live cursor and reverses its visibility, steadiness and sync mode.
/// Neither those atomics nor a busy parser may replace the active publication's frame facts.
#[test]
fn frozen_cursor_uses_one_publication_for_position_phase_generation_and_glide() {
    use std::sync::{atomic::Ordering, Arc};

    for (style, visible, steady, sync_open) in [
        (b"\x1b[?25h\x1b[5 q".as_slice(), true, false, false),
        (b"\x1b[?25l\x1b[5 q", false, false, false),
        (b"\x1b[?25h\x1b[6 q", true, true, false),
        (b"\x1b[?25h\x1b[5 q\x1b[?2026h", true, false, true),
    ] {
        let (mut app, main, child) = owners();
        for owner in [main, child] {
            let window = app.registry.windows.get_mut(&owner).unwrap();
            window.reconcile_display_views();
            let pane_id = window.tab_states[window.tabs.active_index()].active_pane;
            let start = crate::app::sync_clock::origin();
            let mut worker = app.__test_pane_worker(owner, pane_id).unwrap();
            // Coalesce three batches into one view so its serial cannot stand in for generation.
            worker.batch(b"seed", start);
            worker.batch(b"\x1b[4;7H", start);
            worker.batch(style, start);
            let pane = app.registry.pane_mut(pane_id).unwrap();
            // At a synchronized deadline the worker publishes with the mode still open. Local
            // service cannot make this view, so retain the producer through UI acceptance.
            let mut producer = pane.view_producer.try_recv().unwrap();
            producer.service_viewport(
                pane.output_generation.load(Ordering::Acquire),
                |request| {
                    let mut parser = pane.parser.lock();
                    let grid = parser.grid_mut().freeze_view(request.top);
                    let facts = parser.display_facts(&grid);
                    Some(crate::app::pane_publication::PaneView {
                        grid,
                        facts,
                        viewport_top_abs: request.top,
                        viewport_anchor: request.anchor,
                        overlay: None,
                        recovery_proof: None,
                    })
                },
                || {},
            );
            let sample_at = start + crate::app::spawn_pane::SYNC_OUTPUT_TIMEOUT;
            assert!(pane.adopt_display_view_at(sample_at));
            let frame = frozen_frame(&app.registry.windows[&owner]);
            let active = &frame.entries[frame.active_pos];
            assert_eq!(active.id, pane_id);
            assert_eq!(active.view.output_generation, 3);
            assert_ne!(active.view.serial, active.view.output_generation);
            let facts = &active.view.payload.facts;
            assert_eq!(facts.cursor_visible(), visible);
            assert_eq!(facts.cursor_request().unwrap().steady, steady);
            assert_eq!(facts.synchronized_output().set, sync_open);

            // Deliberately advance the live sources only, without adopting a replacement.
            let visibility = if visible { "l" } else { "h" };
            let shape = if steady { 5 } else { 6 };
            let sync = if sync_open { "l" } else { "h" };
            let newer = format!("\x1b[9;12H\x1b[?25{visibility}\x1b[{shape} q\x1b[?2026{sync}");
            worker.batch(newer.as_bytes(), sample_at);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let pane = &window.panes[&pane_id];
            assert_eq!(pane.output_generation.load(Ordering::Acquire), 4);
            assert_ne!(pane.cursor_visible.load(Ordering::Relaxed), visible);
            assert_ne!(pane.cursor_steady.load(Ordering::Relaxed), steady);
            let parser = Arc::clone(&pane.parser);
            let live = parser.lock();
            assert_eq!((live.grid().cursor.row, live.grid().cursor.col), (8, 11));
            assert_ne!(live.synchronized_output().set, sync_open);
            window.cursor_blink = CursorBlink::new(sample_at);
            let first = sample_published_cursor(window, active, sample_at, true, true, true);
            assert!(!first.blink_off);
            assert_eq!(window.cursor_blink.last_cursor, Some((pane_id, 3, 6)));
            assert_eq!(window.cursor_blink.last_output, Some((pane_id, 3)));
            let next =
                sample_published_cursor(window, active, sample_at + BLINK_PHASE, true, true, true);
            assert_eq!(next.visible, visible, "raw DECTCEM is independent of the blink phase");
            assert_eq!(next.blink_off, visible && !steady);
            assert_eq!(window.cursor_blink.last_frame_off, next.blink_off);
            assert_eq!(next.glide_allowed, !sync_open, "only the frozen sync mode gates smooth");
            assert_eq!(window.cursor_blink.output_bits, 0, "the same frame is not new output");
            drop(live);
            window.panes[&pane_id].return_producer.try_send(producer).unwrap();
        }
    }
}

/// Only advances of the sampled publication count toward sustained output. Feed identical VT
/// batches to both cases, adopting each one in only one case, then sample an echo after input.
#[test]
fn frozen_cursor_glide_counts_published_advances_not_live_batches() {
    use std::sync::atomic::Ordering;

    for adopt in [false, true] {
        let (mut app, main, child) = owners();
        for owner in [main, child] {
            let window = app.registry.windows.get_mut(&owner).unwrap();
            window.reconcile_display_views();
            let pane_id = window.tab_states[window.tabs.active_index()].active_pane;
            let start = window.last_render;
            let mut worker = app.__test_pane_worker(owner, pane_id).unwrap();
            let window = app.registry.windows.get_mut(&owner).unwrap();
            window.cursor_blink = CursorBlink::new(start);
            let mut frame = frozen_frame(window);
            let seed = &frame.entries[frame.active_pos];
            assert_eq!(seed.view.output_generation, 0);
            assert!(sample_published_cursor(window, seed, start, true, true, true).glide_allowed);
            for step in 1..=5_u64 {
                let at = start + Duration::from_micros(step);
                worker.batch(b"x", at);
                let pane = window.panes.get_mut(&pane_id).unwrap();
                assert_eq!(pane.output_generation.load(Ordering::Acquire), step);
                if adopt {
                    assert!(pane.adopt_display_view_at(at));
                    frame = frozen_frame(window);
                }
                let active = &frame.entries[frame.active_pos];
                let generation = if adopt { step } else { 0 };
                assert_eq!(active.view.output_generation, generation);
                let sample = sample_published_cursor(window, active, at, true, true, true);
                assert_eq!(window.cursor_blink.last_output, Some((pane_id, generation)));
                assert_eq!(sample.glide_allowed, !adopt || step < 4, "adopt={adopt} step={step}");
            }
            if adopt {
                // The echo still advances the publication. Recent input, not a quiet frame,
                // must allow it to glide despite a full window of advancing generations.
                let typed = start + Duration::from_micros(6);
                window.cursor_blink.activity(typed);
                let echoed = typed + Duration::from_micros(1);
                worker.batch(b"y", echoed);
                assert!(window.panes.get_mut(&pane_id).unwrap().adopt_display_view_at(echoed));
                let echo = frozen_frame(window);
                let active = &echo.entries[echo.active_pos];
                assert_eq!(active.view.output_generation, 6);
                assert!(
                    sample_published_cursor(window, active, echoed, true, true, true).glide_allowed
                );
                assert_eq!(window.cursor_blink.output_bits.count_ones(), 6);
            }
        }
    }
}

/// Blink policy uses the frame's own viewport, but current window focus, setting and copy mode.
/// The renderer separately decides whether to draw a cursor or apply its permitted glide.
#[test]
fn frozen_cursor_respects_pinning_readonly_focus_and_settings_in_both_windows() {
    let (mut app, main, child) = owners();
    for owner in [main, child] {
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.reconcile_display_views();
        let pane_id = window.tab_states[window.tabs.active_index()].active_pane;
        let pane = window.panes.get_mut(&pane_id).unwrap();
        pane.parser.lock().grid_mut().scroll_up(2);
        pane.pin_viewport_top(Some(0));
        let pinned = frozen_frame(window);
        let history = &pinned.entries[pinned.active_pos];
        assert_eq!(history.view.payload.viewport_top_abs, Some(0));
        assert!(window.panes.get_mut(&pane_id).unwrap().release_viewport());
        let current = frozen_frame(window);
        let active = &current.entries[current.active_pos];
        assert!(active.view.payload.viewport_top_abs.is_none());
        assert_eq!(active.view.output_generation, history.view.output_generation);
        let start = window.last_render;
        let off = start + BLINK_PHASE;
        window.cursor_blink = CursorBlink::new(start);
        let first = sample_published_cursor(window, history, start, true, true, true);
        assert!(!first.blink_off);
        assert!(!sample_published_cursor(window, history, off, true, true, true).blink_off);
        let live = sample_published_cursor(window, active, off, true, true, false);
        assert!(live.blink_off, "returning to the same live cell preserves the phase");
        assert!(!live.glide_allowed, "smooth is disabled by configuration");
        // The reverse transition must not lend a newer pin to the unpinned frame either.
        window.panes.get_mut(&pane_id).unwrap().pin_viewport_top(Some(0));
        assert_eq!(window.panes[&pane_id].viewport_top_abs, Some(0));
        assert!(sample_published_cursor(window, active, off, true, true, true).blink_off);
        assert!(window.panes.get_mut(&pane_id).unwrap().release_viewport());
        assert!(!sample_published_cursor(window, active, off, false, true, true).blink_off);
        assert!(!sample_published_cursor(window, active, off, true, false, true).blink_off);
        window.set_copy_mode(Some(CopyModeState::read_only_at((0, 0))));
        assert!(!sample_published_cursor(window, active, off, true, true, true).blink_off);
        window.set_copy_mode(Some(CopyModeState::new_at((0, 0))));
        assert!(sample_published_cursor(window, active, off, true, true, true).blink_off);
    }
}

/// A clock samples on first, off in its second phase, and back on at the rest; a frame that finds
/// the cursor somewhere new restarts it, so output that moves the cursor shows it at once.
#[test]
fn a_moved_cursor_restarts_the_blink() {
    let start = Instant::now();
    let mut blink = CursorBlink::new(start);
    assert!(!blink.sample(start, (1, 0, 0), true), "the first phase is on");
    assert!(blink.sample(start + BLINK_PHASE, (1, 0, 0), true), "the second phase is off");
    // The cursor moved a column: the blink restarts on, mid-phase.
    assert!(!blink.sample(start + BLINK_PHASE, (1, 0, 1), true));
    // Another pane is another cursor, even at the same cell.
    assert!(blink.sample(start + BLINK_PHASE * 2, (1, 0, 1), true));
    assert!(!blink.sample(start + BLINK_PHASE * 2, (2, 0, 1), true));
    assert!(!blink.sample(start + BLINK_PHASE * 2 + BLINK_REST_AFTER, (2, 0, 1), true));
}

/// A frame that does not blink always shows the cursor, whatever the phase, and records that, so a
/// later activity does not ask for a redundant frame.
#[test]
fn a_cursor_that_does_not_blink_is_always_on() {
    let start = Instant::now();
    let mut blink = CursorBlink::new(start);
    // The first frame records the cursor, so the next one, in an off phase, keeps the clock.
    assert!(!blink.sample(start, (1, 0, 0), false));
    assert!(!blink.sample(start + BLINK_PHASE, (1, 0, 0), false), "off phase, not blinking");
    assert!(!blink.activity(start + BLINK_PHASE), "no off frame was drawn");
}

/// Activity during an off phase reports that the last frame hid the cursor, so the caller shows it
/// at once; activity restarts the blink on, and the next deadline is a whole phase later.
#[test]
fn activity_in_an_off_phase_asks_for_a_frame() {
    let start = Instant::now();
    let mut blink = CursorBlink::new(start);
    // The first frame records where the cursor is; a later frame at the same cell keeps the clock.
    assert!(!blink.sample(start, (1, 0, 0), true));
    let off_at = start + BLINK_PHASE + Duration::from_millis(10);
    assert!(blink.sample(off_at, (1, 0, 0), true));
    assert!(blink.activity(off_at), "the cursor was hidden, so a frame is owed now");
    assert!(!blink.sample(off_at, (1, 0, 0), true), "the restarted blink shows the cursor");
    assert_eq!(blink.deadline(off_at), Some(off_at + BLINK_PHASE));
}

/// About 28 blink frames are due in the 15 s after activity, then none, however long the window
/// stays idle; the last due frame shows the cursor.
#[test]
fn an_idle_window_stops_scheduling_blink_frames() {
    let start = Instant::now();
    let mut blink = CursorBlink::new(start);
    // The first frame records where the cursor is, so the frames below find it unmoved.
    assert!(!blink.sample(start, (1, 0, 0), true));
    let mut now = start;
    let mut frames = 0;
    let mut last_off = true;
    while let Some(deadline) = blink.deadline(now) {
        now = deadline;
        last_off = blink.sample(now, (1, 0, 0), true);
        frames += 1;
    }
    assert_eq!(frames, 29);
    assert!(!last_off, "the last frame shows the cursor");
    assert_eq!(blink.deadline(now + Duration::from_secs(3_600)), None);
}

/// A window blinks only with blinking on, focus, a visible cursor at the live view and no read-only
/// copy mode; the main and a child window answer alike, so both schedule blink deadlines.
#[test]
fn only_a_focused_live_visible_cursor_blinks_in_either_window() {
    let (mut app, main, child) = owners();
    for window_id in [main, child] {
        let window = app.registry.windows.get_mut(&window_id).unwrap();
        assert!(blinks(window, true, true), "a focused live cursor blinks");
        assert!(!blinks(window, false, true), "cursor_blink off");
        assert!(!blinks(window, true, false), "an unfocused window");
        let pane_id = window.tab_states[window.tabs.active_index()].active_pane;
        let pane = window.panes.get_mut(&pane_id).unwrap();
        pane.cursor_visible.store(false, std::sync::atomic::Ordering::Relaxed);
        assert!(!blinks(window, true, true), "a cursor the program hid");
        let pane = window.panes.get_mut(&pane_id).unwrap();
        pane.cursor_visible.store(true, std::sync::atomic::Ordering::Relaxed);
        pane.viewport_top_abs = Some(0);
        assert!(!blinks(window, true, true), "a view scrolled back");
        window.panes.get_mut(&pane_id).unwrap().viewport_top_abs = None;
        window.copy_mode = Some(CopyModeState::read_only_at((0, 0)));
        assert!(!blinks(window, true, true), "read-only mode");
        window.copy_mode = Some(CopyModeState::new_at((0, 0)));
        assert!(blinks(window, true, true), "ordinary copy mode keeps the blink");
    }
}

/// A headless window has no renderer, so it never blinks and schedules no blink deadline.
#[test]
fn a_window_without_a_renderer_never_blinks() {
    let (app, main, child) = owners();
    for window_id in [main, child] {
        assert!(!window_blinks(&app.registry.windows[&window_id]));
    }
    let now = Instant::now();
    assert!(
        app.frame_due_work_at(now)
            .iter()
            .all(|work| work.cause != crate::app::redraw::DueCause::Cursor),
        "no window without a renderer schedules a blink frame"
    );
}

/// Output that advances in at least 4 of the last 6 collections is sustained, so the cursor does
/// not glide through a flood; output right after input is its echo and is never sustained, so a
/// typed character or an arrow key still glides; a pane switch is not an advance.
#[test]
fn sustained_output_is_told_from_an_echo() {
    let start = Instant::now();
    let frame = Duration::from_millis(16);
    let mut clock = CursorBlink::new(start);
    let mut generation = 0;
    let mut sustained = false;
    for step in 0..6u32 {
        generation += 1;
        sustained = clock.note_output(start + frame * step, 1, generation);
    }
    assert!(sustained, "six advancing collections with no input are a flood");

    // A keystroke, then its echo: not sustained, even after a flood.
    let typed = start + frame * 7;
    clock.activity(typed);
    generation += 1;
    assert!(!clock.note_output(typed + frame, 1, generation), "the echo of a key glides");

    // Quiet output: one batch among idle collections is not sustained.
    let mut quiet = CursorBlink::new(start);
    for step in 0..6u32 {
        let advanced = u64::from(step == 3);
        assert!(!quiet.note_output(start + frame * step, 1, advanced), "step {step}");
    }

    // Switching panes is not an advance, whatever the generations.
    let mut switching = CursorBlink::new(start);
    for step in 0..6u32 {
        let pane = u64::from(step % 2);
        assert!(!switching.note_output(start + frame * step, pane, u64::from(step)));
    }
}

/// A glide deadline is armed once and kept: unrelated turns before it never push it later, a turn
/// after it passes without a collected frame arms the next one a whole period on, and a collected
/// frame clears it.
#[test]
fn the_glide_deadline_holds_still_under_unrelated_turns() {
    let start = Instant::now();
    let period = Duration::from_millis(16);
    let blink = CursorBlink::new(start);
    let armed = blink.glide_deadline(start, start, period);
    assert_eq!(armed, start + period);
    for turn in 1..=3u32 {
        let now = start + Duration::from_millis(u64::from(turn) * 5);
        assert_eq!(blink.glide_deadline(now, start, period), armed, "turn {turn} slid it");
    }
    // Past it with no frame collected (a deferred frame): the next one is a whole period away.
    let late = start + Duration::from_millis(20);
    assert_eq!(blink.glide_deadline(late, start, period), late + period);
    // A collected frame services it; the next is armed from that frame.
    let mut blink = blink;
    let _ = blink.sample(late, (1, 0, 0), false);
    assert_eq!(blink.glide_deadline(late, late, period), late + period);
}

/// A paste into a torn-out window whose cursor the last frame hid wakes that child window, not the
/// main one; with the cursor already shown no window is woken.
#[test]
fn a_paste_into_a_child_window_wakes_that_child() {
    let (mut app, _main, child) = owners();
    let window = app.registry.windows.get_mut(&child).unwrap();
    let pane = window.tab_states[window.tabs.active_index()].active_pane;
    let start = Instant::now();
    window.cursor_blink = CursorBlink::new(start);
    let _ = window.cursor_blink.sample(start, (pane, 0, 0), true);
    assert!(window.cursor_blink.sample(start + BLINK_PHASE, (pane, 0, 0), true), "hidden");
    assert_eq!(app.note_cursor_activity(pane), Some(child));
    assert_eq!(app.note_cursor_activity(pane), None, "already shown: nothing to wake");
}

/// The sustained-output rule on real programs: a typed character echoed by `cat` is one output
/// batch right after input, so the cursor may still glide; a `yes` flood, with no input, is
/// sustained within a few collections and stops the glide. Collections are taken every 16 ms from
/// the pane's real output generation, as a 60 Hz frame loop would.
#[cfg(unix)]
#[test]
fn a_real_echo_glides_and_a_real_flood_does_not() {
    use sonicterm_types::{CommandLaunch, TerminalLaunch};
    if crate::app::pty_test_support::isolated() {
        return;
    }
    let launch = |program: &str| {
        crate::app::pane_launch::PaneLaunch::for_terminal(TerminalLaunch {
            command: Some(CommandLaunch { program: program.into(), args: Vec::new() }),
            ..TerminalLaunch::default()
        })
    };
    let mut app = App::new(
        sonicterm_cfg::theme::Theme::default(),
        sonicterm_cfg::config::Config::default(),
        sonicterm_cfg::keymap::Keymap::default(),
    );
    app.__test_synthetic_main();
    let main = app.registry.main_window_id.unwrap();
    let generation = |app: &App, pane: u64| {
        app.registry.windows[&main].panes[&pane]
            .output_generation
            .load(std::sync::atomic::Ordering::Acquire)
    };
    let frame = Duration::from_millis(16);

    // Echo: `cat` prints each line it reads; one key stroke and its echo.
    app.new_tab_with_launch("echo", launch("cat"));
    let echo = app.registry.windows[&main].tab_states[0].active_pane;
    let mut clock = CursorBlink::new(Instant::now());
    for _ in 0..6 {
        std::thread::sleep(frame);
        let now = Instant::now();
        assert!(!clock.note_output(now, echo, generation(&app, echo)), "an idle pane is quiet");
    }
    clock.activity(Instant::now());
    app.__test_write_to_pane_with_broadcast(echo, b"x\n".to_vec());
    let mut echoed = false;
    for _ in 0..6 {
        std::thread::sleep(frame);
        let before = generation(&app, echo);
        echoed |= before > 0;
        assert!(!clock.note_output(Instant::now(), echo, before), "an echo is never sustained");
    }
    assert!(echoed, "cat echoed the line");

    // Flood: `yes` writes without input; once its output has run 250 ms it is sustained.
    app.new_tab_with_launch("flood", launch("yes"));
    let flood = app.registry.windows[&main].tab_states[1].active_pane;
    let mut clock = CursorBlink::new(Instant::now());
    let started = Instant::now();
    let mut sustained = false;
    while started.elapsed() < Duration::from_secs(3) && !sustained {
        std::thread::sleep(frame);
        sustained = clock.note_output(Instant::now(), flood, generation(&app, flood));
    }
    assert!(sustained, "a yes flood became sustained within 3 s");
}

/// A program's steady cursor request (DECSCUSR 2, 4 or 6) stops the blink and its deadlines in
/// either window; restoring the configured cursor blinks again. A blinking request never makes a
/// cursor blink while `cursor_blink` is off.
#[test]
fn a_steady_cursor_request_never_blinks() {
    let (mut app, main, child) = owners();
    for window_id in [main, child] {
        let window = app.registry.windows.get_mut(&window_id).unwrap();
        let pane_id = window.tab_states[window.tabs.active_index()].active_pane;
        let pane = window.panes.get_mut(&pane_id).unwrap();
        pane.cursor_steady.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(!blinks(window, true, true), "a steady request");
        let pane = window.panes.get_mut(&pane_id).unwrap();
        pane.cursor_steady.store(false, std::sync::atomic::Ordering::Relaxed);
        assert!(blinks(window, true, true), "the configured cursor blinks again");
        assert!(
            !blinks(window, false, true),
            "a blinking request never overrides cursor_blink off"
        );
    }
}

/// Input that finds the blink's hidden phase on screen asks its own window for one frame, even when
/// it changes nothing else and no program echoes it. With the cursor shown it asks for none.
#[test]
fn input_shows_a_hidden_cursor_once_without_an_echo() {
    use crate::app::window_state::window_redraw_requests_for;
    use winit::event::{Ime, WindowEvent};
    let (mut app, main, child) = owners();
    for (owner, other) in [(main, child), (child, main)] {
        let asks = |app: &App, id: WindowId| window_redraw_requests_for(&app.registry.windows[&id]);
        let before = (asks(&app, owner), asks(&app, other));
        for (hidden, wanted) in [(false, 0), (true, 1)] {
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let pane = window.tab_states[window.tabs.active_index()].active_pane;
            let drawn = Instant::now() - BLINK_PHASE;
            window.cursor_blink = CursorBlink::new(drawn);
            assert!(!window.cursor_blink.sample(drawn, (pane, 0, 0), true));
            if hidden {
                assert!(window.cursor_blink.sample(drawn + BLINK_PHASE, (pane, 0, 0), true));
            }
            // The order an input method delivers a commit in; only the first event owes the frame.
            for event in [Ime::Preedit(String::new(), None), Ime::Commit("a".into())] {
                let _dispatch = app.frame_dispatch_scope();
                app.do_window_event(None, owner, WindowEvent::Ime(event));
            }
            assert_eq!(asks(&app, owner) - before.0, wanted, "hidden {hidden}");
        }
        assert_eq!(asks(&app, other), before.1);
    }
}

/// Input whose handler asks for a frame shows a hidden cursor in that frame and adds none.
#[test]
fn input_that_draws_shows_a_hidden_cursor_in_its_own_frame() {
    use crate::app::window_state::window_redraw_requests_for;
    use winit::event::WindowEvent;
    let (mut app, main, child) = owners();
    for owner in [main, child] {
        let asked = [false, true].map(|hidden| {
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let pane = window.tab_states[window.tabs.active_index()].active_pane;
            let drawn = Instant::now() - BLINK_PHASE;
            window.cursor_blink = CursorBlink::new(drawn);
            assert!(!window.cursor_blink.sample(drawn, (pane, 0, 0), true));
            let sampled = if hidden { drawn + BLINK_PHASE } else { drawn };
            assert_eq!(window.cursor_blink.sample(sampled, (pane, 0, 0), true), hidden);
            let before = window_redraw_requests_for(window);
            let _dispatch = app.frame_dispatch_scope();
            app.do_window_event(None, owner, WindowEvent::Focused(true));
            window_redraw_requests_for(&app.registry.windows[&owner]) - before
        });
        assert!(asked[0] > 0, "gaining focus draws");
        assert_eq!(asked[0], asked[1]);
    }
}
