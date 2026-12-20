//! Complete display captures at VT flush boundaries and on explicit viewport demand.

use super::*;
use crate::app::{
    history_search::{self, Continuation},
    pane_publication::{PaneView, PendingClearance, ViewProducer, ViewRequest},
    runtime_smoke::mark_of,
    viewport_anchor::{ThumbGrid, ViewportBaseline},
};
use crossbeam_channel::{Receiver, Sender};

/// Exclusive ownership travels to the worker at spawn and back before the child-exit event.
pub(super) struct SnapshotWorker {
    producer: ViewProducer<PaneView>,
    handoff: Sender<ViewProducer<PaneView>>,
    search: Option<Continuation>,
}

// Held refits may issue one visible publication, never a second capture or clearance
// until the VT batch actually flushes. Only a flush owns an output token.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Service {
    Demand,
    Refit,
    Flush,
}

// Bound the first live turn to 2,048 offscreen rows at most, one loan at a time.
// Clean merges spend the same credit as loans so dense unchanged results also yield.
const INLINE_SEARCH_SEGMENTS: usize = 32;

impl SnapshotWorker {
    /// Only the production VT worker takes the endpoint, never a cloned `PaneVtHandles`.
    pub(super) fn start(pane: &PaneState) -> Self {
        Self {
            producer: pane.view_producer.try_recv().expect("one VT producer per pane"),
            handoff: pane.return_producer.clone(),
            search: None,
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
                    let input_ready = || !output.is_empty() || !policy.is_empty();
                    self.service_turn(handles, Service::Demand, input_ready, notify);
                } else if flush.held.is_some() {
                    // A changed surface may need a new grid before reset. Check the actual
                    // request inside the capture so a superseding query cannot borrow its permit.
                    self.service_turn(handles, Service::Refit, || true, notify);
                }
                None
            },
            default(wait) => Some(Err(RecvTimeoutError::Timeout)),
        }
    }

    /// Serve an explicit request with idle input channels.
    #[cfg(test)]
    pub(super) fn service(&mut self, handles: &PaneVtHandles, notify: impl FnOnce()) {
        self.service_turn(handles, Service::Demand, || false, notify);
    }

    // Ordering: output_generation Acquire observes the last complete batch, including media actions.
    fn service_turn(
        &mut self,
        handles: &PaneVtHandles,
        service: Service,
        input_ready: impl Fn() -> bool,
        notify: impl FnOnce(),
    ) {
        let generation = handles.output_generation.load(Ordering::Acquire);
        let jobs = self.producer.search_jobs().clone();
        let mut published = None;
        let mut searched = false;
        let mut next = None;
        let mut denied = false;
        self.producer.service_checked(
            generation,
            None,
            |request, cancelled, sender| {
                if service == Service::Refit && !request.force_refit {
                    // When: force_refit is false, a continuation or a superseding edit cannot expose a held batch.
                    return None;
                }
                let view = capture_worker_view(handles, WorkerView::Capture(request))?;
                if let Some(overlay) =
                    view.overlay.as_ref().filter(|overlay| overlay.has_pending_search())
                {
                    // When: overlay has pending search, match its viewport outside the parser guard.
                    searched = true;
                    let Some(_permit) = jobs.admit_live(sender) else {
                        // When: admit_live denies a turn, the credit event will resume the current request.
                        denied = true;
                        return None;
                    };
                    let demand = request.overlay.as_ref()?;
                    let (mut scan, visible) = history_search::start(&view, demand, cancelled)?;
                    // When: service is not a held Refit, short literals can finish before publication.
                    // Regex and long needles retain one segment per input turn.
                    if service != Service::Refit
                        && visible.mode == sonicterm_ui::search::SearchMode::Substring
                        && visible.query.len() <= 256
                    {
                        for _ in 0..INLINE_SEARCH_SEGMENTS {
                            if !scan.has_work() || input_ready() {
                                // When: input_ready reports output or policy work, return to select with the visible result.
                                break;
                            }
                            if cancelled()
                                || !history_search::step(
                                    &mut scan,
                                    &view,
                                    Some(demand),
                                    &handles.parser,
                                    &jobs,
                                    cancelled,
                                )
                            {
                                // When: cancelled or step lost its document, never publish a stale preview or suffix.
                                return None;
                            }
                        }
                    }
                    if scan.has_work() {
                        overlay.publish_search(visible);
                        next = Some(scan);
                    } else {
                        // When: has_work is false, publish the complete ordering without an intermediate frame.
                        overlay.publish_search(scan.finish());
                    }
                }
                Some(view)
            },
            |view| published = Some(Arc::downgrade(view)),
        );
        if let Some(view) = published {
            self.search = next.map(|scan| Continuation { view, scan });
            if searched && service != Service::Flush {
                jobs.notify_live(handles.pane_id, notify);
            } else {
                // When: service owns the output token or searched is false, keep ordinary delivery.
                notify();
            }
        } else if service != Service::Refit && !denied && self.producer.search_credit() {
            // When: search_credit is free, a previous visible result can advance one segment.
            self.continue_search(handles, generation, notify);
        }
        if service == Service::Refit {
            // When: service is a refit, leave the receipt and any continuation for the batch flush.
            return;
        }
        // Sample after service_checked consumes the wake, even on duplicate or full credit.
        // A receipt racing this drain either joins it or leaves the next wake armed.
        if let Some(pending) = self.producer.take_clearance() {
            capture_worker_view(handles, WorkerView::Clear(pending));
        }
    }

    // One select turn per segment lets pending PTY output or clipboard policy preempt history.
    fn continue_search(&mut self, handles: &PaneVtHandles, generation: u64, notify: impl FnOnce()) {
        let Some(Continuation { view: weak, mut scan }) = self.search.take() else {
            // When: search is absent, ordinary viewport and clearance wakes need no matcher work.
            return;
        };
        let Some(view) = weak.upgrade() else {
            // When: weak expired, the displayed publication has been withdrawn.
            return;
        };
        let cancelled = || !self.producer.current_search(view.request());
        if generation != view.output_generation || cancelled() {
            // When: generation or demand changed, never merge a suffix into another document.
            return;
        }
        let jobs = self.producer.search_jobs().clone();
        let Some(_permit) = jobs.admit_live(self.producer.search_sender()) else {
            // When: admit_live has no credit, keep just this continuation until a release wake.
            self.search = Some(Continuation { view: weak, scan });
            return;
        };
        if !history_search::step(
            &mut scan,
            &view.payload,
            view.request().overlay.as_deref(),
            &handles.parser,
            &jobs,
            cancelled,
        ) {
            // When: step lost the revision or demand, new publication work owns recovery.
            return;
        }
        if scan.has_work() {
            self.search = Some(Continuation { view: weak, scan });
            self.producer.resume_search();
        } else {
            // When: has_work is false, refine only the original request through the normal slot.
            let result = scan.finish();
            let original = view.payload.overlay.as_ref().expect("continuation has an overlay");
            self.producer.service_checked(
                generation,
                Some(view.request()),
                |request, _, _| {
                    let replacement =
                        capture_worker_view(handles, WorkerView::Refine(request, &view.payload))?;
                    // Publish only after capture returned the parser and proved the same revision.
                    original.publish_search(result);
                    Some(replacement)
                },
                |_| jobs.notify_live(handles.pane_id, notify),
            );
        }
    }

    /// Flush without competing input, including the final batch on disconnect.
    #[cfg(any(test, windows))]
    pub(super) fn flush(&mut self, handles: &PaneVtHandles, notify: impl FnOnce()) {
        self.flush_with_input(handles, || false, notify);
    }

    /// A real flush always delivers its chrome, bell and command notification, even while hidden.
    pub(super) fn flush_with_input(
        &mut self,
        handles: &PaneVtHandles,
        input_ready: impl Fn() -> bool,
        notify: impl FnOnce(),
    ) {
        // A real output event acknowledges its generation before taking the display credit.
        self.service_turn(handles, Service::Flush, input_ready, || {});
        notify();
    }

    /// Return the serial and demand history as one unit. Retirement can drop the receiving pane first.
    pub(super) fn finish(self) {
        let wake = self
            .search
            .and_then(|pending| self.producer.search_jobs().hand_back(pending, &self.producer));
        if self.handoff.try_send(self.producer).is_ok() {
            // When: handoff returns custody, an accepted viewport may have no further output wake.
            if let Some((pane_id, send)) = wake {
                // When: wake is present, only a closed event loop can refuse the remaining work.
                let _ = send(pane_id, None);
            }
        }
    }
}

