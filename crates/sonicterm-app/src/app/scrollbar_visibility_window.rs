//! Window-owned scrollbar interaction and redraw adapters.

use super::*;

impl App {
    // Ordering: redraw_request_count uses Relaxed as a plain tally of redraw
    // requests; it guards no other data, so no happens-before edge is required.
    pub(super) fn request_scrollbar_redraw(&self) {
        self.redraw_request_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Some(main) = self.main() {
            main.request_window_redraw();
        }
    }

    /// Refresh Auto-mode right-edge hover state from the last cursor
    /// position. Returns `true` when any pane crosses the threshold. The
    /// window's scrollbar wake asks for the frame a crossing needs, once.
    pub(crate) fn refresh_scrollbar_hover_from_cursor(&mut self) -> bool {
        let mode = self.config.appearance.scrollbar;
        let viewport = self.testing.test_viewport_override.map(|(outer, _, _)| outer);
        self.main_mut().is_some_and(|main| main.update_scrollbar_hover(viewport, mode))
    }

    /// Test-only shim for the CursorMoved scrollbar-hover branch. Tests set
    /// `WindowState::cursor_pos`, provide `test_viewport_override`, then call
    /// this to exercise the same production state update and scrollbar wake.
    #[doc(hidden)]
    #[cfg(any(test, feature = "test-support"))]
    pub fn __test_refresh_scrollbar_hover_from_cursor(&mut self) -> bool {
        self.refresh_scrollbar_hover_from_cursor()
    }

    /// Child-window mirror of [`Self::refresh_scrollbar_hover_from_cursor`].
    /// Torn-out windows own their own `WindowState`, cursor position, pane
    /// layout, and redraw target, but the Auto-mode hover math must be shared
    /// with the main window. Returns `true` when any pane crosses the right-edge
    /// proximity threshold; the child's scrollbar wake asks for its frame, once.
    pub(crate) fn refresh_scrollbar_hover_from_cursor_in_child(
        &mut self,
        win_id: winit::window::WindowId,
    ) -> bool {
        let mode = self.config.appearance.scrollbar;
        self.registry.windows.get_mut(&win_id).is_some_and(|child| {
            let viewport = child.test_pane_viewport.map(|(outer, _, _)| outer);
            child.update_scrollbar_hover(viewport, mode)
        })
    }

    pub(crate) fn clear_scrollbar_hover(&mut self) -> bool {
        let mode = self.config.appearance.scrollbar;
        let changed = self
            .main_mut()
            .map(|main| main.clear_scrollbar_hover_states(mode, Instant::now()))
            .unwrap_or(false);
        if changed {
            self.request_scrollbar_redraw();
        }
        changed
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn clear_scrollbar_hover_in_child(
        &mut self,
        win_id: winit::window::WindowId,
    ) -> bool {
        let mode = self.config.appearance.scrollbar;
        let changed = self
            .registry
            .windows
            .get_mut(&win_id)
            .map(|child| child.clear_scrollbar_hover_states(mode, Instant::now()))
            .unwrap_or(false);
        if changed {
            if let Some(child) = self.registry.windows.get(&win_id) {
                child.request_window_redraw();
            }
        }
        changed
    }

    /// Mark a pane's scrollbar as "actively in use" so its alpha
    /// resets to fully-visible and the idle hide timer restarts.
    /// Called from the update points (scroll, drag, view_top jump).
    pub(crate) fn mark_scrollbar_active(&mut self, pane_id: u64) {
        let now = Instant::now();
        let mode = self.config.appearance.scrollbar;
        let marked = self
            .main_mut()
            .map(|main| {
                main.note_scrollbar_activity(pane_id, mode, now);
                true
            })
            .unwrap_or(false);
        if marked {
            self.request_scrollbar_redraw();
        }
    }
}

impl super::super::WindowState {
    /// The pane whose scrollbar thumb this window is dragging, if any.
    pub(super) fn scrollbar_drag_pane(&self) -> Option<u64> {
        self.scrollbar_drag.as_ref().map(|drag| drag.pane_id)
    }

    /// Request this window's frame when a pane's alpha has not reached its
    /// target. A settled window has no frame coming, so a retarget that starts
    /// a fade would otherwise leave the bar frozen. Every window method that
    /// retargets ends here; a request already in flight is reused.
    pub(super) fn wake_scrollbar_if_animating(&mut self) {
        let animating = self
            .scrollbar_vis
            .values()
            .any(|state| (state.alpha - state.target).abs() > f32::EPSILON);
        if !animating {
            // When: no pane is `animating`, every bar shows its target and needs no frame.
            return;
        }
        self.mark_redraw(super::super::redraw::RedrawCause::Scrollbar);
        if self.frame_deadlines_allowed() && !self.redraw.request_in_flight {
            self.redraw.request_in_flight = true;
            self.request_window_redraw();
        }
    }

