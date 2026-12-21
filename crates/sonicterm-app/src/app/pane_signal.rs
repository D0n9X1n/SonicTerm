//! A pane's change signal: a sequence the VT worker bumps after each published batch, the event
//! loop bumps after it records the process's exit, and pane retirement bumps once as it closes the
//! signal, with a condition variable so an MCP wait sleeps until one of them happens instead of
//! polling. The MCP server also wakes every registered waiter when it revokes calls.

use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::time::Instant;

use parking_lot::{Condvar, Mutex};

/// A sequence of pane changes and the waiters sleeping on it. Shared by the pane, its VT worker
/// and every MCP entry that names the pane.
#[derive(Debug, Default)]
pub(crate) struct PaneSignal {
    /// The VT producer follows this pane across transfers, never a window slot.
    pub(super) tap: super::mcp::io_tap::Output,
    /// How many changes have been announced, and whether the pane closed.
    state: Mutex<SignalState>,
    /// Woken, all at once, after each announcement.
    changed: Condvar,
    /// Latest foreground write, in nanoseconds from the shared clock plus one. Zero means unarmed.
    input_flush: AtomicU64,
    /// Capture and receipt service share a ticket but cannot cancel one another's retry.
    local_waiting: AtomicU8,
    /// Zero while no release event is in flight. Tickets distinguish duplicate events and pane reuse.
    local_ticket: AtomicU64,
    /// Told each time any thread is about to sleep on this signal, with its mutex held, so a test
    /// synchronizes with a wait on a thread it does not own (a connection's worker).
    #[cfg(test)]
    pub(crate) park_notifier: Mutex<Option<std::sync::mpsc::Sender<()>>>,
}

/// The guarded part of a [`PaneSignal`].
#[derive(Debug, Default)]
struct SignalState {
    /// How many changes have been announced; only ever grows.
    sequence: u64,
    /// The pane was retired; set once, never cleared.
    closed: bool,
}

const CAPTURE: u8 = 1;
const CLEARANCE: u8 = 2;
const CLOSED: u8 = 4;

