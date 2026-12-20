//! Terminal input dispatch: key targets and writes, PTY input queues with pointer-motion
//! coalescing, and input-rejection reporting.

use super::*;

/// Wrap clipboard text for paste, applying DECSET 2004 bracketed-paste
/// guards (`ESC [ 200 ~` / `ESC [ 201 ~`) when the active pane has
/// requested bracketed paste. Pure function, exported for unit tests.
pub fn wrap_paste(text: &str, bracketed: bool) -> Vec<u8> {
    sonicterm_types::encode_payload(
        &sonicterm_types::UserPayload::Text(text.to_owned()),
        sonicterm_types::PasteTarget { bracketed, dialect: sonicterm_types::ShellDialect::Unknown },
        usize::MAX,
    )
    .expect("text and paste guards fit the address space")
}

/// Compute the absolute viewport-top row for "scroll to previous / next
/// prompt". Returns `None` if there is no prompt in the requested
/// direction. Pure function so tests can drive it without a window.
pub fn pick_prompt_target(
    grid: &sonicterm_grid::grid::Grid,
    current_top_abs: u64,
    forward: bool,
) -> Option<u64> {
    let pick = if forward {
        grid.prompt_after(current_top_abs)
    } else {
        // When: `forward` is unset, so the search runs backward from
        // `current_top_abs` toward older scrollback instead of newer output.
        grid.prompt_before(current_top_abs)
    };
    // The picked region always has a start row: both searches skip regions whose start left history.
    pick.and_then(|prompt| prompt.start_row)
}

/// The pointer modes a motion report was encoded under, carried with its queued bytes: the
/// tracking mode, format and screen the pane had published, and whether a button is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MotionProfile {
    pub(super) tracking: MouseTracking,
    pub(super) format: sonicterm_vt::vt::MouseFormat,
    pub(super) is_alt: bool,
    /// A button is held: 1002 and 1003 report the motion; without one only 1003 does.
    pub(super) held: bool,
}

impl MotionProfile {
    /// The profile of a report encoded under the published `modes`, with a button `held` or not.
    pub(super) fn of(modes: sonicterm_vt::vt::PointerModes, held: bool) -> Self {
        Self { tracking: modes.tracking(), format: modes.format(), is_alt: modes.is_alt(), held }
    }

    /// Whether the profile's tracking mode reports this motion at all.
    pub(super) fn reports_motion(self) -> bool {
        match self.tracking {
            MouseTracking::AnyMotion => true,
            MouseTracking::ButtonMotion => self.held,
            MouseTracking::Off | MouseTracking::Button => false,
        }
    }
}

/// A pane's coalesced pointer motion: the newest report with the profile it was encoded under,
/// and the last 1016 report the writer admitted, which an identical report repeats.
#[derive(Debug)]
pub(super) struct PendingPointerMotion {
    bytes: [u8; 64],
    pub(super) len: usize,
    profile: Option<MotionProfile>,
    /// The whole profile and bytes of the last 1016 report the writer admitted; `None` after an
    /// admitted report in a cell format.
    last_admitted: Option<(MotionProfile, Vec<u8>)>,
}

impl Default for PendingPointerMotion {
    fn default() -> Self {
        Self { bytes: [0; 64], len: 0, profile: None, last_admitted: None }
    }
}

impl PendingPointerMotion {
    /// Queue `bytes`, encoded under `profile`, in place of any older motion. A 1016 report
    /// identical to the last one the writer admitted under the same whole profile (tracking,
    /// format, screen, held) says nothing new: the child already has that position, so the queued
    /// older motion is dropped too. The same bytes on the other screen are a new report.
    pub(super) fn offer(&mut self, profile: MotionProfile, bytes: &[u8]) {
        let repeats_admitted = profile.format == sonicterm_vt::vt::MouseFormat::SgrPixels
            && self
                .last_admitted
                .as_ref()
                .is_some_and(|(admitted, last)| *admitted == profile && last == bytes);
        if repeats_admitted {
            // When: repeats_admitted, the bytes repeat the last admitted 1016 report the child holds.
            self.len = 0;
            return;
        }
        self.replace(bytes);
        self.profile = Some(profile);
    }

