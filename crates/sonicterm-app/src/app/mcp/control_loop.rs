//! The event-loop side of the control tools: scope checks, and the pane mutations only the loop
//! may make. Each call rechecks scope when it runs, not only when it was queued.

use std::sync::atomic::Ordering;

use sonicterm_cfg::config::{McpControl, McpCreateAnchor};
use sonicterm_mcp_server::agents::Access;
use sonicterm_mcp_server::{AgentLaunch, LoopReply, Placement, Refusal, PARSER_WAIT};
use sonicterm_vt::vt::Parser;

use crate::app::input_dispatch::{wrap_paste, PtyInputSource};
use crate::app::keyboard_protocol::KeyboardSnapshot;
use crate::app::pane_target::TargetError;
use crate::app::App;

impl From<TargetError> for Refusal {
    fn from(error: TargetError) -> Self {
        match error {
            TargetError::PaneGone => Self::PaneGone,
            TargetError::ReadOnly => Self::ReadOnly,
            TargetError::InputBusy => Self::InputBusy,
            TargetError::Unavailable => Self::Unavailable,
        }
    }
}

impl App {
    /// Whether an agent with `access` may act on `pane_id`. `anchor_only` is `create_pane`'s
    /// anchor, which never has its input touched: under `create_anchor = "any"` any pane passes,
    /// under `"agent"` only one the session may control.
    pub(crate) fn authorize_control(
        &self,
        access: Access,
        pane_id: u64,
        anchor_only: bool,
    ) -> Result<(), Refusal> {
        let control = access.control;
        if control == McpControl::Off {
            // When: `control` is `Off`, every control tool is refused.
            return Err(Refusal::ControlOff);
        }
        let Some(pane) = self.pane_by_id(pane_id) else {
            // When: no window holds `pane_id`, there is nothing to act on.
            return Err(Refusal::PaneGone);
        };
        if self.pane_window_read_only(pane_id) {
            // When: `pane_window_read_only` holds, READONLY refuses every agent action.
            return Err(Refusal::ReadOnly);
        }
        let any_anchor = anchor_only && access.create_anchor == McpCreateAnchor::Any;
        if control != McpControl::Agent || any_anchor || access.reaches(pane.creator) {
            // When: `control` is `Any`, an `any_anchor` is asked for, or `reaches` covers the creator.
            return Ok(());
        }
        if pane.creator.is_agent() {
            // When: the `creator` is another agent session, `isolation = "session"` refuses it.
            return Err(Refusal::OtherSession);
        }
        Err(Refusal::OutOfScope)
    }

    /// `create_pane` on the loop.
    pub(crate) fn mcp_create_pane(
        &mut self,
        access: Access,
        anchor: u64,
        placement: Placement,
        launch: AgentLaunch,
    ) -> LoopReply {
        if let Err(refusal) = self.authorize_control(access, anchor, true) {
            // When: `authorize_control` refused the anchor, no pane is created.
            return refusal.reply();
        }
        match self.create_pane_for(anchor, placement, launch, access.session) {
            Ok(created) => LoopReply::Created(created),
            Err(error) => Refusal::from(error).reply(),
        }
    }

    /// `send_text` on the loop: bracketed-paste-wrapped when the pane asked for it, then a `\r`
    /// when `submit` is set. Text holding a paste guard is refused for a pane that asked.
    pub(crate) fn mcp_send_text(
        &mut self,
        access: Access,
        pane_id: u64,
        text: &str,
        submit: bool,
    ) -> LoopReply {
        if let Err(refusal) = self.authorize_writable(access, pane_id) {
            // When: `authorize_writable` refused the pane, nothing is written.
            return refusal.reply();
        }
        let bracketed = match self.read_parser_modes(pane_id, Parser::bracketed_paste_enabled) {
            Ok(bracketed) => bracketed,
            Err(refusal) => {
                // When: `read_parser_modes` returned a `refusal`, nothing is written.
                return refusal.reply();
            }
        };
        let mut bytes = match wrap_paste(text, bracketed) {
            Ok(bytes) => bytes,
            Err(refusal) => {
                // When: wrap_paste refuses text that would end its own paste, nothing is written; the
                // reason names the rule and never quotes the text.
                return LoopReply::Refused("invalid_arguments", format!("{refusal:?}"));
            }
        };
        if submit {
            bytes.push(b'\r');
        }
        self.mcp_write(pane_id, bytes)
    }

