//! Native shared-device replacement with original-shell and per-window presentation proof.

use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use sonicterm_gpu::core::{live_renderer_count, PresentOutcome};
use sonicterm_gpu::device_errors::{DeviceErrorState, DeviceState, GpuFaultKind};
use sonicterm_gpu::recovery::{RecoveryPhase, RecoverySnapshot};
use sonicterm_io::pty::PtyChildExitProbe;
use winit::event_loop::ActiveEventLoop;
use winit::window::WindowId;

use super::{grid_marker_rows, RuntimeSmokeFailure, RuntimeSmokePhase, RuntimeSmokeState};
use crate::app::{pane_publication::RecoveryMarker, App, UserEvent, WindowMap, WindowState};

const POLL_INTERVAL: Duration = Duration::from_millis(25);
const DEADLINE: Duration = Duration::from_secs(24);
const QUIET_INTERVAL: Duration = Duration::from_millis(250);
const FAILURE: RuntimeSmokeFailure = RuntimeSmokeFailure::GpuDeviceRecovery;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Create,
    Capture,
    Baseline,
    Recovering,
    Quiet { until: Instant },
    Release,
}

struct PaneProof {
    window: WindowId,
    pane: u64,
    pid: u32,
    exit: PtyChildExitProbe,
    marker_rows: usize,
    presented_generation: Option<u64>,
}

/// Bounded native evidence for the original panes across exactly one device replacement.
pub(super) struct RecoveryProbe {
    // A replacement probe can have identical inputs and start on the same clock tick.
    identity: Arc<()>,
    // Only this lease authorizes scans. Renderer attempts retain identity, never enrollment.
    pub(super) enrollment: Option<Arc<()>>,
    #[cfg(test)]
    oversized_for: Option<u64>,
    started: Instant,
    stage: Stage,
    child: Option<WindowId>,
    original_generation: u64,
    recovered_generation: Option<u64>,
    stale_event_observed: bool,
    original_state: Option<Arc<DeviceErrorState>>,
    panes: Vec<PaneProof>,
}

impl RecoveryProbe {
    fn new(now: Instant) -> Self {
        Self {
            identity: Arc::new(()),
            enrollment: None,
            #[cfg(test)]
            oversized_for: None,
            started: now,
            stage: Stage::Create,
            child: None,
            original_generation: 0,
            recovered_generation: None,
            stale_event_observed: false,
            original_state: None,
            panes: Vec::new(),
        }
    }
}

fn one_rebuild(snapshot: RecoverySnapshot, old: u64) -> bool {
    snapshot.committed != old
        && snapshot.phase == RecoveryPhase::Active
        && snapshot.counts.requests == 1
        && snapshot.counts.rebuilds == 1
        && snapshot.counts.failed_attempts == 0
}

/// One held pane's marker facts, read from its grid before the frame's source is released.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct RecoveryMark {
    pub(in crate::app) pane: u64,
    /// Rows, visible and in history, that carry the marker.
    pub(in crate::app) marker_rows: usize,
    /// Whether the marker is inside the pane's viewport.
    pub(in crate::app) visible: bool,
}

/// The marker facts of every proof pane the frame held, copied before the render call, so the
/// verdict describes the frame that was drawn even when the grid changes during presentation.
#[derive(Clone, Debug, Default)]
pub(in crate::app) struct RecoveryMarkerSample {
    pub(in crate::app) marks: Vec<RecoveryMark>,
    scope: Option<Weak<()>>,
}

/// Marker evidence bound to the probe and device that began one render call.
pub(in crate::app) struct ProjectedRecovery {
    owner: WindowId,
    identity: Arc<()>,
    stage: Stage,
    marker: String,
    generation: u64,
    sample: RecoveryMarkerSample,
}

