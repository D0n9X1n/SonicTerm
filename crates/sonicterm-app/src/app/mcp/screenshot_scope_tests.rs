//! Headless event-loop authorization tests; no renderer means a permitted call is unavailable.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use sonicterm_cfg::config::{
    Config, McpConfig, McpControl, McpCreateAnchor, McpIsolation, McpRead,
};
use sonicterm_cfg::keymap::{Direction, Keymap};
use sonicterm_cfg::theme::Theme;
use sonicterm_vt::vt::CaptureStagingPool;

use super::Target;
use crate::app::mcp::agents::PaneOwner;
use crate::app::mcp::{
    dispatch, CallScope, LoopCall, LoopReply, LoopRequest, McpServer, McpShared,
};
use crate::app::media::InlineMediaPool;
use crate::app::{App, WindowRole};

fn fixture() -> (App, Arc<McpShared>, CallScope) {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default())
        .with_capture_staging_pool(CaptureStagingPool::new())
        .with_inline_media_pool(InlineMediaPool::new());
    let shared = McpShared::new(McpControl::Off, None);
    shared.set_read(McpRead::Agent);
    shared.set_agent_scope(McpIsolation::Session, McpCreateAnchor::Any);
    let scope = CallScope::admit(&shared, &Arc::new(AtomicBool::new(false)));
    app.config.mcp = McpConfig {
        enabled: true,
        read: Some(McpRead::Agent),
        control: McpControl::Off,
        isolation: McpIsolation::Session,
        ..McpConfig::default()
    };
    app.services.mcp_server = Some(McpServer {
        shared: Arc::clone(&shared),
        endpoint: "test-endpoint".into(),
        _endpoint_guard: None,
        config: app.config.mcp,
        charges: Default::default(),
        owner: app.register_mcp_owner(),
        read_notice_due: false,
    });
    (app, shared, scope)
}

fn queue(shared: &McpShared, scope: &CallScope, target: Target) -> mpsc::Receiver<LoopReply> {
    let (reply, answer) = mpsc::sync_channel(1);
    shared.inbox.lock().push(LoopRequest {
        call: LoopCall::Screenshot { target },
        generation: scope.generation,
        deadline: Instant::now() + Duration::from_secs(2),
        closed: Arc::clone(&scope.closed),
        session: scope.session,
        claim: crate::app::mcp::RequestClaim::default(),
        reply,
    });
    answer
}

fn refusal(answer: &mpsc::Receiver<LoopReply>) -> &'static str {
    match answer.try_recv().expect("headless refusal is synchronous") {
        LoopReply::Refused(code, _) => code,
        _ => panic!("no renderer may return pixels"),
    }
}

fn attempt(app: &mut App, shared: &McpShared, scope: &CallScope, target: Target) -> &'static str {
    let answer = queue(shared, scope, target);
    app.drain_mcp_requests();
    refusal(&answer)
}

// A readable active tab never authorizes a whole window if even a background tab belongs
// to the user or to another session. The active pane alone is a read even with control off.
#[test]
fn screenshot_spec_window_checks_every_tab_and_uses_read_not_control() {
    let (mut app, shared, scope) = fixture();
    let hidden = app.__test_seed_tab("background");
    let visible = app.__test_seed_tab("visible");
    app.main_mut().unwrap().tabs.activate(1);
    app.main_mut().unwrap().panes.get_mut(&visible).unwrap().creator =
        PaneOwner::Agent(scope.session);
    let other = shared.sessions.open();
    for creator in [PaneOwner::User, PaneOwner::Agent(other)] {
        app.main_mut().unwrap().panes.get_mut(&hidden).unwrap().creator = creator;
        assert_eq!(attempt(&mut app, &shared, &scope, Target::Window(0)), "out_of_scope");
        assert_eq!(attempt(&mut app, &shared, &scope, Target::Pane(hidden)), "out_of_scope");
        assert_eq!(attempt(&mut app, &shared, &scope, Target::Pane(visible)), "unavailable");
    }
    app.main_mut().unwrap().panes.get_mut(&hidden).unwrap().creator =
        PaneOwner::Agent(scope.session);
    assert_eq!(attempt(&mut app, &shared, &scope, Target::Window(0)), "unavailable");
    assert_eq!(attempt(&mut app, &shared, &scope, Target::Pane(hidden)), "not_visible");
    assert_eq!(app.main().unwrap().tabs.active_index(), 1);
}

