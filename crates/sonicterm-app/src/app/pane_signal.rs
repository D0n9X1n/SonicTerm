//! The foreground-write hint a pane keeps beside its change signal: the time of the latest write,
//! so the first output batch after it can be flushed at once.
//!
//! The signal itself, which the VT worker announces batches on and agent waits sleep on, lives in
//! the control server's crate. The hint is the signal's host word, in the same allocation.

use std::sync::atomic::Ordering;
use std::time::Instant;

pub(crate) use sonicterm_mcp_server::PaneSignal;

/// The input-flush hint on a pane's signal: nanoseconds from the shared clock plus one, or zero
/// while unarmed.
pub(super) trait InputFlush {
    /// Arm before submission so even a synchronous echo can see the hint. No input is retained.
    fn arm_input_flush(&self, at: Instant) -> (u64, u64);
    /// Restore a refused write or revoke a focus lease only if the worker has not spent it.
    fn restore_input_flush(&self, stamp: u64, previous: u64);
    /// Spend one hint only on a batch received after the write. Expiry needs no wake or timer.
    fn take_input_flush(&self, received: Instant) -> bool;
}

impl InputFlush for PaneSignal {
    fn arm_input_flush(&self, at: Instant) -> (u64, u64) {
        // Native reads can straddle the write within one microsecond. Preserve the clock's
        // native resolution and check pre-origin reads separately when consuming the hint.
        let origin = *super::sync_clock::ORIGIN.get_or_init(|| at);
        let elapsed = at.saturating_duration_since(origin);
        let stamp = u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX).saturating_add(1);
        (stamp, self.host_word.swap(stamp, Ordering::SeqCst))
    }

    fn restore_input_flush(&self, stamp: u64, previous: u64) {
        let _ =
            self.host_word.compare_exchange(stamp, previous, Ordering::SeqCst, Ordering::SeqCst);
    }

    fn take_input_flush(&self, received: Instant) -> bool {
        let stamp = self.host_word.load(Ordering::SeqCst);
        if stamp == 0 {
            // When: stamp is zero, streaming output needs no clock conversion or exchange.
            return false;
        }
        let written = super::sync_clock::origin() + std::time::Duration::from_nanos(stamp - 1);
        // Windows duration subtraction can report zero for a read up to one QPC tick
        // before the write. Compare instants directly before measuring the age.
        if received <= written {
            // When: received is earlier or tied, keep the hint for a strictly later batch.
            return false;
        }
        self.host_word.compare_exchange(stamp, 0, Ordering::SeqCst, Ordering::SeqCst).is_ok()
            && received.duration_since(written) < super::spawn_pane::SYNC_OUTPUT_TIMEOUT
    }
}
