//! Provider-neutral cancellation and reaping value types.
//!
//! The supervisor, reaper, and concrete transports live in `sonicterm-resource`
//! and the platform IO crates. This module owns only the outcome contract they
//! share, so a transport cannot invent its own settlement rules.

/// Why a resource was asked to stop.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum CancelReason {
    /// Normal user- or app-initiated close.
    Requested,
    /// The owning parent is closing.
    ParentClosing,
    /// A deadline elapsed.
    Timeout,
    /// The process is shutting down.
    Shutdown,
    /// Cancellation follows a recorded fault.
    Faulted,
}

/// Outcome of asking a resource to stop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum CancelOutcome {
    /// Stopped before the deadline.
    Settled,
    /// Still running; ownership stays with the caller or the reaper.
    Pending,
    /// The deadline elapsed. Ownership is retained, never dropped.
    TimedOut,
}

impl CancelOutcome {
    /// Return whether the resource is fully settled.
    ///
    /// A timeout is an outcome, not a release: unsettled work stays owned by the
    /// reaper and keeps its charge until terminal cleanup.
    #[inline]
    pub const fn is_settled(self) -> bool {
        matches!(self, Self::Settled)
    }
}

/// Terminal disposition of a reaped resource.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ReapResult {
    /// The resource settled and released everything it owned.
    Settled,
    /// Escalation terminated an owned helper process or OS resource.
    Escalated,
    /// The deadline elapsed. The charge stays with the original owner.
    TimedOut,
    /// Settlement failed and evidence is preserved for diagnosis.
    Failed,
}

impl ReapResult {
    /// Return whether the reaper may release its accounting for this task.
    ///
    /// Only a settled or escalated task has actually given up its resources.
    /// Timeouts and failures stay charged so a leak is visible rather than
    /// silently forgiven.
    #[inline]
    pub const fn releases_charge(self) -> bool {
        matches!(self, Self::Settled | Self::Escalated)
    }
}

/// Why a reaper refused to admit a task.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ReapAdmission {
    /// A slot was reserved; ownership may transfer on enqueue.
    Reserved,
    /// No slot is available, possibly until process exit when unresolved custody
    /// retains capacity. Keep ownership, bound retries, then use synchronous
    /// fallback; abandoning the resource is not permitted.
    QueueFull,
    /// The supervisor stopped admitting work.
    ShuttingDown,
    /// The fixed helper or handle ceiling cannot fit one complete native unit.
    BelowMinimumCapacity,
}

impl ReapAdmission {
    /// Return whether a caller may hand ownership to the reaper.
    #[inline]
    pub const fn admits(self) -> bool {
        matches!(self, Self::Reserved)
    }
}

/// Backend-free admission seam for native teardown workers in a pre-reserved whole-unit grant.
///
/// The caller retains native recovery state outside `work`: an OS spawn failure may drop the closure.
/// Each named slot may have at most one live worker, and its permit remains owned through thread exit.
pub trait NativeWorkerSpawner: Send + Sync + 'static {
    /// Start one native phase in the specified reserved slot, returning its owned join handle.
    fn spawn(
        &self,
        slot: usize,
        name: &'static str,
        work: Box<dyn FnOnce() + Send>,
    ) -> std::io::Result<std::thread::JoinHandle<()>>;
}

/// Type-erased RAII accounting retained alongside a native value until that value closes.
pub type NativePermit = Box<dyn Send + Sync>;

#[cfg(test)]
#[path = "lifecycle_tests.rs"]
mod lifecycle_tests;
