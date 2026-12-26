//! Shared, listener-free tool boundary. Only the native event queue is supplied by the test.

use std::sync::atomic::AtomicBool;
use std::sync::mpsc::sync_channel;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::{json, Value};
use sonicterm_cfg::config::{
    Config, McpConfig, McpControl, McpCreateAnchor, McpIsolation, McpRead,
};
use sonicterm_cfg::keymap::{Direction, Keymap};
use sonicterm_cfg::theme::Theme;
use sonicterm_grid::grid::Grid;
use sonicterm_mcp_server::test_support::CallScope;
use sonicterm_mcp_server::test_support::{
    actions, dispatch, mouse, resize, ScopeInternals, SessionInternals, SharedInternals,
};
use sonicterm_mcp_server::McpShared;
use sonicterm_ui::copy_mode::CopyModeState;
use sonicterm_ui::pane::Rect;
use sonicterm_vt::vt::{CaptureStagingPool, Parser};
use winit::window::WindowId;

use super::agents::PaneOwner;
use super::McpServer;
use crate::app::mcp::lifecycle::sink_to;
use crate::app::media::InlineMediaPool;
use crate::app::{next_pane_id, App, PaneState, UserEvent, WindowRole};

pub(super) type Handler = fn(&McpShared, &Value, &CallScope) -> Value;

pub(super) struct Fixture {
    pub app: App,
    pub shared: Arc<McpShared>,
    pub scope: CallScope,
    pub owner: WindowId,
    pub pane: u64,
    // The sender stays installed in McpShared. Keep its peer alive across pointer and resize turns.
    pub pointer_events: Option<std::sync::mpsc::Receiver<UserEvent>>,
}

impl Fixture {
    pub fn new(child: bool) -> Self {
        let mut app = App::new(Theme::default(), Config::default(), Keymap::default())
            .with_capture_staging_pool(CaptureStagingPool::new())
            .with_inline_media_pool(InlineMediaPool::new());
        let main_pane = app.__test_seed_tab("main");
        let main = app.registry.main_window_id.unwrap();
        let outer = Rect::new(20.0, 40.0, 800.0, 480.0);
        assert!(app.__test_set_main_pane_viewport(outer, 10.0, 20.0));
        let (owner, pane) = if child {
            let owner = app.__test_seed_child_window(&["child"]);
            assert!(app.__test_set_child_pane_viewport(owner, outer, 10.0, 20.0));
            (owner, app.__test_child_active_pane(owner).unwrap())
        } else {
            (main, main_pane)
        };
        app.__test_enable_pty_write_log();
        app.__test_set_memory_clipboard("untouched");
        let shared = McpShared::new(McpControl::Agent, None);
        shared.set_agent_scope(McpIsolation::Session, McpCreateAnchor::Any);
        shared.set_read(McpRead::Agent);
        let closed = Arc::new(AtomicBool::new(false));
        let session = shared.sessions.open_connection(None, closed.clone());
        let scope = CallScope::admit_for(&shared, &closed, session);
        app.registry.pane_mut(pane).unwrap().creator = PaneOwner::Agent(session);
        app.config.mcp = McpConfig {
            enabled: true,
            control: McpControl::Agent,
            read: Some(McpRead::Agent),
            isolation: McpIsolation::Session,
            ..McpConfig::default()
        };
        app.services.mcp_server = Some(McpServer {
            shared: shared.clone(),
            endpoint: "private-test".into(),
            _endpoint_guard: None,
            config: app.config.mcp,
            charges: Default::default(),
            owner: app.register_mcp_owner(),
            read_notice_due: false,
        });
        Self { app, shared, scope, owner, pane, pointer_events: None }
    }

    pub fn split(&mut self, creator: PaneOwner) -> u64 {
        let sibling = next_pane_id();
        let parser = Parser::new_with_staging_pool(
            Grid::new(40, 24),
            None,
            self.app.capture_staging_pool.clone(),
        );
        let mut pane = PaneState::new_with_media_pool(
            Arc::new(Mutex::new(parser)),
            None,
            &self.app.inline_media_pool,
        );
        pane.creator = creator;
        let window = self.app.registry.windows.get_mut(&self.owner).unwrap();
        window.panes.attach_new(sibling, pane);
        let tab = &mut window.tab_states[window.tabs.active_index()];
        assert!(tab.tree.split(self.pane, Direction::Right, sibling));
        window.reconcile_display_views();
        sibling
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        assert!(self.app.__test_advance_child_pane_parser(self.owner, self.pane, bytes));
        self.app.__test_install_local_views(self.owner).unwrap();
    }

    pub fn start(&self, handler: Handler, args: Value) -> JoinHandle<Value> {
        let shared = self.shared.clone();
        // Copy the original admission, not a fresh generation after a policy change.
        let scope = self.scope.clone();
        std::thread::spawn(move || handler(&shared, &args, &scope))
    }

