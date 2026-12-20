//! One pane's latest visible demand and one complete replacement, shared with its sole VT worker.
//! The UI owns the committed Arc. No parser, image or UI lock crosses this boundary.

use std::sync::{Arc, Weak};

use arc_swap::ArcSwapOption;
use crossbeam_channel::{Receiver, Sender};
use sonicterm_grid::grid::{Grid, GridView};
use sonicterm_render_model::{AckReceipt, PaneId};
use sonicterm_vt::vt::TerminalFacts;

use super::frame_damage::{
    DamageTicket, DirtyClearance, PaneDamage, ReceiptCoverage, TakenClearance,
};
use super::pane_overlay::{OverlayDemand, OverlayTarget, OverlayWork, PreparedOverlay};
use super::redraw::FrameSettlement;
use super::runtime_smoke::RecoveryMark;
use super::viewport_anchor::ViewportAnchor;

/// Every UI-side change that invalidates a view, independent of the pane's output generation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ViewKey {
    pub(super) incarnation: u64,
    pub(super) owner_epoch: u64,
    pub(super) layout_epoch: u64,
    pub(super) viewport_write: u64,
    pub(super) style_epoch: u64,
}

/// Frozen terminal state and rebased viewport. Image lists belong only to a draw.
pub(super) struct PaneView {
    pub(super) grid: GridView,
    pub(super) facts: TerminalFacts,
    pub(super) viewport_top_abs: Option<u64>,
    pub(super) viewport_anchor: ViewportAnchor,
    pub(super) overlay: Option<Arc<PreparedOverlay>>,
    /// History outside the frozen viewport contributes to freshness, but not visibility.
    pub(super) recovery_proof: Option<(Arc<str>, RecoveryMark)>,
}

impl PaneView {
    /// Return only the facts captured for this exact smoke marker and pane, never live output.
    pub(super) fn recovery_mark(&self, pane_id: PaneId, marker: &str) -> Option<RecoveryMark> {
        let (captured, mark) = self.recovery_proof.as_ref()?;
        (mark.pane == pane_id && captured.as_ref() == marker).then_some(*mark)
    }
}

/// Only the probe owns capture lifetime. Requests and worker copies never pin it.
#[derive(Clone)]
pub(super) struct RecoveryMarker {
    pub(super) pane: PaneId,
    pub(super) text: Arc<str>,
    pub(super) scope: Option<Weak<()>>,
}

impl RecoveryMarker {
    pub(super) fn live(&self) -> bool {
        self.scope.as_ref().is_none_or(|scope| scope.strong_count() != 0)
    }

    // Compare raw identities even after revocation: expired is not unscoped, and a
    // replacement probe can request identical text while the old slot is still ready.
    pub(super) fn same_scope(left: Option<&Weak<()>>, right: Option<&Weak<()>>) -> bool {
        match (left, right) {
            (Some(left), Some(right)) => left.ptr_eq(right),
            (None, None) => true,
            _ => false,
        }
    }
}

impl PartialEq for RecoveryMarker {
    fn eq(&self, other: &Self) -> bool {
        self.pane == other.pane
            && self.text == other.text
            && Self::same_scope(self.scope.as_ref(), other.scope.as_ref())
    }
}

/// Demand and the viewport it names must travel together, even across a concurrent repin.
#[derive(Clone)]
pub(super) struct ViewRequest {
    pub(super) key: ViewKey,
    pub(super) top: Option<u64>,
    pub(super) anchor: ViewportAnchor,
    /// Only the first capture of this exact refit may cross a held synchronized batch.
    pub(super) force_refit: bool,
    pub(super) overlay: Option<Arc<OverlayDemand>>,
    /// Only explicit recovery demand warrants scanning the pane's retained history.
    pub(super) recovery_marker: Option<RecoveryMarker>,
}

impl ViewRequest {
    fn same_owner(&self, key: ViewKey) -> bool {
        self.key.incarnation == key.incarnation && self.key.owner_epoch == key.owner_epoch
    }

