//! Bounded parser acquisition against the frame collection deadline.

use super::*;

/// Clock reads used for the actual deadline decision. A timeout has no final read unless
/// release diagnostics explicitly request one; the normal path does not sample an extra clock.
pub(super) struct Failure {
    pub(super) kind: MissKind,
    #[cfg(feature = "perf-counters")]
    pub(super) start: Instant,
    #[cfg(feature = "perf-counters")]
    pub(super) end: Option<Instant>,
    #[cfg(feature = "perf-counters")]
    pub(super) subtype: u64,
}

/// Take one visible parser under the collection's single absolute `deadline`, or the kind of miss.
///
/// The deadline is checked before the probe, again after a failed probe, and after either path
/// succeeds; a guard obtained after the deadline is dropped and counts as a miss. The kind comes
/// from the same clock read that decided it: a deadline already passed before the probe is
/// [`MissKind::BudgetExpired`] (this pane was never offered time), anything later is
/// [`MissKind::Parser`].
pub(super) fn acquire_parser<'a>(
    acquire: &impl ParserAcquire,
    pane_id: u64,
    parser: &'a Mutex<Parser>,
    deadline: Instant,
) -> Result<MutexGuard<'a, Parser>, Failure> {
    let start = acquire.now();
    let failure = |kind, _subtype: u64, _end: Option<Instant>| Failure {
        kind,
        #[cfg(feature = "perf-counters")]
        start,
        #[cfg(feature = "perf-counters")]
        end: _end,
        #[cfg(feature = "perf-counters")]
        subtype: _subtype,
    };
    if start >= deadline {
        // When: the deadline passed on an earlier pane's wait, no further acquisition is attempted.
        return Err(failure(MissKind::BudgetExpired, 0, Some(start)));
    }
    let guard = match acquire.probe(pane_id, parser) {
        Some(guard) => guard,
        None => {
            // When: the probe found the parser busy, the collection queues on it until the deadline.
            acquire.after_failed_probe(pane_id);
            let busy = acquire.now();
            if busy >= deadline {
                // When: the deadline passed after the failed probe, the timed wait is not entered.
                return Err(failure(MissKind::Parser, 1, Some(busy)));
            }
            acquire
                .wait_until(pane_id, parser, deadline)
                .ok_or_else(|| failure(MissKind::Parser, 2, None))?
        }
    };
    let acquired = acquire.now();
    if acquired >= deadline {
        // When: the guard arrived after the deadline, it is released and reported as contention.
        drop(guard);
        return Err(failure(MissKind::Parser, 3, Some(acquired)));
    }
    Ok(guard)
}

#[cfg(test)]
#[path = "visible_frame_acquire_tests.rs"]
mod visible_frame_acquire_tests;
