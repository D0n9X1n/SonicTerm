//! `run_command` on the event loop: check the prompt, pin its region and write the command. The
//! server's worker then waits for the run to end.

use std::sync::atomic::Ordering;

use sonicterm_mcp_server::agents::Access;
use sonicterm_mcp_server::run::{check_prompt, RunStarted};
use sonicterm_mcp_server::PARSER_WAIT;
use sonicterm_mcp_server::{has_control_character, LoopReply, PaneEntry, Refusal};

use crate::app::input_dispatch::PtyInputSource;
use crate::app::App;

impl App {
    /// The loop side of `run_command`: reserve the pane, check the prompt, pin its region, write
    /// the command and record the typing count. Any refusal releases what it took and writes
    /// nothing.
    // Ordering: agent_run AcqRel swap is the single reservation point; agent_run Release frees a
    // refused start; run_typed_at SeqCst publishes the reset.
    pub(crate) fn mcp_run_start(
        &mut self,
        access: Access,
        pane_id: u64,
        command: &str,
    ) -> LoopReply {
        if has_control_character(command) {
            // When: `has_control_character` finds CR, LF, ESC or another control, nothing runs.
            return LoopReply::Refused(
                "invalid_command",
                "the command holds a control character".into(),
            );
        }
        if let Err(refusal) = self.authorize_control(access, pane_id, false) {
            // When: `authorize_control` refused the pane, nothing runs.
            return refusal.reply();
        }
        let Some(entry) = self.mcp_resolve_pane(pane_id) else {
            // When: the pane has no entry, it is gone.
            return Refusal::PaneGone.reply();
        };
        if entry.agent_run.swap(true, Ordering::AcqRel) {
            // When: `agent_run` was already set, another run owns the pane.
            return Refusal::Busy.reply();
        }
        // Typing from here on is measured against this run's C. The loop is the only writer of
        // pane input, so nothing is admitted between this reset and the command's write.
        entry.run_typed_at.store(0, Ordering::SeqCst);
        match self.pin_and_write(&entry, pane_id, command) {
            Ok(seq) => LoopReply::RunStarted(Box::new(RunStarted { entry, seq })),
            Err(refusal) => {
                // The start was refused, so the reservation is released.
                entry.agent_run.store(false, Ordering::Release);
                refusal.reply()
            }
        }
    }

    /// Check the prompt and pin its region under one parser lock, then queue the command and return
    /// the pinned `seq`. The pin is released when the write is refused.
    fn pin_and_write(
        &mut self,
        entry: &PaneEntry,
        pane_id: u64,
        command: &str,
    ) -> Result<u64, Refusal> {
        let (last_typing, queued) = self
            .pane_by_id(pane_id)
            .map(|pane| {
                let queued = pane.pty.as_ref().is_some_and(|pty| {
                    let diagnostics = pty.input_diagnostics();
                    diagnostics.queued_messages > 0 || diagnostics.in_flight_bytes > 0
                });
                (pane.last_input_at, queued)
            })
            .ok_or(Refusal::PaneGone)?;
        if queued {
            // When: input is `queued` or in flight, the shell has not consumed it yet.
            return Err(Refusal::InputBusy);
        }
        let seq = {
            // Bounded, so a parser the VT worker holds cannot stall the event loop: the start is
            // refused as `parser_busy` and the agent retries.
            let mut parser =
                crate::app::frame_counters::try_lock_parser_for(&entry.parser, PARSER_WAIT)
                    .ok_or(Refusal::ParserBusy)?;
            let seq = check_prompt(parser.grid(), last_typing)?;
            // This run holds the pane's reservation, so a pin still here is one an earlier run's
            // drop could not release without waiting.
            parser.grid_mut().unpin_run();
            if !parser.grid_mut().pin_run(seq) {
                // When: `pin_run` refused, another run is pinned on this screen.
                return Err(Refusal::Busy);
            }
            seq
        };
        let mut line = command.as_bytes().to_vec();
        line.push(b'\r');
        #[cfg(test)]
        let refused_write = AFTER_PIN.with_borrow(|hook| hook.as_ref().is_some_and(|hook| hook()));
        #[cfg(not(test))]
        let refused_write = false;
        let written = if refused_write {
            Err(crate::app::pane_target::TargetError::InputBusy)
        } else {
            // When: `refused_write` is false, the line is written to the pane.
            self.write_agent_input(pane_id, line, PtyInputSource::AgentRun)
        };
        if let Err(error) = written {
            // When: `written` is an `error`, nothing ran, so the run's pin is released.
            // A parser still busy keeps it; only this run's `seq` reads it, and the next start unpins.
            if let Some(mut parser) =
                crate::app::frame_counters::try_lock_parser_for(&entry.parser, PARSER_WAIT)
            {
                parser.grid_mut().unpin_run();
            }
            return Err(Refusal::from(error));
        }
        tracing::info!(target: "mcp", pane = pane_id, "agent run started");
        Ok(seq)
    }
}

#[cfg(test)]
thread_local! {
    /// A test's action once a start has pinned its run and before it writes; returning `true`
    /// refuses the write, to drive the cleanup branch.
    pub(crate) static AFTER_PIN: std::cell::RefCell<Option<Box<dyn Fn() -> bool>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
#[path = "run_bounded_lock_tests.rs"]
mod run_bounded_lock_tests;
