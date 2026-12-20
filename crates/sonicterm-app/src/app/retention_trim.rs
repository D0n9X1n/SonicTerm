//! Covered-window trim eligibility and the matching explicit trim hook.

use super::super::{DiagnosticsState, WarmWindow, WindowState};
use super::*;

/// Every eligibility rule of a covered-window trim except the renderer itself, device-free.
///
/// `device_accepts` is `None` without a renderer, else whether its device accepts GPU work. The
/// renderer is checked last, so a test without a device can prove every earlier rule passed.
pub(in crate::app) fn trim_eligibility(
    redraw: &super::super::redraw::WindowRedrawState,
    device_accepts: Option<bool>,
    now: Instant,
    rule: TrimRule,
) -> Result<(), TrimSkip> {
    let Some(occluded_since) = redraw.occluded_since.filter(|_| redraw.native_occluded) else {
        // When: native_occluded is false or occluded_since is None, the window is not covered.
        return Err(TrimSkip::NotOccluded);
    };
    if rule == TrimRule::After30s
        && now.saturating_duration_since(occluded_since) < COVERED_TRIM_AFTER
    {
        // When: rule is After30s and the covered stretch is shorter than COVERED_TRIM_AFTER.
        return Err(TrimSkip::TooRecent);
    }
    if redraw.trimmed {
        // When: trimmed is set, this covered stretch was already trimmed once.
        return Err(TrimSkip::AlreadyTrimmed);
    }
    if redraw.parked {
        // When: parked is set, the window's topology is invalid and its renderer must stay as is.
        return Err(TrimSkip::Parked);
    }
    if redraw.stopped_generation.is_some() || device_accepts == Some(false) {
        // When: stopped_generation is set or device_accepts is false, recovery owns the renderer.
        return Err(TrimSkip::DeviceUnavailable);
    }
    if device_accepts.is_none() {
        // When: device_accepts is None, the window has no renderer to trim.
        return Err(TrimSkip::NoRenderer);
    }
    Ok(())
}

impl super::super::App {
    /// Trim window `window_id`'s renderer when every covered-window rule holds under `rule`.
    ///
    /// The one production body behind both the retention pass and the perf hook. A skipped or
    /// refused trim changes nothing; a trim numbers itself in `trim_seq` and marks the stretch.
    fn trim_window_if_eligible(
        window_id: WindowId,
        window: Option<&mut WindowState>,
        warm_window_pool: &[WarmWindow],
        diagnostics: &mut DiagnosticsState,
        now: Instant,
        rule: TrimRule,
    ) -> TrimDecision {
        if warm_window_pool.iter().any(|warm| warm.window.id() == window_id) {
            // When: window_id belongs to the warm_window_pool, the hook must report Warm even for an unregistered spare.
            return TrimDecision::Skipped(TrimSkip::Warm);
        }
        let Some(window) = window else {
            // When: the hook names no live window, there is nothing to trim.
            return TrimDecision::Skipped(TrimSkip::NoWindow);
        };
        let device_accepts =
            window.renderer.as_ref().map(|renderer| renderer.device_accepts_gpu_work());
        if let Err(reason) = trim_eligibility(&window.redraw, device_accepts, now, rule) {
            // When: trim_eligibility refuses, the reason is reported and nothing is released.
            return TrimDecision::Skipped(reason);
        }
        let Some(renderer) = window.renderer.as_mut() else {
            // When: renderer is None, which trim_eligibility already excluded.
            return TrimDecision::Skipped(TrimSkip::NoRenderer);
        };
        let report = renderer.trim_for_occlusion();
        if report.refused {
            // When: report.refused, the device stopped between the check and the trim.
            return TrimDecision::Skipped(TrimSkip::DeviceUnavailable);
        }
        window.redraw.trimmed = true;
        window.redraw.trim_released_requested_bytes = report.gpu_released_requested_bytes;
        diagnostics.trim_seq += 1;
        diagnostics.last_trim_source = Some(rule.source());
        TrimDecision::Trimmed { trim_seq: diagnostics.trim_seq }
    }

    /// The retention pass's trim: every live window covered for 30 s gives back what it can rebuild.
    pub(in crate::app) fn trim_covered_renderers(&mut self, now: Instant) {
        // Borrow each window in place: trimming cannot change registry membership.
        for (&window_id, window) in self.registry.windows.iter_mut() {
            let decision = Self::trim_window_if_eligible(
                window_id,
                Some(window),
                &self.registry.warm_window_pool,
                &mut self.diagnostics,
                now,
                TrimRule::After30s,
            );
            #[cfg(test)]
            self.testing.test_scheduler_trims.push((window_id, decision));
            #[cfg(not(test))]
            let _ = decision;
        }
    }

    /// Read the process ledger once, including still-owned teardown work, then add the
    /// uncharged renderer heaps. Never sum window and pane charges into the root twice.
    pub(super) fn reclaim_inactive_storage(&mut self, now: Instant) {
        let Ok(root) = self.governor.snapshot(self.governor.root_owner()) else {
            // When: a root snapshot fails, an unknown reading cannot clear a pressure hold.
            return;
        };
        let renderers = self
            .registry
            .windows
            .values()
            .filter_map(|window| window.renderer.as_ref())
            .chain(self.registry.warm_window_pool.iter().map(|warm| &warm.renderer));
        let bytes = renderers.fold(root.process_amount.bytes, |sum, renderer| {
            sum.saturating_add(renderer.retained_amounts().total().bytes)
        });
        if !self.services.warm_pressure.sample_retention(bytes, now)
            || self.services.runtime_smoke.is_some()
            || self.gpu_recovery_snapshot().is_some_and(|snapshot| {
                snapshot.phase != sonicterm_gpu::recovery::RecoveryPhase::Active
            })
        {
            // When: sample_retention is below pressure or smoke or recovery owns the topology, keep normal trim rules.
            return;
        }
        self.reclaim_covered_owners(now, 1);
    }

