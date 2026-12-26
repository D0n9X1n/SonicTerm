//! Shared contracts for pane reads. Drive the worker boundary directly so registration and
//! per-tool behavior are checked independently, without binding sockets or touching a desktop.

use crate::app::mcp::*;
use crate::app::{media::InlineMediaPool, App, WindowRole};
use agents::{AgentSessionId, PaneOwner};
use serde_json::json;
use sonicterm_cfg::config::McpConfig;
use sonicterm_vt::vt::CaptureStagingPool;

pub(in crate::app::mcp) type Handler = fn(&McpShared, &Value, &CallScope) -> Value;

pub(in crate::app::mcp) struct Fixture {
    pub(in crate::app::mcp) app: App,
    pub(in crate::app::mcp) shared: Arc<McpShared>,
    pub(in crate::app::mcp) pane: u64,
    pub(in crate::app::mcp) session: AgentSessionId,
    pub(in crate::app::mcp) closed: Arc<AtomicBool>,
}

impl Fixture {
    pub(in crate::app::mcp) fn new() -> Self {
        let mut app = App::new(Default::default(), Default::default(), Default::default())
            .with_capture_staging_pool(CaptureStagingPool::new())
            .with_inline_media_pool(InlineMediaPool::new());
        let pane = app.__test_seed_tab("target");
        let shared = McpShared::new(McpControl::Off, None);
        let config = McpConfig {
            enabled: true,
            control: McpControl::Off,
            read: Some(McpRead::Agent),
            ..McpConfig::default()
        };
        shared.set_read(config.read());
        app.config.mcp = config;
        app.services.mcp_server = Some(McpServer {
            shared: shared.clone(),
            config,
            endpoint: "test-only".into(),
            _endpoint_guard: None,
            charges: Default::default(),
            owner: app.register_mcp_owner(),
            read_notice_due: false,
        });
        let closed = Arc::new(AtomicBool::new(false));
        let session = shared.sessions.open_connection(None, closed.clone());
        app.registry.pane_mut(pane).unwrap().creator = PaneOwner::Agent(session);
        Self { app, shared, pane, session, closed }
    }

    pub(in crate::app::mcp) fn enable(&mut self, enabled: bool) {
        self.app.config.mcp.io_tap = enabled;
        self.app.reconcile_mcp();
    }

    pub(in crate::app::mcp) fn scope(&self) -> CallScope {
        CallScope::admit_for(&self.shared, &self.closed, self.session)
    }

    pub(in crate::app::mcp) fn output(&self, bytes: &[u8]) {
        let owner = self.app.registry.window_of_pane(self.pane).unwrap();
        self.app.__test_publish_pane_output(owner, self.pane, bytes);
    }

    pub(in crate::app::mcp) fn parser(&self) -> Arc<Mutex<Parser>> {
        self.app.registry.pane(self.pane).unwrap().parser.clone()
    }

    pub(in crate::app::mcp) fn invoke(&mut self, handler: Handler, arguments: Value) -> Value {
        self.scoped(handler, arguments, self.scope(), None, || {})
    }

    /// Use the connection's worker thread for parser access and the actual bounded App drain
    /// for lookups. A stall fails the test instead of hanging a machine with a contended store.
    pub(in crate::app::mcp) fn scoped(
        &mut self,
        handler: Handler,
        arguments: Value,
        scope: CallScope,
        limit: Option<usize>,
        prepare: impl FnOnce() + Send + 'static,
    ) -> Value {
        let shared = self.shared.clone();
        let dispatcher = tracing::dispatcher::get_default(Clone::clone);
        let worker = std::thread::spawn(move || {
            tracing::dispatcher::with_default(&dispatcher, || {
                reply_budget::REPLY_LIMIT_OVERRIDE.set(limit);
                prepare();
                handler(&shared, &arguments, &scope)
            })
        });
        let deadline = Instant::now() + Duration::from_secs(12);
        while !worker.is_finished() {
            assert!(Instant::now() < deadline, "worker did not return");
            self.app.drain_mcp_requests();
            std::thread::yield_now();
        }
        let result = worker.join().unwrap();
        assert!(serde_json::to_vec(&result).unwrap().len() <= limit.unwrap_or(768 * 1024));
        result
    }
}

