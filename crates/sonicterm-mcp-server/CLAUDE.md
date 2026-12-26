# sonicterm-mcp-server

## Purpose
The local MCP control server inside a running SonicTerm: the JSON-RPC protocol, the per-user
endpoint, connections and their sessions, permissions, tool definitions, bounded pane reads and
waits, and the inbox of work only the event loop may do. It knows nothing of windows, tabs,
rendering or winit. The App is its host: it drains the inbox, checks each request's scope against
live panes, does the work and answers.

## Key files
- `server.rs` - `McpShared` (inbox, generation, scopes, waiters, event sink), one connection's
  reader and call workers, `CallScope` and `LoopRequest`, `PaneEntry`, `start_listener`.
- `loop_call.rs` - the request and reply types that cross to the host, and `RequestClaim`, which
  decides once whether a request started or its asker gave up.
- `endpoint_unix.rs`, `endpoint_windows.rs` - the Unix socket and the named pipe with its
  discovery record.
- `jsonrpc.rs`, `dispatch.rs`, `tool_table.rs`, `tool_schemas.rs` - wire limits and errors, call
  logging and drain budget, the one list of tools, their schemas.
- `agents.rs`, `claims.rs`, `notices.rs` - sessions and scopes, resume tokens, connect and
  departure notices.
- `tools_read.rs`, `tools_control.rs` - the tool handlers; `read.rs`, `scan.rs`, `cells.rs`,
  `history.rs`, `inspect.rs`, `screenshot.rs`, `stream_scan.rs`, `stream_wait.rs`, `run.rs`,
  `reply_budget.rs` hold what they read, wait on and bound.
- `keys.rs`, `mouse.rs`, `resize.rs`, `actions.rs` - parsing of input tools into plain values; the
  App encodes and applies them.
- `io_tap.rs`, `io_tap_registry.rs`, `io_tap_ring.rs` - the opt-in byte tap.
- `pane_signal.rs` - `PaneSignal`, which the VT worker announces batches on and waits sleep on.
- `test_support.rs` - fixtures and private steps the App's tests share.

## Local gate
```bash
cargo test -p sonicterm-mcp-server
cargo clippy -p sonicterm-mcp-server --lib -- -D warnings
```
The end-to-end path against a real app is `python3 scripts/mcp-smoke.py`.

## Guardrails
- Never depend on `sonicterm-app`, `sonicterm-ui`, `sonicterm-gpu`, `wgpu` or `winit`. What the
  host must supply crosses as plain data, as a `PaneEntry` of shared handles, or through a small
  trait such as `inspect::ImageSource`.
- The server never feeds a pane's parser or writes its PTY; in a parser it only pins a run and arms
  the output tap. Every change a user can see is a `LoopCall` the host
  checks again when it runs; a disable, a downgrade or a disconnect revokes queued work.
- The server wakes the host only through the installed `EventSink`. With no sink, only
  `LoopEvent::RequestWaiting` counts as delivered, because a headless host drains the inbox itself.
- Parser locks here are tries or bounded waits (`PARSER_WAIT`), taken off the event loop, and an
  `EntryGuard` tells the host of a view it blocked once the lock is free.
- Every read, wait, reply and queue stays bounded; a reply never exceeds the bridge's 1 MiB line.
- Tool arguments, pane text, keys and tokens never reach a log; every line uses target `mcp`.
- Only what the App uses is `pub`. An item only the App's tests need, such as `CallScope` or a
  `PaneSignal` wait, goes through `test_support`,
  behind the `test-support` feature, which only the App's dev-dependencies enable. Check
  `cargo clippy -p sonicterm-mcp-server --lib` too: only that build has the feature off.
- `sonicterm-app`'s parser-lock and parser-write source scans also read this crate's sources; list
  a new `lock()` in `frame_counters_tests.rs` under `mcp-server/`.

## Cross-references
- Host side: `crates/sonicterm-app/src/app/mcp.rs` and `src/app/mcp/`.
- Client: `crates/sonicterm-mcp`, the stdio bridge agents start.
- Wiki: [MCP Server](../../wiki/MCP-Server.md) (enabling the server, scopes, tools) and
  [Platform Integration](../../wiki/Platform-Integration.md) (endpoints).