    /// Record scrollbar activity on `pane_id`, creating its state when the
    /// pane has not rendered yet, so a scroll before the first frame still shows the bar.
    pub(crate) fn note_scrollbar_activity(
        &mut self,
        pane_id: u64,
        mode: ScrollbarMode,
        now: Instant,
    ) {
        let drag_pane = self.scrollbar_drag_pane();
        note_pane_activity(&mut self.scrollbar_vis, pane_id, mode, drag_pane, now);
        self.wake_scrollbar_if_animating();
    }

    /// Recompute every pane's scrollbar target after this window's drag
    /// started or ended, so a release starts its fade at once.
    pub(super) fn retarget_scrollbars(&mut self, mode: ScrollbarMode, now: Instant) {
        let drag_pane = self.scrollbar_drag_pane();
        retarget_panes(&mut self.scrollbar_vis, mode, drag_pane, now);
        self.wake_scrollbar_if_animating();
    }

    /// Start a scrollbar thumb drag, which holds its bar shown from `now`.
    pub(crate) fn begin_scrollbar_drag(
        &mut self,
        drag: super::super::scrollbar_input::ScrollbarDragState,
        mode: ScrollbarMode,
        now: Instant,
    ) {
        self.thumb_binding = None;
        self.scrollbar_drag = Some(drag);
        self.retarget_scrollbars(mode, now);
    }

    /// End any scrollbar thumb drag (release, focus loss or drag cancel), so a
    /// bar past its idle window starts fading at `now`. Returns whether a drag ended.
    /// An ended drag marks the window's cursor owners stale: the drag may have carried the
    /// pointer off the gutter, so the next decision reclassifies it from where the pointer is.
    pub(crate) fn end_scrollbar_drag(&mut self, mode: ScrollbarMode, now: Instant) -> bool {
        let ended = self.scrollbar_drag.take().is_some();
        // A release preserves only an outstanding position. Explicit cancellation clears it too.
        self.thumb_binding = self.thumb_binding.take().filter(|binding| binding.pending());
        // An ended thumb drag leaves the gutter owner it held to be recomputed at the next decision.
        self.native_cursor.reclassify |= ended;
        self.retarget_scrollbars(mode, now);
        ended
    }

    /// Borrow this window's active layout for the hover pass, then wake it once after retargeting.
    fn update_scrollbar_hover(
        &mut self,
        viewport: Option<sonicterm_ui::pane::Rect>,
        mode: ScrollbarMode,
    ) -> bool {
        if mode != ScrollbarMode::Auto {
            // When: mode fixes visibility, cursor moves must not touch hover state or request frames.
            return false;
        }
        let Some(tab) = self.tab_states.get(self.tabs.active_index()) else {
            // When: the active tab is gone, no layout can qualify the cursor position.
            return false;
        };
        let Some(outer) = viewport.or_else(|| self.renderer.as_ref().map(App::pane_area)) else {
            // When: neither a viewport nor a renderer exists, leave the last hover state intact.
            return false;
        };
        let cursor = (self.cursor_pos.0 as f32, self.cursor_pos.1 as f32);
        let drag_pane = self.scrollbar_drag_pane();
        let changed = tab.tree.with_layout(outer, |rects| {
            if rects.is_empty() {
                // When: rects is empty there is nothing to retarget and no wake is owed.
                return None;
            }
            let panes = rects.iter().map(|(id, rect)| (*id, rect.x, rect.y, rect.w, rect.h));
            Some(update_hover_states_iter(
                &mut self.scrollbar_vis,
                panes,
                cursor,
                mode,
                drag_pane,
                Instant::now(),
            ))
        });
        let Some(changed) = changed else {
            // When: changed is absent, the layout was empty and even a pending fade must not trigger a cursor wake.
            return false;
        };
        self.wake_scrollbar_if_animating();
        changed
    }

    /// Clear this window's right-edge hover flags; true when one was set.
    pub(crate) fn clear_scrollbar_hover_states(
        &mut self,
        mode: ScrollbarMode,
        now: Instant,
    ) -> bool {
        let drag_pane = self.scrollbar_drag_pane();
        let changed = clear_hover_states(&mut self.scrollbar_vis, mode, drag_pane, now);
        self.wake_scrollbar_if_animating();
        changed
    }
}

#[cfg(test)]
#[path = "scrollbar_visibility_window_tests.rs"]
mod scrollbar_visibility_window_tests;
