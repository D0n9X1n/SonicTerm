//! Warm-window pool sizing, pressure admission and spawn rules.

use super::*;
use sonicterm_gpu::recovery::RecoveryPhase;

#[cfg(target_os = "macos")]
#[path = "warm_window_pool_macos.rs"]
mod native;
#[cfg(target_os = "linux")]
#[path = "warm_window_pool_linux.rs"]
mod native;
#[cfg(windows)]
#[path = "warm_window_pool_windows.rs"]
mod native;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum PressureLevel {
    #[default]
    Normal,
    Warning,
    Critical,
}

impl PressureLevel {
    fn peak(mask: u8) -> Self {
        match mask & 0x07 {
            4..=7 => Self::Critical,
            2 | 3 => Self::Warning,
            _ => Self::Normal,
        }
    }
}

/// Bits 0..2 accumulate dispatch flags, bits 3..5 hold the last callback's mask. Zero is idle;
/// closing replaces both with a terminal bit that neither a drain nor a publisher may clear.
#[derive(Default)]
struct PressureMailbox(std::sync::atomic::AtomicU8);

impl PressureMailbox {
    const CLOSED: u8 = 0x80;

    #[cfg(any(target_os = "macos", target_os = "linux", test))]
    fn publish(&self, mask: usize) -> bool {
        let flags = (mask & 0x07) as u8;
        if flags == 0 {
            // When: flags has no recognized pressure bits, do not wake the loop or clear an elevation.
            return false;
        }
        let mut previous = self.0.load(Ordering::SeqCst);
        while previous != Self::CLOSED {
            let next = (previous & 0x07) | flags | (flags << 3);
            match self.0.compare_exchange(previous, next, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(prior) => {
                    // When: prior was empty, this callback alone owes a wake for the new batch.
                    return prior == 0;
                }
                Err(current) => previous = current,
            }
        }
        false
    }

    #[cfg(any(target_os = "macos", test))]
    fn deliver(&self, mask: usize, wake: &dyn Fn()) {
        if self.publish(mask) {
            // Do not hold the mailbox across the platform wake. A late wake carries no authority.
            wake();
        }
    }

    fn take(&self) -> Option<(PressureLevel, PressureLevel)> {
        let pending = self.0.load(Ordering::SeqCst);
        if pending == 0 || pending == Self::CLOSED {
            // When: pending is empty or closed, avoid a write on each maintenance pass. A later publish owns its wake.
            return None;
        }
        // Clear only the batch bits. A simultaneous shutdown must never reopen the mailbox.
        let batch = self.0.fetch_and(Self::CLOSED, Ordering::SeqCst);
        if batch == Self::CLOSED || batch == 0 {
            // When: batch is CLOSED or empty, there is no pressure transition to apply.
            return None;
        }
        let last = batch >> 3;
        // Dispatch ORs simultaneous flags. Normal ends the hold but cannot erase a peak action.
        let level = if last & 1 != 0 {
            PressureLevel::Normal
        } else {
            // When: last has no normal bit, retain its strongest outstanding restriction.
            PressureLevel::peak(last)
        };
        Some((PressureLevel::peak(batch), level))
    }
}

/// Sampled retention and OS notifications recover independently. Neither grants permission
/// to refill while the other still applies, and neither needs a separate wake.
#[derive(Default)]
enum RetentionPressure {
    #[default]
    Normal,
    Elevated,
    Cooling(Instant),
}

/// Only the event loop owns the pool, the active pressure level and its lazy return to normal.
#[derive(Default)]
pub(super) struct WarmPressure {
    mailbox: Arc<PressureMailbox>,
    started: bool,
    attempted: bool,
    level: PressureLevel,
    retention: RetentionPressure,
    normal_since: Option<Instant>,
    // Record an allowance only for a new notification, never for an ordinary idle turn.
    native_pass: Option<(Instant, usize)>,
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    source: Option<native::PressureSource>,
}

impl WarmPressure {
    /// Use one process media envelope as the soft trigger and leave a quarter for regrowth.
    /// A falling ledger is a policy input, never evidence of physical memory returned.
    pub(super) fn sample_retention(&mut self, bytes: usize, now: Instant) -> bool {
        use RetentionPressure::{Cooling, Elevated, Normal};
        const HIGH: usize = media::MAX_PROCESS_INLINE_MEDIA_BYTES;
        const LOW: usize = HIGH / 4 * 3;
        self.retention = match self.retention {
            Normal if bytes < HIGH => Normal,
            _ if bytes > LOW => Elevated,
            Cooling(since)
                if now.saturating_duration_since(since) >= retention::RETENTION_SAMPLE_INTERVAL =>
            {
                Normal
            }
            Cooling(since) => Cooling(since),
            _ => Cooling(now),
        };
        matches!(self.retention, Elevated)
    }

