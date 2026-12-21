//! The connection reader lists tools and the worker dispatches them from one extension table.

use serde_json::{json, Value};

use super::jsonrpc::tool_error;
use super::tools_read::{
    command_history_tool, list_panes, read_pane_tool, search_pane_tool, wait_for,
};
use super::{CallScope, Caller, McpShared};

struct Tool {
    name: &'static str,
    schema: fn() -> Value,
    call: fn(&McpShared, &Value, &CallScope) -> Value,
}

impl Tool {
    const fn new(
        name: &'static str,
        schema: fn() -> Value,
        call: fn(&McpShared, &Value, &CallScope) -> Value,
    ) -> Self {
        Self { name, schema, call }
    }
}

// One registration supplies the name for both listing and dispatch. Schema builders need
// not run on a call, and listing never invokes a connection or event-loop handler.
const EXTRA_TOOLS: &[Tool] = &[
    Tool::new("screenshot", super::screenshot::schema, super::screenshot::call),
    Tool::new("io_tap", super::io_tap::schema, super::io_tap::call),
    Tool::new("read_cells", super::cells::schema, super::cells::call),
    Tool::new("inspect_pane", super::inspect::schema, super::inspect::call),
    Tool::new("send_mouse", super::mouse::schema, super::mouse::call),
    Tool::new("resize", super::resize::schema, super::resize::call),
    Tool::new("list_actions", super::actions::list_schema, super::actions::list_call),
    Tool::new("run_action", super::actions::run_schema, super::actions::run_call),
];

/// List the built-in schemas in wire order, then each registered extension once.
pub(super) fn tool_list() -> Value {
    let mut tools = super::tool_schemas::read_tools();
    tools.extend(super::tools_control::control_tools());
    tools.extend(EXTRA_TOOLS.iter().map(|tool| {
        let mut schema = (tool.schema)();
        schema["name"] = Value::from(tool.name);
        schema
    }));
    json!({"tools": tools})
}

/// Run a call on its connection worker and check revocation again before releasing any result.
pub(super) fn call(
    shared: &McpShared,
    caller: &Caller,
    params: &Value,
    scope: &CallScope,
) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let empty = json!({});
    let arguments = params.get("arguments").unwrap_or(&empty);
    let result = match name {
        "list_panes" => list_panes(shared, caller, scope, arguments["include_memory"] == true),
        "read_pane" => read_pane_tool(shared, arguments, scope),
        "wait_for" => wait_for(shared, arguments, scope),
        "search_pane" => search_pane_tool(shared, arguments, scope),
        "command_history" => command_history_tool(shared, arguments, scope),
        other => EXTRA_TOOLS
            .iter()
            .find(|tool| tool.name == other)
            .map(|tool| (tool.call)(shared, arguments, scope))
            .or_else(|| super::tools_control::call(shared, other, arguments, scope))
            .unwrap_or_else(|| tool_error("unknown_tool", &format!("no tool named {other:?}"))),
    };
    if scope.revoked(shared) {
        // When: scope was revoked during work, neither text nor captured pixels may escape.
        return tool_error("revoked", "the server was disabled or changed during the call");
    }
    result
}

#[cfg(test)]
#[path = "tool_table_tests.rs"]
mod tool_table_tests;