    pub fn finish(&mut self, worker: JoinHandle<Value>) -> Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !worker.is_finished() {
            assert!(Instant::now() < deadline, "tool did not finish");
            // The fixture drives the UI inside the callback, so consume its wake messages too.
            if let Some(events) = &self.pointer_events {
                for event in events.try_iter() {
                    assert_eq!(event, UserEvent::McpRequest);
                }
            }
            self.app.drain_mcp_requests();
            self.shared.wake_for_backlog();
            std::thread::park_timeout(Duration::from_millis(1));
        }
        let reply = worker.join().unwrap();
        bounded(&reply);
        reply
    }

    pub fn call(&mut self, handler: Handler, args: Value) -> Value {
        let worker = self.start(handler, args);
        self.finish(worker)
    }

    pub fn queued(&self, worker: &JoinHandle<Value>, count: usize) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while self.shared.queued() < count {
            assert!(!worker.is_finished(), "tool returned before posting the loop request");
            assert!(Instant::now() < deadline, "missing loop request");
            std::thread::yield_now();
        }
    }
}

pub(super) fn bounded(reply: &Value) {
    assert!(
        serde_json::to_vec(reply).unwrap().len()
            <= sonicterm_mcp_server::test_support::reply_budget::REPLY_BYTES_LIMIT
    );
}

pub(super) fn invalid_arguments(reply: &Value) {
    refused(reply, "invalid_arguments");
}

pub(super) fn refused(reply: &Value, code: &str) {
    bounded(reply);
    assert_eq!(reply["isError"], true, "{reply}");
    assert_eq!(reply["structuredContent"]["error"], code, "{reply}");
}

fn controls(pane: u64) -> [(Handler, Value); 3] {
    [
        (
            mouse::call,
            json!({"pane_id":pane,"events":[{"kind":"wheel","row":1,"col":1,"delta":1}]}),
        ),
        (resize::call, json!({"pane_id":pane,"width_px":800,"height_px":480})),
        (actions::run_call, json!({"pane_id":pane,"action":"Scroll(ToTop)"})),
    ]
}

// A valid action in an unauthorized window must not leak state or mutate a pane.
#[test]
fn mcp_input_control_scope_and_isolation_apply_to_each_targeted_tool() {
    for index in 0..3 {
        for (control, creator, readonly, code) in [
            (McpControl::Off, PaneOwner::User, false, "control_off"),
            (McpControl::Agent, PaneOwner::User, false, "out_of_scope"),
            (McpControl::Agent, PaneOwner::agent_if(true), false, "out_of_scope"),
            (McpControl::Any, PaneOwner::User, true, "readonly"),
        ] {
            let mut fixture = Fixture::new(false);
            fixture.feed(&b"history\r\n".repeat(60));
            fixture.shared.set_control(control);
            fixture.scope = fixture.scope.readmit(&fixture.shared);
            fixture.app.registry.pane_mut(fixture.pane).unwrap().creator = creator;
            fixture.app.main_mut().unwrap().copy_mode =
                readonly.then(|| CopyModeState::read_only_at((0, 0)));
            let (handler, args) = controls(fixture.pane)[index].clone();
            refused(&fixture.call(handler, args), code);
            assert!(fixture.app.__test_pty_write_log().is_empty());
            assert_eq!(fixture.app.registry.pane(fixture.pane).unwrap().viewport_top_abs, None);
        }
    }
}

// Reports are excluded even with unrestricted control, including index-directed resize.
#[test]
fn mcp_input_reports_are_not_terminal_targets() {
    for role in [WindowRole::MemoryReport, WindowRole::About] {
        let mut fixture = Fixture::new(true);
        fixture.shared.set_control(McpControl::Any);
        fixture.scope = fixture.scope.readmit(&fixture.shared);
        fixture.app.registry.windows.get_mut(&fixture.owner).unwrap().role = role;
        let mut requests = controls(fixture.pane).to_vec();
        requests.push((resize::call, json!({"window_index":1,"width_px":800,"height_px":480})));
        for (handler, args) in requests {
            let reply = fixture.call(handler, args.clone());
            assert_eq!(reply["isError"], true, "{role:?}: {reply}");
            refused(
                &reply,
                if args.get("window_index").is_some() { "window_gone" } else { "pane_gone" },
            );
        }
    }
}