    /// Drop the queued motion unless the pane's `live` modes (tracking, format, alternate screen)
    /// are still the ones it was encoded under; the profile is never retagged. `None` (the parser
    /// is busy) keeps it for a later retry.
    fn validate(&mut self, live: Option<(MouseTracking, sonicterm_vt::vt::MouseFormat, bool)>) {
        let (Some(live), Some(profile)) = (live, self.profile) else {
            // When: live or profile is unknown, keep the position until a later retry can validate it.
            return;
        };
        if (profile.tracking, profile.format, profile.is_alt) != live {
            // A changed tracking mode, format or screen cannot receive a report encoded for another.
            self.len = 0;
        }
    }

    /// Record `bytes`, encoded under `profile`, as admitted by the writer: only a 1016 report is
    /// kept for comparison, so an admitted cell-format report clears the comparison.
    fn remember_admitted(&mut self, profile: Option<MotionProfile>, bytes: Vec<u8>) {
        self.last_admitted = profile
            .filter(|profile| profile.format == sonicterm_vt::vt::MouseFormat::SgrPixels)
            .map(|profile| (profile, bytes));
    }

    fn replace(&mut self, bytes: &[u8]) {
        // A report is at most 31 bytes (1016: a code and two signed 32-bit pixels), so every
        // encoding fits this fixed slot; its profile travels with it, so none is replayed in another.
        assert!(bytes.len() <= self.bytes.len());
        self.bytes[..bytes.len()].copy_from_slice(bytes);
        self.len = bytes.len();
    }

    fn take(&mut self) -> Vec<u8> {
        let bytes = self.bytes[..self.len].to_vec();
        self.len = 0;
        bytes
    }