impl RuntimeSmokeState {
    fn active_recovery_probe(&self, owner: WindowId) -> Option<&RecoveryProbe> {
        let probe = self.recovery_probe.as_ref()?;
        (self.recovery_enabled()
            && self.phase == RuntimeSmokePhase::RecoveryReady
            && matches!(probe.stage, Stage::Baseline | Stage::Recovering)
            && probe.panes.iter().any(|proof| proof.window == owner))
        .then_some(probe)
    }

    /// Borrow only the drawn publications. Without an active probe no frame entries are visited.
    pub(in crate::app) fn frozen_recovery_marker_sample(
        &self,
        window: WindowId,
        frame: &crate::app::visible_frame::DisplayFrame,
    ) -> Option<RecoveryMarkerSample> {
        let probe = self.recovery_probe.as_ref()?;
        let scope = probe.enrollment.as_ref().map(Arc::downgrade);
        let marks = frame
            .entries
            .iter()
            .filter(|entry| probe.tracks_pane(window, entry.id))
            .filter_map(|entry| {
                // The immutable request identifies the capture, not today's mailbox demand.
                let marker = entry.view.request().recovery_marker.as_ref()?;
                if !RecoveryMarker::same_scope(marker.scope.as_ref(), scope.as_ref()) {
                    // When: same_scope fails, even matching pixels belong to a different proof.
                    return None;
                }
                entry.view.payload.recovery_mark(entry.id, self.marker())
            })
            .collect();
        Some(RecoveryMarkerSample { marks, scope })
    }

    /// Retire active producer demand before the watchdog or a replacement releases this state.
    pub(in crate::app) fn revoke_recovery_markers(&mut self, windows: &mut WindowMap) {
        if let Some(probe) = self.recovery_probe.as_mut() {
            probe.revoke_markers(windows);
        }
    }
}

impl RecoveryProbe {
    fn set_markers(&self, windows: &mut WindowMap, marker: Option<&str>, scope: &Weak<()>) {
        for proof in &self.panes {
            if let Some(pane) =
                windows.get_mut(&proof.window).and_then(|window| window.panes.get_mut(&proof.pane))
            {
                pane.set_recovery_marker(pane.display_key(), proof.pane, marker, Some(scope));
            }
        }
    }

    fn revoke_markers(&mut self, windows: &mut WindowMap) {
        if let Some(lease) = self.enrollment.take() {
            let scope = Arc::downgrade(&lease);
            // Invalidate queued work first, including a staged thumb that cannot be withdrawn.
            drop(lease);
            self.set_markers(windows, None, &scope);
        }
    }

    fn owns_sample(&self, sample: &RecoveryMarkerSample) -> bool {
        let scope = self.enrollment.as_ref().map(Arc::downgrade);
        RecoveryMarker::same_scope(sample.scope.as_ref(), scope.as_ref())
    }

    fn tracks_pane(&self, window: WindowId, pane: u64) -> bool {
        self.panes.iter().any(|proof| proof.window == window && proof.pane == pane)
    }

    /// Accept only a visible fresh marker presented by a generation valid for the current proof stage.
    pub(super) fn observe_frame(
        &mut self,
        window: WindowId,
        generation: u64,
        sample: &RecoveryMarkerSample,
        outcome: &PresentOutcome,
    ) {
        if !accepts_proof_generation(self.stage, self.original_generation, generation)
            || !matches!(outcome, PresentOutcome::Presented)
            || !self.owns_sample(sample)
        {
            // When: accepts_proof_generation, matches! or owns_sample fails, stale or unpresented pixels cannot prove recovery.
            return;
        }
        for proof in self.panes.iter_mut().filter(|proof| proof.window == window) {
            if let Some(mark) = sample.marks.iter().find(|mark| mark.pane == proof.pane) {
                if mark_proves(mark, proof.marker_rows) {
                    proof.presented_generation = Some(generation);
                }
            }
        }
    }

    /// Observe delivery after the queued stale event passes through the real App handler.
    pub(super) fn observe_device_event(&mut self, generation: u64) {
        if matches!(self.stage, Stage::Quiet { .. }) && generation == self.original_generation {
            self.stale_event_observed = true;
        }
    }

