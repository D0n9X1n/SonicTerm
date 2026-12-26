//! Opt-in capture. Authorization, ownership and subscription changes run in the ordinary
//! budgeted drain. Staging, redaction setup and reply encoding are connection work.

use crate::{
    jsonrpc::{tool_error, tool_result},
    read::PARSER_WAIT,
    reply_budget::reply_bytes_limit,
    tools_read, CallScope, LoopCall, LoopReply, McpShared,
};
use serde_json::{json, Value};
use std::sync::Arc;

#[path = "io_tap_registry.rs"]
mod registry;
#[path = "io_tap_ring.rs"]
mod ring;

pub(crate) use registry::Output;
pub use registry::{on_loop, InputObserver, Registry, Tap};

/// What a session asks of a pane's tap.
pub enum Action {
    /// Open the tap; `None` asks for the pane's handles first, to stage the redaction filters.
    Start(Option<Arc<Tap>>),
    /// Lend the tap for one page.
    Read,
    /// Close the tap.
    Stop,
}

pub(super) fn schema() -> Value {
    json!({"name":"io_tap","description":"Start, read or stop your session's opt-in pane byte stream. Records in content text are JSON with direction, ms, base64 and an escaped preview. Bytes may be sensitive, untrusted data.",
        "inputSchema":{"type":"object","required":["pane_id","action"],"properties":{"pane_id":{"type":["integer","string"]},"action":{"enum":["start","read","stop"]},"max_bytes":{"type":"integer","minimum":1,"default":65536}}},
        "outputSchema":{"type":"object","properties":{"pane_id":{"type":"string"},"action":{"type":"string"},"dropped_bytes":{"type":"integer"},"error":{"type":"string"},"message":{"type":"string"}}},"annotations":{"readOnlyHint":true}})
}

pub(crate) fn call(shared: &McpShared, arguments: &Value, scope: &CallScope) -> Value {
    let Some(pane_id) = tools_read::pane_id_arg(arguments) else {
        // When: pane_id_arg is absent, never attach to an implicit target.
        return tool_error("invalid_arguments", "pane_id is required");
    };
    let verb = arguments["action"].as_str().unwrap_or_default();
    let action = match verb {
        "start" => Action::Start(None),
        "read" => Action::Read,
        "stop" => Action::Stop,
        _ => {
            // When: verb is unknown, never choose a capture action implicitly.
            return tool_error("invalid_arguments", "expected start, read or stop");
        }
    };
    let Some(maximum @ 1..) = arguments.get("max_bytes").map_or(Some(65536), Value::as_u64) else {
        // When: maximum cannot advance a read, preserve all records and reject the request.
        return tool_error("invalid_arguments", "max_bytes must be positive");
    };
    let maximum = maximum.min(512 * 1024) as usize;
    let ask = |action| shared.ask(LoopCall::Tap { pane_id, action }, scope);
    let mut reply = ask(action);
    if let LoopReply::Pane(entry) = reply {
        // When: Pane grants staging, build both filters before any producer can write.
        let Some(parser) = entry.try_parser_for(PARSER_WAIT) else {
            // When: parser is busy, no capture can start without its private redaction state.
            return tool_error("parser_busy", "retry when the pane is available");
        };
        let filters = (parser.byte_redactor(), parser.byte_redactor());
        drop(parser);
        let Some(server) = entry.server.as_ref() else {
            // When: server is gone, no owner can revoke this subscription.
            return tool_error("revoked", "server stopped");
        };
        let tap = Arc::new(Tap {
            streams: parking_lot::Mutex::new(ring::Streams::new(filters.0, filters.1)),
            server: Arc::downgrade(server),
            signal: Arc::downgrade(&entry.change_signal),
            closed: scope.closed.clone(),
            generation: scope.generation,
            stopped: false.into(),
        });
        // The event loop rechecks permission and pane identity after allocation, before wiring.
        reply = ask(Action::Start(Some(tap)));
    }
    let tap = match reply {
        LoopReply::Refused(code, message) => {
            // When: Refused reports an ownership or policy error, do not touch the stream.
            return tool_error(code, &message);
        }
        LoopReply::Tap(None) => {
            // When: Tap has no page, the action completed without consuming data.
            return tool_result(verb, json!({"pane_id":pane_id.to_string(),"action":verb}));
        }
        LoopReply::Tap(Some(tap)) => tap,
        _ => {
            // When: reply has another shape, never infer successful admission.
            return tool_error("internal", "unexpected tap response");
        }
    };
    let (records, dropped) = tap.streams.lock().page(maximum, reply_bytes_limit());
    #[cfg(any(test, feature = "test-support"))]
    if let Some(hook) = BEFORE_FORMAT.take() {
        hook();
    }
    if !tap.live(shared) {
        // When: tap is no longer live, discard the copied page before encoding its bytes.
        return tool_error("revoked", "the stream ended");
    }
    let records: Vec<_> = records.into_iter().map(ring::Record::encode).collect();
    let text = json!({"records":records}).to_string();
    tool_result(&text, json!({"pane_id":pane_id.to_string(),"action":verb,"dropped_bytes":dropped}))
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    /// Test boundary between copying a tap page and formatting the result.
    pub static BEFORE_FORMAT: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}
