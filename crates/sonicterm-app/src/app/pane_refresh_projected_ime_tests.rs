//! IME ownership at the shared projected presentation boundary.

use crate::app::{
    frame_counters::{DispatchScope, DispatchTotals},
    media::InlineMediaPool,
    redraw::{
        redraw_dispatch_tests::{at_ms, paced_owners_in, set_fake_now, test_base},
        FrameSettlement,
    },
    visible_frame::DisplayFrame,
    App,
};
use sonicterm_cfg::keymap::Action;
use sonicterm_gpu::{
    core::{FrameOutcome, PresentOutcome, SkipReason, SurfaceRetryReason, SuspendedContext},
    device_errors::{DeviceGate, DeviceState},
};
use sonicterm_render_model::SnapshotSource;
use sonicterm_ui::{ime::ImeCursorArea, pane::Rect};
use sonicterm_vt::vt::CaptureStagingPool;
use std::sync::{atomic::Ordering, Arc};
use winit::window::WindowId;

#[cfg(test)]
#[path = "pane_refresh_projected_ime_tests_search_present_tests.rs"]
pub mod search_present_tests;

// The synthetic viewport contributes only cell metrics. The frame tiles two 80x24 grids
// with zero padding at a different physical origin, independent of the window scale.
fn ime_projection(child: bool) -> (App, WindowId, WindowId, DisplayFrame) {
    let base = test_base();
    let app = App::new(Default::default(), Default::default(), Default::default())
        .with_capture_staging_pool(CaptureStagingPool::new())
        .with_inline_media_pool(InlineMediaPool::new());
    let (mut app, main, detached) = paced_owners_in(app, base);
    let (owner, peer) = if child { (detached, main) } else { (main, detached) };
    assert!(app.__test_child_split_active_right(owner));
    app.__test_set_frontmost_window(Some(peer));
    for target in [owner, peer] {
        let pane_id = app.__test_child_active_pane(target).unwrap();
        let window = app.registry.windows.get_mut(&target).unwrap();
        assert!(window.window.is_none() && window.renderer.is_none());
        assert!(window.ime_cursor_throttle.should_update(ImeCursorArea {
            pane_id,
            position: (31, 47),
            size: (8, 16),
        }));
    }
    let active = app.__test_child_active_pane(owner).unwrap();
    let mut worker = app.__test_pane_worker(owner, active).unwrap();
    worker.batch(b"\x1b[4;6H", base);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.dpi_scale = 2.0;
    window.test_pane_viewport = Some((Rect::new(205.0, 301.0, 960.0, 480.0), 10.5, 20.25));
    assert!(window.panes.get_mut(&active).unwrap().adopt_display_view_at(base));
    let frame =
        DisplayFrame::capture(window, Rect::new(16.0, 37.0, 1680.0, 486.0)).unwrap().unwrap();
    assert_eq!((frame.entries.len(), frame.active_pos), (2, 1));
    let entry = &frame.entries[1];
    assert_eq!(entry.id, active);
    assert_eq!((entry.rect.x, entry.rect.y), (856.0, 37.0));
    // A later batch must not move the anchor for the already committed pixels.
    worker.batch(b"\x1b[9;12H", at_ms(base, 1));
    assert!(frame.is_current(window));
    set_fake_now(at_ms(base, 100));
    (app, owner, peer, frame)
}

// Row 3, column 5 at the right leaf's physical origin. Position truncates; cell size rounds up.
fn terminal_area(frame: &DisplayFrame) -> ImeCursorArea {
    ImeCursorArea { pane_id: frame.entries[1].id, position: (908, 97), size: (11, 21) }
}