    /// Distinguish a phase deadline from the earlier process watchdog without changing either bound.
    pub(super) fn report_timeout(&self, now: Instant, cause: &'static str) {
        tracing::error!(target: "sonic::gpu::recovery", cause, stage = ?self.stage,
            elapsed_ms = now.saturating_duration_since(self.started).as_millis(),
            "runtime smoke GPU recovery timeout");
    }
}

fn accepts_proof_generation(stage: Stage, original: u64, generation: u64) -> bool {
    match stage {
        Stage::Baseline => generation == original,
        Stage::Recovering => generation != original,
        Stage::Create | Stage::Capture | Stage::Quiet { .. } | Stage::Release => false,
    }
}

fn visible_marker(
    grid: &sonicterm_grid::grid::Grid,
    viewport_top_abs: Option<u64>,
    marker: &str,
) -> bool {
    let top = sonicterm_gpu::core::GpuRenderer::resolved_view_top_abs(grid, viewport_top_abs);
    (top..top + u64::from(grid.rows))
        .filter_map(|row| grid.row_at_abs(row))
        .any(|row| row.iter().map(|cell| cell.ch).collect::<String>().contains(marker))
}

/// One pane's marker facts, read from its grid while the frame's guard is held.
pub(in crate::app) fn mark_of(
    pane: u64,
    grid: &sonicterm_grid::grid::Grid,
    viewport_top_abs: Option<u64>,
    marker: &str,
) -> RecoveryMark {
    RecoveryMark {
        pane,
        marker_rows: grid_marker_rows(grid, marker),
        visible: visible_marker(grid, viewport_top_abs, marker),
    }
}

/// Whether a frame whose marker facts are `mark` shows a marker newer than `baseline_rows`.
fn mark_proves(mark: &RecoveryMark, baseline_rows: usize) -> bool {
    mark.marker_rows > baseline_rows && mark.visible
}

impl WindowState {
    fn projected_recovery_generation(&self, _owner: WindowId) -> Option<u64> {
        if !self.frame_deadlines_allowed() {
            // When: frame_deadlines_allowed excludes a hidden or stopped owner, its pixels cannot prove recovery.
            return None;
        }
        #[cfg(all(test, any(unix, windows)))]
        if self.renderer.is_none() {
            // When: renderer is absent, only the scoped headless owner can supply device evidence.
            let (generation, usable) = gpu_recovery_smoke_tests::projected_tests::sample(_owner)?;
            return usable.then_some(generation);
        }
        let renderer = self.renderer.as_ref()?;
        renderer.device_accepts_gpu_work().then(|| renderer.device_generation())
    }
}

impl App {
    /// Capture the enrolled panes' frozen markers before rendering can change their owner.
    pub(in crate::app) fn begin_projected_recovery(
        &self,
        owner: WindowId,
        frame: &crate::app::visible_frame::DisplayFrame,
    ) -> Option<ProjectedRecovery> {
        let smoke = self.services.runtime_smoke.as_ref()?;
        let probe = smoke.active_recovery_probe(owner)?;
        let window = self.registry.windows.get(&owner)?;
        let generation = window.projected_recovery_generation(owner)?;
        if !accepts_proof_generation(probe.stage, probe.original_generation, generation)
            || !frame.is_current(window)
        {
            // When: generation or frame disagrees with the active proof, do not collect marker evidence.
            return None;
        }
        let sample = smoke.frozen_recovery_marker_sample(owner, frame)?;
        (!sample.marks.is_empty()).then(|| ProjectedRecovery {
            owner,
            identity: Arc::clone(&probe.identity),
            stage: probe.stage,
            marker: smoke.marker.clone(),
            generation,
            sample,
        })
    }

