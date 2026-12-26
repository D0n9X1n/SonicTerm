//! Exercise the production connection rather than a hand-built list of schemas.

use std::collections::HashSet;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use serde_json::json;
use sonicterm_cfg::config::McpControl;

use crate::server::{spawn_connection, Caller};
use crate::test_support::{call, connection, fake_loop, test_entry, tool};
use crate::{tools_read, CallScope, McpShared};

// The reader and the worker must use the same extension point, not duplicate the name match.
#[test]
fn screenshot_spec_table_owns_listing_and_dispatch() {
    let server = include_str!("server.rs");
    let reads = include_str!("tools_read.rs");
    let table = include_str!("tool_table.rs");
    assert!(server.contains("tool_table::tool_list("));
    assert!(server.contains("tool_table::call("));
    assert!(!reads.contains("match name {"));
    assert_eq!(table.matches("\"screenshot\"").count(), 1, "one registration supplies both paths");
}

// All existing schemas retain their relative order, and every extension is advertised once.
#[test]
fn screenshot_spec_table_preserves_existing_tools_and_adds_one_read_schema() {
    let shared = McpShared::new(McpControl::Off, None);
    let (mut client, transport) = connection();
    spawn_connection(&shared, transport);
    client.send(&call(1, "tools/list", json!({})));
    let reply = client.reply();
    shared.stop();
    let tools = reply["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = tools.iter().map(|item| item["name"].as_str().unwrap()).collect();
    assert_eq!(names.iter().collect::<HashSet<_>>().len(), names.len());
    let existing = [
        "list_panes",
        "read_pane",
        "wait_for",
        "search_pane",
        "command_history",
        "create_pane",
        "send_text",
        "send_keys",
        "run_command",
        "close_pane",
        "session_token",
        "claim_panes",
        "focus_pane",
        "set_title",
        "notify",
    ];
    assert_eq!(
        names.into_iter().filter(|name| existing.contains(name)).collect::<Vec<_>>(),
        existing
    );
    let shot = tools.iter().find(|item| item["name"] == "screenshot").expect("screenshot schema");
    assert_eq!(shot["annotations"]["readOnlyHint"], true);
    let input = &shot["inputSchema"];
    let properties = &input["properties"];
    assert_eq!(properties["pane_id"]["type"], "string");
    assert_eq!(properties["window_index"]["type"], "integer");
    assert_eq!(properties["window_index"]["minimum"], 0);
    assert_eq!(properties["max_side"]["type"], "integer");
    assert_eq!(properties["max_side"]["default"], 1600);
    assert_eq!(properties["max_side"]["minimum"], 256);
    assert_eq!(properties["max_side"]["maximum"], 4096);
    let targets = input["oneOf"].as_array().expect("exactly one target");
    assert_eq!(targets.len(), 2);
    for target in ["pane_id", "window_index"] {
        assert!(targets.iter().any(|branch| branch["required"] == json!([target])));
    }
    for field in ["width", "height", "error", "message"] {
        assert!(shot["outputSchema"]["properties"][field].is_object(), "{field}");
    }
}

// A real connection still reaches a read, a control validator and the unknown-tool refusal.
#[test]
fn screenshot_spec_table_keeps_legacy_worker_routes() {
    let shared = McpShared::new(McpControl::Agent, None);
    let looper = fake_loop(&shared, test_entry(8, 2, 0));
    let (mut client, transport) = connection();
    spawn_connection(&shared, transport);
    client.send(&tool(1, "read_pane", json!({"pane_id":"7"})));
    let read = client.reply();
    client.send(&tool(2, "send_keys", json!({})));
    let control = client.reply();
    client.send(&tool(3, "does_not_exist", json!({})));
    let unknown = client.reply();
    shared.stop();
    looper.join().unwrap();
    assert_eq!(read["result"]["isError"], false);
    assert_eq!(control["result"]["structuredContent"]["error"], "invalid_arguments");
    assert_eq!(unknown["result"]["structuredContent"]["error"], "unknown_tool");
}

// Revocation supersedes even a local dispatch result, including errors and control replies.
#[test]
fn screenshot_spec_table_revokes_every_route() {
    let shared = McpShared::new(McpControl::Agent, None);
    let scope = CallScope::admit(&shared, &Arc::new(AtomicBool::new(false)));
    shared.set_control(McpControl::Off);
    for name in ["read_pane", "session_token", "unknown", "screenshot"] {
        let reply = tools_read::call(&shared, &Caller::default(), &json!({"name":name}), &scope);
        assert_eq!(reply["structuredContent"]["error"], "revoked", "{name}");
    }
}

/// A tool declaration must publish typed arguments and leave room for the standard refusal.
#[test]
fn read_tools_declare_matching_schemas() {
    for (name, schema, fields) in [
        ("io_tap", crate::io_tap::schema(), &["pane_id", "action", "max_bytes"][..]),
        ("read_cells", crate::cells::schema(), &["pane_id", "first_row", "rows", "mode"][..]),
        ("inspect_pane", crate::inspect::schema(), &["pane_id"][..]),
    ] {
        assert_eq!(schema["name"], name);
        assert_eq!(schema["annotations"]["readOnlyHint"], true);
        for field in fields {
            assert!(schema["inputSchema"]["properties"][*field].is_object(), "{name}.{field}");
        }
        assert_eq!(schema["outputSchema"]["properties"]["error"]["type"], "string");
    }
    let schema = crate::io_tap::schema();
    assert_eq!(schema["inputSchema"]["properties"]["max_bytes"]["default"], 65536);
}