pub(in crate::app::mcp) fn success(reply: &Value) -> &Value {
    assert_eq!(reply["isError"], false, "tool error: {}", reply["structuredContent"]["error"]);
    &reply["structuredContent"]
}

pub(in crate::app::mcp) fn refused(reply: &Value, code: &str) {
    assert_eq!(reply["isError"], true);
    assert_eq!(reply["structuredContent"]["error"], code);
    assert!(!reply.to_string().contains("PRIVATE-PANE"));
}

fn reads(pane: u64) -> [(Handler, Value); 3] {
    [
        (cells::call, json!({"pane_id":pane,"first_row":0,"rows":1,"mode":"screen"})),
        (inspect::call, json!({"pane_id":pane.to_string()})),
        (io_tap::call, json!({"pane_id":pane,"action":"start"})),
    ]
}

/// A tool declaration must publish typed arguments and leave room for the standard refusal.
#[test]
fn read_tools_declare_matching_schemas() {
    for (name, schema, fields) in [
        ("io_tap", io_tap::schema(), &["pane_id", "action", "max_bytes"][..]),
        ("read_cells", cells::schema(), &["pane_id", "first_row", "rows", "mode"][..]),
        ("inspect_pane", inspect::schema(), &["pane_id"][..]),
    ] {
        assert_eq!(schema["name"], name);
        assert_eq!(schema["annotations"]["readOnlyHint"], true);
        for field in fields {
            assert!(schema["inputSchema"]["properties"][*field].is_object(), "{name}.{field}");
        }
        assert_eq!(schema["outputSchema"]["properties"]["error"]["type"], "string");
    }
    let schema = io_tap::schema();
    assert_eq!(schema["inputSchema"]["properties"]["max_bytes"]["default"], 65536);
}

/// The production list and dispatcher must agree, independent of a direct handler call.
#[test]
fn read_tools_are_listed_once_and_dispatched() {
    let mut fixture = Fixture::new();
    fixture.enable(true);
    let tools = tool_table::tool_list();
    let entries = tools["tools"].as_array().unwrap();
    for (name, (_, arguments)) in
        ["read_cells", "inspect_pane", "io_tap"].into_iter().zip(reads(fixture.pane))
    {
        assert_eq!(entries.iter().filter(|entry| entry["name"] == name).count(), 1, "{name}");
        let result = fixture.invoke(
            |shared, params, scope| tool_table::call(shared, &Caller::default(), params, scope),
            json!({"name":name,"arguments":arguments}),
        );
        success(&result);
    }
}

/// No read tool may default a missing ID to the caller's pane or accept an invalid ID.
#[test]
fn read_tools_require_valid_explicit_targets() {
    let mut fixture = Fixture::new();
    fixture.enable(true);
    for (handler, mut args) in reads(fixture.pane) {
        args.as_object_mut().unwrap().remove("pane_id");
        refused(&fixture.invoke(handler, args.clone()), "invalid_arguments");
        args["pane_id"] = json!(-1);
        refused(&fixture.invoke(handler, args), "invalid_arguments");
    }
}

/// Changing isolation or widening read scope affects these tools, not the separate write grant.
pub(in crate::app::mcp) fn check_access(handler: Handler, mut args: Value) {
    let mut fixture = Fixture::new();
    fixture.enable(true);
    fixture.output(b"PRIVATE-PANE");
    args["pane_id"] = json!(fixture.pane.to_string());
    fixture.app.registry.pane_mut(fixture.pane).unwrap().creator = PaneOwner::User;
    refused(&fixture.invoke(handler, args.clone()), "out_of_scope");
    let other = fixture.shared.sessions.open();
    fixture.app.registry.pane_mut(fixture.pane).unwrap().creator = PaneOwner::Agent(other);
    fixture.app.config.mcp.isolation = McpIsolation::Session;
    fixture.app.reconcile_mcp();
    refused(&fixture.invoke(handler, args.clone()), "out_of_scope");
    fixture.app.config.mcp.isolation = McpIsolation::Shared;
    fixture.app.reconcile_mcp();
    success(&fixture.invoke(handler, args.clone()));
    fixture.app.config.mcp.read = Some(McpRead::Any);
    fixture.app.reconcile_mcp();
    fixture.app.registry.pane_mut(fixture.pane).unwrap().creator = PaneOwner::User;
    success(&fixture.invoke(handler, args.clone()));
    let owner = fixture.app.registry.window_of_pane(fixture.pane).unwrap();
    for role in [WindowRole::MemoryReport, WindowRole::About] {
        fixture.app.registry.windows.get_mut(&owner).unwrap().role = role;
        refused(&fixture.invoke(handler, args.clone()), "pane_gone");
    }
}

