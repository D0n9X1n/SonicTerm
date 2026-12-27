//! Short output taken on the reader thread itself, without waking the queue's consumer.
//!
//! A program's question is a few bytes, and it waits for the answer. Handing those bytes to another
//! thread adds that thread's wake to every answer. A flood still goes through the queue, where
//! reading and parsing run side by side.

use std::sync::Arc;

use parking_lot::Mutex;

use super::PtyOutputChunk;

/// Longest chunk the reader offers directly. A key's echo and a program's question fit; the reader
/// must be back at the pipe soon, so anything that takes long to parse belongs in the queue.
pub(super) const DIRECT_OUTPUT_BYTES: usize = 512;

/// Takes one chunk on the reader thread, or gives it back for the queue.
///
/// It must give the chunk back unless the second argument says that the queue is empty while it holds
/// what its queue consumer needs to take a chunk, or output would be parsed out of order.
pub type OutputTaker =
    Box<dyn FnMut(PtyOutputChunk, &dyn Fn() -> bool) -> Option<PtyOutputChunk> + Send>;

/// The consumer's direct entry, shared by a PTY's handle and its reader.
#[derive(Clone, Default)]
pub(super) struct DirectOutput(Arc<Mutex<Option<OutputTaker>>>);

impl DirectOutput {
    /// Offer short output to `taker` from now on.
    pub(super) fn set(&self, taker: OutputTaker) {
        *self.0.lock() = Some(taker);
    }

    /// Offer `chunk`; what comes back goes to the queue.
    pub(super) fn offer(
        &self,
        chunk: PtyOutputChunk,
        queue_empty: &dyn Fn() -> bool,
    ) -> Option<PtyOutputChunk> {
        if chunk.len() > DIRECT_OUTPUT_BYTES || !queue_empty() {
            // When: chunk is over DIRECT_OUTPUT_BYTES or something is queued before it, it queues too.
            return Some(chunk);
        }
        match self.0.lock().as_mut() {
            Some(taker) => taker(chunk, queue_empty),
            None => Some(chunk),
        }
    }

    /// Release the taker and what it holds. The reader calls this before it closes the queue.
    pub(super) fn clear(&self) {
        let taker = self.0.lock().take();
        drop(taker);
    }
}

impl super::PtyHandle {
    /// Offer each short chunk that arrives while the output queue is empty to `taker`, on the reader
    /// thread. The queue's consumer calls this once, when it is ready to share its work.
    pub fn take_short_output(&self, taker: OutputTaker) {
        self.direct_output.set(taker);
    }
}

#[cfg(test)]
#[path = "pty_direct_output_tests.rs"]
mod pty_direct_output_tests;