    /// Both pressure sources spend a bounded allowance on the same eligible owners.
    /// Ordinary aged trims still reach every covered window independently.
    pub(in crate::app) fn reclaim_covered_owners(&mut self, now: Instant, mut remaining: usize) {
        for (&id, window) in self.registry.windows.iter_mut() {
            let redraw = &window.redraw;
            if self.registry.frontmost_window == Some(id)
                || !redraw.native_occluded
                || redraw.request_in_flight
                || redraw.deferred
                || redraw.attempt_started.is_some()
                || redraw.parked
                || redraw.stopped_generation.is_some()
                || self.registry.warm_window_pool.iter().any(|warm| warm.window.id() == id)
            {
                // When: id is active, in flight, parked, stopped or warm, its owner controls release.
                continue;
            }
            // A lent frame keeps its return slot. Only an unshared home can release
            // its empty projected-entry buffer without losing the next handback.
            let entries =
                redraw.entry_home.get().is_some_and(|home| std::rc::Rc::strong_count(home) == 1);
            let resets = window.redraw.attempt_sync_resets.is_empty()
                && window.redraw.attempt_sync_resets.capacity() != 0;
            if entries {
                window.redraw.entry_home.take();
            }
            if resets {
                window.redraw.attempt_sync_resets = Vec::new();
            }
            let decision = Self::trim_window_if_eligible(
                id,
                Some(window),
                &self.registry.warm_window_pool,
                &mut self.diagnostics,
                now,
                TrimRule::Pressure,
            );
            if entries || resets || matches!(decision, TrimDecision::Trimmed { .. }) {
                // When: entries, resets or a successful trim released storage, count this owner only once.
                remaining -= 1;
                if remaining == 0 {
                    // When: remaining reaches zero, leave further owners to the ordinary retention pass.
                    break;
                }
            }
        }
    }

    /// Trim window `window_id`'s renderer now, as the covered-window retention rule would but
    /// without its 30 s age, for a perf checkpoint. Every other rule applies; it runs no
    /// retention pass, reclamation or charge and leaves the sample cadence alone.
    #[cfg(any(test, feature = "perf-hook-trim"))]
    #[doc(hidden)]
    pub fn __trim_covered_now(&mut self, window_id: WindowId) -> TrimDecision {
        let now = (self.dispatch_clock)();
        Self::trim_window_if_eligible(
            window_id,
            self.registry.windows.get_mut(&window_id),
            &self.registry.warm_window_pool,
            &mut self.diagnostics,
            now,
            TrimRule::IgnoreAge,
        )
    }
}

/// What the idle background trim reads about one window, so the rule is testable without one.
#[derive(Clone, Copy, Debug)]
pub(in crate::app) struct IdleFrameFacts {
    /// Visible, not parked or stopped, nothing deferred, in flight or pending (a retry included).
    pub(in crate::app) quiescent: bool,
    /// The window holds native focus.
    pub(in crate::app) frontmost: bool,
    /// A warm spare, never shown.
    pub(in crate::app) warm: bool,
    /// Its last presented or reused frame; `None` before the first.
    pub(in crate::app) last_present: Option<Instant>,
    /// Its last native focus change; `None` before the first.
    pub(in crate::app) focus_changed_at: Option<Instant>,
}

/// Whether a window's retained frame texture may be given back at `now`: it is a quiescent,
/// visible background window that has presented at least once, nothing since
/// [`IDLE_FRAME_TRIM_AFTER`] ago, and has not gained or lost focus within it either.
pub(in crate::app) fn idle_frame_trim_due(facts: IdleFrameFacts, now: Instant) -> bool {
    let aged = |at: Instant| now.saturating_duration_since(at) >= IDLE_FRAME_TRIM_AFTER;
    facts.quiescent
        && !facts.frontmost
        && !facts.warm
        && facts.last_present.is_some_and(aged)
        && facts.focus_changed_at.is_none_or(aged)
}

impl super::super::App {
    /// The retention pass's idle trim: every visible background window that has drawn nothing for
    /// [`IDLE_FRAME_TRIM_AFTER`] gives back its retained frame texture, keeping everything else.
    /// A renderer whose texture is already released, or that runs the software presenter, does
    /// nothing, so repeated passes over a still idle window release nothing more.
    pub(in crate::app) fn trim_idle_background_frames(&mut self, now: Instant) {
        let frontmost = self.registry.frontmost_window;
        let warm_window_pool = &self.registry.warm_window_pool;
        for (&window_id, window) in self.registry.windows.iter_mut() {
            let warm = warm_window_pool.iter().any(|warm| warm.window.id() == window_id);
            let facts = IdleFrameFacts {
                quiescent: window.image_atlas_release_collectable(),
                frontmost: frontmost == Some(window_id),
                warm,
                last_present: window.redraw.last_present,
                focus_changed_at: window.redraw.focus_changed_at,
            };
            if !idle_frame_trim_due(facts, now) {
                // When: idle_frame_trim_due is false, the window is busy, focused or recent.
                continue;
            }
            #[cfg(test)]
            if let Some(due) = &mut self.testing.test_idle_trim_due {
                due.push(window_id);
            }
            if let Some(renderer) = window.renderer.as_mut() {
                let _released = renderer.trim_idle_frame_texture();
            }
        }
    }
}

#[cfg(test)]
#[path = "retention_trim_tests.rs"]
mod retention_trim_tests;
