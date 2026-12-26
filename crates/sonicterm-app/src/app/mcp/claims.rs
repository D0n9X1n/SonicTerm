//! `claim_panes` on the event loop: check the tokens and move the closed session's panes in one
//! step, and forget closed sessions that own no pane any more.

use std::collections::HashSet;

use sonicterm_cfg::config::McpControl;
use sonicterm_mcp_server::agents::{Access, AgentSessionId, PaneOwner};
use sonicterm_mcp_server::claims::{ClaimRefusal, ResumeRegistry, ResumeToken};
use sonicterm_mcp_server::{LoopReply, Refusal};

use crate::app::App;

impl App {
    /// `claim_panes` on the loop: with control on, move every pane the session holding `resume`
    /// created to the caller, whose `own` token proves it received that token, and delete the
    /// source's token in the same step. READONLY does not refuse it: ownership moves, no pane is
    /// written, and READONLY still refuses every later write.
    pub(crate) fn mcp_claim_panes(
        &mut self,
        registry: &ResumeRegistry,
        access: Access,
        resume: &ResumeToken,
        own: &ResumeToken,
    ) -> LoopReply {
        if access.control == McpControl::Off {
            // When: `control` is `Off`, ownership never moves.
            return Refusal::ControlOff.reply();
        }
        let source = match registry.take(access.session, resume, own) {
            Ok(source) => source,
            Err(ClaimRefusal::NotFound) => {
                // When: `take` found no `NotFound` match, the reply reveals nothing more.
                return LoopReply::Refused(
                    "not_found",
                    "no closed session holds that token".into(),
                );
            }
            Err(ClaimRefusal::SessionLive) => {
                // When: `take` says `SessionLive`, the claim is refused at once, never waited on.
                return LoopReply::Refused(
                    "session_live",
                    "that session is still connected or finishing a call".into(),
                );
            }
        };
        let mut claimed = 0;
        for window in self.registry.windows.values_mut() {
            for pane in window.panes.values_mut() {
                if pane.creator == PaneOwner::Agent(source) {
                    pane.creator = PaneOwner::Agent(access.session);
                    claimed += 1;
                }
            }
        }
        self.prune_resume_tokens(registry);
        tracing::info!(target: "mcp", panes = claimed, "agent claimed panes");
        LoopReply::Claimed(claimed)
    }
}

impl App {
    /// Forget every closed session that no longer owns a pane, so the registry holds only live
    /// sessions and closed ones a claim could still move panes from. Runs after each claim and on
    /// every retention pass, so a session's record goes at most one interval after its last pane.
    pub(crate) fn prune_resume_tokens(&self, registry: &ResumeRegistry) {
        let owners: HashSet<AgentSessionId> = self
            .registry
            .windows
            .values()
            .flat_map(|window| window.panes.values())
            .filter_map(|pane| match pane.creator {
                PaneOwner::Agent(session) => Some(session),
                PaneOwner::User => None,
            })
            .collect();
        registry.prune(&owners);
    }
}

#[cfg(test)]
#[path = "claims_tests.rs"]
mod claims_tests;