// A revoked admission is never renewed by resolving the target again on a worker.
#[test]
fn mcp_input_all_four_tools_refuse_disconnected_stopped_and_stale_scopes() {
    for revoke in 0..3 {
        let mut fixture = Fixture::new(false);
        match revoke {
            0 => assert!(fixture.shared.disconnect_agent(fixture.scope.session())),
            1 => fixture.shared.stop(),
            _ => fixture.shared.set_read(McpRead::Any),
        }
        let mut requests = controls(fixture.pane).to_vec();
        requests.push((actions::list_call, json!({})));
        for (handler, args) in requests {
            refused(&fixture.call(handler, args), "revoked");
        }
        assert!(fixture.shared.queued() == 0);
    }
}

// A forced one-request slice leaves the second request in the real inbox. Changing
// isolation before the second slice must revoke it rather than apply it under a new scope.
#[test]
fn mcp_input_each_mutation_uses_the_two_ms_drain_and_rechecks_queued_revocation() {
    assert_eq!(dispatch::drain_budget(), Duration::from_millis(2));
    for index in 0..3 {
        let mut fixture = Fixture::new(false);
        fixture.feed(&b"history\r\n".repeat(60));
        let (sender, events) = sync_channel(4);
        fixture.shared.set_event_sink(sink_to(sender));
        let first = fixture
            .start(actions::run_call, json!({"pane_id":fixture.pane,"action":"Scroll(LineUp)"}));
        fixture.queued(&first, 1);
        let (handler, args) = controls(fixture.pane)[index].clone();
        let second = fixture.start(handler, args);
        fixture.queued(&second, 2);
        assert!(matches!(events.recv_timeout(Duration::from_secs(1)), Ok(UserEvent::McpRequest)));
        dispatch::BUDGET_OVERRIDE.set(Some(Duration::ZERO));
        fixture.app.drain_mcp_requests();
        dispatch::BUDGET_OVERRIDE.set(None);
        assert_eq!(fixture.shared.queued(), 1);
        assert!(!second.is_finished());
        assert_eq!(first.join().unwrap()["isError"], false);
        let before = fixture.app.registry.pane(fixture.pane).unwrap().viewport_top_abs;
        fixture.shared.set_agent_scope(McpIsolation::Shared, McpCreateAnchor::Any);
        refused(&fixture.finish(second), "revoked");
        assert_eq!(fixture.app.registry.pane(fixture.pane).unwrap().viewport_top_abs, before);
        assert!(fixture.app.__test_pty_write_log().is_empty());
    }
}

// The UI must apply its own control policy even to already parsed work. No worker-side
// rejection or scope check can make this test pass instead of the loop's decision.
#[test]
fn mcp_input_loop_refuses_typed_commands_for_another_session() {
    use sonicterm_mcp_server::{LoopCall, LoopReply};
    let mut fixture = Fixture::new(false);
    let pane_id = fixture.pane;
    fixture.app.registry.pane_mut(pane_id).unwrap().creator = PaneOwner::agent_if(true);
    for call in [
        LoopCall::SendMouse {
            pane_id,
            events: vec![sonicterm_mcp_server::mouse::PointerStep {
                row: 0,
                col: 0,
                modifiers: sonicterm_mcp_server::keys::Modifiers::default(),
                kind: sonicterm_mcp_server::mouse::PointerKind::Wheel(1),
            }],
        },
        LoopCall::Resize {
            target: sonicterm_mcp_server::screenshot::Target::Pane(pane_id),
            size: sonicterm_mcp_server::resize::Size::Pixels(640, 360),
        },
        LoopCall::RunAction { pane_id, action: sonicterm_cfg::keymap::ScrollAction::ToTop },
    ] {
        let deadline = Instant::now() + Duration::from_secs(2);
        let (request, answer) = fixture.scope.request(call, deadline);
        fixture.shared.queue(request);
        fixture.app.drain_mcp_requests();
        assert!(matches!(answer.try_recv(), Ok(LoopReply::Refused("out_of_scope", _))));
    }
    assert!(fixture.app.__test_pty_write_log().is_empty());
}

