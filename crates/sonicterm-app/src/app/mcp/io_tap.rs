//! `io_tap` on the event loop: the pane's own handles for the server's tap rules.

use sonicterm_mcp_server::io_tap::{on_loop, Action};
use sonicterm_mcp_server::{LoopReply, LoopRequest, McpShared, PaneEntry};

use crate::app::App;

/// Apply `action` to `entry`'s tap under the running config, subscribing a new tap to the pane's
/// PTY input.
pub(super) fn apply(
    app: &App,
    shared: &McpShared,
    request: &LoopRequest,
    entry: PaneEntry,
    action: &Action,
) -> LoopReply {
    let pane = app.registry.pane(entry.pane_id).expect("resolved pane");
    on_loop(shared, request, entry, action, app.config.mcp.io_tap, |observe| {
        pane.pty.as_ref().map(|pty| pty.observe_admissions(observe))
    })
}

#[cfg(test)]
#[path = "io_tap_tests.rs"]
mod io_tap_tests;

#[cfg(test)]
#[path = "io_tap_fixture_tests.rs"]
pub mod fixture;
