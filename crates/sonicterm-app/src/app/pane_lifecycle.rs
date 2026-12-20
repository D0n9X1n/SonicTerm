//! Event-loop ownership of pane display demand and committed views.

use super::pane_publication::{PaneView, PublishedView, ViewKey};
use super::{frame_counters, PaneState, WindowState};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

// The display binding is independent of clipboard consent: reordering a tab revokes consent
// but does not move its parser or make its last complete view unsafe to show.
static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);

// Ordering: Relaxed NEXT_OWNER only allocates unique bindings; the mailbox publishes their contents.
fn next_owner() -> u64 {
    NEXT_OWNER.fetch_add(1, Ordering::Relaxed)
}

/// Event-loop state. Shared-reference mutation helpers may invalidate the key, not adopt a view.
pub(super) struct DisplayLifecycle {
    owner: u64,
    layout: AtomicU64,
    style: AtomicU64,
    active: bool,
    // An unresolved compatibility write has no eviction baseline until its first publication.
    pending_assignment: bool,
    committed: Option<ViewKey>,
    /// Presented row stamps belong to this display binding, not to the worker's latest view.
    pub(super) damage: super::frame_damage::PaneDamage,
}

impl Default for DisplayLifecycle {
    fn default() -> Self {
        Self {
            owner: next_owner(),
            layout: AtomicU64::new(0),
            style: AtomicU64::new(0),
            active: false,
            pending_assignment: false,
            committed: None,
            damage: Default::default(),
        }
    }
}

impl PaneState {
    /// Invalidate the display without pretending a PTY batch or a new input event occurred.
    // Ordering: Relaxed style is an event-loop token only; parser and image locks protect payloads.
    pub(super) fn display_changed(&self) {
        self.display.style.fetch_add(1, Ordering::Relaxed);
    }

    /// Geometry is staged after the parser resize, including when there is no native PTY.
    // Ordering: Relaxed layout is a local request version, not a fence for parser or media writes.
    pub(super) fn display_resized(&self) {
        self.display.layout.fetch_add(1, Ordering::Relaxed);
    }

    // Ordering: Relaxed layout and style only identify owner changes; request_view publishes the complete key.
    pub(super) fn display_key(&self) -> ViewKey {
        ViewKey {
            incarnation: self.pty.as_ref().map_or(0, |pty| pty.incarnation()),
            owner_epoch: self.display.owner,
            layout_epoch: self.display.layout.load(Ordering::Relaxed),
            viewport_write: self.viewport_anchor.resolved_write_generation(self.viewport_top_abs),
            style_epoch: self.display.style.load(Ordering::Relaxed),
        }
    }

    /// Borrow the last accepted projection. Staged geometry must not displace it before acceptance.
    pub(super) fn display_view(&self) -> Option<&Arc<PublishedView<PaneView>>> {
        self.committed_view(self.display.committed?)
    }

    /// Service explicit owner changes or a producer wake outside rendering. True returns one
    /// replacement credit; output tokens, frame receipts and synchronized reset credits are separate.
    pub(super) fn adopt_display_view(&mut self) -> bool {
        self.adopt_display_view_at(Instant::now())
    }

    /// Evaluate the synchronized hold at the same instant as the output event's pacing checks.
    pub(super) fn adopt_display_view_at(&mut self, now: Instant) -> bool {
        self.adopt_display_at(now, false)
    }

    // Only a window-level refit may require a replacement during a synchronized hold.
    fn adopt_display_at(&mut self, now: Instant, force_refit: bool) -> bool {
        if !self.display.active {
            // When: active is false, a late release or output wake cannot revive hidden demand.
            return false;
        }
        let assignment = self.viewport_anchor.has_assignment(self.viewport_top_abs);
        if assignment != self.display.pending_assignment {
            // Introducing or cancelling a raw field write can reuse the original requested row.
            // Give it a distinct demand even when the anchor's write count has not advanced.
            self.display_changed();
            self.display.pending_assignment = assignment;
        }
        let key = self.display_key();
        // The producer continues from its resolved anchor. Resubmitting its last projection
        // as a new pin would withdraw the next ready view at the same write generation.
        if self.display.committed != Some(key) {
            if force_refit && self.sync_hold_until(now).is_some() {
                self.stage_view(key, self.publication.overlay_for(key), true);
            } else {
                // When: force_refit is absent or no update holds the pane, use ordinary demand.
                self.request_view(key);
            }
        } else if self.publication.pending_thumb().is_some() {
            // When: pending_thumb owns the release ticket, pane-only refresh cannot consume its wake or authorize the press.
            return false;
        }
        if !self.exit_reported
            && self.sync_hold_until(now).is_some()
            && !self.publication.pending_refit()
        {
            // When: sync_hold_until is live, retain the previous complete projection until release.
            return false;
        }
        // The producer channel is empty during live VT custody. After handback local service
        // must supersede an older ready generation before take_ready_view returns its credit.
        self.service_local_view();
        let Some(view) = self.take_ready_view(key) else {
            // When: take_ready_view has no complete match, leave the last accepted anchor and rows intact.
            return false;
        };
        self.install_display_view(&view);
        true
    }

