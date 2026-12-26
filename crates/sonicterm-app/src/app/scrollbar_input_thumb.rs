//! One thumb target per window. A busy parser defers motion to the pane's display producer.

use std::sync::{Arc, Weak};
use std::time::Instant;

use parking_lot::Mutex;
#[cfg(test)]
use parking_lot::MutexGuard;
use sonicterm_grid::grid::Grid;
use sonicterm_ui::tabs::TabId;
use sonicterm_vt::vt::Parser;

use super::{apply_drag_at, Point, ScrollbarMode};
use crate::app::{
    pane_publication::{ViewKey, ViewRequest},
    viewport_anchor::ThumbGrid,
    PaneState, WindowState,
};
#[cfg(test)]
use crate::app::{viewport_anchor::FrameViewports, visible_frame::ParserGuards};

/// A fresh demand Arc distinguishes two motions even when both ask for the same absolute row.
struct StagedThumb {
    base: ViewKey,
    request: Weak<ViewRequest>,
}

/// The press owns its pane across focus changes, but not across a tab switch, transfer,
/// parser replacement, screen change, resize or a newer viewport command.
pub(in crate::app) struct ThumbBinding {
    pane_id: u64,
    parser: Weak<Mutex<Parser>>,
    owner_epoch: u64,
    tab: TabId,
    activation: u64,
    grid: ThumbGrid,
    staged: Option<StagedThumb>,
    generation: u64,
    projection: Option<u64>,
    pending: Option<u64>,
}

impl ThumbBinding {
    /// Whether this gesture moves the view of `pane_id`.
    pub(in crate::app) fn is_of(&self, pane_id: u64) -> bool {
        self.pane_id == pane_id
    }

    /// Capture under the same press guard that supplied the thumb's geometry.
    pub(in crate::app) fn capture(window: &WindowState, pane_id: u64, grid: &Grid) -> Option<Self> {
        let pane = window.panes.get(&pane_id)?;
        Some(Self {
            pane_id,
            parser: Arc::downgrade(&pane.parser),
            owner_epoch: pane.read_identity.owner_epoch(),
            tab: window.tabs.active()?.id,
            activation: window.tabs.activation(),
            grid: ThumbGrid::capture(grid)?,
            staged: None,
            generation: pane.viewport_anchor.write_generation(),
            projection: pane.viewport_top_abs,
            pending: None,
        })
    }

    fn current(&self, window: &WindowState) -> bool {
        window.scrollbar_drag.is_none_or(|drag| drag.pane_id == self.pane_id)
            && window.tabs.active().is_some_and(|tab| tab.id == self.tab)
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
                    && self.staged.as_ref().is_none_or(|staged| {
                        staged.base == pane.display_key()
                            && pane
                                .publication
                                .requested_view()
                                .is_some_and(|active| active.ptr_eq(&staged.request))
                    })
            })
    }

    fn matches_grid(&self, grid: &Grid) -> bool {
        ThumbGrid::capture(grid) == Some(self.grid)
    }

    /// The pane may already have superseded this gesture with a newer command.
    fn withdraw(&self, panes: &mut crate::app::PaneMap) {
        let Some(staged) = &self.staged else {
            // When: staged is absent, a guarded-only motion has no publication to withdraw.
            return;
        };
        if let Some(pane) = panes.get_mut(&self.pane_id).filter(|pane| {
            pane.publication.requested_view().is_some_and(|active| active.ptr_eq(&staged.request))
        }) {
            pane.withdraw_thumb();
        }
    }

    /// Reserve the next viewport write only in producer demand. Keep the current display
    /// key and pin untouched so the last committed frame can still lend every pane.
    fn stage(&mut self, pane: &mut PaneState) {
        let base = pane.display_key();
        if pane.publication.requested_view().is_none() {
            // When: requested_view is absent, a guarded-only pane must not acquire display demand.
            return;
        }
        let key = ViewKey { viewport_write: self.generation + 1, ..base };
        pane.publication.request_owner_view(ViewRequest {
            key,
            force_refit: false,
            top: self.pending,
            anchor: pane.viewport_anchor.for_thumb(self.grid),
            overlay: pane.publication.overlay_for(base),
            recovery_marker: pane.publication.marker_for(base),
        });
        self.staged =
            pane.publication.requested_view().map(|request| StagedThumb { base, request });
    }

    fn refresh(&mut self, pane: &PaneState) {
        self.pending = None;
        self.staged = None;
        self.generation = pane.viewport_anchor.write_generation();
        self.projection = pane.viewport_top_abs;
    }

    /// The absolute target is clamped at application time, just like an uncontended motion.
    /// A successful immediate move supersedes any queued position. A rebase alone also refreshes
    /// the projection, so evicting history cannot look like an intervening user command.
    fn commit(&mut self, pane: &mut PaneState, grid: &Grid) {
        if let Some(target) = self.pending {
            // Both callers hold the parser. Stage only; the input path services after release,
            // and frame reconciliation must never attempt a local capture under its guards.
            pane.viewport_anchor.set_thumb(&mut pane.viewport_top_abs, target, grid);
            if self.staged.is_some() {
                pane.withdraw_thumb();
            }
        }
        self.refresh(pane);
    }

    pub(in crate::app) fn pending(&self) -> bool {
        self.pending.is_some()
    }
}

