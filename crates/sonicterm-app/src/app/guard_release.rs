//! Sparse, opt-in release bounds beside the V1 take. Only the offline reader joins the clocks.

use std::time::Instant;

use super::guard_correlation::epoch_ns;

pub(super) const MAX_PANES: usize = 32;
const LONG_NS: u64 = super::visible_frame::COLLECTION_LOCK_BUDGET.as_nanos() as u64;
const WORKER_LIMIT: usize = 128;
const MISS_LIMIT: usize = 256;

/// Only the managed counters driver opts in. No new feature is negotiated with the base.
pub(super) fn enabled() -> bool {
    std::env::var_os("SONICTERM_PERF_RELEASE_BOUNDS").is_some_and(|value| value == "1")
}

/// One row per retained candidate: section sequence, pre-unlock and post-unlock clock bounds.
#[derive(Debug)]
pub(super) struct Worker {
    checked: u64,
    dropped: u64,
    records: Vec<[u64; 3]>,
}

impl Worker {
    pub(super) fn new() -> Box<Self> {
        Box::new(Self { checked: 0, dropped: 0, records: Vec::with_capacity(WORKER_LIMIT) })
    }

    /// Account only for V1 records that fit. A V1 loss remains a loss in the offline join.
    pub(super) fn note(&mut self, seq: u64, locked_ns: u64, bounds: Option<(Instant, Instant)>) {
        let Some((before, after)) =
            bounds.and_then(|(pre, post)| epoch_ns(pre).zip(epoch_ns(post)))
        else {
            // When: bounds cannot be read, the take cannot certify even a short section.
            self.dropped += 1;
            return;
        };
        if before < locked_ns || after < before {
            // When: before or after reverses the clock order, no duration can be inferred.
            self.dropped += 1;
            return;
        }
        self.checked += 1;
        if after - locked_ns >= LONG_NS {
            // A long post-unlock interval can include descheduling. Keep both endpoints.
            if self.records.len() < WORKER_LIMIT {
                self.records.push([seq, before, after]);
            } else {
                // When: records fill WORKER_LIMIT, report loss rather than overwrite evidence.
                self.dropped += 1;
            }
        }
    }

    /// Called after the worker's mutex has been released, never during parsing.
    pub(super) fn emit(&self, take: u64, taken: Option<u64>, pane: u64) {
        emit(serde_json::json!({"schema":1, "kind":"worker", "pid":std::process::id(),
            "take_seq":take, "taken_at_ns":taken, "pane_id":pane, "checked":self.checked,
            "dropped":self.dropped, "records":self.records}));
    }
}

/// One row per failed acquisition: collection, pane, probe start, deadline, observed end, subtype.
#[derive(Debug)]
pub(super) struct Misses {
    dropped: u64,
    pub(super) records: Vec<[u64; 6]>,
}

impl Misses {
    pub(super) fn new() -> Box<Self> {
        Box::new(Self { dropped: 0, records: Vec::with_capacity(MISS_LIMIT) })
    }

    #[cfg(test)]
    pub(super) fn note(
        &mut self,
        seq: Option<u64>,
        pane: u64,
        start: Instant,
        deadline: Instant,
        end: Instant,
        subtype: u64,
    ) {
        match (seq, epoch_ns(start), epoch_ns(deadline), epoch_ns(end)) {
            (Some(seq), Some(start), Some(deadline), Some(end))
                if self.records.len() < MISS_LIMIT =>
            {
                self.records.push([seq, pane, start, deadline, end, subtype]);
            }
            _ => self.dropped += 1,
        }
    }

    pub(super) fn emit(&self, take: u64, taken: Option<u64>) {
        emit(serde_json::json!({"schema":1, "kind":"ui", "pid":std::process::id(),
            "take_seq":take, "taken_at_ns":taken, "dropped":self.dropped, "records":self.records}));
    }
}

// The harness's Info filter admits the sonic target only at WARN. One line per bounded buffer.
fn emit(row: serde_json::Value) {
    tracing::warn!(target: "sonic::perf_release", "release_bounds {row}");
}

#[cfg(test)]
#[path = "guard_release_tests.rs"]
mod guard_release_tests;