// The connection worker must resolve the wire form before asking the event loop. The
// drain retains the original session and generation instead of constructing a fresh call.
#[test]
fn mcp_input_workers_queue_parsed_requests_with_the_original_scope() {
    use sonicterm_mcp_server::LoopCall;
    for index in 0..3 {
        let mut fixture = Fixture::new(false);
        let (handler, arguments) = controls(fixture.pane)[index].clone();
        let worker = fixture.start(handler, arguments);
        fixture.queued(&worker, 1);
        fixture.shared.with_inbox(&mut |inbox| {
            let request = &inbox[0];
            assert_eq!(request.session, fixture.scope.session());
            assert!(fixture.scope.admitted(request), "the original admission");
            match &request.call {
                LoopCall::SendMouse { pane_id, events } => {
                    assert_eq!(index, 0);
                    assert_eq!(*pane_id, fixture.pane);
                    assert_eq!(events.len(), 1);
                    assert_eq!((events[0].row, events[0].col), (1, 1));
                    assert_eq!(
                        events[0].modifiers,
                        sonicterm_mcp_server::keys::Modifiers::default()
                    );
                    assert!(matches!(
                        events[0].kind,
                        sonicterm_mcp_server::mouse::PointerKind::Wheel(1)
                    ));
                }
                LoopCall::Resize {
                    target: sonicterm_mcp_server::screenshot::Target::Pane(pane_id),
                    size: sonicterm_mcp_server::resize::Size::Pixels(width, height),
                } => {
                    assert_eq!(index, 1);
                    assert_eq!((*pane_id, *width, *height), (fixture.pane, 800, 480));
                }
                LoopCall::RunAction { pane_id, action } => {
                    assert_eq!(index, 2);
                    assert_eq!(*pane_id, fixture.pane);
                    assert_eq!(*action, sonicterm_cfg::keymap::ScrollAction::ToTop);
                }
                _ => panic!("unexpected loop request"),
            }
        });
        fixture.shared.set_control(McpControl::Off);
        refused(&fixture.finish(worker), "revoked");
    }
}

// A successful action is acknowledged by the loop only after it has moved the pane.
#[test]
fn mcp_input_loop_acknowledges_applied_scroll() {
    use sonicterm_mcp_server::{LoopCall, LoopReply};
    let mut fixture = Fixture::new(false);
    fixture.feed(&b"scroll\r\n".repeat(90));
    let scroll = LoopCall::RunAction {
        pane_id: fixture.pane,
        action: sonicterm_cfg::keymap::ScrollAction::ToTop,
    };
    let (request, answer) = fixture.scope.request(scroll, Instant::now() + Duration::from_secs(2));
    fixture.shared.queue(request);
    fixture.app.drain_mcp_requests();
    let reply = answer.try_recv().expect("immediate scroll result");
    assert_eq!(std::mem::discriminant(&reply), std::mem::discriminant(&LoopReply::ActionRan));
    assert_eq!(fixture.app.registry.pane(fixture.pane).unwrap().viewport_top_abs, Some(0));
}

// Ask a real connection, not the module's schema builder. A missing or duplicated
// extension or a mislabelled write is visible even before a client can issue a call.
#[test]
fn mcp_input_server_lists_each_tool_once_with_its_safety_and_error_schema() {
    use sonicterm_mcp_server::test_support::{call, connection};
    let shared = McpShared::new(McpControl::Off, None);
    let (mut client, transport) = connection();
    sonicterm_mcp_server::test_support::spawn_connection(&shared, transport);
    client.send(&call(1, "tools/list", json!({})));
    let reply = client.reply();
    shared.stop();
    let tools = reply["result"]["tools"].as_array().unwrap();
    for (name, read_only, destructive) in [
        ("list_actions", true, false),
        ("run_action", false, false),
        ("send_mouse", false, true),
        ("resize", false, false),
    ] {
        let entries: Vec<_> = tools.iter().filter(|tool| tool["name"] == name).collect();
        assert_eq!(entries.len(), 1, "{name}");
        let tool = entries[0];
        assert_eq!(tool["annotations"]["readOnlyHint"], read_only, "{name}");
        assert_eq!(tool["annotations"]["destructiveHint"], destructive, "{name}");
        for field in ["error", "message"] {
            assert_eq!(tool["outputSchema"]["properties"][field]["type"], "string", "{name}");
        }
    }
}

// Route valid requests through the server worker table. Each command must reach its
// own handler even if a different entry has a valid schema with the same arguments.
#[test]
fn mcp_input_real_dispatch_reaches_each_registered_handler() {
    let mut fixture = Fixture::new(false);
    fixture.feed(&b"line\r\n".repeat(90));
    let pane = fixture.pane;
    let dispatch: Handler = |shared, params, scope| {
        sonicterm_mcp_server::test_support::tool_table::call(
            shared,
            &sonicterm_mcp_server::test_support::Caller::default(),
            params,
            scope,
        )
    };
    let list = fixture.call(dispatch, json!({"name":"list_actions","arguments":{}}));
    assert_eq!(list["structuredContent"]["actions"].as_array().map(Vec::len), Some(6), "{list}");
    for (name, arguments, code) in [
        ("run_action", json!({"pane_id":pane,"action":"NewTab"}), "not_allowed"),
        (
            "send_mouse",
            json!({"pane_id":pane,"events":[{"kind":"wheel","row":0,"col":0,"delta":1}]}),
            "overlay_open",
        ),
        ("resize", json!({"window_index":999,"width_px":800,"height_px":480}), "window_gone"),
    ] {
        fixture.app.interaction.command_palette.open();
        let result = fixture.call(dispatch, json!({"name":name,"arguments":arguments}));
        refused(&result, code);
    }
}