    fn same_capture_inputs(&self, other: &Self) -> bool {
        // Overlay seeds carry mutable scan state; marker equality includes the proof scope.
        self.recovery_marker == other.recovery_marker && self.same_overlay(&other.overlay)
    }

    pub(super) fn same_overlay(&self, overlay: &Option<Arc<OverlayDemand>>) -> bool {
        match (&self.overlay, overlay) {
            (Some(left), Some(right)) => Arc::ptr_eq(left, right),
            (None, None) => true,
            _ => false,
        }
    }
}

/// An immutable replacement. A viewport change can publish again at the same output generation.
pub(super) struct PublishedView<T> {
    request: Arc<ViewRequest>,
    pub(super) serial: u64,
    pub(super) output_generation: u64,
    pub(super) payload: T,
}

impl<T> PublishedView<T> {
    /// The owner's view identity at build time.
    pub(super) fn key(&self) -> ViewKey {
        self.request.key
    }

    /// Borrow the exact demand for a weak damage ticket, without retaining the payload.
    pub(super) fn request(&self) -> &Arc<ViewRequest> {
        &self.request
    }
}

struct Mailbox<T> {
    // Only the UI writes demand. A fresh allocation distinguishes hide/show and key ABA even
    // when every field matches; a producer holding the old Arc prevents address reuse.
    demand: ArcSwapOption<ViewRequest>,
    ready: ArcSwapOption<PublishedView<T>>,
    clearance: DirtyClearance,
    search: super::history_search::SearchJobs,
    wake: Sender<()>,
}

impl<T> Mailbox<T> {
    fn current(&self, request: &Arc<ViewRequest>) -> bool {
        self.demand.load().as_ref().is_some_and(|active| Arc::ptr_eq(active, request))
    }

    fn withdraw(&self) {
        // The UI is the sole submitter. A batch already taken by the worker rechecks demand.
        let revoked = self.demand.swap(None);
        let scanning =
            revoked.as_ref().and_then(|request| request.overlay.as_ref()).is_some_and(|overlay| {
                self.search.cancel();
                overlay.scanning()
            });
        drop(self.clearance.take());
        self.ready.store(None);
        if scanning {
            // Clear credit before waking: an idle producer must be able to drop its continuation.
            self.wake_worker();
        }
    }

    fn remove_exact(&self, view: &Arc<PublishedView<T>>) -> bool {
        // A concurrent invalidation must not return the credit for a different replacement.
        let previous = self.ready.compare_and_swap(view, None);
        previous.as_ref().is_some_and(|old| Arc::ptr_eq(old, view))
    }

    fn wake_worker(&self) {
        // A full channel already carries this demand. A disconnected receiver means the VT worker exited.
        let _ = self.wake.try_send(());
    }
}

/// The event loop's single owner of demand, acceptance and the last committed view.
pub(super) struct PanePublication<T> {
    shared: Arc<Mailbox<T>>,
    committed: Option<Arc<PublishedView<T>>>,
    // A marker supplied directly to request_viewport belongs only to that request.
    carry_marker: bool,
    closed: bool,
}

/// Only the exact demand can continue a resolved pin, suspended primary or live tail.
/// The weak identity preserves generation ordering without retaining overlay or view data.
struct LastPublication {
    request: Weak<ViewRequest>,
    incarnation: u64,
    generation: u64,
    anchor: ViewportAnchor,
    top: Option<u64>,
}

/// The only writer of the ready slot. Service it at complete batch boundaries and on idle wakes.
pub(super) struct ViewProducer<T> {
    shared: Arc<Mailbox<T>>,
    wakeups: Receiver<()>,
    last: Option<LastPublication>,
    serial: u64,
}