// Keep both leaves busy through settlement. Each caller runs in a bounded subprocess so a
// blocking live lookup cannot hang the suite. Only the callback supplies the typed outcome.
fn present(
    app: &mut App,
    owner: WindowId,
    peer: WindowId,
    frame: &DisplayFrame,
    outcome: PresentOutcome,
    detach: bool,
) -> Option<ImeCursorArea> {
    let active = &frame.entries[frame.active_pos];
    let prior = app.registry.windows[&owner].ime_cursor_throttle.last().unwrap();
    let other = app.registry.windows[&peer].ime_cursor_throttle.last().unwrap();
    assert!(app.admit_published_redraw(owner, active.id, active.view.key()));
    let window = &app.registry.windows[&owner];
    let parsers = [0, 1].map(|index| Arc::clone(&window.panes[&frame.entries[index].id].parser));
    let images =
        [0, 1].map(|index| Arc::clone(&window.panes[&frame.entries[index].id].inline_images));
    // Lock order: take both parsers in frame order before either image store.
    let live = parsers.each_ref().map(|parser| parser.lock());
    let totals = Arc::new(DispatchTotals::default());
    let scope = DispatchScope::enter(Some(Arc::clone(&totals)));
    let expected = FrameSettlement::of(&outcome);
    let returned = app
        .present_projected(
            owner,
            frame,
            &Default::default(),
            &Default::default(),
            |app, source| {
                let media = images.each_ref().map(|store| store.try_lock().unwrap());
                assert_eq!(source.active, active.id);
                source.lend(|panes| {
                    let focused = &panes[1];
                    assert!(focused.is_active && focused.id == active.id);
                    let cursor = focused.grid.cursor();
                    assert_eq!((cursor.row, cursor.col), (3, 5));
                });
                assert_eq!((live[1].grid().cursor.row, live[1].grid().cursor.col), (8, 11));
                assert!(media[1].is_empty());
                assert_eq!(app.registry.windows[&peer].ime_cursor_throttle.last(), Some(other));
                let window = app.registry.windows.get_mut(&owner).unwrap();
                assert_eq!(window.ime_cursor_throttle.last(), Some(prior), "not presented yet");
                assert!(frame.is_current(window));
                if active.view.payload.overlay.is_some() {
                    let search = window.tab_states[frame.tab_index].search.as_ref().unwrap();
                    assert_eq!(search.matches.len(), 1, "the bridge adopted the prepared hit");
                }
                if detach {
                    window.panes.get_mut(&active.id).unwrap().detach_display();
                    assert!(!frame.is_current(window));
                }
                FrameOutcome { outcome, receipts: Vec::new() }
            },
            |_, _| panic!("no receipt to clear"),
        )
        .unwrap()
        .expect("the admitted projection must reach the renderer");
    drop(scope);
    drop(live);
    assert_eq!(FrameSettlement::of(&returned), expected);
    assert_eq!((totals.locks.load(Ordering::Relaxed), totals.wait.snapshot().count()), (0, 0));
    assert_eq!(app.registry.windows[&peer].ime_cursor_throttle.last(), Some(other));
    app.registry.windows[&owner].ime_cursor_throttle.last()
}

/// All three seeded panes and the split must use the fixture's private pools. An unfinished
/// APC keeps each capture live until the fixture drops, without decoding an image.
#[test]
fn projected_ime_bridge_seeds_private_pools_before_pane_creation() {
    let (app, _, _, _) = ime_projection(false);
    let staging = Arc::clone(&app.capture_staging_pool);
    let media = Arc::clone(&app.inline_media_pool);
    assert!(!Arc::ptr_eq(&staging, &CaptureStagingPool::process_default()));
    assert!(!Arc::ptr_eq(&media, &InlineMediaPool::process_default()));
    for window in app.registry.windows.values() {
        for pane in window.panes.values() {
            pane.parser.lock().advance(b"\x1b_Gf=100;AAAA");
        }
    }
    assert_eq!(staging.live_captures(), 4);
    assert_eq!(media.live_charges(), 4);
    drop(app);
    assert_eq!(staging.live_captures(), 0);
    assert_eq!(media.live_charges(), 0);
}

