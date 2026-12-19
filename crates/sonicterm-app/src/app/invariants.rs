//! Debug-only invariant probes for the concurrency land-mines documented in
//! CLAUDE.md §4.
//!
//! These helpers exist so that violations of the rules trip in tests rather
//! than as production deadlocks / CPU pin / dropped frames. Projection probes are
//! test-only; the other debug assertions compile out of shipping builds.
//!
//! Three invariants are guarded:
//!
//! 1. **Native redraw never acquires a parser.** Test and test-support builds scope
//!    the entire event and reject even an unsuccessful parser probe. The renderer
//!    reads installed text and takes only nonblocking image snapshots.
//!
//! 2. **PTY-thread redraw coalescer respects a minimum interval.** §4 /
//!    bound consecutive redraw requests apart so the OS does not flag the app
//!    as unresponsive. [`RedrawCoalescerProbe`] is a debug-only tracker that
//!    panics if two consecutive `note_redraw()` calls land closer than the
//!    configured minimum.
//!
//! 3. **PTY burst flag is a monotonically-increasing generation counter.** §4
//!    replaced the original `bool input_dirty` with a `AtomicU32`
//!    that only ever goes up. [`debug_assert_burst_gen_monotonic`] verifies
//!    that a sampled generation value never went backwards.

use std::time::Duration;
#[cfg(debug_assertions)]
use std::time::Instant;

// ---------------------------------------------------------------------------
// 1. Render-path no-lock invariant
// ---------------------------------------------------------------------------

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static PROJECTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(any(test, feature = "test-support"))]
pub(super) struct ProjectionScope {
    previous: bool,
    // Only the entering thread can restore its own projection state.
    _thread: std::marker::PhantomData<std::rc::Rc<()>>,
}

/// Forbid live parser acquisition throughout a frozen capture or presentation.
#[cfg(any(test, feature = "test-support"))]
#[must_use]
pub(super) fn projecting() -> ProjectionScope {
    ProjectionScope { previous: PROJECTING.replace(true), _thread: std::marker::PhantomData }
}

// Lifecycle: ProjectionScope drop restores the previous PROJECTING flag even on unwind.
#[cfg(any(test, feature = "test-support"))]
impl Drop for ProjectionScope {
    fn drop(&mut self) {
        PROJECTING.set(self.previous);
    }
}

/// Check before acquisition so a failed probe is visible even without dispatch counters.
#[cfg(any(test, feature = "test-support"))]
pub(super) fn parser_attempt() {
    assert!(!PROJECTING.get(), "parser acquisition during projection");
}

/// Type-check a nonblocking mutex result for compatibility callers. Native redraws
/// cannot use this helper as authorization to probe a parser.
#[inline]
pub fn assert_render_try_lock<T>(_guard_result: &Option<parking_lot::MutexGuard<'_, T>>) {}

/// Reject a blocking render-path parser lock in debug builds.
#[inline]
pub fn assert_render_lock_forbidden() {
    debug_assert!(false, "lock() called from render path is forbidden — use installed text");
}

// ---------------------------------------------------------------------------
// 2. PTY-thread redraw coalescer interval invariant
// ---------------------------------------------------------------------------

/// Debug-only tracker that consecutive redraw requests issued from the VT
/// thread are spaced at least `min_interval` apart. The first call is treated
/// as a fresh start and never trips the assertion. Release builds skip the
/// timing math entirely.
///
/// Note: the production coalescer in `spawn_pane.rs` currently uses a **3 ms**
/// floor (P3, down from the original 16 ms) plus a 128 KB byte
/// threshold for early flush. 3 ms is safe because the macOS "not responding"
/// beach ball is driven by *main-thread* blocking, not by how often a
/// *background* PTY thread posts redraw requests — the main thread coalesces
/// RedrawRequested via vsync. wezterm ships the same 3 ms / 128 KB
/// combo. CLAUDE.md §4 documents the rationale. This probe is a generic
/// utility — call sites pass whichever interval they actually enforce so the
/// probe matches the implementation rather than the historical doc value.
#[derive(Debug, Default)]
pub struct RedrawCoalescerProbe {
    #[cfg(debug_assertions)]
    last: Option<Instant>,
}

/// Reason a redraw was flushed by the PTY-thread coalescer.
///
/// The coalescer in `spawn_pane.rs` has two legitimate flush triggers:
/// the interval timer elapsing (`Interval`), or the pending byte buffer
/// crossing the `FLUSH_BYTES` (128 KB) threshold (`Buffer`). Buffer-driven
/// flushes can legally fire faster than `min_interval` — under a heavy PTY
/// burst the 128 KB threshold can be hit in well under 3 ms, and the
/// renderer needs that data immediately. The probe therefore only enforces
/// the spacing rule for `Interval` flushes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlushReason {
    /// Time-based flush — must respect the `min_interval` floor.
    Interval,
    /// Byte-threshold flush — may fire at any interval.
    Buffer,
}

impl RedrawCoalescerProbe {
    /// Construct a fresh probe.
    pub const fn new() -> Self {
        Self {
            #[cfg(debug_assertions)]
            last: None,
        }
    }

    /// Note that a redraw was issued. In debug builds, panics if this call is
    /// closer than `min_interval` to the previous one **and** the flush
    /// reason was [`FlushReason::Interval`]. Byte-threshold ([`FlushReason::Buffer`])
    /// flushes are always permitted regardless of spacing — a heavy PTY burst
    /// can legally drop > 128 KB into the buffer in well under 3 ms, and the
    /// whole point of the byte threshold is to keep the renderer fed in that
    /// case. In release builds, a no-op.
    #[inline]
    #[allow(unused_variables)]
    pub fn note_redraw(&mut self, min_interval: Duration, reason: FlushReason) {
        #[cfg(debug_assertions)]
        {
            let now = Instant::now();
            if matches!(reason, FlushReason::Interval) {
                if let Some(prev) = self.last {
                    let elapsed = now.saturating_duration_since(prev);
                    debug_assert!(
                        elapsed >= min_interval,
                        "PTY redraw coalescer fired Interval-flush too fast — \
                         interval {} µs < min {} µs (see CLAUDE.md §4 / \
                         spawn_pane.rs min_interval)",
                        elapsed.as_micros(),
                        min_interval.as_micros(),
                    );
                }
            }
            // Buffer-driven flushes are allowed at any interval — they exist
            // precisely to short-circuit the timer when a burst exceeds
            // FLUSH_BYTES.
            self.last = Some(now);
        }
    }
}

// ---------------------------------------------------------------------------
// 3. PTY burst generation counter monotonicity invariant
// ---------------------------------------------------------------------------

/// Check the legacy 32-bit burst-counter contract for callers that still use it.
///
/// Production output identities are pane-owned 64-bit generations published
/// after complete VT batches; this compatibility helper does not own them.
///
/// Release builds skip the check.
#[inline]
#[allow(unused_variables)]
pub fn debug_assert_burst_gen_monotonic(prev: u32, new: u32) {
    debug_assert!(
        new >= prev,
        "PTY burst generation counter went backwards: {prev} -> {new} \
         (the counter must be monotonic)"
    );
}
