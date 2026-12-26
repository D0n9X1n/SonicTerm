//! Pins that a request its connection already gave up does nothing when the loop reaches it.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use sonicterm_cfg::config::McpControl;
use sonicterm_mcp_server::test_support::SharedInternals;

use super::lifecycle_tests::{enabled, install_server, refusal, request, test_app};
use super::*;

/// A text request its connection gave up while it waited in the inbox writes nothing when the loop
/// reaches it, so a client that was told so can send it again without typing it twice.
#[test]
fn a_request_given_up_in_the_inbox_writes_nothing() {
    for given_up in [true, false] {
        let mut app = test_app();
        let pane_id = app.__test_seed_tab("one");
        app.__test_enable_pty_write_log();
        let shared = install_server(&mut app, enabled(McpControl::Any));
        let current = shared.generation();
        let (mut queued, answer) = request(current, Instant::now() + Duration::from_secs(5), false);
        queued.call = LoopCall::SendText { pane_id, text: "ls".into(), submit: true };
        let claim = queued.claim.clone();
        shared.queue(queued);
        if given_up {
            let expired = Instant::now();
            let reply = sonicterm_mcp_server::test_support::loop_call::wait_reply(
                &answer,
                expired,
                &AtomicBool::new(false),
                Some(&claim),
            );
            assert_eq!(refusal(&reply), Some("revoked"));
        }
        app.drain_mcp_requests();
        let expected = if given_up { Vec::new() } else { vec![(pane_id, b"ls\r".to_vec())] };
        assert_eq!(app.__test_pty_write_log(), expected);
    }
}

/// A request whose wake-up the event loop refused is answered `unavailable` and never runs, even if
/// a later drain finds it in the inbox.
#[test]
fn a_request_whose_wake_failed_never_runs() {
    let mut app = test_app();
    let pane_id = app.__test_seed_tab("one");
    app.__test_enable_pty_write_log();
    let shared = install_server(&mut app, enabled(McpControl::Any));
    let (send, _events) = std::sync::mpsc::sync_channel(1);
    // The channel is full, so it refuses the wake-up as a closed event loop would.
    send.send(crate::app::UserEvent::McpRequest).unwrap();
    shared.set_event_sink(sink_to(send));
    let scope = sonicterm_mcp_server::test_support::CallScope::admit(
        &shared,
        &Arc::new(AtomicBool::new(false)),
    );
    let call = LoopCall::SendText { pane_id, text: "ls".into(), submit: true };
    assert_eq!(refusal(&shared.ask(call, &scope)), Some("unavailable"));
    assert_eq!(shared.queued(), 1, "the drain below reaches it");
    app.drain_mcp_requests();
    assert_eq!(app.__test_pty_write_log(), Vec::new());
}