    fn maintain<T>(
        &mut self,
        spares: &mut Vec<T>,
        target: usize,
        device_ready: bool,
        phase: RecoveryPhase,
        smoke: bool,
        now: Instant,
    ) -> bool {
        // The configured and software caps are independent of pressure, including smoke cleanup.
        spares.truncate(target);
        let startup = !std::mem::replace(&mut self.started, true);
        if !device_ready || phase != RecoveryPhase::Active {
            // When: device_ready or phase prevents safe maintenance, keep the pending batch for recovery.
            return false;
        }
        if startup || smoke {
            // When: startup or smoke owns the topology, only the ordinary pool limits apply.
            return true;
        }
        let batch = self.mailbox.take();
        let (peak, last) = batch.unwrap_or((self.level, self.level));
        if batch.is_some() && peak != PressureLevel::Normal {
            // Escalation can spend only the difference inside the same cooldown.
            let limit = if peak == PressureLevel::Critical { 2 } else { 1 };
            let (start, spent) = self
                .native_pass
                .filter(|(start, _)| {
                    now.saturating_duration_since(*start) < retention::RETENTION_SAMPLE_INTERVAL
                })
                .unwrap_or((now, 0));
            self.native_pass = Some((start, spent.max(limit)));
        }
        if peak == PressureLevel::Critical || matches!(self.retention, RetentionPressure::Elevated)
        {
            // A spare returned by a failed promotion is also expendable while pressure persists.
            spares.clear();
        }
        if peak != PressureLevel::Normal || self.level != PressureLevel::Normal {
            // A new elevation cancels any cooldown; repeated normal callbacks do not slide it.
            self.normal_since = (last == PressureLevel::Normal).then_some(now);
        }
        self.level = last;
        matches!(self.retention, RetentionPressure::Normal)
            && self.level == PressureLevel::Normal
            && self
                .normal_since
                .is_none_or(|since| now.saturating_duration_since(since) >= Duration::from_secs(30))
    }

    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    fn register(&mut self, wake: impl Fn() + Send + Sync + 'static) -> bool {
        if self.attempted {
            // When: attempted, a duplicate registration or shutdown must not replace the source.
            return false;
        }
        self.attempted = true;
        self.source = native::PressureSource::new(Arc::clone(&self.mailbox), wake);
        self.source.is_some()
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    fn register(&mut self, _wake: impl Fn()) -> bool {
        self.attempted = true;
        false
    }

    #[cfg(test)]
    fn is_registered(&self) -> bool {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            self.source.is_some()
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            false
        }
    }

    pub(super) fn shutdown(&mut self) {
        self.attempted = true;
        self.mailbox.0.store(PressureMailbox::CLOSED, Ordering::SeqCst);
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            self.source = None;
        }
    }
}

// Lifecycle: WarmPressure calls shutdown to close the mailbox before releasing the native source.
impl Drop for WarmPressure {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl App {
    pub(super) fn warm_pressure_admission(
        &mut self,
        target: usize,
        device_ready: bool,
        phase: RecoveryPhase,
    ) -> bool {
        let now = self.dispatch_now();
        let service = &mut self.services.warm_pressure;
        #[cfg(target_os = "linux")]
        if let Some(source) = &service.source {
            if let Err(error) = source.drain(&service.mailbox) {
                // Close the descriptors rather than repeatedly waking on a failed source.
                service.source = None;
                tracing::debug!(target: "memory", %error, "memory pressure source stopped");
            }
        }
        let previous = service.native_pass;
        let allowed = service.maintain(
            &mut self.registry.warm_window_pool,
            target,
            device_ready,
            phase,
            self.services.runtime_smoke.is_some(),
            now,
        );
        if let Some((start, limit)) = service.native_pass.filter(|pass| Some(*pass) != previous) {
            let spent = previous.filter(|prior| prior.0 == start).map_or(0, |prior| prior.1);
            // Log the allowance, not a release: no covered owner may be eligible.
            tracing::info!(target: "memory", owner_limit = limit - spent, critical = limit == 2, "native pressure admission");
            self.reclaim_covered_owners(now, limit - spent);
        }
        allowed
    }

    pub(super) fn register_warm_pressure(&mut self) {
        let service = &mut self.services.warm_pressure;
        if service.attempted {
            // When: attempted, avoid cloning a proxy or creating another native source on each turn.
            return;
        }
        if self.services.runtime_smoke.is_some() {
            // When: runtime_smoke is installed, skip the whole session, even while recovery borrows it out.
            service.attempted = true;
            return;
        }
        let Some(proxy) = self.event_loop_proxy.as_ref() else {
            // When: event_loop_proxy is absent, there is no quiet loop to wake.
            return;
        };
        let proxy = proxy.clone();
        if !service.register(move || {
            // A closed loop has no remaining maintenance turn to wake.
            let _ = proxy.send_event(UserEvent::WarmPressure);
        }) {
            tracing::debug!(target: "memory", "warm-window memory pressure source unavailable");
        }
    }
}

/// How many pre-created windows to hold ready, from the configured request.
///
/// Prewarmed windows trade idle memory for tear-out latency, so the request is
/// capped and reduced when that trade is a poor one.
#[must_use]
pub fn warm_window_pool_target(configured: u8, software_rendering: bool) -> usize {
    if configured == 0 {
        // When: `configured` opts out of prewarming, so no window is held and each
        // tear-out pays full creation cost.
        return 0;
    }
    if software_rendering {
        // When: `software_rendering` makes every spare window a full CPU surface,
        // so hold one rather than the configured count.
        return 1;
    }
    usize::from(configured).min(WARM_WINDOW_POOL_MAX)
}

/// Whether another window should be prewarmed into the pool right now.
#[must_use]
pub fn warm_window_pool_should_spawn(
    current_len: usize,
    configured: u8,
    software_rendering: bool,
) -> bool {
    current_len < warm_window_pool_target(configured, software_rendering)
}

/// Whether the pool may prewarm another window right now.
///
/// A stopped device refuses every renderer creation, so prewarming would create
/// and drop a hidden native window on every event-loop pass. While the main
/// window's device accepts no GPU work, nothing is prewarmed.
#[must_use]
pub fn warm_window_pool_may_spawn(
    device_accepts_gpu_work: bool,
    current_len: usize,
    configured: u8,
    software_rendering: bool,
) -> bool {
    device_accepts_gpu_work
        && warm_window_pool_should_spawn(current_len, configured, software_rendering)
}

pub struct WarmWindow {
    pub window: Arc<Window>,
    pub renderer: GpuRenderer,
    pub created_at: Instant,
}

#[cfg(test)]
#[path = "warm_window_pool_tests.rs"]
mod warm_window_pool_tests;
