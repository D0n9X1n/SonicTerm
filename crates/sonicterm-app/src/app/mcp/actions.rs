//! The only palette commands available to an agent are explicit, pane-local scrolls.

use super::{
    agents::Access,
    jsonrpc::{tool_error, tool_result},
    tools_read::pane_id_arg,
    CallScope, LoopCall, LoopReply, McpShared,
};
use crate::app::App;
use serde_json::{json, Value};
use sonicterm_cfg::keymap::{Action, ScrollAction};
use sonicterm_ui::command_palette::action_display_name;

const SCROLLS: [ScrollAction; 6] = [
    ScrollAction::LineUp,
    ScrollAction::LineDown,
    ScrollAction::PageUp,
    ScrollAction::PageDown,
    ScrollAction::ToTop,
    ScrollAction::ToBottom,
];

fn name(scroll: ScrollAction) -> String {
    action_display_name(&Action::Scroll(scroll))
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

pub(super) fn run_call(shared: &McpShared, args: &Value, scope: &CallScope) -> Value {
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

pub(super) fn run(app: &mut App, access: Access, pane_id: u64, action: ScrollAction) -> LoopReply {
    if let Err(reason) = app.authorize_control(access, pane_id, false) {
        // When: authorize_control refuses the pane, do not reveal its active state.
        return reason.reply();
    }
    let Some(slot) = app.registry.locate_pane(pane_id) else {
        // When: locate_pane cannot resolve a live leaf, no cached focus can substitute for it.
        return super::control_loop::Refusal::PaneGone.reply();
    };
    let window = &app.registry.windows[&slot.window_id];
    if window.role.is_report() {
        // When: the window role is a report, its navigation is not agent input.
        return super::control_loop::Refusal::PaneGone.reply();
    }
    if window.tabs.active_index() != slot.tab_index
        || window.tab_states[slot.tab_index].active_pane != pane_id
    {
        // When: the active tab or active_pane differs, explicit source dispatch would scroll a different terminal.
        return LoopReply::Refused("not_active", "use focus_pane first".into());
    }
    if !app.run_action_for_window(&Action::Scroll(action), slot.window_id) {
        // When: run_action_for_window cannot handle the source window, no scroll was applied.
        return super::control_loop::Refusal::Unavailable.reply();
    }
    LoopReply::ActionRan
}

#[cfg(test)]
#[path = "actions_tests.rs"]
mod actions_tests;
