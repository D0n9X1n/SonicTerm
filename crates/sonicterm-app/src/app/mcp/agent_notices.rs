//! When a departed agent reaches the user: only while its session still owns panes when the event
//! loop handles the departure, and never for a disconnect the user made from the Agents page,
//! which shows its own confirmation. The server decides what is announced and queues it.

use sonicterm_mcp_server::agents::{AgentSessionId, PaneOwner};

use crate::app::App;

impl App {
    /// A departed session's notice on the loop: shown only when it still owns panes now, so a
    /// probe, an agent that created none, or one whose panes a reconnect already claimed is silent.
    pub(crate) fn mcp_agent_left(&mut self, session: AgentSessionId, client: Option<&str>) {
        let owned = self
            .registry
            .windows
            .values()
            .flat_map(|window| window.panes.values())
            .filter(|pane| pane.creator == PaneOwner::Agent(session))
            .count();
        if owned == 0 {
            // When: the session `owned` no pane, its departure leaves nothing behind to report.
            return;
        }
        let name = client.unwrap_or("unknown");
        self.show_notification_for_kind(
            self.frontmost_kind(),
            sonicterm_ui::overlays::NotificationLevel::Info,
            format!("Agent disconnected: {name}; {owned} pane(s) left without an agent"),
        );
    }
}

#[cfg(test)]
#[path = "agent_notices_tests.rs"]
mod agent_notices_tests;