/// The main window publishes the drawn right leaf, not the frontmost child's or live cursor.
#[test]
fn projected_ime_bridge_main_uses_presented_active_cell() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    let (mut app, owner, peer, frame) = ime_projection(false);
    let area = present(&mut app, owner, peer, &frame, PresentOutcome::Presented, false);
    assert_eq!(area, Some(terminal_area(&frame)));
}

/// A detached window advances its own throttle without replacing the main window's anchor.
#[test]
fn projected_ime_bridge_child_uses_presented_active_cell() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    let (mut app, owner, peer, frame) = ime_projection(true);
    let area = present(&mut app, owner, peer, &frame, PresentOutcome::Presented, false);
    assert_eq!(area, Some(terminal_area(&frame)));
}

/// No new pixels, a binding revoked during render, or missing metrics must leave the previous
/// rectangle intact. Each outcome gets a fresh owner so retry pacing cannot mask the callback.
#[test]
fn projected_ime_bridge_retries_stale_owner_and_missing_geometry_preserve_anchor() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    for child in [false, true] {
        for (outcome, detach, geometry) in [
            (PresentOutcome::AtlasRetry, false, true),
            (PresentOutcome::SurfaceRetry(SurfaceRetryReason::Timeout), false, true),
            (PresentOutcome::CachedReblit, false, true),
            (PresentOutcome::Skipped(SkipReason::Unchanged), false, true),
            (PresentOutcome::Failed(anyhow::anyhow!("presentation failed")), false, true),
            (
                PresentOutcome::RenderingUnavailable(SuspendedContext {
                    generation: 2,
                    gate: DeviceGate { state: DeviceState::Lost, destroy_requested: false },
                    reports_stop: true,
                }),
                false,
                true,
            ),
            (PresentOutcome::Presented, true, true),
            (PresentOutcome::Presented, false, false),
        ] {
            let (mut app, owner, peer, frame) = ime_projection(child);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let prior = window.ime_cursor_throttle.last();
            if !geometry {
                window.test_pane_viewport = None;
            }
            let area = present(&mut app, owner, peer, &frame, outcome, detach);
            assert_eq!(area, prior, "child={child} detach={detach} geometry={geometry}");
        }
    }
}

// Headless main has no native ID, so opening without a foreground selects main. Move
// focus away afterward to distinguish the attached owner from the frontmost window.
fn open_palette(app: &mut App, target: WindowId, other: WindowId) {
    let attachment = (app.registry.main_window_id != Some(target)).then_some(target);
    app.__test_set_frontmost_window(attachment);
    app.toggle_command_palette();
    assert_eq!(app.__test_palette_attached_window(), attachment);
    app.__test_set_frontmost_window(Some(other));
    assert!(app.command_palette_owns_input(target));
    assert!(!app.command_palette_owns_input(other));
}

/// An attached palette without a presented caret resets the terminal throttle instead of
/// falling back to the grid, but cannot reset it on a retry or after losing the binding.
#[test]
fn projected_ime_bridge_pending_palette_waits_for_current_presentation() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    for child in [false, true] {
        for (outcome, detach) in [
            (PresentOutcome::AtlasRetry, false),
            (PresentOutcome::Presented, true),
            (PresentOutcome::Presented, false),
        ] {
            let (mut app, owner, peer, frame) = ime_projection(child);
            open_palette(&mut app, owner, peer);
            let prior = app.registry.windows[&owner].ime_cursor_throttle.last();
            let reset = !detach && matches!(outcome, PresentOutcome::Presented);
            let area = present(&mut app, owner, peer, &frame, outcome, detach);
            assert_eq!(area, if reset { None } else { prior }, "child={child} detach={detach}");
        }
    }
}

