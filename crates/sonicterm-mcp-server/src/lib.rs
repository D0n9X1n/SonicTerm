//! The local MCP control server: agents connect to it through the `sonicterm-mcp` bridge, read
//! panes and drive the ones they may control.
//!
//! This crate owns the protocol, the per-user endpoint, connections and their sessions, the tool
//! definitions, bounded pane reads and waits, and the inbox of work only the event loop may do. It
//! knows nothing of windows, tabs, rendering or the event loop itself: the host drains
//! [`McpShared::take_requests`], answers each [`LoopRequest`], and installs an [`EventSink`] that
//! wakes it. The host hands a pane over as a [`PaneEntry`] of shared handles, so reads never wait
//! for the event loop.

#![deny(missing_docs)]
#![warn(clippy::min_ident_chars)]

pub mod actions;
pub mod agents;
mod cells;
pub mod claims;
pub mod dispatch;
#[cfg(unix)]
mod endpoint_unix;
#[cfg(windows)]
mod endpoint_windows;
pub mod inspect;
pub mod io_tap;
mod jsonrpc;
pub mod keys;
mod loop_call;
pub mod mouse;
mod notices;
mod pane_signal;
mod read;
mod refusal;
mod reply_budget;
pub mod resize;
pub mod run;
mod scan;
pub mod screenshot;
mod server;
mod stream_scan;
mod stream_wait;
mod tool_schemas;
mod tool_table;
mod tools_control;
mod tools_read;

pub use loop_call::{
    AgentLaunch, CreatedPane, LaunchOutcome, LoopCall, LoopReply, PixelSize, Placement,
    RequestClaim,
};
pub use notices::NoticeSlot;
pub use pane_signal::PaneSignal;
pub use read::PARSER_WAIT;
pub use refusal::{has_control_character, Refusal};
pub(crate) use server::CallScope;
pub use server::{
    start_listener, EndpointGuard, EventSink, LoopEvent, LoopRequest, McpShared, PaneEntry,
    PaneMetadata, TabTitle,
};

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
