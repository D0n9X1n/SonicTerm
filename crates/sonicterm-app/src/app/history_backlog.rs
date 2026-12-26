//! History rows an output flood left unpacked, packed by the VT worker once output pauses.

use parking_lot::Mutex;
use sonicterm_vt::vt::Parser;
use std::time::Duration;

/// Whether history rows may be left to pack, and how the VT worker waits while they are.
#[derive(Default)]
pub(in crate::app) struct HistoryBacklog {
    /// Whether enough output arrived since the last full pass to be worth a wake.
    pending: bool,
}

impl HistoryBacklog {
    /// A batch this large can scroll more rows than its own pass packs.
    const FLOOD_BATCH_BYTES: usize = 1024;
    /// How long output must pause first, so packing never competes with a flood or an echo.
    const QUIET: Duration = Duration::from_millis(50);

    /// Note a batch of `byte_count` bytes.
    pub(in crate::app) fn receive(&mut self, byte_count: usize) {
        self.pending |= byte_count > Self::FLOOD_BATCH_BYTES;
    }

    /// Shorten an idle wait while rows may be left to pack.
    pub(in crate::app) fn wait(&self, wait: Duration) -> Duration {
        if self.pending {
            wait.min(Self::QUIET)
        } else {
            // When: nothing is `pending`, packing asks for no wake of its own.
            wait
        }
    }

    /// Pack block after block while output stays quiet, releasing the parser between blocks. Runs
    /// only on the VT worker, like the parser section that feeds it.
    pub(in crate::app) fn on_quiet(&mut self, parser: &Mutex<Parser>, quiet: impl Fn() -> bool) {
        while self.pending && quiet() {
            self.pending = parser.lock().grid_mut().compact_cold_history();
        }
    }
}

#[cfg(test)]
#[path = "history_backlog_tests.rs"]
mod history_backlog_tests;
