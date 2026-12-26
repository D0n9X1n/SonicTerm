//! The only palette commands available to an agent are explicit, pane-local scrolls.

use crate::{
    jsonrpc::{tool_error, tool_result},
    tools_read::pane_id_arg,
    CallScope, LoopCall, LoopReply, McpShared,
};
use serde_json::{json, Value};
use sonicterm_types::ScrollAction;

const SCROLLS: [ScrollAction; 6] = [
    ScrollAction::LineUp,
    ScrollAction::LineDown,
    ScrollAction::PageUp,
    ScrollAction::PageDown,
    ScrollAction::ToTop,
    ScrollAction::ToBottom,
];

/// The palette's display name for `scroll`, which is how `run_action` names it.
fn name(scroll: ScrollAction) -> String {
    format!("Scroll({})", scroll.name())
}

pub(super) fn list_schema() -> Value {
    json!({
        "name": "list_actions",
        "description": "List the scroll actions allowed by run_action. No pane is required.",
        "annotations": {"readOnlyHint": true, "destructiveHint": false},
        "inputSchema": {"type": "object", "properties": {}},
        "outputSchema": {"type": "object", "properties": {
            "actions": {"type": "array", "items": {"type": "string"}},
            "error": {"type": "string"}, "message": {"type": "string"}
        }}
    })
}

pub(super) fn list_call(shared: &McpShared, _: &Value, scope: &CallScope) -> Value {
    if scope.revoked(shared) {
        // When: scope is revoked, even static discovery cannot return a successful result.
        return tool_error("revoked", "the connection or its permissions changed");
    }
    tool_result("Allowed scroll actions", json!({"actions":SCROLLS.map(name)}))
}

pub(super) fn run_schema() -> Value {
    json!({
        "name": "run_action",
        "description": "Scroll the active pane of its window. Use focus_pane first for an inactive pane.",
        "annotations": {"readOnlyHint": false, "destructiveHint": false},
        "inputSchema": {"type": "object", "required": ["pane_id", "action"], "properties": {
            "pane_id": {"type": "string"}, "action": {"enum": SCROLLS.map(name)}
        }},
        "outputSchema": {"type": "object", "properties": {
            "action": {"type": "string"}, "error": {"type": "string"}, "message": {"type": "string"}
        }}
    })
}

pub(crate) fn run_call(shared: &McpShared, args: &Value, scope: &CallScope) -> Value {
    let (Some(pane_id), Some(requested)) = (pane_id_arg(args), args["action"].as_str()) else {
        // When: pane_id or the action string is missing, the worker has no unambiguous request.
        return tool_error("invalid_arguments", "provide pane_id and an action string");
    };
    let Some(action) = SCROLLS.into_iter().find(|scroll| name(*scroll) == requested) else {
        // When: SCROLLS excludes the requested action, do not parse arbitrary keymap commands or echo unbounded input.
        return tool_error("not_allowed", "choose a scroll action from list_actions");
    };
    match shared.ask(LoopCall::RunAction { pane_id, action }, scope) {
        LoopReply::ActionRan => tool_result("Scrolled pane", json!({"action":requested})),
        LoopReply::Refused(code, message) => tool_error(code, &message),
        _ => tool_error("internal", "unexpected action reply"),
    }
}
