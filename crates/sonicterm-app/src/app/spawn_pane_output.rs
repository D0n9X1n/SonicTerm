//! Synchronized-output publication, batch coalescing and redraw delivery.

use super::*;
use crate::app::pane_signal::InputFlush;

#[cfg(test)]
thread_local! {
    /// Count only the worker's hold deadline reads, not the event loop's independent sync checks.
    static HOLD_DEADLINE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Drain only ready reads, one publication at a time. Check work between whole reads:
/// never split a parser section or retain a prefetched chunk across a policy wake.
// Ordering: ready_turns and output_queue_peak are Relaxed observations, not channel synchronization.
pub(super) fn turn<Bytes: AsRef<[u8]>>(
    first: Bytes,
    output: &crossbeam_channel::Receiver<Bytes>,
    policy: &crossbeam_channel::Receiver<u64>,
    handles: &PaneVtHandles,
    now: impl Fn() -> Instant,
    mut consume: impl FnMut(Bytes, Instant),
) {
    let start = now();
    let mut received_at = start;
    let mut chunk = first;
    let mut bytes = 0usize;
    if let Some(counters) = &handles.frame_counters {
        counters.vt.ready_turns.fetch_add(1, Ordering::Relaxed);
    }
    // The read cap bounds tiny messages even on a coarse clock. Slow reads spend the
    // time budget sooner; a full ring returns to selection without taking another read.
    for reads in 1..=8 {
        if let Some(counters) = &handles.frame_counters {
            counters.vt.output_queue_peak.fetch_max(output.len() as u64, Ordering::Relaxed);
        }
        bytes = bytes.saturating_add(chunk.as_ref().len());
        consume(chunk, received_at);
        if reads == 8 || bytes >= sonicterm_io::pty::PTY_READ_RING_BYTES || !policy.is_empty() {
            // When: reads or bytes exhaust the turn, or policy needs service, re-enter select.
            break;
        }
        received_at = now();
        if received_at.saturating_duration_since(start) >= Duration::from_millis(1) {
            // When: received_at is a millisecond past start, check deadlines before taking more.
            break;
        }
        let Ok(next) = output.try_recv() else {
            // When: output is empty or disconnected, the blocking select owns quiet and EOF.
            break;
        };
        chunk = next;
    }
}

impl OutputFlush {
    /// A decision with nothing pending, whose latch has seen the pane's published resets.
    pub(in crate::app) fn new(pane_id: u64, handles: &PaneVtHandles) -> Self {
        // A pane runs exactly one worker, so an update already open when it starts was opened by a
        // parser this worker never published for; it has no deadline of its own and never holds.
        let sync_latch = SyncLatch::for_pane(handles);
        Self {
            pane_id,
            pending: false,
            pending_since: None,
            pending_bytes: 0,
            released_epoch: sync_latch.epoch,
            sync_latch,
            held: None,
            redraw_probe: crate::app::invariants::RedrawCoalescerProbe::new(),
        }
    }

    /// How long the worker waits for more output at `now`.
    pub(in crate::app) fn wait(&self, now: Instant) -> Duration {
        if let Some((_, deadline)) = self.held {
            // When: `self.held` names an open update, wake at its deadline so a silent one is released.
            return deadline.saturating_duration_since(now);
        }
        if self.pending {
            // A new quiet wait must not extend the oldest pending batch's deadline.
            let age = now.saturating_duration_since(self.pending_since.unwrap_or(now));
            let remaining = crate::app::PTY_REDRAW_MAX_LATENCY.saturating_sub(age);
            crate::app::PTY_REDRAW_QUIESCENT.min(remaining)
        } else {
            // When: `self.pending` is false and nothing is held, park until output or exit arrives.
            PANE_IDLE_WAIT
        }
    }

    /// Note a batch of `byte_count` bytes received at `now`, before it is parsed.
    pub(in crate::app) fn receive(&mut self, byte_count: usize, now: Instant) {
        if byte_count > 0 {
            self.pending_bytes = self.pending_bytes.saturating_add(byte_count);
            self.pending_since.get_or_insert(now);
        }
    }

    /// Decide after a batch has been parsed and published.
    ///
    /// A reset anywhere in the batch flushes at once; an open update holds until its deadline;
    /// otherwise foreground input, size, age or an outstanding event can prompt a flush.
    // Ordering: output_outstanding is a Relaxed hint; only the AcqRel swap in send_output_redraw
    // establishes coverage. An acknowledgement racing this hint causes a fresh send.
    pub(in crate::app) fn after_batch(
        &mut self,
        handles: &PaneVtHandles,
        now: Instant,
        send: impl FnOnce(),
    ) {
        // Spend even on a held batch: its reset or timeout owns publication. Never let the
        // same input accelerate unrelated output after synchronization ends.
        let interactive = self
            .sync_latch
            .batch_read
            .take()
            .is_some_and(|received| handles.change_signal.take_input_flush(received));
        if self.sync_latch.reset_pending {
            // When: `reset_pending` latched a reset in any section, the published batch flushes now.
            send();
            self.sync_latch.reset_pending = false;
            self.clear_pending();
            self.refresh_hold(handles);
            return;
        }
        self.refresh_hold(handles);
        if let Some((epoch, deadline)) = self.held {
            // When: `self.held` names an open update, keep coalescing and send only at its deadline.
            self.pending = true;
            if now >= deadline {
                // The update outlived its bound; present what it has.
                self.release_timeout(handles, epoch, send);
            }
            return;
        }
        let pending_for = self
            .pending_since
            .map(|since| now.saturating_duration_since(since))
            .unwrap_or(Duration::ZERO);
        if crate::app::should_flush_pending_pty_redraw(self.pending_bytes, pending_for) {
            // should_flush_pending_pty_redraw accepted pending_bytes and pending_for: dispatch the coalesced frame.
            send();
            let reason = if self.pending_bytes >= crate::app::PTY_REDRAW_FLUSH_BYTES {
                crate::app::invariants::FlushReason::Buffer
            } else {
                crate::app::invariants::FlushReason::Interval
            };
            self.redraw_probe.note_redraw(crate::app::PTY_REDRAW_QUIESCENT, reason);
            self.clear_pending();
        } else if interactive || handles.output_outstanding.load(Ordering::Relaxed) {
            // When: interactive output needs a view before quiet, or output_outstanding can
            // already carry this tail, publish through the same single-credit token.
            send();
            self.clear_pending();
        } else {
            // When: output_outstanding is false and no threshold fired, keep the quiet wake.
            self.pending = true;
        }
    }

    /// Decide at a quiet wake: pending output flushes once.
    pub(in crate::app) fn on_quiet(
        &mut self,
        handles: &PaneVtHandles,
        now: Instant,
        send: impl FnOnce(),
    ) {
        if let Some((epoch, deadline)) = self.held {
            // When: `self.held` names an open update, a quiet wake releases it only at its deadline.
            if now >= deadline {
                // The update outlived its bound; present what it has.
                self.release_timeout(handles, epoch, send);
            }
            return;
        }
        if self.pending {
            // pending is true at the quiet wake: dispatch the coalesced trailing frame.
            send();
            self.redraw_probe.note_redraw(
                crate::app::PTY_REDRAW_QUIESCENT,
                crate::app::invariants::FlushReason::Interval,
            );
            self.clear_pending();
        }
    }

    /// Decide at disconnect: the shell's final output flushes whatever the mode.
    pub(in crate::app) fn on_disconnect(&mut self, send: impl FnOnce()) {
        if self.pending {
            // pending is true at disconnect: dispatch the shell's final output.
            send();
            self.clear_pending();
        }
    }

    /// Hold for the parser's update when it is open in an epoch after the released one.
    ///
    /// Release identity is the parser's full epoch, which the latch read under the lock; the
    /// published epoch is truncated and is compared only for equality, never for order.
    pub(super) fn refresh_hold(&mut self, handles: &PaneVtHandles) {
        let (set, epoch) = (self.sync_latch.set, self.sync_latch.epoch);
        self.held = (set && epoch > self.released_epoch).then(|| {
            if let Some(held) = self.held.filter(|&(held_epoch, deadline)| {
                held_epoch == epoch && deadline != super::super::sync_clock::origin()
            }) {
                // When: held matches the full epoch, its sole writer keeps the deadline fixed. Never reuse the origin fallback.
                return held;
            }
            #[cfg(test)]
            HOLD_DEADLINE_READS.set(HOLD_DEADLINE_READS.get() + 1);
            let published = read_published_sync(&handles.sync_word, &handles.sync_deadline_word);
            let deadline = published
                .deadline
                .filter(|_| published.epoch == epoch & SYNC_EPOCH_MASK)
                // This worker published the deadline with its epoch; the origin is the passed
                // fallback should that store ever be missing.
                .unwrap_or_else(super::super::sync_clock::origin);
            (epoch, deadline)
        });
    }

    /// Release update `epoch` at its deadline: flush what it holds, log it, and count it.
    // Ordering: sync_timeouts uses Relaxed; it is a statistic and orders nothing.
    pub(super) fn release_timeout(
        &mut self,
        handles: &PaneVtHandles,
        epoch: u64,
        send: impl FnOnce(),
    ) {
        if self.pending {
            // Output parsed during the update is presented now; later output flushes normally.
            send();
            self.clear_pending();
        }
        self.released_epoch = epoch;
        self.held = None;
        tracing::debug!(
            target: "sonicterm_app::sync_output",
            pane_id = self.pane_id,
            epoch,
            "synchronized output held past 150 ms; released"
        );
        if let Some(counters) = handles.frame_counters.as_ref() {
            counters.vt.sync_timeouts.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Forget the output a flush just covered.
    pub(super) fn clear_pending(&mut self) {
        self.pending = false;
        self.pending_since = None;
        self.pending_bytes = 0;
    }
}

impl PaneVtHandles {
    /// Flush this pane's output through `send`, coalesced on its outstanding token as the worker does.
    pub(in crate::app) fn send_output_with(&self, send: impl FnOnce(WindowId) -> bool) {
        send_output_redraw(
            &self.redraw_target,
            &self.output_outstanding,
            self.frame_counters.as_ref(),
            Instant::now,
            send,
        );
    }
}

/// Send this pane's output event to its current redraw target.
pub(super) fn send_pane_output(
    handles: &PaneVtHandles,
    proxy: &EventLoopProxy<UserEvent>,
    pane_id: u64,
) {
    send_output_redraw(
        &handles.redraw_target,
        &handles.output_outstanding,
        handles.frame_counters.as_ref(),
        Instant::now,
        |window_id| proxy.send_event(UserEvent::PaneOutput { window_id, pane_id }).is_ok(),
    );
}

/// Send at most one outstanding output event to the pane's current redraw target.
///
/// A targeted flush always publishes its timestamp (gate on), then sends only when no event is
/// outstanding; otherwise it is counted as suppressed (gate on). A send the event loop refuses
/// releases the token so the next flush sends again. An untargeted flush leaves the token alone.
/// An armed echo watch records the publication before the token decision and the decision after
/// it, reading `now` only then; it never changes the decision or the send.
// Ordering: output_outstanding swaps AcqRel with acknowledgement, Release on refusal.
// flushes_suppressed and output_notifications are Relaxed counts.
pub(in crate::app) fn send_output_redraw(
    redraw_target: &Mutex<Option<WindowId>>,
    output_outstanding: &AtomicBool,
    counters: Option<&super::super::frame_counters::PaneFrameCounters>,
    mut now: impl FnMut() -> Instant,
    send: impl FnOnce(WindowId) -> bool,
) {
    let mut targeted = false;
    let mut decided = None;
    super::super::redraw_target::dispatch(redraw_target, |target| {
        targeted = true;
        let publication = counters.and_then(|counters| {
            // The timestamp is published before the send, so the event loop never wakes without it.
            let now_ns = super::super::frame_counters::flush_clock_ns();
            let coalesced = super::super::frame_counters::publish_flush(
                &counters.pending_flush,
                now_ns,
                &counters.vt,
            );
            counters.echo.record_publication(Some(target), coalesced, &mut now)
        });
        let outcome = if output_outstanding.swap(true, Ordering::AcqRel) {
            // output_outstanding was already set: that queued event's service reads this batch.
            if let Some(counters) = counters {
                counters.vt.flushes_suppressed.fetch_add(1, Ordering::Relaxed);
            }
            super::super::echo_watch::EchoDeliveryOutcome::Suppressed
        } else if send(target) {
            // When: send(target) queued the event, its token stays set until the event loop services it.
            if let Some(counters) = counters {
                counters.vt.output_notifications.fetch_add(1, Ordering::Relaxed);
            }
            super::super::echo_watch::EchoDeliveryOutcome::Sent
        } else {
            // When: send refused the event, the loop is gone and nothing is queued; the token must not stay set.
            output_outstanding.store(false, Ordering::Release);
            super::super::echo_watch::EchoDeliveryOutcome::Refused
        };
        decided = publication.map(|publication| (publication, outcome));
    });
    if let (Some((publication, outcome)), Some(counters)) = (decided, counters) {
        // the armed watch recorded this flush's publication, so its token decision is recorded too.
        counters.echo.record_delivery(publication, outcome, now());
    }
    if let (false, Some(counters)) = (targeted, counters) {
        // the pane has no redraw target, no window can consume a timestamp; none is stored.
        super::super::frame_counters::note_untargeted_flush(&counters.vt);
        counters.echo.record_publication(None, false, &mut now);
    }
}

/// Publish the parser's synchronized output to the pane; the caller holds the parser lock.
///
/// A new epoch that is set gets a deadline `SYNC_OUTPUT_TIMEOUT` from `now`; a repeated set keeps it.
// Ordering: sync_resets and sync_deadline_word store Relaxed, then sync_word Release;
// a later epoch's deadline_word is rejected by its epoch tag.
pub(super) fn publish_sync_output(
    handles: &PaneVtHandles,
    state: SyncState,
    now: impl FnOnce() -> Instant,
) {
    handles.sync_resets.store(state.resets, Ordering::Relaxed);
    let published_epoch = (handles.sync_word.load(Ordering::Relaxed) >> 1) & SYNC_EPOCH_MASK;
    if state.set && state.epoch & SYNC_EPOCH_MASK != published_epoch {
        // A newly opened epoch starts its own deadline; a repeated set keeps the old one.
        let deadline = pack_sync_deadline(state.epoch, now() + SYNC_OUTPUT_TIMEOUT);
        handles.sync_deadline_word.store(deadline, Ordering::Relaxed);
    }
    #[cfg(test)]
    PUBLISH_PAUSE.with(|slot| {
        if let Some(pause) = slot.borrow_mut().as_mut() {
            pause();
        }
    });
    handles.sync_word.store(sync_word_of(state), Ordering::Release);
}

/// A fair unlock hands the parser to a selected parked waiter before this worker can relock.
/// On unwind RAII still releases the parser before the section registration is abandoned.
pub(super) fn release_parser(
    parser: MutexGuard<'_, Parser>,
    _registration: &mut Option<crate::app::guard_correlation::SectionRegistration<'_>>,
    _now: &mut impl FnMut() -> Instant,
) {
    #[cfg(feature = "perf-counters")]
    let armed = _registration.as_mut().filter(|section| section.armed);
    #[cfg(feature = "perf-counters")]
    let before = armed.as_ref().map(|_| _now());
    MutexGuard::unlock_fair(parser);
    #[cfg(feature = "perf-counters")]
    if let (Some(section), Some(before)) = (armed, before) {
        // Do not publish under the parser guard. The log mutex is taken later, with V1.
        section.bounds = Some((before, _now()));
    }
}

#[cfg(test)]
#[path = "spawn_pane_output_ready_tests.rs"]
mod spawn_pane_output_ready_tests;

#[cfg(test)]
#[path = "spawn_pane_output_tests.rs"]
mod spawn_pane_output_tests;
