//! Pinned viewport admission against real frozen frames and the dispatch clock.

use super::*;
use sonicterm_gpu::core::{FrameOutcome, PresentOutcome};
use sonicterm_render_model::{AckReceipt, AckRows, SnapshotSource};
use sonicterm_ui::pane::Rect;

fn scroll(app: &mut App, owner: WindowId, pane_id: u64, lines: i32) {
    app.mark_window_redraw(owner, RedrawCause::Input);
    if app.registry.main_window_id == Some(owner) {
        app.scroll_pane(pane_id, lines);
    } else {
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let mode = app.config.appearance.scrollbar;
        crate::app::child_window::scroll_child_pane(window, pane_id, lines, mode);
    }
}

fn next_tick(app: &mut App, owner: WindowId, start: Instant) {
    set_fake_now(at_ms(start, 1));
    assert!(!app.admit_installed_redraw(owner));
    app.sync_display_links();
    set_fake_now(at_ms(start, 10));
    fire(app, owner);
    assert!(app.admit_installed_redraw(owner));
}

// Keep the first batch outstanding when the wheel pins the pane, then admit on its tick.
fn pinned(child: bool, lines: i32) -> (App, WindowId, u64, Instant) {
    let (mut app, owner, _log, base) = linked_owner(child);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.reconcile_display_views();
    let pane_id = window.tab_states[0].active_pane;
    assert_eq!(app.__test_publish_pane_output(owner, pane_id, &b"row\r\n".repeat(80)), [owner]);
    scroll(&mut app, owner, pane_id, lines);
    next_tick(&mut app, owner, base);
    (app, owner, pane_id, at_ms(base, 10))
}

// Only the presenter is substituted. The real collection, damage lend and settlement run
// even when output races the captured generation or the plan omits this pane's receipt.
fn present(app: &mut App, owner: WindowId, generation: u64, drawn: bool, race: bool) {
    let outer = Rect::new(0.0, 0.0, 800.0, 480.0);
    let frame = app.capture_display_frame(owner, outer).unwrap().unwrap();
    assert_eq!(frame.entries[0].view.output_generation, generation);
    if race {
        publish_output(app, owner);
    }
    let result = app
        .present_projected(
            owner,
            &frame,
            &Default::default(),
            &Default::default(),
            |_, source| {
                source.lend(|panes| {
                    let pane = &panes[0];
                    let rows = AckRows::Rows(pane.live_damage.unwrap().clone());
                    let receipt = AckReceipt::from_read(0, pane.id, pane.grid, rows);
                    let receipts = if drawn { vec![receipt] } else { Vec::new() };
                    FrameOutcome { outcome: PresentOutcome::Presented, receipts }
                })
            },
            |_, _| true,
        )
        .unwrap();
    assert!(matches!(result, Some(PresentOutcome::Presented)));
}

/// The last PTY batch can arrive just as scrolling starts. A pinned presentation paces that
/// batch once without acknowledging hidden rows. Only another batch needs another link tick.
#[test]
fn pinned_scroll_does_not_repace_the_same_output_on_each_wheel_step() {
    for child in [false, true] {
        // Exercise both a visible live prefix and a history-only view with an empty live mask.
        for (lines, drawn, newer_output) in
            [(-3, false, false), (-3, true, true), (-3, true, false), (-30, true, false)]
        {
            let (mut app, owner, pane_id, tick) = pinned(child, lines);
            assert!(app.registry.pane(pane_id).unwrap().viewport_top_abs.is_some());
            present(&mut app, owner, 1, drawn, false);
            if newer_output {
                publish_output(&app, owner);
            }
            scroll(&mut app, owner, pane_id, lines);
            set_fake_now(at_ms(tick, 1));
            let pane = app.registry.pane(pane_id).unwrap();
            let generation = pane.output_generation.load(Ordering::Acquire);
            let observed = pane.observed_output_generation;
            assert_eq!(observed, 0);
            let streaming = app.registry.windows[&owner].visible_output_advanced();
            let admitted = app.admit_installed_redraw(owner);
            assert_eq!(
                (streaming, admitted),
                (!drawn || newer_output, drawn && !newer_output),
                "child={child} lines={lines} drawn={drawn} generation={generation} observed={observed}"
            );
            assert_eq!(link_counts(&app, owner), (1, 1, 0));
        }
    }
}

/// Publishing between collection and presentation cannot spend the next batch's tick.
#[test]
fn pinned_pacing_uses_the_installed_generation_then_presents_new_output_on_the_next_tick() {
    for child in [false, true] {
        let (mut app, owner, pane_id, tick) = pinned(child, -3);
        present(&mut app, owner, 1, true, true);
        let pane = app.registry.pane(pane_id).unwrap();
        assert_eq!(pane.output_generation.load(Ordering::Acquire), 2);
        assert_eq!(pane.display.damage.pinned_generation, Some(1));
        assert!(app.registry.windows[&owner].visible_output_advanced());
        scroll(&mut app, owner, pane_id, -3);
        next_tick(&mut app, owner, tick);
        present(&mut app, owner, 2, true, false);
        let pane = app.registry.pane(pane_id).unwrap();
        assert_eq!(pane.display.damage.pinned_generation, Some(2));
        assert_eq!(pane.observed_output_generation, 0);
        assert!(!app.registry.windows[&owner].visible_output_advanced());
        assert_eq!(link_counts(&app, owner), (2, 2, 0));
    }
}

/// Returning to the tail immediately restores streaming; only the live presentation
/// acknowledges the batch and retires the separate history pacing marker.
#[test]
fn pinned_pacing_ends_before_the_live_frame_is_presented() {
    for child in [false, true] {
        let (mut app, owner, pane_id, tick) = pinned(child, -3);
        present(&mut app, owner, 1, true, false);
        assert!(!app.registry.windows[&owner].visible_output_advanced());
        scroll(&mut app, owner, pane_id, 3);
        assert!(app.registry.pane(pane_id).unwrap().viewport_top_abs.is_none());
        assert!(app.registry.windows[&owner].visible_output_advanced());
        next_tick(&mut app, owner, tick);
        present(&mut app, owner, 1, true, false);
        let pane = app.registry.pane(pane_id).unwrap();
        assert_eq!(pane.observed_output_generation, 1);
        assert_eq!(pane.display.damage.pinned_generation, None);
        assert!(!app.registry.windows[&owner].visible_output_advanced());
    }
}

/// A style-only replacement still draws at the same generation. Hiding the pane revokes
/// its presented pin even when the same owner could reactivate the projection.
#[test]
fn pinned_pacing_allows_theme_repaint_and_resets_on_hide() {
    for child in [false, true] {
        let (mut app, owner, pane_id, tick) = pinned(child, -3);
        present(&mut app, owner, 1, true, false);
        let before = app.registry.pane(pane_id).unwrap().display_key();
        app.install_theme(sonicterm_cfg::theme::Theme::default(), "test");
        assert!(app.registry.pane(pane_id).unwrap().display_key().style_epoch > before.style_epoch);
        app.mark_window_redraw(owner, RedrawCause::Chrome);
        next_tick(&mut app, owner, tick);
        present(&mut app, owner, 1, true, false);
        let pane = app.registry.pane_mut(pane_id).unwrap();
        assert_eq!(pane.display.damage.pinned_generation, Some(1));
        pane.hide_display();
        assert_eq!(pane.display.damage.pinned_generation, None);
    }
}