// A zoom-hidden split is unreadable in a pane shot even if it is the caller's, and a
// foreign split still blocks the window. Shared agent scope must not include user panes.
#[test]
fn screenshot_spec_zoom_and_isolation_are_checked_without_mutating_selection() {
    let (mut app, shared, scope) = fixture();
    let anchor = app.__test_seed_tab("active");
    let peer = crate::app::next_pane_id();
    let parser = crate::app::mcp::test_entry(8, 2, 0).parser;
    let media = Arc::clone(&app.inline_media_pool);
    let main = app.main_mut().unwrap();
    main.panes.attach_new(peer, crate::app::PaneState::new_with_media_pool(parser, None, &media));
    main.panes.get_mut(&anchor).unwrap().creator = PaneOwner::Agent(scope.session);
    main.panes.get_mut(&peer).unwrap().creator = PaneOwner::Agent(shared.sessions.open());
    assert!(main.tab_states[0].tree.split(anchor, Direction::Right, peer));
    assert!(main.tab_states[0].tree.toggle_zoom(anchor));
    assert_eq!(attempt(&mut app, &shared, &scope, Target::Window(0)), "out_of_scope");
    shared.set_agent_scope(McpIsolation::Shared, McpCreateAnchor::Any);
    let scope = CallScope::admit_for(&shared, &scope.closed, scope.session);
    assert_eq!(attempt(&mut app, &shared, &scope, Target::Pane(peer)), "not_visible");
    assert_eq!(attempt(&mut app, &shared, &scope, Target::Window(0)), "unavailable");
    app.main_mut().unwrap().panes.get_mut(&peer).unwrap().creator = PaneOwner::User;
    assert_eq!(attempt(&mut app, &shared, &scope, Target::Window(0)), "out_of_scope");
    assert_eq!(app.main().unwrap().tab_states[0].tree.zoomed_pane_id(), Some(anchor));
}

// Report slots are holes in list_panes order, never aliases for a later terminal window.
#[test]
fn screenshot_spec_reports_never_targetable_even_with_read_any() {
    let (mut app, shared, scope) = fixture();
    shared.set_read(McpRead::Any);
    let scope = CallScope::admit_for(&shared, &scope.closed, scope.session);
    app.__test_seed_tab("main");
    for (index, role) in [(1, WindowRole::About), (2, WindowRole::MemoryReport)] {
        let child = app.__test_seed_child_window(&["report"]);
        let pane = app.__test_child_active_pane(child).unwrap();
        app.registry.windows.get_mut(&child).unwrap().role = role;
        assert_eq!(attempt(&mut app, &shared, &scope, Target::Pane(pane)), "pane_gone");
        assert_eq!(attempt(&mut app, &shared, &scope, Target::Window(index)), "window_gone");
    }
    app.__test_seed_child_window(&["terminal"]);
    assert_eq!(attempt(&mut app, &shared, &scope, Target::Window(3)), "unavailable");
    assert_eq!(attempt(&mut app, &shared, &scope, Target::Window(42)), "window_gone");
    assert_eq!(attempt(&mut app, &shared, &scope, Target::Pane(u64::MAX)), "pane_gone");
}

// A queued call goes through the existing cooperative drain and is rechecked when it runs.
// A zero test budget forces a yield after the first request without a wall-clock assertion.
#[test]
fn screenshot_spec_drain_yields_and_revokes_queued_requests() {
    let (mut app, shared, scope) = fixture();
    let pane = app.__test_seed_tab("main");
    let first = queue(&shared, &scope, Target::Pane(pane));
    let second = queue(&shared, &scope, Target::Window(0));
    assert_eq!(dispatch::drain_budget(), Duration::from_millis(2));
    dispatch::BUDGET_OVERRIDE.set(Some(Duration::ZERO));
    app.drain_mcp_requests();
    dispatch::BUDGET_OVERRIDE.set(None);
    assert!(matches!(second.try_recv(), Err(mpsc::TryRecvError::Empty)));
    scope.closed.store(true, Ordering::Release);
    app.drain_mcp_requests();
    assert_eq!(refusal(&second), "revoked");
    assert_eq!(refusal(&first), "out_of_scope");
}

// Capture ticks join the normal wait fold and never need a parser, a second event loop,
// a wgpu dependency in the App, or an encoder running inside the UI drain.
#[test]
fn screenshot_spec_idle_wake_and_worker_boundaries_are_wired() {
    let waits = include_str!("../event_loop_wait.rs");
    let lifecycle = include_str!("lifecycle.rs");
    let manifest = include_str!("../../../Cargo.toml");
    assert!(waits.contains("capture_deadline("), "a pending map needs a bounded wake");
    assert!(waits.contains("service_captures("), "idle maps must advance without redraw");
    assert!(!lifecycle.contains("PngEncoder"));
    // dev-dependencies provide native test adapters; only the shipping graph is constrained.
    let mut production = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            production = line == "[dependencies]"
                || (line.starts_with("[target.") && line.ends_with(".dependencies]"));
        } else if production {
            assert!(!line.starts_with("wgpu"), "production App dependency: {line}");
        }
    }
}
