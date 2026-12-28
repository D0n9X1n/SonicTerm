//! A held local selection drag: extending it to the pointer, and scrolling the press pane while
//! the pointer is held past its top or bottom edge, so one drag can select more than a screen.
//!
//! The scroll is a deadline in the gesture's own anchor. A release, a focus loss, an OS drag, a
//! closed pane, a tab switch and a screen switch all drop the gesture, and the deadline with it; a
//! step that cannot move the view any farther arms no other one. An idle window never wakes for it.

use std::time::{Duration, Instant};

use sonicterm_gpu::core::PaneLayoutSnapshot;
use winit::window::WindowId;

use super::{App, WindowState};

/// Time between two scroll steps of a held drag.
const STEP_INTERVAL: Duration = Duration::from_millis(50);

/// Most lines one step scrolls, however far out the pointer is.
const MAX_STEP_LINES: i32 = 20;

/// A pending scroll step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EdgeScroll {
    /// Lines the step moves the view: negative goes back into history.
    lines: i32,
    /// The pointer in whole window pixels when it last moved. A pointer that left the window
    /// reports no position, so the window's own cursor cannot stand in for it.
    pointer: (i32, i32),
    due: Instant,
}

/// Lines per step for a pointer at `pointer_y`: 0 inside the pane's text rows, else one line plus
/// one for each whole row the pointer is past the edge, at most [`MAX_STEP_LINES`].
fn step_lines(layout: PaneLayoutSnapshot, pointer_y: f32) -> i32 {
    let top = layout.origin_y_logical;
    let bottom = top + f32::from(layout.rows) * layout.cell_h_logical;
    // The cast saturates, so a pointer any distance away stays in range.
    let lines =
        |distance: f32| 1 + ((distance / layout.cell_h_logical) as i32).min(MAX_STEP_LINES - 1);
    if pointer_y < top {
        -lines(top - pointer_y)
    } else if pointer_y >= bottom {
        // When: `pointer_y` reached `bottom`, the pointer is below the last text row.
        lines(pointer_y - bottom)
    } else {
        // When: `pointer_y` is between `top` and `bottom`, the drag selects without scrolling.
        0
    }
}

impl WindowState {
    /// When the held drag's next scroll step is due, if the pointer is past its pane's edge.
    pub(super) fn selection_scroll_deadline(&self) -> Option<Instant> {
        self.local_selection_anchor()?.scroll.map(|scroll| scroll.due)
    }

    /// Set or clear the held drag's scroll step.
    fn set_selection_scroll(&mut self, scroll: Option<EdgeScroll>) {
        if let Some(anchor) = self.pointer_gesture.as_mut().and_then(|held| held.anchor.as_mut()) {
            anchor.scroll = scroll;
        }
    }
}

impl App {
    /// The press pane's cell geometry as `window` last drew it.
    ///
    /// A headless test with a pane viewport and no renderer lays the pane out on that viewport.
    pub(super) fn press_pane_layout(
        window: &WindowState,
        pane_id: u64,
    ) -> Option<PaneLayoutSnapshot> {
        #[cfg(test)]
        if window.renderer.is_none() {
            // When: no `renderer` exists, `test_pane_viewport` holds the uniform cell size.
            let (_, cell_w, cell_h) = window.test_pane_viewport?;
            let rects = Self::compute_pane_rects_for(window);
            let rect = rects.into_iter().find(|(id, _)| *id == pane_id)?.1;
            return Some(PaneLayoutSnapshot {
                id: pane_id,
                origin_x_logical: rect.x,
                origin_y_logical: rect.y,
                w_logical: rect.w,
                h_logical: rect.h,
                cell_w_logical: cell_w,
                cell_h_logical: cell_h,
                cols: (rect.w / cell_w) as u16,
                rows: (rect.h / cell_h) as u16,
            });
        }
        window.renderer.as_ref()?.pane_layout(pane_id)
    }

    /// Follow a held local drag to `pointer` (window pixels): extend the selection, and arm, change
    /// or stop the scroll. Motion never moves a step that is already armed, so shaking the pointer
    /// scrolls no faster.
    pub(super) fn drag_local_selection(&mut self, win_id: WindowId, pointer: (f32, f32)) {
        let now = self.dispatch_now();
        #[cfg(test)]
        let viewport = self.testing.test_viewport_override;
        #[cfg(test)]
        if let Some(main) = self.main_mut().filter(|main| main.test_pane_viewport.is_none()) {
            // A headless `main` keeps its viewport on the App, where the press resolved its cell.
            main.test_pane_viewport = viewport;
        }
        let Some(window) = self.registry.windows.get_mut(&win_id) else {
            // When: `win_id` has closed, its drag is gone with it.
            return;
        };
        if window.extend_local_selection_with(pointer.0, pointer.1, Self::press_pane_layout) {
            // Selection is window identity; the row caches key on its overlap.
            window.request_window_redraw();
        }
        let Some(anchor) = window.local_selection_anchor() else {
            // When: no `anchor` remains, the button drags no local selection.
            return;
        };
        let lines = Self::press_pane_layout(window, anchor.pane_id())
            .filter(|_| !anchor.on_alt_screen())
            .map_or(0, |layout| step_lines(layout, pointer.1));
        window.set_selection_scroll((lines != 0).then(|| EdgeScroll {
            lines,
            pointer: (pointer.0 as i32, pointer.1 as i32),
            due: anchor.scroll.map_or(now + STEP_INTERVAL, |armed| armed.due),
        }));
    }

    /// Run `win_id`'s due scroll step: move the press pane's view, extend the selection to the held
    /// pointer, and arm the next step while the view still moves. Returns whether a frame is owed.
    pub(super) fn step_selection_scroll(&mut self, win_id: WindowId, now: Instant) -> bool {
        let mode = self.config.appearance.scrollbar;
        let Some(window) = self.registry.windows.get_mut(&win_id) else {
            // When: `win_id` has closed, its drag is gone with it.
            return false;
        };
        let armed =
            window.local_selection_anchor().and_then(|anchor| Some((anchor, anchor.scroll?)));
        let Some((anchor, scroll)) = armed.filter(|(_, scroll)| scroll.due <= now) else {
            // When: `armed` is gone or not due, the drag ended or changed since the wake was set.
            return false;
        };
        window.set_selection_scroll(None);
        if !window.mouse_down || !window.anchor_topology_holds(anchor) {
            // When: `mouse_down` is over, or the press pane or its tab is gone or was left.
            window.cancel_local_selection();
            return false;
        }
        let pane_id = anchor.pane_id();
        let Some(pane) = window.panes.get_mut(&pane_id) else {
            // When: the press `pane` is missing, the topology check already ended the drag.
            return false;
        };
        let before = pane.viewport_top_abs;
        // The alternate screen refuses, and a view at its limit stays where it was.
        let moved = pane.scroll_view_by(scroll.lines) && pane.viewport_top_abs != before;
        if moved {
            window.note_scrollbar_activity(pane_id, mode, now);
        }
        let (pointer_x, pointer_y) = (scroll.pointer.0 as f32, scroll.pointer.1 as f32);
        let extended =
            window.extend_local_selection_with(pointer_x, pointer_y, Self::press_pane_layout);
        if moved {
            // The extension drops a drag whose anchored text is gone, and this then arms nothing.
            window.set_selection_scroll(Some(EdgeScroll { due: now + STEP_INTERVAL, ..scroll }));
        }
        moved || extended
    }
}

#[cfg(test)]
#[path = "selection_drag_tests.rs"]
pub mod selection_drag_tests;