    fn flush(
        &mut self,
        send: impl FnOnce(Vec<u8>) -> Result<(), sonicterm_io::pty::PtyInputError>,
    ) -> Result<(), sonicterm_io::pty::PtyInputError> {
        use sonicterm_io::pty::PtyInputError;
        if self.len == 0 {
            // When: self.len is zero, do not consume a writer queue slot.
            return Ok(());
        }
        let bytes = self.take();
        match send(bytes.clone()) {
            Ok(()) => {
                // Only the writer's admission makes the report the one the child last received.
                self.remember_admitted(self.profile, bytes);
                Ok(())
            }
            Err(PtyInputError::QueueFull(bytes)) => {
                // QueueFull retains the latest position for a later non-rendering wake.
                self.replace(&bytes);
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    fn send_ordered(
        &mut self,
        bytes: Vec<u8>,
        send: impl FnOnce(Vec<u8>) -> Result<(), sonicterm_io::pty::PtyInputError>,
    ) -> Result<(), sonicterm_io::pty::PtyInputError> {
        use sonicterm_io::pty::{pty_input_message_allowed, PtyInputError};
        let prefix_len = self.len;
        let pending = self.take();
        if prefix_len == 0 || !pty_input_message_allowed(prefix_len.saturating_add(bytes.len())) {
            // When: prefix_len is zero or the combined length exceeds the cap, give discrete input the queue slot.
            return send(bytes);
        }
        let mut combined = Vec::with_capacity(prefix_len + bytes.len());
        combined.extend_from_slice(&pending);
        combined.extend_from_slice(&bytes);
        match send(combined) {
            Ok(()) => {
                // The prepended motion reached the writer with the discrete input.
                self.remember_admitted(self.profile, pending);
                Ok(())
            }
            Err(error) => {
                // Rejection attribution covers only discrete input; stale motion cannot replay after it.
                let strip = |mut rejected: Vec<u8>| {
                    rejected.drain(..prefix_len);
                    rejected
                };
                Err(match error {
                    PtyInputError::QueueFull(bytes) => PtyInputError::QueueFull(strip(bytes)),
                    PtyInputError::WriterDisconnected(bytes) => {
                        PtyInputError::WriterDisconnected(strip(bytes))
                    }
                    PtyInputError::MessageTooLarge(bytes) => {
                        PtyInputError::MessageTooLarge(strip(bytes))
                    }
                })
            }
        }
    }
}

/// Producer-assigned input category retained without inspecting terminal bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PtyInputSource {
    /// Encoded physical or logical key event.
    Keyboard,
    /// Clipboard text, including bracketed-paste framing.
    Paste,
    /// Quoted paths dropped onto a terminal.
    FileDrop,
    /// Committed input-method text.
    Ime,
    /// Terminal mouse-button press or release.
    PointerButton,
    /// Terminal pointer movement, with or without a held button.
    PointerMotion,
    /// Mouse-wheel reports or translated arrow sequences.
    Wheel,
    /// Terminal focus-in or focus-out notification.
    FocusReport,
    /// Reply generated by the terminal parser.
    TerminalReply,
    /// Initial shell draft for an opened script.
    ScriptDraft,
    /// Text or keys an agent sent through the control server.
    Agent,
    /// The command an agent's `run_command` writes; not counted as interfering typing.
    AgentRun,
}

impl PtyInputSource {
    /// Whether the source types into the pane, as a person or another agent would. Terminal
    /// replies, focus and pointer reports, and an agent run's own command are not typing.
    pub(crate) fn is_typing(self) -> bool {
        !matches!(
            self,
            Self::PointerButton
                | Self::PointerMotion
                | Self::Wheel
                | Self::FocusReport
                | Self::TerminalReply
                | Self::AgentRun
        )
    }
}

fn pty_input_rejected_event(
    pane_id: u64,
    source: PtyInputSource,
    error: sonicterm_io::pty::PtyInputError,
    diagnostics: sonicterm_io::pty::PtyInputDiagnostics,
) -> UserEvent {
    let reason = error.to_string();
    let rejected_bytes = error.into_bytes().len();
    UserEvent::PtyInputRejected { pane_id, source, rejected_bytes, reason, diagnostics }
}

impl App {
    /// Admit a new user gesture unless the pane's owning window is READONLY.
    pub(super) fn admits_new_user_input(&self, pane_id: u64) -> bool {
        !self.pane_window_read_only(pane_id)
    }

    pub(super) fn terminal_key_targets(&self, source_pane: u64) -> BTreeSet<u64> {
        let mut targets = BTreeSet::from([source_pane]);
        if matches!(
            self.interaction.broadcast,
            BroadcastState::On {
                source_pane: broadcast_source,
                ..
            } if broadcast_source == source_pane
        ) {
            // A matching broadcast source includes
            // every receiver so each can negotiate its own keyboard encoding.
            let (receivers, blocked) = self.broadcast_receivers_counted();
            if let Some(window_id) = self.window_of_pane(source_pane).filter(|_| blocked > 0) {
                // READONLY receivers were skipped; the strip names how many.
                self.defer_pane_input(
                    window_id,
                    sonicterm_ui::status_line::InputState::Blocked(blocked),
                );
            }
            targets.extend(receivers);
        }
        targets
    }

    // Ordering: keyboard_input is a self-contained Relaxed snapshot; encoding and ownership share this exact loaded word.
    pub(super) fn encoded_terminal_key_writes(
        &self,
        event: &winit::event::KeyEvent,
        modifiers: ModifiersState,
        targets: &BTreeSet<u64>,
        mut previous: Option<&mut keyboard_protocol::KeyRoutes>,
        synthetic: bool,
    ) -> Vec<(u64, keyboard_protocol::EncodedKey)> {
        use keyboard_protocol::{encode_routed_key, KeyboardSnapshot};
        let native = key_encoding::native_key_event(event);
        targets
            .iter()
            .filter_map(|pane_id| {
                let (window_id, pane) = self
                    .registry.windows
                    .iter()
                    .find_map(|(id, window)| window.panes.get(pane_id).map(|pane| (*id, pane)))?;
                let state =
                    KeyboardSnapshot::from_bits(pane.keyboard_input.load(Ordering::Relaxed));
                let held = previous.as_ref().and_then(|routes| routes.get(pane_id).copied());
                if held.is_some_and(|held| !held.compatible(state, cfg!(windows))) {
                    // When: a held route crosses a protocol boundary, remove it permanently until a fresh press.
                    if let Some(routes) = previous.as_mut() {
                        routes.remove(pane_id);
                    }
                    return None;
                }
                if let Some(reason) =
                    state.refusal_reason(cfg!(windows), native.is_some(), synthetic)
                {
                    // When: native input is unavailable, report only destination metadata and the refusal reason.
                    tracing::warn!(target: "sonicterm_app::app", ?window_id, pane_id, reason, "native keyboard input refused");
                    self.defer_pane_input(window_id, sonicterm_ui::status_line::InputState::KeyNotSent);
                }
                encode_routed_key(
                    state,
                    cfg!(windows),
                    native,
                    synthetic,
                    event.repeat,
                    held,
                    || {
                        key_encoding::encode_key(
                            event,
                            modifiers,
                            state.kitty_flags(),
                            state.modes(),
                            self.config.terminal.keypad_mode,
                        )
                    },
                )
                .map(|encoded| (*pane_id, encoded))
            })
            .collect()
    }

    /// Write encoded keys to their panes. `acknowledge` is set only for a key the user pressed or
    /// released, never for synthetic focus-loss cleanup: such a key ends the pane's done and error
    /// records first, as the user saw the pane.
    pub(super) fn dispatch_terminal_key_writes(
        &mut self,
        writes: Vec<(u64, keyboard_protocol::EncodedKey)>,
        acknowledge: bool,
    ) -> keyboard_protocol::KeyRoutes {
        self.dispatch_key_routes(writes, acknowledge, None)
    }

    /// Only a real press or retained repeat has a source; release and cleanup use ordinary writes.
    pub(super) fn dispatch_pressed_keys(
        &mut self,
        owner: WindowId,
        physical: PhysicalKey,
        repeat: bool,
        synthetic: bool,
        writes: Vec<(u64, keyboard_protocol::EncodedKey)>,
    ) -> keyboard_protocol::KeyRoutes {
        let source = self.registry.windows.get_mut(&owner).and_then(|window| {
            let pane_id = window.priority_key_source(physical, repeat)?;
            (!synthetic).then_some((owner, pane_id, physical))
        });
        let delivered = self.dispatch_key_routes(writes, !synthetic, source);
        if repeat && !synthetic && source.is_none() {
            // An ambiguous repeat cannot earn priority, but an admitted active write changes the
            // expected edit. Only accepted routes count, not a refused source or its siblings.
            if let Some(window) = self.registry.windows.get_mut(&owner) {
                if window
                    .tab_states
                    .get(window.tabs.active_index())
                    .is_some_and(|tab| delivered.contains_key(&tab.active_pane))
                {
                    window.redraw.priority.invalidate();
                }
            }
        }
        delivered
    }

    fn dispatch_key_routes(
        &mut self,
        writes: Vec<(u64, keyboard_protocol::EncodedKey)>,
        acknowledge: bool,
        source: Option<(WindowId, u64, PhysicalKey)>,
    ) -> keyboard_protocol::KeyRoutes {
        keyboard_protocol::dispatch_key_writes(writes, |pane_id, bytes| {
            let acknowledged = acknowledge
                && self
                    .registry
                    .pane_mut(pane_id)
                    .is_some_and(|pane| pane.acknowledge_program_status());
            if acknowledged {
                self.redraw_window_of_pane(pane_id);
            }
            if let Some((owner, _, physical)) = source.filter(|(_, active, _)| *active == pane_id) {
                self.write_source_input(owner, pane_id, bytes, Some(physical))
            } else {
                // When: pane_id is not the active source, a broadcast or release gets no priority.
                self.write_to_pane(pane_id, bytes, PtyInputSource::Keyboard)
            }
        })
    }

    // Ordering: keyboard_input loads Relaxed; cleanup validates one complete epoch without locking parser output.
    pub(super) fn release_window_native_keys(&mut self, window_id: WindowId) {
        use keyboard_protocol::KeyboardSnapshot;
        let Some(window) = self.registry.windows.get_mut(&window_id) else {
            // When: window_id is no longer live, no accepted key ownership remains to drain.
            return;
        };
        let pressed = std::mem::take(&mut window.pty_pressed_keys);
        let ordered: std::collections::BTreeMap<_, _> = pressed.into_iter().collect();
        let mut writes = std::collections::BTreeMap::<u64, Vec<u8>>::new();
        for (pane_id, held) in ordered.into_values().flat_map(|routes| routes.into_iter()) {
            let Some(pane) = self.pane_by_id(pane_id) else {
                // When: pane_id has closed, no live input queue can receive its cleanup.
                continue;
            };
            let snapshot = KeyboardSnapshot::from_bits(pane.keyboard_input.load(Ordering::Relaxed));
            if let Some(bytes) = held.focus_release(snapshot, cfg!(windows)) {
                // When: focus_release returns bytes, combine this pane's releases into one queue admission.
                writes.entry(pane_id).or_default().extend(bytes);
            }
        }
        for (pane_id, bytes) in writes {
            tracing::debug!(
                target: "sonicterm_app::app",
                ?window_id,
                pane_id,
                synthetic_cleanup = true,
                "native keyboard focus release"
            );
            self.write_to_pane(pane_id, bytes, PtyInputSource::Keyboard);
        }
    }

    /// Write discrete input to `pane_id`. Pointer motion goes through `write_pointer_motion`, which
    /// carries the profile each report was encoded under.
    pub(super) fn write_to_pane(
        &mut self,
        pane_id: u64,
        bytes: Vec<u8>,
        source: PtyInputSource,
    ) -> bool {
        self.submit_discrete(pane_id, bytes, source, &mut None)
    }

    /// Submit the original keyboard press or IME commit. Its copies use ordinary discrete writes.
    pub(super) fn write_source_input(
        &mut self,
        owner: WindowId,
        pane_id: u64,
        bytes: Vec<u8>,
        physical: Option<PhysicalKey>,
    ) -> bool {
        let source =
            if physical.is_some() { PtyInputSource::Keyboard } else { PtyInputSource::Ime };
        // Publication need not predict a visible insertion. Only the separate verified edit
        // can bypass frame pacing; neither hint proves what a shell printed.
        let mut demand = None;
        let flush = self.input_source(owner, pane_id).filter(|_| !bytes.is_empty()).map(|pane| {
            let now = self.dispatch_now();
            demand = self.input_demand(owner, pane_id, pane, &bytes, now);
            let (stamp, previous) = pane.change_signal.arm_input_flush(now);
            (Arc::clone(&pane.change_signal), stamp, previous)
        });
        let queued = self.submit_discrete(pane_id, bytes, source, &mut demand);
        if queued {
            // A successful control write also supersedes any earlier, still pending edit.
            if let Some(window) = self.registry.windows.get_mut(&owner) {
                window.redraw.priority.replace_flush(
                    flush.map(|(signal, stamp, _)| (Arc::downgrade(&signal), stamp)),
                );
                window.accepted_source(demand, physical);
            }
        } else if let Some((signal, stamp, previous)) = flush {
            // When: flush was armed but the queue refused this write, preserve any unspent earlier hint.
            signal.restore_input_flush(stamp, previous);
        }
        queued
    }

    fn submit_discrete(
        &mut self,
        pane_id: u64,
        bytes: Vec<u8>,
        source: PtyInputSource,
        demand: &mut Option<pane_priority::Demand>,
    ) -> bool {
        debug_assert_ne!(source, PtyInputSource::PointerMotion, "motion carries its profile");
        self.log_test_write(pane_id, &bytes, source);
        let Some(pane) = self.registry.pane_mut(pane_id) else {
            // When: find_map cannot resolve pane_id, its input has no live destination.
            return false;
        };
        let queued = Self::queue_discrete(
            self.event_loop_proxy.as_ref(),
            pane,
            pane_id,
            source,
            bytes,
            demand,
        );
        if queued {
            // Accepted discrete input may stay outstanding; the status line checks on it later.
            self.arm_held_input(pane_id);
        }
        #[cfg(windows)]
        if queued {
            // Accepted discrete input can launch a silent command; motion never comes here, so it schedules no probe.
            self.arm_foreground_probe_after_input(Instant::now());
        }
        queued
    }

    /// Record an attempted write in the test ledger: skipped entirely in production, so no write
    /// locks, clones or grows a log over a long session.
    pub(super) fn log_test_write(&self, pane_id: u64, bytes: &[u8], source: PtyInputSource) {
        if self.testing.pty_write_log_enabled {
            self.testing.test_pty_writes.lock().push((pane_id, bytes.to_vec()));
            #[cfg(test)]
            self.record_test_write_source(pane_id, source);
        }
        #[cfg(not(test))]
        let _ = source;
    }

    /// Unit-test ledger of each logged write's producer source, kept apart from the shared byte log.
    #[cfg(test)]
    fn record_test_write_source(&self, pane_id: u64, source: PtyInputSource) {
        self.testing.test_pty_write_sources.borrow_mut().push((pane_id, source));
    }

    pub(super) fn queue_pane_input(
        proxy: Option<&EventLoopProxy<UserEvent>>,
        pane: &mut PaneState,
        pane_id: u64,
        source: PtyInputSource,
        bytes: Vec<u8>,
    ) -> bool {
        Self::queue_discrete(proxy, pane, pane_id, source, bytes, &mut None)
    }

    // Ordering: output_generation Acquire samples completed VT batches before the writer sees the input.
    fn queue_discrete(
        proxy: Option<&EventLoopProxy<UserEvent>>,
        pane: &mut PaneState,
        pane_id: u64,
        source: PtyInputSource,
        bytes: Vec<u8>,
        demand: &mut Option<pane_priority::Demand>,
    ) -> bool {
        if pane.pending_pointer_motion.len != 0 {
            // Queued motion is checked against the parser's live modes; the check never blocks
            // discrete input behind parser output.
            let live = pane.parser.try_lock().map(|parser| {
                (parser.mouse_tracking(), parser.mouse_format(), parser.grid().is_alt())
            });
            pane.pending_pointer_motion.validate(live);
            if live.is_none() {
                // An unknown profile at a discrete barrier supersedes motion rather than delaying the key or replaying stale bytes.
                pane.pending_pointer_motion.len = 0;
            }
        }
        let Some(pty) = pane.pty.as_ref() else {
            // When: a pane has no writer, input cannot acquire delivery ownership.
            return false;
        };
        let typing = source.is_typing();
        // Typing is stamped before the bytes can reach the shell, so a run never sees its C first;
        // a refused write takes the stamp back.
        let now = Instant::now();
        let claimed = typing && crate::app::mcp::run::claim_typing_stamp(&pane.run_typed_at, now);
        let sent = pane.pending_pointer_motion.send_ordered(bytes, |bytes| {
            #[cfg(test)]
            let submitted = mod_tests::submission_snapshot(&bytes);
            // A newer completed batch makes the committed cursor stale before this submission.
            demand
                .take_if(|input| input.watermark != pane.output_generation.load(Ordering::Acquire));
            pty.send_input_nonblocking(bytes)?;
            #[cfg(test)]
            if let Some(bytes) = submitted {
                // For a scoped test, record only the bytes the PTY accepted.
                mod_tests::record_submission(pane_id, bytes);
            }
            Ok(())
        });
        match sent {
            Ok(()) => {
                if typing {
                    // Typing is recorded only once admitted, so a refused write leaves no trace.
                    pane.last_input_at = Some(now);
                }
                true
            }
            Err(error) => {
                // A refused write takes back a stamp it claimed; a run that read the stamp
                // meanwhile reports interference, which errs on the safe side.
                if claimed {
                    crate::app::mcp::run::release_typing_stamp(&pane.run_typed_at, now);
                }
                // Refused discrete input preserves attribution without retaining its payload.
                Self::report_pty_input_rejection(
                    proxy,
                    pane_id,
                    source,
                    error,
                    pty.input_diagnostics(),
                );
                false
            }
        }
    }

    pub(super) fn flush_pointer_motion(&mut self, now: Instant) -> Option<Instant> {
        let mut pending = false;
        for window in self.registry.windows.values_mut() {
            for (&pane_id, pane) in &mut window.panes {
                if pane.pending_pointer_motion.len == 0 {
                    // When: pending_pointer_motion.len is zero, idle panes need no parser or writer work.
                    continue;
                }
                let profile = pane.parser.try_lock().map(|parser| {
                    (parser.mouse_tracking(), parser.mouse_format(), parser.grid().is_alt())
                });
                pane.pending_pointer_motion.validate(profile);
                let Some(pty) = pane.pty.as_ref() else {
                    // When: a pane loses its PTY, discard its unsendable position without arming a timer.
                    pane.pending_pointer_motion.len = 0;
                    continue;
                };
                if profile.is_none() {
                    // When: profile is unavailable, retry without dropping the latest position or writing unvalidated bytes.
                    pending = true;
                    continue;
                }
                if let Err(error) = pane.pending_pointer_motion.flush(|bytes| {
                    #[cfg(test)]
                    let submitted = mod_tests::submission_snapshot(&bytes);
                    pty.send_input_nonblocking(bytes)?;
                    #[cfg(test)]
                    if let Some(bytes) = submitted {
                        // For a scoped test, a successful flush is real queue admission.
                        mod_tests::record_submission(pane_id, bytes);
                    }
                    Ok(())
                }) {
                    // When: flush returns error, the disconnected writer reports once because the pending slot is consumed.
                    Self::report_pty_input_rejection(
                        self.event_loop_proxy.as_ref(),
                        pane_id,
                        PtyInputSource::PointerMotion,
                        error,
                        pty.input_diagnostics(),
                    );
                }
                pending |= pane.pending_pointer_motion.len != 0;
            }
        }
        pending.then_some(now + Duration::from_millis(10))
    }

    pub(super) fn queue_pty_input(
        proxy: Option<&EventLoopProxy<UserEvent>>,
        pty: &sonicterm_io::pty::PtyHandle,
        pane_id: u64,
        source: PtyInputSource,
        bytes: Vec<u8>,
    ) -> bool {
        #[cfg(test)]
        let submitted = mod_tests::submission_snapshot(&bytes);
        // A script draft is typed without Enter and runs nothing, so it alone keeps the pane's
        // shell token trusted; every other source withdraws that trust.
        let send = match source {
            PtyInputSource::ScriptDraft => sonicterm_io::pty::PtyHandle::send_draft_nonblocking,
            _ => sonicterm_io::pty::PtyHandle::send_input_nonblocking,
        };
        let queued = send(pty, bytes);
        if let Err(error) = queued {
            // When: `queued` holds an error, report metadata rather than retaining or replaying the payload.
            Self::report_pty_input_rejection(
                proxy,
                pane_id,
                source,
                error,
                pty.input_diagnostics(),
            );
            return false;
        }
        #[cfg(test)]
        if let Some(bytes) = submitted {
            // For a scoped test, observe the standalone write only after admission.
            mod_tests::record_submission(pane_id, bytes);
        }
        true
    }

    fn report_pty_input_rejection(
        proxy: Option<&EventLoopProxy<UserEvent>>,
        pane_id: u64,
        source: PtyInputSource,
        error: sonicterm_io::pty::PtyInputError,
        diagnostics: sonicterm_io::pty::PtyInputDiagnostics,
    ) {
        let event = pty_input_rejected_event(pane_id, source, error, diagnostics);
        Self::deliver_pty_input_rejection(
            proxy.map(|proxy| |event| proxy.send_event(event).map_err(|closed| closed.0)),
            event,
        );
    }

    fn deliver_pty_input_rejection(
        send_event: Option<impl FnOnce(UserEvent) -> Result<(), UserEvent>>,
        event: UserEvent,
    ) {
        let event = match send_event {
            Some(send_event) => {
                // When: `send_event` exists, defer logging only after the event loop accepts ownership.
                match send_event(event) {
                    Ok(()) => {
                        // When: `send_event` succeeds, the event loop owns logging and current-window attribution.
                        return;
                    }
                    Err(event) => event,
                }
            }
            None => event,
        };
        if let UserEvent::PtyInputRejected {
            pane_id,
            source,
            rejected_bytes,
            reason,
            diagnostics,
        } = event
        {
            // Delivery failure preserves overload evidence without payload or stale window attribution.
            tracing::warn!(
                target: "sonicterm_app::app",
                pane_id,
                window_id = ?None::<WindowId>,
                ?source,
                rejected_bytes,
                %reason,
                observation = "concurrent",
                queued_messages = diagnostics.queued_messages,
                queued_bytes = diagnostics.queued_bytes,
                queue_capacity = diagnostics.queue_capacity,
                writer_phase = ?diagnostics.writer_phase,
                in_flight_bytes = diagnostics.in_flight_bytes,
                in_flight_millis = ?diagnostics.in_flight_millis,
                completed_messages = diagnostics.completed_messages,
                "terminal input was not queued"
            );
        }
    }
}

#[cfg(test)]
#[path = "input_dispatch_tests.rs"]
mod input_dispatch_tests;
