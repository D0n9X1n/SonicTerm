//! Streaming and input pacing decisions, including per-window deferral bookkeeping.

use super::App;
use super::{should_defer_streaming_redraw, should_flush_pending_pty_redraw};
use sonicterm_cfg::{config::Config, keymap::Keymap, theme::Theme};
use std::time::Duration;

const FRAME: Duration = Duration::from_micros(16_667); // ~60Hz

#[test]
fn streaming_redraw_within_frame_defers() {
    // Pure PTY-streaming repaint that already drew this vsync window:
    // defer to the next boundary (the coalescing win).
    assert!(should_defer_streaming_redraw(
        false, // not input-driven
        false, // no fresh burst
        false, // hardware GPU
        Duration::from_millis(2),
        FRAME,
    ));
}

#[test]
fn input_driven_redraw_never_defers() {
    // Keystroke / resize / theme / IME must render immediately even
    // inside the vsync window — gating them adds perceptible latency.
    assert!(!should_defer_streaming_redraw(true, false, false, Duration::from_millis(1), FRAME));
}

#[test]
fn pty_burst_within_frame_defers_like_other_streaming_redraws() {
    // A PTY burst is still streaming work, not input. Rendering it early
    // can block in surface acquisition waiting for the next drawable; defer
    // inside the current frame window and render at the next boundary.
    assert!(should_defer_streaming_redraw(false, true, false, Duration::from_millis(1), FRAME));
}

#[test]
fn past_frame_boundary_never_defers() {
    // We're past this vsync window — render now, don't defer forever.
    assert!(!should_defer_streaming_redraw(false, false, false, Duration::from_millis(20), FRAME));
    // Exactly at the boundary also renders (`<` is strict).
    assert!(!should_defer_streaming_redraw(false, false, false, FRAME, FRAME));
}

#[test]
fn input_with_concurrent_burst_coalesces() {
    // The typing case: a keystroke sets input_dirty and the
    // char's PTY echo arrives as a burst, so the echo's redraw is BOTH
    // dirty AND a burst. It must coalesce like other streaming work, not
    // render per echo chunk — otherwise fast typing / Claude Code streams
    // storm the renderer.
    assert!(should_defer_streaming_redraw(true, true, false, Duration::ZERO, FRAME));
    // ...but only within the frame window; past the boundary it renders.
    assert!(!should_defer_streaming_redraw(true, true, false, Duration::from_millis(20), FRAME));
}

#[test]
fn software_render_defers_even_pure_input() {
    // on a CPU rasterizer, even a pure input redraw (dirty,
    // no burst) coalesces to the frame cap — fast typing must not force a
    // full-screen software raster per keystroke. Within the frame window
    // it defers...
    assert!(should_defer_streaming_redraw(true, false, true, Duration::from_millis(1), FRAME));
    // ...but still renders once past the boundary (bounded latency, not
    // dropped).
    assert!(!should_defer_streaming_redraw(true, false, true, Duration::from_millis(40), FRAME));
}

#[test]
fn pty_redraw_flush_waits_for_burst_window() {
    assert!(!should_flush_pending_pty_redraw(512, Duration::from_millis(2)));
    assert!(should_flush_pending_pty_redraw(512, Duration::from_millis(8)));
}

#[test]
fn pty_redraw_flushes_large_bursts_without_waiting() {
    assert!(should_flush_pending_pty_redraw(super::PTY_REDRAW_FLUSH_BYTES, Duration::ZERO,));
}

/// Deferring a child queues only that window, without losing an earlier child's request.
#[test]
fn defer_child_redraw_records_then_is_independent_per_window() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let first_child = app.__test_seed_child_window(&["a"]);
    let second_child = app.__test_seed_child_window(&["b"]);

    // Nothing deferred initially.
    assert!(!app.__test_child_redraw_deferred(first_child));
    assert!(!app.__test_child_redraw_deferred(second_child));

    // Defer a streaming redraw on `first_child` (was_dirty=false → coalescing path).
    app.defer_child_redraw(first_child, false);
    assert!(
        app.__test_child_redraw_deferred(first_child),
        "first_child must be queued for the next frame boundary"
    );
    assert!(
        !app.__test_child_redraw_deferred(second_child),
        "deferral is per-window, second_child untouched"
    );

    // Defer on `second_child` too; both tracked independently.
    app.defer_child_redraw(second_child, false);
    assert!(app.__test_child_redraw_deferred(first_child));
    assert!(app.__test_child_redraw_deferred(second_child));
}

/// Deferred input stays dirty so the next hardware frame can bypass streaming coalescing.
#[test]
fn deferred_input_driven_redraw_preserves_dirty_flag() {
    // When an input-driven redraw is deferred (e.g. lost a try_lock race),
    // the was_dirty flag must be preserved so it bypasses the coalescing
    // gate when it re-fires — input must never get stuck behind the vsync
    // deadline.
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let child = app.__test_seed_child_window(&["w"]);
    app.defer_child_redraw(child, true);
    assert!(app.__test_child_redraw_deferred(child));
    assert!(app.__test_input_dirty(), "input-driven deferral must keep input_dirty set");
}
