//! Scrollback scroll mutator + cursor→pane resolver.
//!
//! Wires mouse-wheel and `Action::Scroll(_)` keymap actions into the
//! canonical `PaneState.viewport_top_abs` field that the scrollbar drag
//! path already writes to. Three callers converge here:
//!
//! * `WindowEvent::MouseWheel` — uses [`App::pane_at_cursor`] to pick the
//!   pane under the cursor before scrolling.
//! * `Action::Scroll(_)` keymap dispatch — always targets the active pane.
//! * (Future) Copy-mode scroll — out of scope.
//!
//! Alt-screen panes short-circuit: full-screen TUIs (vim/htop/fzf) own
//! scroll semantics themselves and the host must not synthesize a viewport
//! shift behind their back.

use super::App;

impl App {
    /// Apply a signed line delta to a pane's `viewport_top_abs`, clamped to
    /// `[0, scrollback.len()]`. Negative `delta_lines` scrolls UP into the
    /// scrollback; positive scrolls DOWN toward the live tail. When the
    /// resulting offset is at or past the live tail, `viewport_top_abs`
    /// snaps back to `None` so auto-follow resumes.
    ///
    /// Alt-screen panes are a no-op: full-screen TUIs own their own scroll
    /// semantics and the host must not synthesize a viewport shift behind
    /// their back.
    ///
    /// Sole writer for wheel + keymap; scrollbar drag writes the
    /// same field via `scrollbar_input::set_active_pane_view_top`. Both pin
    /// the new top against the eviction count its row was measured at.
    #[doc(hidden)]
    pub fn scroll_pane(&mut self, pane_id: u64, delta_lines: i32) {
        if delta_lines == 0 {
            // When: a zero delta_lines still repaints every pane and marks the
            // scrollbar active, so it is discarded before the parser lock.
            return;
        }
        let Some(main) = self.main_mut() else {
            // When: main_mut() has no workspace there is no pane map to resolve
            // pane_id against, so the wheel event is dropped.
            return;
        };
        let Some(pane) = main.panes.get_mut(&pane_id) else {
            // When: panes no longer holds pane_id the pane closed between the
            // wheel event and this lookup, so the scroll is dropped.
            return;
        };
        if !pane.scroll_view_by(delta_lines) {
            // When: scroll_view_by refused, the pane is a full-screen TUI that owns
            // scroll itself, so the host must not shift its viewport.
            return;
        }
        // The viewport is pane identity, so the frame plan repaints it without row dirt.
        if let Some(window) = main.window.as_ref() {
            crate::app::frame_counters::request_native_redraw(window);
        }
        // Parity: any view_top jump from wheel/keymap is
        // scrollbar activity for auto-hide bookkeeping.
        self.mark_scrollbar_active(pane_id);
    }

    /// Return the pane id under the given logical-px cursor position in the
    /// active tab, or `None` if the point falls outside every pane (e.g.
    /// over the tab bar or window padding).
    ///
    /// Used by `WindowEvent::MouseWheel` to target the pane under the
    /// cursor. The keymap path always targets the active pane and does
    /// NOT call this.
    #[doc(hidden)]
    pub fn pane_at_cursor(&self, cursor_x: f32, cursor_y: f32) -> Option<u64> {
        for (pane_id, rect) in self.compute_active_pane_rects() {
            if cursor_x >= rect.x
                && cursor_x < rect.x + rect.w
                && cursor_y >= rect.y
                && cursor_y < rect.y + rect.h
            {
                // When: the point falls inside rect the first matching pane_id
                // in layout order wins and later rects are not tested.
                return Some(pane_id);
            }
        }
        None
    }

    /// The pane and cell under a main-window point, from the main renderer.
    ///
    /// A headless test with a viewport override and no renderer resolves it on that grid.
    pub(super) fn main_pane_cell_at(
        &self,
        cursor_x: f32,
        cursor_y: f32,
    ) -> Option<(u64, u16, u16)> {
        if let Some(renderer) = self.main_renderer() {
            // When: `main_renderer` exists, it owns the laid-out grid, including padding and the tab bar.
            return renderer.pixel_to_pane_cell(cursor_x, cursor_y);
        }
        #[cfg(test)]
        if let Some((_, cell_width_px, cell_height_px)) = self.testing.test_viewport_override {
            // When: `test_viewport_override` is set and no renderer exists, resolve on its uniform grid.
            return super::window_event::headless_pane_cell(
                &self.compute_active_pane_rects(),
                (cell_width_px, cell_height_px),
                cursor_x,
                cursor_y,
            );
        }
        None
    }

    /// Viewport row count of the active pane (for `Page{Up,Down}` deltas).
    /// Returns `None` when there is no active pane or the parser lock is
    /// contended on an alternate code path.
    pub(crate) fn active_pane_viewport_rows(&self) -> Option<u16> {
        let pane = self.active_pane()?;
        let parser = pane.parser.try_lock()?;
        Some(parser.grid().rows)
    }
}
