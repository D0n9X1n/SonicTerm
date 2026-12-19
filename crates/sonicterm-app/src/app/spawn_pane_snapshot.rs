//! Complete display captures at VT flush boundaries and on explicit viewport demand.

use super::*;
use crate::app::{
    pane_publication::{PaneView, PendingClearance, ViewProducer, ViewRequest},
    runtime_smoke::mark_of,
    viewport_anchor::{ThumbGrid, ViewportBaseline},
};
use crossbeam_channel::{Receiver, Sender};

/// Exclusive ownership travels to the worker at spawn and back before the child-exit event.
pub(super) struct SnapshotWorker {
    producer: ViewProducer<PaneView>,
    handoff: Sender<ViewProducer<PaneView>>,
}

impl SnapshotWorker {
    /// Only the production VT worker takes the endpoint, never a cloned `PaneVtHandles`.
    pub(super) fn start(pane: &PaneState) -> Self {
        Self {
            producer: pane.view_producer.try_recv().expect("one VT producer per pane"),
            handoff: pane.return_producer.clone(),
        }
    }

    /// The existing worker select also services demand when output is idle.
    pub(super) fn wakeups(&self) -> &Receiver<()> {
        self.producer.wakeups()
    }

    /// Wait on the worker's existing PTY and policy channels plus one bounded display wake.
    /// Pending output owns its flush. Only a forced refit can request one held projection.
    pub(super) fn wait_for_input<Chunk>(
        &mut self,
        output: &Receiver<Chunk>,
        policy: &Receiver<u64>,
        wait: Duration,
        handles: &PaneVtHandles,
        flush: &OutputFlush,
        notify: impl FnOnce(),
    ) -> Option<Result<Chunk, crossbeam_channel::RecvTimeoutError>> {
        use crossbeam_channel::RecvTimeoutError;
        crossbeam_channel::select! {
            recv(output) -> message => Some(message.map_err(|_| RecvTimeoutError::Disconnected)),
            recv(policy) -> _ => None,
            recv(self.wakeups()) -> _ => {
                if !flush.pending {
                    self.service(handles, notify);
                } else if flush.held.is_some() {
                    // A changed surface may need a new grid before reset. Check the actual
                    // request inside the capture so a superseding query cannot borrow its permit.
                    self.service_refit(handles, notify);
                }
                None
            },
            default(wait) => Some(Err(RecvTimeoutError::Timeout)),
        }
    }

    // Do not flush the held batch or consume clearance on a display-only wake.
    // Ordering: output_generation Acquire pairs with publication of the worker's completed batch.
    fn service_refit(&mut self, handles: &PaneVtHandles, notify: impl FnOnce()) {
        self.producer.service_viewport(
            handles.output_generation.load(Ordering::Acquire),
            |request| {
                if !request.force_refit {
                    // When: force_refit is false, an ordinary demand or credit wake cannot expose held text.
                    return None;
                }
                capture_worker_view(handles, WorkerView::Capture(request))
            },
            notify,
        );
    }

    /// Serve an explicit request without synthesizing a flush if no publication is due.
    // Ordering: output_generation Acquire observes the last complete batch, including media actions.
    pub(super) fn service(&mut self, handles: &PaneVtHandles, notify: impl FnOnce()) {
        self.producer.service_viewport(
            handles.output_generation.load(Ordering::Acquire),
            |request| capture_worker_view(handles, WorkerView::Capture(request)),
            notify,
        );
        // Sample after service_viewport consumes the wake, even on duplicate or full credit.
        // A receipt racing this drain either joins it or leaves the next wake armed.
        if let Some(pending) = self.producer.take_clearance() {
            capture_worker_view(handles, WorkerView::Clear(pending));
        }
    }

    /// A real flush always delivers its chrome, bell and command notification, even while hidden.
    pub(super) fn flush(&mut self, handles: &PaneVtHandles, notify: impl FnOnce()) {
        self.service(handles, || {});
        notify();
    }

    /// Return the serial and demand history as one unit. Retirement can drop the receiving pane first.
    pub(super) fn finish(self) {
        let _ = self.handoff.try_send(self.producer);
    }
}

