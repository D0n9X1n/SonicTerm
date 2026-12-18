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
    retry: bool,
) -> Result<MutexGuard<'a, Parser>, Failure> {
    // A flood can release and retake the parser while a timed lock yields before parking.
    // Limit active probing both by elapsed time and by work if the clock advances coarsely.
    const RETRY_WINDOW: Duration = Duration::from_micros(100);
    const MAX_REPROBES: usize = 4096;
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
            // When: the initial probe fails, keep every retry and the timed wait on the same deadline.
            acquire.after_failed_probe(pane_id);
            let mut remaining = if retry { MAX_REPROBES } else { 0 };
            loop {
                let busy = acquire.now();
                if busy >= deadline {
                    // When: the deadline passed after a failed probe, do not enter the timed wait.
                    return Err(failure(MissKind::Parser, 1, Some(busy)));
                }
                if remaining == 0 || busy.duration_since(start) >= RETRY_WINDOW {
                    // When: remaining hits zero or RETRY_WINDOW ends, queue within the original budget.
                    break acquire
                        .wait_until(pane_id, parser, deadline)
                        .ok_or_else(|| failure(MissKind::Parser, 2, None))?;
                }
                remaining -= 1;
                std::hint::spin_loop();
                if let Some(guard) = acquire.probe(pane_id, parser) {
                    // When: acquire.probe returns a guard, reject late success just like a timed wait.
                    break guard;
                }
            }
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