    /// `send_keys` on the loop: the pane's keyboard modes are read under its parser lock right
    /// before encoding.
    pub(crate) fn mcp_send_keys(
        &mut self,
        access: Access,
        pane_id: u64,
        keys: &[sonicterm_mcp_server::keys::KeySpec],
    ) -> LoopReply {
        if let Err(refusal) = self.authorize_writable(access, pane_id) {
            // When: `authorize_writable` refused the pane, nothing is written.
            return refusal.reply();
        }
        let snapshot = match self.read_parser_modes(pane_id, Parser::keyboard_input_snapshot) {
            Ok(bits) => KeyboardSnapshot::from_bits(bits),
            Err(refusal) => {
                // When: `read_parser_modes` returned a `refusal`, nothing is written.
                return refusal.reply();
            }
        };
        match super::keys::encode_keys(keys, snapshot, cfg!(windows)) {
            Ok(bytes) => self.mcp_write(pane_id, bytes),
            Err(error) => LoopReply::Refused("invalid_arguments", format!("{error:?}")),
        }
    }

    /// Read one of the pane's input modes under its parser lock. The wait is bounded, so a parser its
    /// VT worker holds cannot stall the event loop: the write is refused and the agent retries.
    fn read_parser_modes<Modes>(
        &self,
        pane_id: u64,
        read: impl FnOnce(&Parser) -> Modes,
    ) -> Result<Modes, Refusal> {
        let pane = self.pane_by_id(pane_id).ok_or(Refusal::PaneGone)?;
        crate::app::frame_counters::try_lock_parser_for(&pane.parser, PARSER_WAIT)
            .map(|parser| read(&parser))
            .ok_or(Refusal::ParserBusy)
    }

    /// Scope, then the pane's run reservation: an agent run on the pane refuses every other
    /// agent write.
    // Ordering: agent_run Acquire pairs with the run's AcqRel swap and Release clear.
    pub(super) fn authorize_writable(&self, access: Access, pane_id: u64) -> Result<(), Refusal> {
        self.authorize_control(access, pane_id, false)?;
        let running = self
            .registry
            .windows
            .values()
            .find_map(|window| window.panes.get(&pane_id))
            .is_some_and(|pane| pane.agent_run.load(Ordering::Acquire));
        if running {
            // When: an agent run owns the pane (`running`), other agent writes are refused.
            return Err(Refusal::Busy);
        }
        Ok(())
    }

    /// Queue `bytes` as agent typing and report how many were written.
    fn mcp_write(&mut self, pane_id: u64, bytes: Vec<u8>) -> LoopReply {
        match self.write_agent_input(pane_id, bytes, PtyInputSource::Agent) {
            Ok(written) => {
                // This thread's own admission ordinal, so another producer's later write cannot
                // stand in for this one.
                let receipt =
                    self.registry.pane(pane_id).and_then(|pane| pane.pty.as_ref()).map(|pty| {
                        let probe = pty.delivery_probe();
                        (sonicterm_io::pty::last_admitted_ticket(), probe)
                    });
                LoopReply::Written(written, receipt)
            }
            Err(error) => Refusal::from(error).reply(),
        }
    }

    /// `close_pane` on the loop: one of several leaves closes alone, a sole leaf closes its tab
    /// (reaping an emptied child window), and the main window's last tab is refused.
    pub(crate) fn mcp_close_pane(&mut self, access: Access, pane_id: u64) -> LoopReply {
        if let Err(refusal) = self.authorize_control(access, pane_id, false) {
            // When: `authorize_control` refused the pane, nothing closes.
            return refusal.reply();
        }
        let Some(location) = self.locate_pane(pane_id) else {
            // When: `locate_pane` finds no tab for the pane, nothing closes.
            return Refusal::PaneGone.reply();
        };
        let Some(window) = self.registry.windows.get(&location.window_id) else {
            // When: the pane's window is gone, nothing closes.
            return Refusal::PaneGone.reply();
        };
        let leaves =
            window.tab_states.get(location.tab_index).map_or(0, |tab| tab.tree.leaf_count());
        let last_tab = location.is_main && window.tab_states.len() == 1 && leaves == 1;
        if last_tab {
            // When: it is the main window's `last_tab`, closing it would quit SonicTerm.
            return Refusal::LastTab.reply();
        }
        if leaves > 1 {
            self.close_pty_pane(pane_id);
        } else if location.is_main {
            // When: the sole leaf `is_main`, its tab closes and an emptied main window is reaped.
            self.close_tab_at(location.tab_index);
            self.reap_empty_main_window_after_close();
        } else {
            // When: neither several `leaves` nor `is_main`, the child's tab closes and an emptied
            // child window reaps itself.
            self.close_tab_at_in_child(location.window_id, location.tab_index);
        }
        tracing::info!(target: "mcp", pane = pane_id, "agent closed pane");
        LoopReply::Closed
    }
}

#[cfg(test)]
#[path = "control_loop_tests.rs"]
mod control_loop_tests;

#[cfg(test)]
#[path = "control_loop_boundary_tests.rs"]
mod control_loop_boundary_tests;