    /// After the bridge revalidates the frame, require the same usable device and smoke stage.
    pub(in crate::app) fn finish_projected_recovery(
        &mut self,
        attempt: Option<ProjectedRecovery>,
        outcome: &PresentOutcome,
    ) {
        let Some(attempt) = attempt else {
            // When: attempt is absent, ordinary frames need no smoke or device observations.
            return;
        };
        let Some(smoke) = self.services.runtime_smoke.as_mut() else {
            // When: runtime_smoke ended during rendering, discard its outstanding evidence.
            return;
        };
        let owner = attempt.owner;
        if !matches!(outcome, PresentOutcome::Presented)
            || smoke.active_recovery_probe(owner).is_none_or(|probe| {
                !Arc::ptr_eq(&probe.identity, &attempt.identity)
                    || probe.stage != attempt.stage
                    || !probe.owns_sample(&attempt.sample)
            })
            || smoke.marker != attempt.marker
            || self
                .registry
                .windows
                .get(&owner)
                .and_then(|window| window.projected_recovery_generation(owner))
                != Some(attempt.generation)
        {
            // When: outcome, probe, marker or generation changed, the draw cannot satisfy this proof.
            return;
        }
        smoke.observe_recovery_frame(owner, attempt.generation, &attempt.sample, outcome);
    }

    /// Only the explicit recovery smoke arms this native-observation timer.
    pub(in crate::app) fn gpu_recovery_smoke_deadline(&self) -> Option<Instant> {
        self.services
            .runtime_smoke
            .as_ref()
            .filter(|smoke| smoke.phase == RuntimeSmokePhase::RecoveryReady)
            .map(|smoke| smoke.next_probe_at.unwrap_or_else(Instant::now))
    }

    /// Run the recovery oracle outside parser/render borrows and return only terminal completion.
    pub(in crate::app) fn drive_gpu_recovery_smoke(
        &mut self,
        event_loop: &ActiveEventLoop,
        now: Instant,
    ) -> bool {
        self.advance_gpu_recovery_smoke(now, |app, smoke, probe| {
            app.tick_gpu_recovery_smoke(event_loop, smoke, probe, now)
        })
    }

    // Deadline and retirement are independent of the native operations in a due tick.
    fn advance_gpu_recovery_smoke(
        &mut self,
        now: Instant,
        tick: impl FnOnce(
            &mut App,
            &RuntimeSmokeState,
            &mut RecoveryProbe,
        ) -> Result<bool, RuntimeSmokeFailure>,
    ) -> bool {
        if !self.services.runtime_smoke.as_ref().is_some_and(|smoke| {
            smoke.phase == RuntimeSmokePhase::RecoveryReady
                && smoke.next_probe_at.is_none_or(|due| now >= due)
        }) {
            // When: `runtime_smoke` has no due recovery phase, normal sessions gain no polling or native work.
            return false;
        }
        let mut smoke =
            self.services.runtime_smoke.take().expect("due recovery smoke remains installed");
        let mut probe = smoke.recovery_probe.take().unwrap_or_else(|| RecoveryProbe::new(now));
        let result = if now.saturating_duration_since(probe.started) >= DEADLINE {
            probe.report_timeout(now, "phase-deadline");
            Err(FAILURE)
        } else {
            // When: `saturating_duration_since` is below DEADLINE, advance only the due native stage.
            tick(self, &smoke, &mut probe)
        };
        let terminal = match result {
            Ok(true) => {
                smoke.phase = RuntimeSmokePhase::Complete;
                smoke.outcome = Some(Ok(()));
                true
            }
            Ok(false) => false,
            Err(failure) => {
                // Preserve the recovery boundary instead of falling back to warm-lifecycle success.
                smoke.fail(failure);
                true
            }
        };
        if terminal || matches!(probe.stage, Stage::Quiet { .. }) {
            // Quiet observes only device events. Keep the probe for diagnostics, not history scans.
            probe.revoke_markers(&mut self.registry.windows);
        }
        if terminal {
            tracing::warn!(target: "sonic::gpu::recovery", stage = ?probe.stage, outcome = ?smoke.outcome, "runtime smoke GPU recovery verdict");
        }
        smoke.recovery_probe = Some(probe);
        smoke.next_probe_at = Some(Instant::now() + POLL_INTERVAL);
        self.services.runtime_smoke = Some(smoke);
        terminal
    }