    /// Advance the projected row, anchor and display key together after exact slot acceptance.
    pub(super) fn install_display_view(&mut self, view: &Arc<PublishedView<PaneView>>) {
        if view.payload.overlay.is_some() && !self.view_producer.is_empty() {
            self.search_jobs.schedule(view, self);
        }
        self.viewport_top_abs = view.payload.viewport_top_abs;
        self.viewport_anchor = view.payload.viewport_anchor;
        self.display.committed = Some(view.key());
        self.display.pending_assignment = false;
    }

    /// Seed before a worker takes custody or when the pane becomes visible again.
    pub(super) fn activate_display(&mut self) {
        self.display.active = true;
        self.adopt_display_view();
    }

    /// A hidden pane retains neither a ready replacement nor the UI's committed projection.
    pub(super) fn hide_display(&mut self) {
        self.display.active = false;
        self.display.committed = None;
        self.display.damage = Default::default();
        self.deactivate_view();
    }

    /// Revoke the binding before returning custody. Only the final window knows visibility.
    pub(super) fn detach_display(&mut self) {
        self.hide_display();
        self.display.owner = next_owner();
    }

    /// A terminal close cancels future demand, unlike a transfer.
    pub(super) fn retire_display(&mut self) {
        self.display.active = false;
        self.display.committed = None;
        self.display.damage = Default::default();
        self.close_view();
    }
}

impl WindowState {
    /// Reconcile only on owner, topology and visibility transitions, never on the render path.
    pub(super) fn reconcile_display_views(&mut self) {
        self.redraw.overlay_dirty = true;
        // Visibility and recovery can also revoke every usable display key during a hold.
        let force_refit = self.refit_required();
        let tab = self.tab_states.get(self.tabs.active_index()).filter(|_| {
            !self.hidden && !self.redraw.native_occluded && !self.redraw.backend_occluded
        });
        for pane in self.panes.values_mut() {
            pane.display.active = false;
        }
        if let Some(tab) = tab {
            frame_counters::for_each_shown_pane(&tab.tree, &mut |id| {
                if let Some(pane) = self.panes.get_mut(&id) {
                    pane.display.active = true;
                    pane.adopt_display_at(Instant::now(), force_refit);
                }
            });
        }
        // A tab switch or zoom must retire invisible bars before the next wait,
        // even if projection stalls. A covered window keeps its bars until reveal.
        self.scrollbar_vis.retain(|id, _| {
            self.panes.get(id).is_some_and(|pane| tab.is_none() || pane.display.active)
        });
        for pane in self.panes.values_mut() {
            if !pane.display.active {
                pane.hide_display();
            }
        }
    }

    fn refit_required(&self) -> bool {
        self.redraw.resize_pending
            || self.redraw.cause_pending(super::redraw::RedrawCause::Visibility)
            || self.redraw.cause_pending(super::redraw::RedrawCause::DeviceRecovered)
    }

    /// Revisit invalidated panes after a shared-reference writer drops its resource guards.
    pub(super) fn adopt_display_changes(&mut self) -> bool {
        let force_refit = self.refit_required();
        let mut changed = false;
        for pane in self.panes.values_mut() {
            if pane.display.active
                && (pane.viewport_anchor.has_assignment(pane.viewport_top_abs)
                    || pane.display_view().is_none_or(|view| view.key() != pane.display_key()))
            {
                changed |= pane.adopt_display_at(Instant::now(), force_refit);
            }
        }
        changed
    }

    /// Refresh the visible projections after changing renderer or parser style without PTY output.
    pub(super) fn display_style_changed(&mut self) {
        for pane in self.panes.values_mut() {
            if pane.display.active {
                pane.display_changed();
                pane.adopt_display_view();
            }
        }
    }
}

#[cfg(test)]
#[path = "pane_lifecycle_clearance_tests.rs"]
mod pane_lifecycle_clearance_tests;

#[cfg(test)]
#[path = "pane_lifecycle_tests.rs"]
mod pane_lifecycle_tests;