impl<T> PanePublication<T> {
    /// Split the UI owner from the worker endpoint; a new pane has no demand until visible.
    pub(super) fn new() -> (Self, ViewProducer<T>) {
        let (wake, wakeups) = crossbeam_channel::bounded(1);
        let shared = Arc::new(Mailbox {
            demand: ArcSwapOption::empty(),
            ready: ArcSwapOption::empty(),
            clearance: DirtyClearance::default(),
            search: Default::default(),
            wake,
        });
        let worker = ViewProducer { shared: Arc::clone(&shared), wakeups, last: None, serial: 0 };
        (Self { shared, committed: None, carry_marker: false, closed: false }, worker)
    }

    #[cfg(test)]
    fn request(&mut self, key: ViewKey) {
        self.request_viewport(ViewRequest {
            key,
            top: None,
            anchor: ViewportAnchor::default(),
            force_refit: false,
            overlay: None,
            recovery_marker: None,
        });
    }

    /// Only a viewport or style change may carry the active owner's existing overlay forward.
    pub(super) fn overlay_for(&self, key: ViewKey) -> Option<Arc<OverlayDemand>> {
        let active = self.shared.demand.load();
        let request = active.as_ref()?;
        if !request.same_owner(key) {
            // When: the key changes owners, only an explicit request can bind a new field.
            return None;
        }
        request.overlay.clone()
    }

    /// Keep only an explicitly enrolled marker across overlay and viewport restaging.
    pub(super) fn marker_for(&self, key: ViewKey) -> Option<RecoveryMarker> {
        self.raw_marker_for(key).filter(RecoveryMarker::live)
    }

    /// Withdrawal must still identify its own request after the strong lease is gone.
    pub(super) fn raw_marker_for(&self, key: ViewKey) -> Option<RecoveryMarker> {
        if !self.carry_marker {
            // When: carry_marker is false, ordinary panes need no additional demand read.
            return None;
        }
        let active = self.shared.demand.load();
        active.as_ref().filter(|request| request.same_owner(key))?.recovery_marker.clone()
    }

    /// Owner enrollment travels with this request, not with arbitrary mailbox submissions.
    pub(super) fn request_owner_view(&mut self, request: ViewRequest) {
        let armed = request.recovery_marker.is_some();
        self.request_viewport(request);
        self.carry_marker = armed && !self.closed;
    }

    /// Replace demand, preserving an in-flight build when a redraw asks for the same view.
    pub(super) fn request_viewport(&mut self, request: ViewRequest) {
        let key = request.key;
        if self.closed
            || self.shared.demand.load().as_ref().is_some_and(|active| {
                // A press and a subsequent explicit repin can have the same row and next write.
                active.key == key
                    && request.anchor.thumb().is_none()
                    && !self.unaccepted_thumb(active)
                    && (!request.force_refit || active.force_refit)
                    && active.top == request.top
                    && active.same_capture_inputs(&request)
            })
        {
            // When: closed panes cannot reactivate and identical demand needs no second wake.
            return;
        }
        // Withdraw demand before clearing the slot: no build for the new key can be cleared here.
        self.carry_marker = false;
        self.shared.withdraw();
        if self.committed.as_ref().is_some_and(|old| {
            !old.request.same_owner(key) || !old.request.same_capture_inputs(&request)
        }) {
            // A new owner, overlay or proof request revokes the commit; staged geometry alone does not.
            self.committed = None;
        }
        self.shared.demand.store(Some(Arc::new(request)));
        self.shared.wake_worker();
    }

    /// Identify this exact demand without pinning its data across withdrawal and same-key reissue.
    pub(super) fn requested_view(&self) -> Option<std::sync::Weak<ViewRequest>> {
        self.shared.demand.load().as_ref().map(Arc::downgrade)
    }

    /// Borrow the UI's last accepted view without touching the worker's replacement slot.
    pub(super) fn committed(&self, key: ViewKey) -> Option<&Arc<PublishedView<T>>> {
        self.committed.as_ref().filter(|view| view.key() == key)
    }