    fn tick_gpu_recovery_smoke(
        &mut self,
        event_loop: &ActiveEventLoop,
        smoke: &RuntimeSmokeState,
        probe: &mut RecoveryProbe,
        now: Instant,
    ) -> Result<bool, RuntimeSmokeFailure> {
        match probe.stage {
            Stage::Create => {
                // When: `stage` is Create, use production window creation so the shell and renderer keep normal ownership.
                if self.registry.windows.len() != 1 {
                    // When: `windows` contains another owner already, the two-window oracle has no controlled baseline.
                    return Err(FAILURE);
                }
                self.config.window.warm_window_pool = 1;
                let main = self.registry.main_window_id.ok_or(FAILURE)?;
                self.create_new_terminal_window(event_loop, self.window_request(Some(main)));
                let child =
                    self.registry.windows.keys().copied().find(|id| *id != main).ok_or(FAILURE)?;
                if let (Some(main), Some(child)) = (
                    self.main_window(),
                    self.registry.windows.get(&child).and_then(|window| window.window.as_ref()),
                ) {
                    if let Ok(position) = main.outer_position() {
                        child.set_outer_position(winit::dpi::PhysicalPosition::new(
                            position.x + 64,
                            position.y + 64,
                        ));
                    }
                }
                probe.child = Some(child);
                probe.stage = Stage::Capture;
            }
            Stage::Capture => {
                // When: `stage` is Capture, require the complete topology before freezing original shell identities.
                if self.registry.windows.len() != 2 || self.registry.warm_window_pool.len() != 1 {
                    // When: `warm_window_pool` is not replenished yet, wait under the smoke's fixed deadline.
                    return Ok(false);
                }
                if live_renderer_count() != smoke.renderer_baseline + 3 {
                    // When: `live_renderer_count` differs from baseline plus three, an untracked renderer invalidates proof.
                    return Err(FAILURE);
                }
                let context = self.gpu_recovery_snapshot().ok_or(FAILURE)?;
                if context.phase != RecoveryPhase::Active || context.counts.requests != 0 {
                    // When: `context` is not an untouched active generation, the single-rebuild baseline is already lost.
                    return Err(FAILURE);
                }
                let mut panes = Vec::with_capacity(2);
                let mut ids: Vec<_> = self.registry.windows.keys().copied().collect();
                ids.sort_unstable();
                for id in ids {
                    let window = &self.registry.windows[&id];
                    let renderer = window.renderer.as_ref().ok_or(FAILURE)?;
                    if renderer.successful_frame_count() == 0 {
                        // When: `successful_frame_count` is zero, establish presentation before injecting any loss.
                        window.request_window_redraw();
                        return Ok(false);
                    }
                    if renderer.device_generation() != context.committed
                        || !renderer.device_accepts_gpu_work()
                    {
                        // When: `device_generation` or `device_accepts_gpu_work` differs, this is not one healthy shared device.
                        return Err(FAILURE);
                    }
                    let pane_id = window
                        .tab_states
                        .get(window.tabs.active_index())
                        .ok_or(FAILURE)?
                        .active_pane;
                    let pane = window.panes.get(&pane_id).ok_or(FAILURE)?;
                    let Some(parser) = pane.parser.try_lock() else {
                        // When: `parser` is busy, defer the complete proof without retaining any partial parser borrow.
                        return Ok(false);
                    };
                    let marker_rows = grid_marker_rows(parser.grid(), smoke.marker());
                    drop(parser);
                    let pty = pane.pty.as_ref().ok_or(FAILURE)?;
                    let exit = pty.child_exit_probe();
                    if exit.has_exited().map_err(|_| FAILURE)? {
                        // When: `has_exited` is true, an already-dead shell cannot prove survival through recovery.
                        return Err(FAILURE);
                    }
                    panes.push(PaneProof {
                        window: id,
                        pane: pane_id,
                        pid: pty.pid().ok_or(FAILURE)?,
                        exit,
                        marker_rows,
                        presented_generation: None,
                    });
                }
                if !self
                    .registry
                    .warm_window_pool
                    .iter()
                    .all(|warm| warm.renderer.device_generation() == context.committed)
                {
                    // When: `warm_window_pool` holds a different generation, recovery would not exercise one shared device.
                    return Err(FAILURE);
                }
                probe.original_generation = context.committed;
                probe.panes = panes;
                self.send_recovery_markers(smoke, probe)?;
                probe.stage = Stage::Baseline;
            }
            Stage::Baseline => {
                // When: `stage` is Baseline, prove both original shells presented their markers before device destruction.
                let generation = probe.original_generation;
                if !self.observe_recovery_markers(smoke, probe, generation)? {
                    // When: `observe_recovery_markers` lacks a fresh acknowledged marker, keep waiting on the same shells.
                    return Ok(false);
                }
                if !self.capture_recovery_marker_baselines(smoke, &mut probe.panes)? {
                    // When: `capture_recovery_marker_baselines` is contended, delay injection rather than keep a partial baseline.
                    return Ok(false);
                }
                let renderer = self.main_renderer_mut().ok_or(FAILURE)?;
                probe.original_state = Some(Arc::clone(renderer.device_error_state()));
                tracing::warn!(target: "sonic::gpu::recovery", generation = probe.original_generation, windows = 2, warm = 1, "runtime smoke destroy shared GPU device");
                renderer.__inject_gpu_fault(GpuFaultKind::DestroyDevice);
                if renderer.device_error_snapshot().state != DeviceState::Lost {
                    // When: `device_error_snapshot` did not record Lost, the destroy hook failed to reach the recovery trigger.
                    return Err(FAILURE);
                }
                self.send_recovery_markers(smoke, probe)?;
                probe.stage = Stage::Recovering;
            }
            Stage::Recovering => {
                // When: `stage` is Recovering, no old marker or device can satisfy the replacement and liveness checks.
                self.recovery_shells_alive(&probe.panes)?;
                let snapshot = self.gpu_recovery_snapshot().ok_or(FAILURE)?;
                if snapshot.counts.failed_attempts != 0
                    || snapshot.phase == RecoveryPhase::Exhausted
                {
                    // When: `snapshot` records a failed attempt or Exhausted, the one-rebuild golden path did not occur.
                    return Err(FAILURE);
                }
                if !one_rebuild(snapshot, probe.original_generation) {
                    // When: `one_rebuild` is not yet established, retain the original identities under the fixed deadline.
                    return Ok(false);
                }
                self.recovery_renderers_share(snapshot.committed, smoke.renderer_baseline)?;
                if !self.observe_recovery_markers(smoke, probe, snapshot.committed)? {
                    // When: `observe_recovery_markers` lacks a fresh acknowledged marker, keep waiting on the same shells.
                    return Ok(false);
                }
                probe.recovered_generation = Some(snapshot.committed);
                probe.stage = Stage::Quiet { until: now + QUIET_INTERVAL };
                self.event_loop_proxy
                    .as_ref()
                    .ok_or(FAILURE)?
                    .send_event(UserEvent::GpuDeviceGenerationChanged {
                        generation: probe.original_generation,
                    })
                    .map_err(|_| FAILURE)?;
            }
            Stage::Quiet { until } => {
                // When: `stage` is Quiet, a stale callback must leave the successful replacement and its shells unchanged.
                self.recovery_shells_alive(&probe.panes)?;
                let snapshot = self.gpu_recovery_snapshot().ok_or(FAILURE)?;
                if !one_rebuild(snapshot, probe.original_generation) {
                    // When: `one_rebuild` stops holding after the stale event, a second request or loss violated containment.
                    return Err(FAILURE);
                }
                self.recovery_renderers_share(snapshot.committed, smoke.renderer_baseline)?;
                let old = probe.original_state.as_ref().ok_or(FAILURE)?.snapshot();
                if !old.destroy_requested || old.state != DeviceState::Lost {
                    // When: `old` lacks the retired loss state, the quiet interval cannot prove intentional-destroy handling.
                    return Err(FAILURE);
                }
                if now < until || !probe.stale_event_observed {
                    // When: `now` is before `until` or the queued stale event is unobserved, completion is still unproven.
                    return Ok(false);
                }
                self.config.window.warm_window_pool = 0;
                let child = probe.child.ok_or(FAILURE)?;
                if !self.close_child_window(child) {
                    // When: `close_child_window` refuses the exact child, renderer-count agreement cannot prove its release.
                    return Err(FAILURE);
                }
                self.warm_window_pool_maintain(event_loop);
                probe.stage = Stage::Release;
            }
            Stage::Release => {
                // When: `stage` is Release, require child exit and the original main shell before accepting renderer teardown.
                let snapshot = self.gpu_recovery_snapshot().ok_or(FAILURE)?;
                if !one_rebuild(snapshot, probe.original_generation)
                    || probe.recovered_generation != Some(snapshot.committed)
                    || !probe.stale_event_observed
                    || self.main_renderer().is_none_or(|renderer| {
                        renderer.device_generation() != snapshot.committed
                            || !renderer.device_accepts_gpu_work()
                    })
                {
                    // When: `snapshot` or renderer identity changed during teardown, the final single-rebuild proof is invalid.
                    return Err(FAILURE);
                }
                let child = probe.child.ok_or(FAILURE)?;
                let exited = probe.panes.iter().find(|pane| pane.window == child).ok_or(FAILURE)?;
                if !exited.exit.has_exited().map_err(|_| FAILURE)? {
                    // When: `has_exited` is false, asynchronous PTY cleanup still owns the child and needs another observation.
                    return Ok(false);
                }
                let main = probe.panes.iter().find(|pane| pane.window != child).ok_or(FAILURE)?;
                self.recovery_shells_alive(std::slice::from_ref(main))?;
                if self.registry.windows.len() != 1
                    || !self.registry.warm_window_pool.is_empty()
                    || live_renderer_count() != smoke.renderer_baseline + 1
                {
                    // When: `windows`, `warm_window_pool`, or `live_renderer_count` retains an extra owner, cleanup is incomplete.
                    return Err(FAILURE);
                }
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn recovery_shells_alive(&self, panes: &[PaneProof]) -> Result<(), RuntimeSmokeFailure> {
        for proof in panes {
            let pane = self
                .registry
                .windows
                .get(&proof.window)
                .and_then(|window| window.panes.get(&proof.pane))
                .ok_or(FAILURE)?;
            let pty = pane.pty.as_ref().ok_or(FAILURE)?;
            if pty.pid() != Some(proof.pid) || proof.exit.has_exited().map_err(|_| FAILURE)? {
                // When: `pid` changed or `has_exited` is true, a replacement shell cannot satisfy original-session survival.
                return Err(FAILURE);
            }
        }
        Ok(())
    }

    /// Validate the whole batch before changing demand or writing to the first shell.
    fn enroll_recovery_markers(
        &mut self,
        smoke: &RuntimeSmokeState,
        probe: &mut RecoveryProbe,
    ) -> Result<(), RuntimeSmokeFailure> {
        if smoke.marker().is_empty() || self.recovery_shells_alive(&probe.panes).is_err() {
            // When: marker is empty or recovery_shells_alive fails, no pane can prove this round.
            probe.revoke_markers(&mut self.registry.windows);
            return Err(FAILURE);
        }
        let scope = Arc::downgrade(probe.enrollment.get_or_insert_with(|| Arc::new(())));
        probe.set_markers(&mut self.registry.windows, Some(smoke.marker()), &scope);
        Ok(())
    }

    fn send_recovery_markers(
        &mut self,
        smoke: &RuntimeSmokeState,
        probe: &mut RecoveryProbe,
    ) -> Result<(), RuntimeSmokeFailure> {
        self.enroll_recovery_markers(smoke, probe)?;
        for proof in &probe.panes {
            let command = smoke.command().to_vec();
            // Exercise a real queue refusal on a selected PTY without racing its writer.
            #[cfg(test)]
            let command = if probe.oversized_for == Some(proof.pane) {
                vec![b' '; sonicterm_io::pty::MAX_PTY_INPUT_MESSAGE_BYTES + 1]
            } else {
                // When: oversized_for names another pane, its peer must exercise normal admission.
                command
            };
            if self.registry.windows[&proof.window].panes[&proof.pane]
                .pty
                .as_ref()
                .is_none_or(|pty| pty.send_input_nonblocking(command).is_err())
            {
                // When: send_input_nonblocking fails, another PTY may already have accepted its command.
                probe.revoke_markers(&mut self.registry.windows);
                return Err(FAILURE);
            }
            tracing::warn!(target: "sonic::gpu::recovery", window = ?proof.window, pane = proof.pane, pid = proof.pid, "runtime smoke recovery shell marker queued");
        }
        Ok(())
    }

    fn capture_recovery_marker_baselines(
        &self,
        smoke: &RuntimeSmokeState,
        panes: &mut [PaneProof],
    ) -> Result<bool, RuntimeSmokeFailure> {
        self.recovery_shells_alive(panes)?;
        let mut counts = Vec::with_capacity(panes.len());
        for proof in panes.iter() {
            let pane = &self.registry.windows[&proof.window].panes[&proof.pane];
            let Some(parser) = pane.parser.try_lock() else {
                // When: `parser` is busy, capture none of this round's baseline until every pane is observable.
                return Ok(false);
            };
            counts.push(grid_marker_rows(parser.grid(), smoke.marker()));
        }
        for (proof, count) in panes.iter_mut().zip(counts) {
            proof.marker_rows = count;
            proof.presented_generation = None;
        }
        Ok(true)
    }

    fn observe_recovery_markers(
        &mut self,
        smoke: &RuntimeSmokeState,
        probe: &mut RecoveryProbe,
        generation: u64,
    ) -> Result<bool, RuntimeSmokeFailure> {
        // A restored pane or completed drag gets demand on this proof tick, never a second command.
        self.enroll_recovery_markers(smoke, probe)?;
        let mut ready = true;
        for proof in &probe.panes {
            let window = &self.registry.windows[&proof.window];
            let pane = &window.panes[&proof.pane];
            let Some(parser) = pane.parser.try_lock() else {
                // When: `parser` is busy, no stale marker or presentation count can satisfy this observation.
                return Ok(false);
            };
            let fresh = grid_marker_rows(parser.grid(), smoke.marker()) > proof.marker_rows;
            drop(parser);
            if !fresh || proof.presented_generation != Some(generation) {
                ready = false;
                window.request_window_redraw();
            }
        }
        Ok(ready)
    }

    fn recovery_renderers_share(
        &self,
        generation: u64,
        baseline: usize,
    ) -> Result<(), RuntimeSmokeFailure> {
        if self.registry.windows.len() != 2
            || self.registry.warm_window_pool.len() != 1
            || live_renderer_count() != baseline + 3
        {
            // When: `windows`, `warm_window_pool`, or `live_renderer_count` differs, the required three-renderer topology was lost.
            return Err(FAILURE);
        }
        let accepts = |renderer: &sonicterm_gpu::core::GpuRenderer| {
            renderer.device_generation() == generation && renderer.device_accepts_gpu_work()
        };
        if !self
            .registry
            .windows
            .values()
            .all(|window| window.renderer.as_ref().is_some_and(accepts))
            || !self.registry.warm_window_pool.iter().all(|warm| accepts(&warm.renderer))
        {
            // When: `accepts` rejects any live or warm renderer, partial replacement cannot count as recovery.
            return Err(FAILURE);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "gpu_recovery_smoke_tests.rs"]
mod gpu_recovery_smoke_tests;
