//! Bounded, numeric-only render-attempt diagnostics. No fingerprint leaves the attempt.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::hash::BuildHasher;
use std::marker::PhantomData;
use std::rc::Rc;
use std::time::{Duration, Instant};

const KEY_LIMIT: usize = 256;

#[derive(Default)]
struct Stats {
    keys: HashSet<u64>,
    repeats: u64,
    untracked: u64,
    native: (u64, Duration),
    cold: (u64, Duration),
}

thread_local! {
    static ACTIVE: RefCell<Option<Stats>> = const { RefCell::new(None) };
    static TIMING: Cell<bool> = const { Cell::new(false) };
}

/// Measures native shaping and cold face opens on the render thread, and repeated body-run inputs.
#[must_use]
pub struct BodyShapeAttempt {
    previous: Option<Stats>,
    previous_timing: bool,
    notice_id: u64,
    generation: u64,
    applied: bool,
    // The guard must restore the thread on which it displaced the previous attempt.
    _thread: PhantomData<Rc<()>>,
}

impl BodyShapeAttempt {
    /// Enter one renderer's attempt; only `render_timing` DEBUG collects observations.
    pub fn enter(notice_id: u64, generation: u64, applied: bool) -> Self {
        Self::install(
            tracing::enabled!(target: "render_timing", tracing::Level::DEBUG),
            notice_id,
            generation,
            applied,
        )
    }

    fn install(enabled: bool, notice_id: u64, generation: u64, applied: bool) -> Self {
        Self {
            previous: ACTIVE.replace(enabled.then(Stats::default)),
            previous_timing: TIMING.replace(enabled),
            notice_id,
            generation,
            applied,
            _thread: PhantomData,
        }
    }

    /// Observe the text and face-selecting style of one body run that is about to be shaped.
    pub fn observe(text: &str, bold: bool, italic: bool) {
        if !TIMING.get() {
            // When: TIMING is disabled, leave the text untouched rather than hashing it.
            return;
        }
        ACTIVE.with_borrow_mut(|slot| {
            let stats = slot.as_mut().expect("enabled attempt");
            let key = stats.keys.hasher().hash_one((text, bold, italic));
            if stats.keys.contains(&key) {
                stats.repeats += 1;
            } else if stats.keys.len() < KEY_LIMIT {
                // When: keys has room under KEY_LIMIT, keep this input so later observations can match it.
                stats.keys.insert(key);
            } else {
                // When: keys reached KEY_LIMIT, unknown observations cannot be classified as unique or repeated.
                stats.untracked += 1;
            }
        });
    }
}

// Lifecycle: BodyShapeAttempt restores ACTIVE to the enclosing renderer before emitting its own numeric summary.
impl Drop for BodyShapeAttempt {
    fn drop(&mut self) {
        TIMING.set(self.previous_timing);
        if let Some(stats) = ACTIVE.replace(self.previous.take()) {
            let unique_keys = stats.keys.len() as u64;
            tracing::debug!(target: "render_timing", notice_id = self.notice_id, generation = self.generation,
                applied = self.applied, body_runs = unique_keys + stats.repeats + stats.untracked,
                unique_keys, repeat_runs = stats.repeats, untracked_runs = stats.untracked,
                native_calls = stats.native.0, native_ns = stats.native.1.as_nanos() as u64,
                cold_opens = stats.cold.0, cold_open_ns = stats.cold.1.as_nanos() as u64, "body shape attempt");
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Native,
    Cold,
}

impl Operation {
    /// Start a clock only inside an opted-in attempt on this thread.
    pub(super) fn start(self) -> Option<OperationTimer> {
        self.start_with(Instant::now)
    }

    fn start_with(self, clock: impl FnOnce() -> Instant) -> Option<OperationTimer> {
        TIMING.get().then(|| OperationTimer { operation: self, started: clock() })
    }
}

pub(super) struct OperationTimer {
    operation: Operation,
    started: Instant,
}

// Lifecycle: OperationTimer records the native call or cold slot even when opening a face returns an error.
impl Drop for OperationTimer {
    fn drop(&mut self) {
        let elapsed = self.started.elapsed();
        ACTIVE.with_borrow_mut(|slot| {
            let stats = slot.as_mut().expect("operation within its attempt");
            let totals = match self.operation {
                Operation::Native => &mut stats.native,
                Operation::Cold => &mut stats.cold,
            };
            totals.0 += 1;
            totals.1 += elapsed;
        });
    }
}

#[cfg(test)]
pub(super) fn operation_counts() -> (u64, u64) {
    ACTIVE.with_borrow(|slot| {
        let stats = slot.as_ref().unwrap();
        (stats.native.0, stats.cold.0)
    })
}

#[cfg(test)]
#[path = "body_diagnostics_tests.rs"]
mod body_diagnostics_tests;