impl PaneState {
    /// A motion shares the capture bit with ordinary display work. Drop it only when the
    /// committed view covers both the current UI demand and the last complete output batch.
    // Ordering: Acquire pairs with output_generation publication before declaring the view current.
    fn cancel_thumb_wake_if_current(&self) {
        if !self.viewport_anchor.has_assignment(self.viewport_top_abs)
            && self.display_view().is_some_and(|view| {
                view.key() == self.display_key()
                    && view.output_generation
                        == self.output_generation.load(std::sync::atomic::Ordering::Acquire)
            })
        {
            self.change_signal.cancel_local_view();
        }
    }

    /// A cancelled press cannot leave a ready replacement blocking unrelated output.
    fn withdraw_thumb(&mut self) {
        if self.publication.pending_thumb().is_some() {
            self.request_view(self.display_key());
            self.cancel_thumb_wake_if_current();
        }
    }
}

impl WindowState {
    /// Withdraw only this press's request, never a newer command or a replacement pane's work.
    pub(in crate::app) fn cancel_thumb(&mut self) {
        if let Some(binding) = self.thumb_binding.take() {
            binding.withdraw(&mut self.panes);
        }
    }

    /// Both release tickets and worker output arrive here after their event token is consumed.
    /// Only the window can prove the press still owns the tab, pane and exact request.
    pub(in crate::app) fn adopt_pane_view_at(&mut self, pane_id: u64, now: Instant) -> bool {
        let pane = self.panes.get_mut(&pane_id).expect("event resolved the pane owner");
        let Some(binding) = self
            .thumb_binding
            .as_mut()
            .filter(|binding| binding.pane_id == pane_id && binding.staged.is_some())
        else {
            // When: binding has no staged motion for pane_id, ordinary output needs no demand walk.
            return pane.adopt_display_view_at(now);
        };
        let Some(request) = pane.publication.pending_thumb().filter(|request| {
            binding.pending == request.top
                && Some(binding.grid) == request.anchor.thumb()
                && binding
                    .staged
                    .as_ref()
                    .is_some_and(|staged| staged.request.as_ptr() == Arc::as_ptr(request))
        }) else {
            // When: pending_thumb was superseded, only the current owner demand can advance.
            self.thumb_binding = None;
            return pane.adopt_display_view_at(now);
        };
        if !pane.exit_reported && pane.sync_hold_until(now).is_some() {
            // When: sync_hold_until is active, leave the ready slot intact until release.
            return false;
        }
        pane.service_local_view();
        if !pane.publication.has_ready() {
            // When: has_ready is false, a worker or an armed reader release still owns delivery.
            return false;
        }
        let Some(view) = pane.publication.take_thumb(&request) else {
            // When: take_thumb rejects the captured grid, no later motion may reuse the press.
            self.thumb_binding = None;
            pane.withdraw_thumb();
            return pane.adopt_display_view_at(now);
        };
        pane.install_display_view(&view);
        binding.refresh(pane);
        if self.scrollbar_drag.is_none() {
            self.thumb_binding = None;
        }
        true
    }

    /// Keep at most one missed position. Delivery does not depend on another frame or PTY byte.
    pub(in crate::app) fn move_thumb(&mut self, cursor: Point, mode: ScrollbarMode) -> bool {
        let Some(drag) = self.scrollbar_drag else {
            // When: scrollbar_drag is absent, selection or hover owns the move.
            return false;
        };
        self.validate_thumb();
        let Some(mut binding) = self.thumb_binding.take() else {
            // When: the binding is gone, consume the stale drag without changing another pane.
            return true;
        };
        binding.pending = Some(apply_drag_at(&drag, cursor));
        let pane = self.panes.get_mut(&drag.pane_id).expect("validated thumb owner");
        let parser = Arc::clone(&pane.parser);
        // A local reader can release between the probe and staging. Register first; the
        // queued notice cannot run on this UI thread until the new demand is installed.
        let local = !pane.view_producer.is_empty() && pane.publication.requested_view().is_some();
        if local {
            pane.change_signal.arm_local_view();
        }
        if let Some(guard) = parser.try_lock() {
            // When: try_lock returns a guard, apply now instead of waiting for frame reconciliation.
            if local {
                pane.cancel_thumb_wake_if_current();
            }
            if !binding.matches_grid(guard.grid()) {
                // When: matches_grid fails, the press geometry no longer names this screen.
                pane.withdraw_thumb();
                return true;
            }
            binding.commit(pane, guard.grid());
            drop(guard);
            pane.adopt_display_view();
        } else {
            // When: try_lock misses, wake the worker or let the registered local release serve the move.
            binding.stage(pane);
        }
        self.thumb_binding = Some(binding);
        self.note_scrollbar_activity(drag.pane_id, mode, Instant::now());
        self.request_window_redraw();
        true
    }

    /// Reject superseding writes before the captured frame projects or rebases the viewport.
    pub(in crate::app) fn validate_thumb(&mut self) {
        if self.thumb_binding.as_ref().is_some_and(|binding| !binding.current(self)) {
            self.cancel_thumb();
        }
    }

    /// Use the frame's validated parser rather than reacquiring it. Keep both projections
    /// coherent for the frame that consumes the pending motion.
    #[cfg(test)]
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
            binding.withdraw(&mut self.panes);
            return;
        };
        if !std::ptr::eq(binding.parser.as_ptr(), MutexGuard::mutex(guard))
            || !binding.matches_grid(guard.grid())
        {
            // When: parser identity or matches_grid disagrees, the target has been replaced.
            binding.withdraw(&mut self.panes);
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