    /// Once installed, this request's later output must wait for ordinary synchronization.
    pub(super) fn pending_refit(&self) -> bool {
        self.shared.demand.load().as_ref().is_some_and(|request| {
            request.force_refit
                && !self.committed.as_ref().is_some_and(|view| Arc::ptr_eq(view.request(), request))
        })
    }

    /// Recheck display readiness after acknowledging the coalesced output event.
    pub(super) fn has_ready(&self) -> bool {
        self.shared.ready.load().as_ref().is_some_and(|view| self.shared.current(view.request()))
    }

    /// A staged motion needs window authorization only for its first commit. Subsequent
    /// output for the same demand already continues the producer's resolved anchor.
    fn unaccepted_thumb(&self, request: &Arc<ViewRequest>) -> bool {
        request.anchor.thumb().is_some()
            && !self.committed.as_ref().is_some_and(|view| Arc::ptr_eq(view.request(), request))
    }

    pub(super) fn pending_thumb(&self) -> Option<Arc<ViewRequest>> {
        self.shared.demand.load_full().filter(|request| self.unaccepted_thumb(request))
    }

    /// Accept only the current request's newer publication, returning its build credit after removal.
    pub(super) fn take_ready(&mut self, key: ViewKey) -> Option<Arc<PublishedView<T>>> {
        self.take_ready_if(key, |publication, view| !publication.unaccepted_thumb(view.request()))
    }

    fn take_ready_if(
        &mut self,
        key: ViewKey,
        accepts: impl FnOnce(&Self, &PublishedView<T>) -> bool,
    ) -> Option<Arc<PublishedView<T>>> {
        let view = self.shared.ready.load_full()?;
        if view.key() != key
            || !self.shared.current(view.request())
            || !accepts(self, &view)
            || self.committed.as_ref().is_some_and(|old| old.serial >= view.serial)
            || !self.shared.remove_exact(&view)
        {
            // When: the request, serial or exact Arc disagrees, this take cannot advance the UI.
            return None;
        }
        self.committed = Some(Arc::clone(&view));
        self.shared.wake_worker();
        Some(view)
    }

    /// Hide or detach without joining the worker. Racing builds recheck their request after storing.
    pub(super) fn deactivate(&mut self) {
        self.carry_marker = false;
        self.shared.withdraw();
        self.committed = None;
    }

    /// Revoke the pane permanently; a new PTY must have its own endpoints.
    pub(super) fn close(&mut self) {
        self.closed = true;
        self.deactivate();
    }
}

impl PanePublication<PaneView> {
    /// Resume a producer denied search credit, without advancing output generation.
    pub(super) fn resume_search(&self) {
        self.shared.wake_worker();
    }

    pub(super) fn search_jobs(&self) -> super::history_search::SearchJobs {
        self.shared.search.clone()
    }

    /// Check the producer's resolution before replacing the drawable Arc. Rejected geometry
    /// returns an unresolved anchor so the event can restore ordinary demand instead.
    pub(super) fn take_thumb(
        &mut self,
        request: &Arc<ViewRequest>,
    ) -> Option<Arc<PublishedView<PaneView>>> {
        let press = request.anchor.thumb()?;
        self.take_ready_if(request.key, |_, view| {
            let anchor = view.payload.viewport_anchor;
            Arc::ptr_eq(view.request(), request)
                && anchor.thumb().is_none()
                && anchor.write_generation() == request.key.viewport_write
                && press.matches_view(&view.payload.grid)
        })
    }

    /// Include ceiling storage already taken by the producer as well as the pending slot.
    pub(super) fn clearance_row_bytes(&self) -> usize {
        self.shared.clearance.retained_row_bytes()
    }

    /// Check whether local service has work without taking the batch from the sole producer.
    pub(super) fn has_pending_clearance(&self) -> bool {
        self.shared.clearance.has_pending()
    }