// Edit an initially empty grid, then let the producer prepare the first hit. The bridge,
// not the fixture, must install that hit before the callback sees the active search.
fn prepare_search(app: &mut App, target: WindowId) -> DisplayFrame {
    app.registry.windows.get_mut(&target).unwrap().reconcile_display_views();
    assert!(app.run_action_for_window(&Action::OpenSearch, target));
    assert!(app.search_handle_ime_commit(target, "hit"));
    let now = app.dispatch_now();
    let active = app.__test_child_active_pane(target).unwrap();
    let mut worker = app.__test_pane_worker(target, active).unwrap();
    worker.batch(b"\x1b[Hhit\x1b[4;6H", now);
    let window = app.registry.windows.get_mut(&target).unwrap();
    assert!(window.panes.get_mut(&active).unwrap().adopt_display_view_at(now));
    let frame =
        DisplayFrame::capture(window, Rect::new(16.0, 37.0, 1680.0, 486.0)).unwrap().unwrap();
    let entry = &frame.entries[frame.active_pos];
    assert_eq!(entry.id, active);
    assert!(entry.view.request().overlay.is_some() && entry.view.payload.overlay.is_some());
    let search = window.tab_states[frame.tab_index].search.as_ref().unwrap();
    assert!(search.matches.is_empty());
    worker.batch(b"\x1b[2;1Hhit\x1b[9;12H", at_ms(now, 1));
    assert!(frame.is_current(window));
    set_fake_now(at_ms(now, 2));
    frame
}

/// A pending search caret owns IME only on a current presentation. A stale binding or
/// a retry must preserve the previous terminal area even when the overlay was accepted.
#[test]
fn projected_ime_bridge_pending_search_waits_for_current_presentation() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    for child in [false, true] {
        for (outcome, detach) in [
            (PresentOutcome::SurfaceRetry(SurfaceRetryReason::Timeout), false),
            (PresentOutcome::Presented, true),
            (PresentOutcome::Presented, false),
        ] {
            let (mut app, owner, peer, _) = ime_projection(child);
            let frame = prepare_search(&mut app, owner);
            let prior = app.registry.windows[&owner].ime_cursor_throttle.last();
            let reset = !detach && matches!(outcome, PresentOutcome::Presented);
            let area = present(&mut app, owner, peer, &frame, outcome, detach);
            assert_eq!(area, if reset { None } else { prior }, "child={child} detach={detach}");
        }
    }
}

/// A frontmost peer's prepared search can neither own the presenting terminal's IME nor
/// have its pending match installed by a redraw in the other window.
#[test]
fn projected_ime_bridge_peer_search_keeps_terminal_anchor() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    for child in [false, true] {
        let (mut app, owner, peer, frame) = ime_projection(child);
        let foreign = prepare_search(&mut app, peer);
        let area = present(&mut app, owner, peer, &frame, PresentOutcome::Presented, false);
        assert_eq!(area, Some(terminal_area(&frame)), "child={child}");
        let window = &app.registry.windows[&peer];
        assert!(foreign.is_current(window));
        assert!(window.tab_states[foreign.tab_index].search.as_ref().unwrap().matches.is_empty());
    }
}

/// A fractional pane height leaves seven physical pixels above the bottom-aligned rows.
/// Neither rounding the pane up nor using the raw pane corner yields the drawn cell.
#[test]
fn projected_ime_bridge_uses_aligned_grid_origin() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    let (mut app, owner, peer, _) = ime_projection(false);
    let frame =
        DisplayFrame::capture(&app.registry.windows[&owner], Rect::new(16.0, 37.0, 1680.0, 493.75))
            .unwrap()
            .unwrap();
    let area = present(&mut app, owner, peer, &frame, PresentOutcome::Presented, false);
    assert_eq!(area, Some(ImeCursorArea { position: (908, 104), ..terminal_area(&frame) }));
}

/// A palette owned by the peer leaves the presenting window's terminal anchor available.
#[test]
fn projected_ime_bridge_foreign_palette_keeps_terminal_anchor() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    for child in [false, true] {
        let (mut app, owner, peer, frame) = ime_projection(child);
        open_palette(&mut app, peer, owner);
        let area = present(&mut app, owner, peer, &frame, PresentOutcome::Presented, false);
        assert_eq!(area, Some(terminal_area(&frame)), "child={child}");
    }
}
