//! Bounded, numeric-only render-attempt diagnostics. No fingerprint leaves the attempt.

use super::harfbuzz::set_attempt;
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
    row_hits: u64,
    row_misses: u64,
    body_native: (u64, Duration),
    native: (u64, Duration),
    cold: (u64, Duration),
    candidates: HashSet<u64>,
    cold_repeats: u64,
    cold_untracked: u64,
    cold_failures: u64,
    discovered_unloads: u64,
}

thread_local! {
    static ACTIVE: RefCell<Option<Stats>> = const { RefCell::new(None) };
    static TIMING: Cell<bool> = const { Cell::new(false) };
}

/// Bounds discovered-face reuse on the render thread and optionally measures body shaping.
#[must_use]
pub struct BodyShapeAttempt {
    previous: Option<Stats>,
    previous_timing: bool,
    previous_reuse: bool,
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
            // Charge a nested entry's eviction to the enclosing attempt, even if timing changes.
            previous_reuse: set_attempt(true),
            previous: ACTIVE.replace(enabled.then(Stats::default)),
            previous_timing: TIMING.replace(enabled),
            notice_id,
            generation,
            applied,
            _thread: PhantomData,
        }
    }

    /// Exercise the immediate unload policy while retaining the real diagnostic scope.
    #[cfg(test)]
    pub(super) fn enter_uncached() -> Self {
        let attempt = Self::enter(1, 1, true);
        set_attempt(false);
        attempt
    }

    /// Record a real row-cache decision independently of the number of runs in the row.
    #[inline]
    pub fn row_lookup(hit: bool) {
        if TIMING.get() {
            ACTIVE.with_borrow_mut(|slot| {
                let stats = slot.as_mut().expect("enabled attempt");
                stats.row_hits += u64::from(hit);
                stats.row_misses += u64::from(!hit);
            });
        }
    }

    /// Attribute synchronous native calls to one body request without timing cache hits or chrome.
    #[inline]
    pub fn measure<Output>(
        text: &str,
        bold: bool,
        italic: bool,
        shape: impl FnOnce() -> Output,
    ) -> Output {
        if !TIMING.get() {
            // When: TIMING is disabled, make the original request without reading counters or clocks.
            return shape();
        }
        Self::observe(text, bold, italic);
        // Never hold the diagnostic borrow across the native calls that update these totals.
        let before = ACTIVE.with_borrow(|slot| slot.as_ref().expect("enabled attempt").native);
        let output = shape();
        ACTIVE.with_borrow_mut(|slot| {
            let stats = slot.as_mut().expect("enabled attempt");
            stats.body_native.0 += stats.native.0 - before.0;
            stats.body_native.1 += stats.native.1 - before.1;
        });
        output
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
        set_attempt(self.previous_reuse);
        TIMING.set(self.previous_timing);
        if let Some(stats) = ACTIVE.replace(self.previous.take()) {
            let unique_keys = stats.keys.len() as u64;
            tracing::debug!(target: "render_timing", notice_id = self.notice_id, generation = self.generation,
                applied = self.applied, body_runs = unique_keys + stats.repeats + stats.untracked,
                unique_keys, repeat_runs = stats.repeats, untracked_runs = stats.untracked,
                body_row_hits = stats.row_hits, body_row_misses = stats.row_misses,
                body_native_calls = stats.body_native.0, body_native_ns = stats.body_native.1.as_nanos() as u64,
                native_calls = stats.native.0, native_ns = stats.native.1.as_nanos() as u64,
                cold_opens = stats.cold.0, cold_open_ns = stats.cold.1.as_nanos() as u64,
                cold_first = stats.candidates.len() as u64, cold_repeats = stats.cold_repeats,
                cold_untracked = stats.cold_untracked, cold_failures = stats.cold_failures,
                discovered_unloads = stats.discovered_unloads, "body shape attempt");
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Native,
    Cold { opened: bool },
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

impl OperationTimer {
    /// Classify an empty slot before timing its fallible open. No attempt borrow survives the call.
    pub(super) fn cold(
        face: &crate::locator::FontDataHandle,
        shaper: usize,
        dpi: u32,
    ) -> Option<Self> {
        use crate::locator::FontDataSource;
        if !TIMING.get() {
            // When: TIMING is off, neither fingerprint the source nor read the clock.
            return None;
        }
        ACTIVE.with_borrow_mut(|slot| {
            let stats = slot.as_mut().expect("enabled attempt");
            // Source hashing uses the full disk path or a name. Also distinguish same-named
            // buffers without hashing bytes or keeping them alive. Addresses never leave this key.
            let backing = match &face.source {
                FontDataSource::OnDisk(_) => None,
                FontDataSource::Memory { data, .. } => Some(data.as_ptr()),
                FontDataSource::BuiltIn { data, .. } => Some(data.as_ptr()),
            };
            let key = stats.candidates.hasher().hash_one((
                &face.source,
                backing,
                face.index,
                face.variation,
                shaper,
                dpi,
            ));
            if stats.candidates.contains(&key) {
                stats.cold_repeats += 1;
            } else if stats.candidates.len() < KEY_LIMIT {
                // When: candidates has space, retain only the attempt-keyed fingerprint.
                stats.candidates.insert(key);
            } else {
                // When: KEY_LIMIT is reached, an unknown key is not necessarily a new candidate.
                stats.cold_untracked += 1;
            }
        });
        Some(Self { operation: Operation::Cold { opened: false }, started: Instant::now() })
    }

    /// Only an installed pair completes a cold open; early returns leave it failed.
    pub(super) fn opened(&mut self) {
        self.operation = Operation::Cold { opened: true };
    }
}

/// Count a discovered pair actually removed, not a visit to an already empty slot.
pub(super) fn note_discovered_unload() {
    if TIMING.get() {
        ACTIVE.with_borrow_mut(|slot| {
            slot.as_mut().expect("enabled attempt").discovered_unloads += 1
        });
    }
}

// Lifecycle: OperationTimer records the native call or cold slot even when opening a face returns an error.
impl Drop for OperationTimer {
    fn drop(&mut self) {
        let elapsed = self.started.elapsed();
        ACTIVE.with_borrow_mut(|slot| {
            let stats = slot.as_mut().expect("operation within its attempt");
            let totals = match self.operation {
                Operation::Native => &mut stats.native,
                Operation::Cold { opened } => {
                    stats.cold_failures += u64::from(!opened);
                    &mut stats.cold
                }
            };
            totals.0 += 1;
            totals.1 += elapsed;
        });
    }
}

/// Read only totals so loader tests need no access to the candidate keys.
#[cfg(test)]
pub(super) fn candidate_counts() -> (u64, u64, u64, u64, u64) {
    ACTIVE.with_borrow(|slot| {
        let stats = slot.as_ref().unwrap();
        (
            stats.candidates.len() as u64,
            stats.cold_repeats,
            stats.cold_untracked,
            stats.cold_failures,
            stats.discovered_unloads,
        )
    })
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