impl PaneSignal {
    /// Arm before submission so even a synchronous echo can see the hint. No input is retained.
    pub(super) fn arm_input_flush(&self, at: Instant) -> (u64, u64) {
        // Native reads can straddle the write within one microsecond. Preserve the clock's
        // native resolution and check pre-origin reads separately when consuming the hint.
        let origin = *super::sync_clock::ORIGIN.get_or_init(|| at);
        let elapsed = at.saturating_duration_since(origin);
        let stamp = u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX).saturating_add(1);
        (stamp, self.input_flush.swap(stamp, Ordering::SeqCst))
    }

    /// Restore a refused write or revoke a focus lease only if the worker has not spent it.
    pub(super) fn restore_input_flush(&self, stamp: u64, previous: u64) {
        let _ =
            self.input_flush.compare_exchange(stamp, previous, Ordering::SeqCst, Ordering::SeqCst);
    }

    /// Spend one hint only on a batch received after the write. Expiry needs no wake or timer.
    pub(super) fn take_input_flush(&self, received: Instant) -> bool {
        let stamp = self.input_flush.load(Ordering::SeqCst);
        if stamp == 0 {
            // When: stamp is zero, streaming output needs no clock conversion or exchange.
            return false;
        }
        let written = super::sync_clock::origin() + std::time::Duration::from_nanos(stamp - 1);
        // Windows duration subtraction can report zero for a read up to one QPC tick
        // before the write. Compare instants directly before measuring the age.
        if received <= written {
            // When: received is earlier or tied, keep the hint for a strictly later batch.
            return false;
        }
        self.input_flush.compare_exchange(stamp, 0, Ordering::SeqCst, Ordering::SeqCst).is_ok()
            && received.duration_since(written) < super::spawn_pane::SYNC_OUTPUT_TIMEOUT
    }

    /// Arm before probing the parser: a concurrent release either sees demand or precedes the probe.
    pub(super) fn arm_local_view(&self) {
        self.local_waiting.fetch_or(CAPTURE, Ordering::SeqCst);
    }

    /// A successful probe needs no retry. Leave any queued ticket occupied until the UI drains it.
    pub(super) fn cancel_local_view(&self) {
        self.local_waiting.fetch_and(!CAPTURE, Ordering::SeqCst);
    }

    /// A receipt can need its own turn even if the last capture already succeeded.
    pub(super) fn arm_local_clearance(&self) {
        self.local_waiting.fetch_or(CLEARANCE, Ordering::SeqCst);
    }

    /// Leave a capture retry intact if it lost the parser before clearance acquired it.
    pub(super) fn cancel_local_clearance(&self) {
        self.local_waiting.fetch_and(!CLEARANCE, Ordering::SeqCst);
    }

    /// Post at most one release notice until the UI acknowledges it, without waking MCP waiters.
    pub(super) fn reader_released(&self, send: impl FnOnce(u64) -> bool) {
        static NEXT_TICKET: AtomicU64 = AtomicU64::new(1);
        let waiting = self.local_waiting.load(Ordering::SeqCst);
        if waiting == 0 || waiting & CLOSED != 0 || self.local_ticket.load(Ordering::SeqCst) != 0 {
            // When: waiting is empty, retired or covered by local_ticket, no additional event is needed.
            return;
        }
        let ticket = NEXT_TICKET.fetch_add(1, Ordering::SeqCst);
        if self.local_ticket.compare_exchange(0, ticket, Ordering::SeqCst, Ordering::SeqCst).is_ok()
            && !send(ticket)
        {
            // A failed send returns only this ticket, never a later send's credit.
            self.return_local_ticket(ticket);
        }
    }

    /// A deferred post failed. Preserve both pending reasons for the next reader release.
    pub(super) fn return_local_ticket(&self, ticket: u64) {
        let _ = self.local_ticket.compare_exchange(ticket, 0, Ordering::SeqCst, Ordering::SeqCst);
    }

    /// Clear the matching ticket before retrying. Repeated releases can then cover a new miss.
    pub(super) fn take_local_view_wake(&self, ticket: u64) -> bool {
        if ticket == 0
            || self
                .local_ticket
                .compare_exchange(ticket, 0, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
        {
            // When: ticket is stale, the current owner's retry reasons must remain armed.
            return false;
        }
        // Both services run on the same event. Retirement dominates any racing arm.
        let waiting = self.local_waiting.fetch_and(CLOSED, Ordering::SeqCst);
        waiting & CLOSED == 0 && waiting & (CAPTURE | CLEARANCE) != 0
    }

    /// The current sequence. A waiter reads it *before* it inspects the pane, so a change that
    /// lands during the inspection still moves the sequence past what it waits on.
    pub(crate) fn sequence(&self) -> u64 {
        self.state.lock().sequence
    }

    /// Whether the pane was retired. A waiter that saw this still scans output published before
    /// the close, which the close announcement follows.
    pub(crate) fn is_closed(&self) -> bool {
        self.state.lock().closed
    }

    /// Mark the pane closed and wake every waiter. Only pane retirement calls this; a pane moved
    /// between tabs or windows keeps its signal open.
    pub(crate) fn close(&self) {
        self.local_waiting.store(CLOSED, Ordering::SeqCst);
        let mut state = self.state.lock();
        state.closed = true;
        state.sequence += 1;
        drop(state);
        self.changed.notify_all();
    }

    /// Announce a change and wake every waiter. Callers announce only after the change is
    /// visible (the batch's generation published, the exit cell set) and with no parser or
    /// media guard held, so a woken waiter never blocks on the announcer.
    pub(crate) fn notify(&self) {
        self.state.lock().sequence += 1;
        self.changed.notify_all();
    }

    /// Sleep until the sequence moves past `seen`, the signal is closed, or `deadline` passes, and
    /// return the sequence then. The check and the sleep happen under one lock, so a change
    /// announced after `seen` was read is never slept through, and a closed signal never sleeps.
    // Lock order: state, then the test-only park_notifier; nothing takes park_notifier first.
    pub(crate) fn wait_past(&self, seen: u64, deadline: Instant) -> u64 {
        let mut state = self.state.lock();
        while state.sequence == seen && !state.closed {
            // Reported with the mutex held and the sequence confirmed unchanged, so a publisher that
            // acts on it can only bump the sequence after this waiter is on the condition variable.
            #[cfg(test)]
            PARK_HOOK.with_borrow(|hook| hook.as_ref().map(|hook| hook()));
            #[cfg(test)]
            if let Some(notifier) = self.park_notifier.lock().as_ref() {
                // When: a test installed a `notifier`; one that stopped listening is ignored.
                let _ = notifier.send(());
            }
            if self.changed.wait_until(&mut state, deadline).timed_out() {
                // When: the `deadline` passed with no announcement, the caller rechecks its state.
                break;
            }
        }
        state.sequence
    }
}

#[cfg(test)]
thread_local! {
    /// Called on this thread each time a wait is about to block on the condition variable, with
    /// the signal's mutex held, so a test synchronizes on real registration rather than sleeping.
    pub(crate) static PARK_HOOK: std::cell::RefCell<Option<Box<dyn Fn()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
#[path = "pane_signal_tests.rs"]
mod pane_signal_tests;