/// Every handler must reach the existing drain. Queue a sentinel behind its request, yield
/// after one answer, and revoke a fresh queued call before the loop can read the pane.
pub(in crate::app::mcp) fn check_revocation(handler: Handler, mut args: Value) {
    assert_eq!(dispatch::DRAIN_BUDGET, Duration::from_millis(2));
    for revoke in [true, false] {
        let mut fixture = Fixture::new();
        fixture.enable(true);
        fixture.output(b"PRIVATE-PANE");
        args["pane_id"] = json!(fixture.pane);
        let parameters = args.clone();
        let scope = fixture.scope();
        let shared = fixture.shared.clone();
        let worker = std::thread::spawn(move || handler(&shared, &parameters, &scope));
        let deadline = Instant::now() + Duration::from_secs(5);
        while fixture.shared.inbox.lock().is_empty() && !worker.is_finished() {
            assert!(Instant::now() < deadline, "no lookup queued");
            std::thread::yield_now();
        }
        assert!(!fixture.shared.inbox.lock().is_empty(), "read bypassed the MCP drain");
        let (reply, sentinel) = sync_channel(1);
        fixture.shared.inbox.lock().push(LoopRequest {
            call: LoopCall::ResolvePane { pane_id: fixture.pane },
            generation: fixture.scope().generation,
            deadline,
            closed: Arc::new(AtomicBool::new(false)),
            session: fixture.session,
            claim: crate::app::mcp::RequestClaim::default(),
            reply,
        });
        if revoke {
            fixture.shared.set_read(McpRead::Any);
        } else {
            close_connection(&fixture.shared, &fixture.closed);
        }
        dispatch::BUDGET_OVERRIDE.set(Some(Duration::ZERO));
        fixture.app.drain_mcp_requests();
        dispatch::BUDGET_OVERRIDE.set(None);
        assert!(sentinel.try_recv().is_err());
        assert_eq!(fixture.shared.inbox.lock().len(), 1);
        fixture.app.drain_mcp_requests();
        assert!(sentinel.try_recv().is_ok());
        refused(&worker.join().unwrap(), "revoked");
    }
}

/// A real connection must advertise each extension once and route all three tools through
/// the same worker and event-loop drain, without test-only direct handler calls.
#[test]
fn read_tools_round_trip_over_the_connection() {
    use crate::app::mcp::mcp_read_scope_tests::exchange;
    use crate::app::mcp::mcp_tests::{call, connection, tool};
    let mut fixture = Fixture::new();
    fixture.enable(true);
    let (mut client, transport) = connection();
    spawn_connection(&fixture.shared, transport);
    client.send(&call(1, "tools/list", json!({})));
    let listed = client.reply();
    let entries = listed["result"]["tools"].as_array().unwrap();
    for (index, (name, (_, arguments))) in
        ["read_cells", "inspect_pane", "io_tap"].into_iter().zip(reads(fixture.pane)).enumerate()
    {
        assert_eq!(entries.iter().filter(|entry| entry["name"] == name).count(), 1, "{name}");
        let (reply, next) =
            exchange(&mut fixture.app, client, tool(index as u64 + 2, name, arguments));
        assert_eq!(success(&reply["result"])["pane_id"], fixture.pane.to_string());
        client = next;
    }
    client.hang_up();
    fixture.shared.stop();
}