/// Capture and refinement spend the display credit. Clearance only retires drawn rows.
enum WorkerView<'a> {
    Capture(&'a mut ViewRequest),
    Refine(&'a ViewRequest, &'a PaneView),
    Clear(PendingClearance<'a>),
}

/// Only the VT producer waits for the parser. Image writes cannot delay text publication.
fn capture_worker_view(handles: &PaneVtHandles, work: WorkerView<'_>) -> Option<PaneView> {
    let mut parser = handles.parser.lock();
    let view = match work {
        WorkerView::Capture(request) => Some((freeze(&mut parser, request), request)),
        WorkerView::Refine(request, original) => {
            // When: Refine proves the original revision, reuse selection and recovery proof
            // without preparing the completed overlay again under the parser guard.
            let replacement = original.grid.matches_search(parser.grid()).then(|| {
                let grid = parser.grid_mut().freeze_display_view(request.top);
                let facts = parser.display_facts(&grid);
                PaneView {
                    grid,
                    facts,
                    viewport_top_abs: request.top,
                    viewport_anchor: request.anchor,
                    overlay: original.overlay.clone(),
                    recovery_proof: original.recovery_proof.clone(),
                }
            });
            MutexGuard::unlock_fair(parser);
            return replacement;
        }
        WorkerView::Clear(pending) => {
            pending.apply(handles.pane_id, parser.grid_mut());
            None
        }
    };
    MutexGuard::unlock_fair(parser);
    view.map(|(capture, request)| capture.finish(request))
}

struct Capture {
    view: PaneView,
    immediate: Option<sonicterm_grid::grid::SmallSearch>,
}

impl Capture {
    // Both local and VT producers release the parser before matching even a small input.
    fn finish(mut self, request: &ViewRequest) -> PaneView {
        if let (Some(demand), Some(overlay)) = (&request.overlay, &mut self.view.overlay) {
            demand.finish_capture(
                overlay,
                self.immediate.as_ref(),
                self.view.grid.reusable_stamps(),
            );
        }
        self.view
    }
}

/// Advance only the producer's private anchor. The UI projection waits for acceptance.
fn freeze(parser: &mut Parser, request: &mut ViewRequest) -> Capture {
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
    // Capture selection and the search seed with this viewport. History matching runs after unlock.
    let overlay = request
        .overlay
        .as_ref()
        .and_then(|demand| demand.capture(request.key.owner_epoch, parser.grid()));
    let grid = parser.grid_mut().freeze_display_view(viewport_top_abs);
    let facts = parser.display_facts(&grid);
    let immediate = overlay
        .as_ref()
        .and_then(|overlay| overlay.search_seed())
        .filter(|(_, field)| field.immediate_search(parser.grid()))
        .and_then(|_| parser.grid_mut().freeze_small_search(grid.view_top_abs()));
    Capture {
        view: PaneView {
            grid,
            facts,
            viewport_top_abs,
            viewport_anchor: request.anchor,
            overlay,
            recovery_proof,
        },
        immediate,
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
                let capture = freeze(&mut parser, request);
                drop(parser);
                Some(capture.finish(request))
            },
            || published = true,
        );
        self.return_producer.try_send(producer).expect("local producer slot is vacant");
        published
    }
}

#[cfg(test)]
#[path = "spawn_pane_snapshot_search_tests.rs"]
mod spawn_pane_snapshot_search_tests;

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
