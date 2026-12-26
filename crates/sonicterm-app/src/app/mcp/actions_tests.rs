use serde_json::json;
use sonicterm_cfg::config::{McpControl, McpRead};
use sonicterm_cfg::keymap::Action;
use sonicterm_mcp_server::test_support::actions::{list_call, list_schema, run_call, run_schema};
use sonicterm_mcp_server::test_support::{ScopeInternals, SharedInternals};
use sonicterm_ui::command_palette::{action_display_name, all_actions};

use crate::app::mcp::agents::PaneOwner;
use crate::app::mcp::input_tests::{bounded, invalid_arguments, refused, Fixture};

const NAMES: [&str; 6] = [
    "Scroll(LineUp)",
    "Scroll(LineDown)",
    "Scroll(PageUp)",
    "Scroll(PageDown)",
    "Scroll(ToTop)",
    "Scroll(ToBottom)",
];

// Discovery is a static read, not an enumeration of panes or currently focused commands.
#[test]
fn mcp_input_discovery_has_no_target_and_lists_only_six_canonical_names() {
    let schema = list_schema();
    assert_eq!(schema["name"], "list_actions");
    assert_eq!(schema["annotations"]["readOnlyHint"], true);
    assert!(schema["inputSchema"]["properties"]["pane_id"].is_null());
    assert_eq!(schema["outputSchema"]["properties"]["actions"]["type"], "array");
    for read in [McpRead::Agent, McpRead::Any] {
        let fixture = Fixture::new(false);
        fixture.shared.set_control(McpControl::Off);
        fixture.shared.set_read(read);
        let scope = fixture.scope.readmit(&fixture.shared);
        let result = list_call(&fixture.shared, &json!({}), &scope);
        bounded(&result);
        assert_eq!(result["isError"], false);
        let mut names: Vec<String> =
            serde_json::from_value(result["structuredContent"]["actions"].clone()).unwrap();
        names.sort();
        let mut expected = NAMES;
        expected.sort();
        assert_eq!(names, expected);
        assert!(fixture.shared.queued() == 0);
    }
}

// The wire allow-list and dispatcher must agree even as the command palette grows.
#[test]
fn mcp_input_run_action_refuses_every_other_palette_action_and_lookalike() {
    let fixture = Fixture::new(false);
    let mut denied: Vec<_> = all_actions()
        .into_iter()
        .filter(|action| !matches!(action, Action::Scroll(_)))
        .map(|action| action_display_name(&action))
        .collect();
    assert!(denied.iter().any(|name| name == "NewTab"));
    denied.extend(
        [
            "Scroll(Unknown)",
            "scroll(line_up)",
            "Scroll(LineUp) ",
            "Scroll(LineUp)\nQuitApp",
            "",
            &"x".repeat(900_000),
        ]
        .map(str::to_owned),
    );
    for name in denied {
        let args = json!({"pane_id":fixture.pane,"action":name});
        refused(&run_call(&fixture.shared, &args, &fixture.scope), "not_allowed");
    }
    assert!(fixture.shared.queued() == 0);
}

// The only admissible values are existing Action display names; both fields are required.
#[test]
fn mcp_input_run_schema_and_argument_types_are_enforced_before_dispatch() {
    let schema = run_schema();
    assert_eq!(schema["name"], "run_action");
    let required = schema["inputSchema"]["required"].as_array().unwrap();
    for field in ["pane_id", "action"] {
        assert!(required.contains(&json!(field)));
    }
    let fixture = Fixture::new(false);
    for args in [
        json!({}),
        json!({"pane_id":fixture.pane}),
        json!({"action":NAMES[0]}),
        json!({"pane_id":false,"action":NAMES[0]}),
        json!({"pane_id":fixture.pane,"action":{"scroll":"line_up"}}),
    ] {
        let reply = run_call(&fixture.shared, &args, &fixture.scope);
        invalid_arguments(&reply);
    }
    assert!(fixture.shared.queued() == 0);
}

// Use a non-frontmost child as well as main. Each page is one real grid height, not a
// hard-coded number of lines or a scroll applied to the global frontmost pane.
#[test]
fn mcp_input_each_scroll_moves_only_its_explicit_active_pane() {
    for child in [false, true] {
        let mut fixture = Fixture::new(child);
        fixture.feed(&b"line\r\n".repeat(150));
        let pane_id = fixture.pane;
        let (tail, rows) = {
            let parser = fixture.app.registry.pane(pane_id).unwrap().parser.lock();
            (parser.grid().scrollback_len() as u64, u64::from(parser.grid().rows))
        };
        let focus = fixture.app.registry.frontmost_window;
        for (name, expected) in
            NAMES.into_iter().zip([Some(tail - 1), None, Some(tail - rows), None, Some(0), None])
        {
            let result =
                fixture.call(run_call, json!({"pane_id":pane_id.to_string(),"action":name}));
            assert_eq!(result["isError"], false, "{name} {result}");
            assert_eq!(
                fixture.app.registry.pane(pane_id).unwrap().viewport_top_abs,
                expected,
                "{name}"
            );
            assert_eq!(fixture.app.registry.frontmost_window, focus);
            if child {
                assert!(fixture
                    .app
                    .main()
                    .unwrap()
                    .panes
                    .values()
                    .all(|pane| pane.viewport_top_abs.is_none()));
            }
        }
    }
}

// Reject both a visible inactive split and a hidden tab. Only explicit focus can retarget scrolling.
#[test]
fn mcp_input_inactive_tab_or_leaf_requires_focus_pane_first() {
    for split in [false, true] {
        let mut fixture = Fixture::new(false);
        let creator = PaneOwner::Agent(fixture.scope.session());
        let inactive = if split {
            fixture.split(creator)
        } else {
            let next = fixture.app.__test_seed_tab("active");
            assert_ne!(next, fixture.pane);
            fixture.pane
        };
        let args = json!({"pane_id":inactive,"action":NAMES[0]});
        let active = fixture.app.main_active_pane_id();
        refused(&fixture.call(run_call, args.clone()), "not_active");
        assert_eq!(fixture.app.main_active_pane_id(), active);
        assert!(matches!(
            fixture.app.mcp_focus_pane(
                &fixture.shared.sessions,
                fixture.shared.access(fixture.scope.session()),
                inactive
            ),
            sonicterm_mcp_server::LoopReply::Focused { .. }
        ));
        assert_eq!(fixture.call(run_call, args)["isError"], false);
    }
}