    /// Bind the receipt to the validated layout entry and resolve the current commit here.
    /// A staged projection cannot authorize clearance for a replacement demand.
    pub(super) fn settle_damage(
        &self,
        index: usize,
        pane_id: PaneId,
        ledger: &mut PaneDamage,
        ticket: DamageTicket,
        outcome: FrameSettlement,
        receipt: AckReceipt,
    ) -> ReceiptCoverage {
        if pane_id == 0 || receipt.index != index || receipt.pane_id != pane_id {
            // When: the receipt misses this layout entry, never displace the pane's pending rows.
            return ReceiptCoverage::Rejected;
        }
        let Some(view) = self.committed.as_ref().filter(|view| self.shared.current(view.request()))
        else {
            // When: no committed view matches demand, the ticket belongs to a withdrawn frame.
            return ReceiptCoverage::Rejected;
        };
        let coverage = ledger.settle(ticket, view, outcome, receipt, &self.shared.clearance);
        if coverage != ReceiptCoverage::Rejected && self.shared.clearance.has_pending() {
            self.shared.wake_worker();
        }
        coverage
    }

    /// Reject held views superseded at the same key, including query ABA and hide/show.
    pub(super) fn apply_overlay(
        &self,
        key: ViewKey,
        view: &Arc<PublishedView<PaneView>>,
        target: OverlayTarget<'_>,
    ) -> Result<Option<Arc<OverlayWork>>, ()> {
        if !self.committed(key).is_some_and(|current| Arc::ptr_eq(current, view)) {
            // When: view is no longer the exact commit, its overlay cannot advance the current field.
            return Err(());
        }
        let demand = view.request.overlay.as_ref().ok_or(())?;
        let prepared = view.payload.overlay.as_ref().ok_or(())?;
        demand.apply(key.owner_epoch, &view.payload.grid, prepared, target)
    }
}

/// A detached batch still checks the mailbox's live demand under the worker's parser guard.
pub(super) struct PendingClearance<'a> {
    batch: TakenClearance<'a>,
    demand: &'a ArcSwapOption<ViewRequest>,
}

impl PendingClearance<'_> {
    pub(super) fn apply(self, pane_id: PaneId, grid: &mut Grid) {
        self.batch.apply_current(self.demand, pane_id, grid);
    }
}

impl ViewProducer<PaneView> {
    /// Return to the existing PTY select between bounded matcher turns.
    pub(super) fn resume_search(&self) {
        self.shared.wake_worker();
    }

    /// Wake a waiting matcher without retaining this mailbox or its demand.
    pub(super) fn search_sender(&self) -> &Sender<()> {
        &self.shared.wake
    }

    pub(super) fn search_jobs(&self) -> &super::history_search::SearchJobs {
        &self.shared.search
    }

    pub(super) fn search_credit(&self) -> bool {
        self.shared.ready.load().is_none()
    }

    pub(super) fn current_search(&self, request: &Arc<ViewRequest>) -> bool {
        self.shared.current(request)
    }

    /// Take before waiting on the parser. A later receipt owns its own slot and wake, even if
    /// a hide/show cycle replaces demand while this worker is waiting for the guard.
    pub(super) fn take_clearance(&mut self) -> Option<PendingClearance<'_>> {
        Some(PendingClearance { batch: self.shared.clearance.take()?, demand: &self.shared.demand })
    }
}

impl<T> ViewProducer<T> {
    /// Once the worker has handed back custody, no thread can answer a credit wake. Reclaim only
    /// an older, untaken replacement for this request, never the UI's committed projection.
    pub(super) fn reclaim_local_credit(&mut self, generation: u64) {
        if let Some(view) = self.shared.ready.load_full().filter(|view| {
            view.output_generation < generation && self.shared.current(view.request())
        }) {
            self.shared.remove_exact(&view);
        }
    }

    /// Include this receiver in the VT worker's existing select so a quiet PTY can serve demand.
    pub(super) fn wakeups(&self) -> &Receiver<()> {
        &self.wakeups
    }

