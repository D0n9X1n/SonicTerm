//! The wheel rules main and child windows share: how far a wheel event moves, and whether it
//! becomes mouse reports, cursor keys, or local scrollback for the pane under the pointer. Each
//! window's handler only finds the pane and cell, then carries the plan out.

use std::time::{Duration, Instant};

use sonicterm_vt::vt::{MouseFormat, MouseTracking};
use winit::event::{MouseScrollDelta, TouchPhase};
use winit::keyboard::ModifiersState;

use super::window_event::{wheel_report_bytes, wheel_route, WheelRoute};

/// Lines one wheel notch moves, matching the stock GTK and Cocoa feel.
const LINES_PER_TICK: f32 = 3.0;

/// What one wheel event does to the pane under the pointer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum WheelPlan {
    /// The motion has not reached another whole line.
    None,
    /// Bytes for the pane's PTY: mouse reports or cursor keys.
    Input(Vec<u8>),
    /// Move the pane's local scrollback by this many lines; negative goes back into history.
    Scroll(i32),
}

/// The pane state a wheel plan reads: its published pointer modes and whether READONLY holds.
#[derive(Debug, Clone, Copy)]
pub(super) struct WheelTarget {
    /// The pane's mouse tracking mode.
    pub(super) tracking: MouseTracking,
    /// The pane shows its alternate screen.
    pub(super) alt_screen: bool,
    /// The pane's mouse report format.
    pub(super) format: MouseFormat,
    /// Cursor keys use application mode (`ESC O`) rather than `ESC [`.
    pub(super) application_cursor: bool,
    /// The keys held in the pane's own window when the wheel turned; only mouse reports carry them.
    pub(super) modifiers: ModifiersState,
    /// The pane's window is in READONLY, so the wheel may not send input.
    pub(super) readonly: bool,
    /// The cell under the pointer, 0-based (row, column); reports fall back to the first cell.
    pub(super) cell: Option<(u16, u16)>,
    /// The pointer's pixel from the pane's cell-area origin, which 1016 reports.
    pub(super) pixel: (i32, i32),
}

/// How long the wheel may rest before its next event starts a new gesture. Windows and X11 report
/// no gesture phases, so a pause is the only sign there.
const GESTURE_GAP: Duration = Duration::from_millis(500);

/// The pointer's wheel gesture. A trackpad splits one motion into many small events, so the distance is
/// added up and moves whole lines: however it was split, the same distance moves the same lines.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct WheelMotion {
    gesture: Option<Gesture>,
}

/// The gesture in progress and what must stay the same for an event to continue it.
#[derive(Debug, Clone, Copy)]
struct Gesture {
    /// The pane the gesture moves; the pointer reaching another one ends it.
    pane_id: u64,
    route: WheelRoute,
    cell_height_px: f32,
    /// Distance so far in lines; negative goes back into history.
    travel_lines: f32,
    /// Lines already moved for `travel_lines`, without a sign: at most one more than its distance.
    moved_lines: i32,
    last_event_at: Instant,
}

impl WheelMotion {
    /// Lines `delta` moves now at a cell height of `cell_height_px`; negative lines scroll back into
    /// history, the opposite of winit's sign. A gesture's first motion moves one line at once, so a
    /// small nudge answers, and that line is part of the total. No event moves less than its own
    /// whole lines, and one of whole lines moves exactly those, so a mouse notch after a nudge is
    /// never shortened or stretched; the total stays within one line of the distance. A new `phase`, a pause, or a change of direction,
    /// pane, `route` or cell height starts a new gesture.
    pub(super) fn travel(
        &mut self,
        delta: MouseScrollDelta,
        phase: TouchPhase,
        cell_height_px: f32,
        (pane_id, route): (u64, WheelRoute),
        now: Instant,
    ) -> i32 {
        let lines = match delta {
            MouseScrollDelta::LineDelta(_, vertical_ticks) => -vertical_ticks * LINES_PER_TICK,
            MouseScrollDelta::PixelDelta(position) => -(position.y as f32) / cell_height_px,
        };
        if phase == TouchPhase::Started {
            self.gesture = None;
        }
        let mut moved = 0;
        if lines != 0.0 && lines.is_finite() {
            let continued = self.gesture.filter(|gesture| {
                gesture.pane_id == pane_id
                    && gesture.route == route
                    && gesture.cell_height_px == cell_height_px
                    && gesture.travel_lines.is_sign_negative() == lines.is_sign_negative()
                    && now.saturating_duration_since(gesture.last_event_at) < GESTURE_GAP
            });
            let mut gesture = continued.unwrap_or(Gesture {
                pane_id,
                route,
                cell_height_px,
                travel_lines: 0.0,
                moved_lines: 0,
                last_event_at: now,
            });
            gesture.travel_lines += lines;
            gesture.last_event_at = now;
            // The casts saturate, so an absurd distance stays a finite scroll.
            let target = gesture.travel_lines.abs().max(1.0) as i32;
            let own = lines.abs() as i32;
            let due = target.saturating_sub(gesture.moved_lines).max(own);
            // Rounding in the sum may put a line due here that a whole notch did not travel.
            let is_whole = lines.fract() == 0.0;
            let step = if is_whole { own } else { due };
            gesture.moved_lines = gesture.moved_lines.saturating_add(step);
            self.gesture = Some(gesture);
            moved = step * lines.signum() as i32;
        }
        if matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            self.gesture = None;
        }
        moved
    }
}

impl WheelTarget {
    /// Where this pane's wheel goes. READONLY keeps it local even when the pane asked for reports or
    /// shows an alternate screen, because it may produce no input.
    pub(super) fn route(&self) -> WheelRoute {
        if self.readonly {
            WheelRoute::LocalScrollback
        } else {
            // When: not `readonly`, the pane's tracking mode and screen choose the route.
            wheel_route(self.tracking, self.alt_screen)
        }
    }
}

/// Plan one wheel event of `lines` for `target`.
pub(super) fn plan_wheel(lines: i32, target: WheelTarget) -> WheelPlan {
    if lines == 0 {
        // When: `lines` is zero, the motion moves nothing.
        return WheelPlan::None;
    }
    let up = lines < 0;
    let count = lines.unsigned_abs() as usize;
    match target.route() {
        WheelRoute::MouseReport => {
            let cell = target.cell.unwrap_or((0, 0));
            WheelPlan::Input(wheel_report_bytes(
                target.format,
                up,
                target.modifiers,
                cell,
                target.pixel,
                count,
            ))
        }
        WheelRoute::CursorKeys => {
            let sequence: &[u8] = match (target.application_cursor, up) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1bOB",
                (false, true) => b"\x1b[A",
                (false, false) => b"\x1b[B",
            };
            WheelPlan::Input(sequence.repeat(count))
        }
        WheelRoute::LocalScrollback => WheelPlan::Scroll(lines),
    }
}

#[cfg(test)]
#[path = "wheel_plan_tests.rs"]
mod wheel_plan_tests;

#[cfg(test)]
#[path = "wheel_plan_handlers_tests.rs"]
mod wheel_plan_handlers_tests;
