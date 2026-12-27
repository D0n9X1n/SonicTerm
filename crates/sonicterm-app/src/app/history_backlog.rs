//! History rows an output flood left unpacked, packed by the VT worker once output pauses.

use parking_lot::Mutex;
use sonicterm_vt::vt::Parser;
use std::time::{Duration, Instant};

/// Whether history rows may be left to pack, and how the VT worker waits while they are.
#[derive(Default)]
pub(in crate::app) struct HistoryBacklog {
    /// When the newest output arrived, while rows may be left to pack.
    pending_since: Option<Instant>,
}

impl HistoryBacklog {
    /// A batch no longer than this scrolls no more rows than its own pass packs, because each line
    /// takes at least one byte. A longer one may leave rows behind.
    const PACKED_BATCH_BYTES: usize = 32;
    /// How long output must pause first, so packing never competes with a flood or an echo.
    const QUIET: Duration = Duration::from_millis(50);

    /// Note a batch of `byte_count` bytes that arrived at `now`.
    pub(in crate::app) fn receive(&mut self, byte_count: usize, now: Instant) {
        if self.pending_since.is_some() || byte_count > Self::PACKED_BATCH_BYTES {
            self.pending_since = Some(now);
        }
    }

    /// Shorten an idle wait at `now` while rows may be left to pack.
    pub(in crate::app) fn wait(&self, now: Instant, wait: Duration) -> Duration {
        self.pending_since.map_or(wait, |since| {
            wait.min(Self::QUIET.saturating_sub(now.saturating_duration_since(since)))
        })
    }

    /// Pack block after block while output stays quiet, releasing the parser between blocks. Runs
    /// only on the VT worker, like the parser section that feeds it. A worker woken for something
    /// else before output paused long enough packs nothing yet.
    pub(in crate::app) fn on_quiet(
        &mut self,
        parser: &Mutex<Parser>,
        now: Instant,
        quiet: impl Fn() -> bool,
    ) {
        let paused = |since: Instant| now.saturating_duration_since(since) >= Self::QUIET;
        while self.pending_since.is_some_and(paused) && quiet() {
            if !parser.lock().grid_mut().compact_cold_history() {
                self.pending_since = None;
            }
        }
    }
}

#[cfg(test)]
#[path = "history_backlog_tests.rs"]
mod history_backlog_tests;