    /// Arm this callback on resource release before trying a fallible capture. It retains only the
    /// bounded sender, not a pane or a view; even a release during capture leaves a wake for select.
    #[cfg(test)]
    pub(super) fn retry_waker(&self) -> impl Fn() + Send + Sync + 'static {
        let wake = self.shared.wake.clone();
        move || {
            // A pending wake covers every release; a disconnected worker no longer needs credit.
            let _ = wake.try_send(());
        }
    }

    #[cfg(test)]
    fn service_view(
        &mut self,
        output_generation: u64,
        build: impl FnOnce(ViewKey) -> Option<T>,
        notify: impl FnOnce(),
    ) {
        self.service_viewport(output_generation, |request| build(request.key), notify);
    }

    /// Resolve the viewport on a private copy. Only a complete publication advances the baseline.
    pub(super) fn service_viewport(
        &mut self,
        output_generation: u64,
        build: impl FnOnce(&mut ViewRequest) -> Option<T>,
        notify: impl FnOnce(),
    ) {
        self.service_checked(output_generation, None, |request, _, _| build(request), |_| notify());
    }

    pub(super) fn service_checked(
        &mut self,
        output_generation: u64,
        refinement: Option<&Arc<ViewRequest>>,
        build: impl FnOnce(&mut ViewRequest, &dyn Fn() -> bool, &Sender<()>) -> Option<T>,
        notify: impl FnOnce(&Arc<PublishedView<T>>),
    ) {
        // Clear before sampling: a racing request is either observed below or leaves another wake.
        let _ = self.wakeups.try_recv();
        let Some(request) = self.shared.demand.load_full() else {
            // When: no demand is active, hidden panes must not build on output.
            return;
        };
        if refinement.is_some_and(|expected| !Arc::ptr_eq(expected, &request)) {
            // When: refinement raced a replacement, leave that request its service turn.
            self.shared.wake_worker();
            return;
        }
        if self.shared.ready.load().is_some() {
            // When: ready holds the only replacement credit, its consumer will rearm this worker.
            return;
        }
        let continuation =
            self.last.as_ref().filter(|last| last.request.as_ptr() == Arc::as_ptr(&request));
        if self.last.as_ref().is_some_and(|last| {
            last.incarnation == request.key.incarnation && output_generation < last.generation
        }) || continuation
            .is_some_and(|last| output_generation == last.generation && refinement.is_none())
        {
            // When: a late or duplicate service cannot supersede the last complete publication.
            return;
        }
        let mut capture = (*request).clone();
        if let Some(last) = continuation {
            capture.force_refit = false;
            capture.anchor = last.anchor;
            capture.top = last.top;
        }
        let Some(payload) =
            build(&mut capture, &|| !self.shared.current(&request), &self.shared.wake)
        else {
            // When: the producer cannot supply a complete payload, keep the committed frame.
            return;
        };
        if !self.shared.current(&request) {
            // When: the request changed during the build, discard the result before exposing it.
            return;
        }
        self.serial = self.serial.checked_add(1).expect("pane publication serial exhausted");
        let view = Arc::new(PublishedView {
            request: Arc::clone(&request),
            serial: self.serial,
            output_generation,
            payload,
        });
        // The unique producer is the only writer of Some. Invalidation can race the store in
        // either order, so both sides check identity and the worker retracts only its own Arc.
        self.shared.ready.store(Some(Arc::clone(&view)));
        if !self.shared.current(&request) {
            // When: the request was revoked across the store, leave no orphaned credit or stale notification.
            self.shared.remove_exact(&view);
            return;
        }
        self.last = Some(LastPublication {
            request: Arc::downgrade(&request),
            incarnation: request.key.incarnation,
            generation: output_generation,
            anchor: capture.anchor,
            top: capture.top,
        });
        // The consumer may already have taken ready. Lend the actual publication, not a slot lookup.
        notify(&view);
    }
}

#[cfg(test)]
#[path = "pane_publication_tests.rs"]
mod pane_publication_tests;
