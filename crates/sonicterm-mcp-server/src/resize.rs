//! `resize`: the schema, the requested size and the wait for the size the window took. The host
//! checks the size and asks the window for it once; only the connection waits.

use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sonicterm_grid::grid::MAX_GRID_AXIS;

use crate::{
    jsonrpc::{tool_error, tool_result},
    screenshot::Target,
    tools_read::pane_id_arg,
    CallScope, LoopCall, LoopReply, McpShared,
};

/// The requested inner size of a window, in one unit system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    /// Width and height in physical pixels.
    Pixels(u32, u32),
    /// Columns and rows of the window's one pane.
    Cells(u32, u32),
}

pub(super) fn schema() -> Value {
    json!({
        "name": "resize",
        "description": "Request a terminal window inner size in physical pixels or, for an unsplit tab, cells. Requires control of all panes.",
        "annotations": {"readOnlyHint": false, "destructiveHint": false},
        "inputSchema": {
            "type": "object",
            "allOf": [
                {"oneOf": [{"required": ["window_index"]}, {"required": ["pane_id"]}]},
                {"oneOf": [
                    {"required": ["width_px", "height_px"], "not": {"anyOf": [{"required": ["cols"]}, {"required": ["rows"]}]}},
                    {"required": ["cols", "rows"], "not": {"anyOf": [{"required": ["width_px"]}, {"required": ["height_px"]}]}}
                ]}
            ],
            "properties": {
                "pane_id": {"type": "string"}, "window_index": {"type": "integer", "minimum": 0},
                "width_px": {"type": "integer", "minimum": 200}, "height_px": {"type": "integer", "minimum": 100},
                "cols": {"type": "integer", "minimum": 20, "maximum": MAX_GRID_AXIS},
                "rows": {"type": "integer", "minimum": 5, "maximum": MAX_GRID_AXIS}
            }
        },
        "outputSchema": {"type": "object", "properties": {
            "pending": {"type": "boolean"}, "width_px": {"type": "integer"}, "height_px": {"type": "integer"},
            "error": {"type": "string"}, "message": {"type": "string"}
        }}
    })
}

/// The one complete pixel or cell pair in `args`; `None` when it is missing, mixed or out of range.
pub(crate) fn parse_size(args: &Value) -> Option<Size> {
    let number = |value: &Value| u32::try_from(value.as_u64()?).ok();
    match (args.get("width_px"), args.get("height_px"), args.get("cols"), args.get("rows")) {
        (Some(width), Some(height), None, None) => {
            Some(Size::Pixels(number(width)?, number(height)?))
        }
        (None, None, Some(cols), Some(rows)) => Some(Size::Cells(number(cols)?, number(rows)?)),
        _ => None,
    }
}

pub(crate) fn call(shared: &McpShared, args: &Value, scope: &CallScope) -> Value {
    let target = match (args.get("pane_id"), args.get("window_index")) {
        (Some(_), None) => pane_id_arg(args).map(Target::Pane),
        (None, Some(index)) => {
            index.as_u64().and_then(|number| usize::try_from(number).ok()).map(Target::Window)
        }
        _ => None,
    };
    let (Some(target), Some(size)) = (target, parse_size(args)) else {
        // When: target or size is ambiguous, reject the entire request before resolving window state.
        return tool_error(
            "invalid_arguments",
            "specify one window_index or pane_id and one complete pixel or cell pair",
        );
    };
    let deadline = Instant::now() + Duration::from_secs(2);
    let receiver = match shared.ask_until(LoopCall::Resize { target, size }, scope, deadline) {
        LoopReply::Resizing(receiver) => receiver,
        LoopReply::Refused(code, message) => {
            // When: Refused carries the window decision, preserve its stable code on the wire.
            return tool_error(code, &message);
        }
        _ => {
            // When: ask_until returned no resize receipt, never report a pending request.
            return tool_error("internal", "unexpected resize reply");
        }
    };
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let reply = receiver.recv_timeout(remaining.min(Duration::from_millis(100)));
        if scope.revoked(shared) {
            // When: scope changed while waiting, the native response is no longer authorized.
            return tool_error("revoked", "the connection or its permissions changed");
        }
        match reply {
            Ok(actual) => {
                // When: actual is available, return the applied physical extent rather than the requested grid.
                return tool_result(
                    "Resized window",
                    json!({"pending":false,"width_px":actual.width,"height_px":actual.height}),
                );
            }
            Err(_) if Instant::now() >= deadline => {
                // When: deadline passes after submission, leave the request pending rather than fabricating a size.
                return tool_result("Resize pending", json!({"pending":true}));
            }
            Err(RecvTimeoutError::Disconnected) => {
                // When: Disconnected before the deadline means no window can confirm this resize.
                return tool_error("window_gone", "window unavailable");
            }
            Err(RecvTimeoutError::Timeout) => {
                // When: Timeout is only a short interval, recheck permission and the original deadline.
                continue;
            }
        }
    }
}