/// Only capture spends a replacement credit. Both operations need just the parser.
enum WorkerView<'a> {
    Capture(&'a mut ViewRequest),
    Clear(PendingClearance<'a>),
}

/// Only the VT producer waits for the parser. Image writes cannot delay text publication.
fn capture_worker_view(handles: &PaneVtHandles, work: WorkerView<'_>) -> Option<PaneView> {
    let mut parser = handles.parser.lock();
    let view = match work {
        WorkerView::Capture(request) => Some(freeze(&mut parser, request)),
        WorkerView::Clear(pending) => {
            pending.apply(handles.pane_id, parser.grid_mut());
            None
        }
    };
    MutexGuard::unlock_fair(parser);
    view
}

/// Advance only the producer's private anchor. The UI projection waits for acceptance.
fn freeze(parser: &mut Parser, request: &mut ViewRequest) -> PaneView {
    let viewport_top_abs = match request.anchor.thumb() {
        Some(press) if ThumbGrid::capture(parser.grid()) == Some(press) => {
            let target = request.top.expect("thumb demand carries a target");
            request.anchor.set_thumb(&mut request.top, target, parser.grid());
            request.top
        }
        // Leave a rejected press unresolved. The UI needs the notification to withdraw
        // this demand even on a quiet PTY, but must never install its projection.
        Some(_) => None,
        None => request.anchor.reconcile(&mut request.top, ViewportBaseline::of(parser.grid())),
    };
    // A queued capture can outlive its scope. Check again at the scan without pinning the
    // probe; presentation separately validates the exact request if cancellation races us.
    let recovery_proof =
        request.recovery_marker.as_ref().filter(|marker| marker.live()).map(|marker| {
            (
                Arc::clone(&marker.text),
                mark_of(marker.pane, parser.grid(), viewport_top_abs, &marker.text),
            )
        });
    // The full history is available only here. Freeze the matching viewport under this same guard.
    let overlay = request
        .overlay
        .as_ref()
        .and_then(|demand| demand.prepare(request.key.owner_epoch, parser.grid()));
    let grid = parser.grid_mut().freeze_view(viewport_top_abs);
    let facts = parser.display_facts(&grid);
    PaneView {
        grid,
        facts,
        viewport_top_abs,
        viewport_anchor: request.anchor,
        overlay,
        recovery_proof,
    }
}

impl PaneState {
    /// Post a service turn for presented rows only when the VT worker has returned custody.
    /// A shared ticket coalesces this with a reader release without probing either resource.
    pub(in crate::app) fn schedule_local_clearance(&self, send: impl FnOnce(u64) -> bool) {
        if !self.view_producer.is_empty() && self.publication.has_pending_clearance() {
            self.change_signal.arm_local_clearance();
            self.change_signal.reader_released(send);
        }
    }

    /// Drain only on a local service turn. A busy parser leaves the receipt in its mailbox;
    /// a live worker keeps exclusive access to its batch and its own channel wake.
    pub(in crate::app) fn service_local_clearance(&mut self, pane_id: u64) {
        if !self.publication.has_pending_clearance() {
            // When: has_pending_clearance is false, a capture-only wake needs no extra parser probe.
            return;
        }
        let Ok(mut producer) = self.view_producer.try_recv() else {
            // When: view_producer is empty, only the worker can retire its rows.
            return;
        };
        #[cfg(any(test, feature = "test-support"))]
        super::super::invariants::parser_attempt();
        self.change_signal.arm_local_clearance();
        if let Some(mut parser) = self.parser.try_lock() {
            self.change_signal.cancel_local_clearance();
            if let Some(pending) = producer.take_clearance() {
                pending.apply(pane_id, parser.grid_mut());
            }
        }
        self.return_producer.try_send(producer).expect("local producer slot is vacant");
    }

    /// Try to capture a local or held pane. A busy resource leaves demand unserved for the next
    /// opportunity; a live VT worker has exclusive custody and cannot expose a parser prefix.
    /// Only probe the parser on the UI thread; image collection belongs to the draw.
    // Ordering: output_generation Acquire observes the last completed change before capture.
    pub(in crate::app) fn service_local_view(&mut self) -> bool {
        let Ok(mut producer) = self.view_producer.try_recv() else {
            // When: view_producer is empty, the worker owns display publication.
            return false;
        };
        let generation = self.output_generation.load(Ordering::Acquire);
        producer.reclaim_local_credit(generation);
        let mut published = false;
        producer.service_viewport(
            generation,
            |request| {
                // Only an off-loop parser reader can outlive this turn after worker handback.
                // Arm first so its release cannot fall between a failed probe and registration.
                #[cfg(any(test, feature = "test-support"))]
                super::super::invariants::parser_attempt();
                self.change_signal.arm_local_view();
                let mut parser = self.parser.try_lock()?;
                self.change_signal.cancel_local_view();
                if !self.exit_reported && !request.force_refit && parser.synchronized_output().set {
                    // When: synchronized_output is open, only exit or a forced refit can bypass the hold.
                    return None;
                }
                Some(freeze(&mut parser, request))
            },
            || published = true,
        );
        self.return_producer.try_send(producer).expect("local producer slot is vacant");
        published
    }
}

#[cfg(test)]
#[path = "spawn_pane_snapshot_clearance_tests.rs"]
mod spawn_pane_snapshot_clearance_tests;

#[cfg(test)]
#[path = "spawn_pane_snapshot_tests.rs"]
mod spawn_pane_snapshot_tests;

#[cfg(test)]
#[path = "spawn_pane_snapshot_geometry_tests.rs"]
mod spawn_pane_snapshot_geometry_tests;

#[cfg(test)]
#[path = "spawn_pane_snapshot_sync_tests.rs"]
mod spawn_pane_snapshot_sync_tests;

#[cfg(test)]
#[path = "spawn_pane_snapshot_output_tests.rs"]
mod spawn_pane_snapshot_output_tests;
