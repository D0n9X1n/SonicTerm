//! The App's side of the MCP control server: what only the event loop may do.
//!
//! The server itself, its endpoint, connections, tools and pane reads, is the
//! `sonicterm-mcp-server` crate. Here the App starts and stops it, drains its inbox, checks each
//! request's scope against live panes, and does the work: typing, pointer input, resizes, new and
//! closed panes, captures. A request is rechecked when it runs, so a disable, a downgrade or a
//! disconnect drops queued work.

#[path = "mcp/actions.rs"]
mod actions;
#[path = "mcp/agent_notices.rs"]
mod agent_notices;
#[path = "mcp/capture_loop.rs"]
pub(in crate::app) mod capture_loop;
#[path = "mcp/claims.rs"]
mod claims;
#[path = "mcp/control_loop.rs"]
mod control_loop;
#[path = "mcp/control_loop_ui.rs"]
mod control_loop_ui;
#[path = "mcp/inspect.rs"]
mod inspect;
#[path = "mcp/io_tap.rs"]
mod io_tap;
#[path = "mcp/keys.rs"]
pub(in crate::app) mod keys;
#[path = "mcp/lifecycle.rs"]
mod lifecycle;
#[path = "mcp/mouse.rs"]
pub(in crate::app) mod mouse;
#[path = "mcp/resize.rs"]
pub(in crate::app) mod resize;
#[path = "mcp/run.rs"]
mod run;

pub(crate) use lifecycle::McpServer;
pub(crate) use sonicterm_mcp_server::agents;

#[cfg(test)]
#[path = "mcp_input_tests.rs"]
mod input_tests;
#[cfg(test)]
#[path = "mcp_cells_tests.rs"]
mod mcp_cells_tests;
#[cfg(test)]
#[path = "mcp_isolation_tests.rs"]
mod mcp_isolation_tests;
#[cfg(test)]
#[path = "mcp_read_scope_tests.rs"]
mod mcp_read_scope_tests;
#[cfg(test)]
#[path = "mcp_stream_wait_tests.rs"]
mod mcp_stream_wait_tests;
#[cfg(test)]
#[path = "mcp_tools_read_wake_tests.rs"]
mod mcp_tools_read_wake_tests;
