//! One thumb target per window. A busy parser defers motion to the next coherent frame.

use std::sync::{Arc, Weak};
use std::time::Instant;

use parking_lot::{Mutex, MutexGuard};
use sonicterm_grid::grid::Grid;
use sonicterm_ui::tabs::TabId;
use sonicterm_vt::vt::Parser;

use super::{apply_drag_at, Point, ScrollbarMode, ViewportBaseline};
use crate::app::{
    viewport_anchor::FrameViewports, visible_frame::ParserGuards, PaneState, WindowState,
};

/// The press owns its pane across focus changes, but not across a tab switch, transfer,
/// parser replacement, screen change, resize or a newer viewport command.
pub(in crate::app) struct ThumbBinding {
    pane_id: u64,
    parser: Weak<Mutex<Parser>>,
    owner_epoch: u64,
    tab: TabId,
    activation: u64,
    incarnation: u64,
    screen: u64,
    size: u64,
    generation: u64,
    projection: Option<u64>,
    pending: Option<u64>,
}

impl ThumbBinding {
    /// Capture under the same press guard that supplied the thumb's geometry.
    pub(in crate::app) fn capture(window: &WindowState, pane_id: u64, grid: &Grid) -> Option<Self> {
        let pane = window.panes.get(&pane_id)?;
        Some(Self {
            pane_id,
            parser: Arc::downgrade(&pane.parser),
            owner_epoch: pane.read_identity.owner_epoch(),
            tab: window.tabs.active()?.id,
            activation: window.tabs.activation(),
            incarnation: grid.selection_content_key()?.0,
            screen: grid.screen_epoch(),
            size: grid.size_generation(),
            generation: pane.viewport_anchor.write_generation(),
            projection: pane.viewport_top_abs,
            pending: None,
        })
    }

    fn current(&self, window: &WindowState) -> bool {
        window.tabs.active().is_some_and(|tab| tab.id == self.tab)
            && window.tabs.activation() == self.activation
            && window.tab_states.get(window.tabs.active_index()).is_some_and(|tab| {
                tab.tree.contains_pane(self.pane_id)
                    && tab.tree.zoomed_pane_id().is_none_or(|id| id == self.pane_id)
            })
            && window.panes.get(&self.pane_id).is_some_and(|pane| {
                self.parser.as_ptr() == Arc::as_ptr(&pane.parser)
                    && self.owner_epoch == pane.read_identity.owner_epoch()
                    && self.generation != u64::MAX
                    && self.generation == pane.viewport_anchor.write_generation()
                    && self.projection == pane.viewport_top_abs
            })
    }

    fn matches_grid(&self, grid: &Grid) -> bool {
        grid.selection_content_key().is_some_and(|(id, _)| id == self.incarnation)
            && self.screen == grid.screen_epoch()
            && self.size == grid.size_generation()
    }

    /// The absolute target is clamped at application time, just like an uncontended motion.
    /// A successful immediate move supersedes any queued position. A rebase alone also refreshes
    /// the projection, so evicting history cannot look like an intervening user command.
    fn commit(&mut self, pane: &mut PaneState, grid: &Grid) {
        if let Some(target) = self.pending.take() {
            let top = (target < grid.scrollback_len() as u64).then_some(target);
            pane.set_viewport_top_at(ViewportBaseline::of(grid), top);
        }
        self.generation = pane.viewport_anchor.write_generation();
        self.projection = pane.viewport_top_abs;
    }

    pub(in crate::app) fn pending(&self) -> bool {
        self.pending.is_some()
    }
}

impl WindowState {
    /// Keep at most one missed position. The redraw already needed for the thumb supplies
    /// the retry, including after the user releases the mouse before the worker unlocks.
    pub(in crate::app) fn move_thumb(&mut self, cursor: Point, mode: ScrollbarMode) -> bool {
        let Some(drag) = self.scrollbar_drag else {
            // When: scrollbar_drag is absent, selection or hover owns the move.
            return false;
        };
        let Some(mut binding) = self
            .thumb_binding
            .take()
            .filter(|bound| bound.pane_id == drag.pane_id && bound.current(self))
        else {
            // When: the binding is gone, consume the stale drag without changing another pane.
            return true;
        };
        binding.pending = Some(apply_drag_at(&drag, cursor));
        let pane = self.panes.get_mut(&drag.pane_id).expect("validated thumb owner");
        let parser = Arc::clone(&pane.parser);
        if let Some(guard) = parser.try_lock() {
            // When: try_lock returns a guard, apply now instead of waiting for frame reconciliation.
            if !binding.matches_grid(guard.grid()) {
                // When: matches_grid fails, the press geometry no longer names this screen.
                return true;
            }
            binding.commit(pane, guard.grid());
        }
        self.thumb_binding = Some(binding);
        self.note_scrollbar_activity(drag.pane_id, mode, Instant::now());
        self.request_window_redraw();
        true
    }

    /// Reject superseding writes before the captured frame projects or rebases the viewport.
    pub(in crate::app) fn validate_thumb(&mut self) {
        if self.thumb_binding.as_ref().is_some_and(|binding| !binding.current(self)) {
            self.thumb_binding = None;
        }
    }

    /// Use the frame's validated parser rather than reacquiring it. Keep both projections
    /// coherent for the frame that consumes the pending motion.
    pub(in crate::app) fn finish_thumb_frame(
        &mut self,
        guards: &ParserGuards<'_>,
        active: u64,
        viewports: &mut FrameViewports,
    ) {
        let Some(mut binding) = self.thumb_binding.take() else {
            // When: thumb_binding is absent, the common frame has no extra guard lookup.
            return;
        };
        let pane_id = binding.pane_id;
        let Some((_, guard, _)) = guards.iter().find(|entry| entry.0 == pane_id) else {
            // When: guards omit pane_id, it is no longer visible in the press window.
            return;
        };
        if !std::ptr::eq(binding.parser.as_ptr(), MutexGuard::mutex(guard))
            || !binding.matches_grid(guard.grid())
        {
            // When: parser identity or matches_grid disagrees, the target has been replaced.
            return;
        }
        let pane = self.panes.get_mut(&pane_id).expect("validated frame owner");
        binding.commit(pane, guard.grid());
        viewports.per_pane.insert(pane_id, binding.projection);
        if active == pane_id {
            viewports.active = binding.projection;
        }
        if self.scrollbar_drag.is_some() {
            self.thumb_binding = Some(binding);
        }
    }
}
