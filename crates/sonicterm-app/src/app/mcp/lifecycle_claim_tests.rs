//! Pins that a request its connection already gave up does nothing when the loop reaches it.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use sonicterm_cfg::config::McpControl;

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
        let current = shared.generation.load(Ordering::Acquire);
        let (mut queued, answer) = request(current, Instant::now() + Duration::from_secs(5), false);
        queued.call = LoopCall::SendText { pane_id, text: "ls".into(), submit: true };
        let claim = queued.claim.clone();
        shared.inbox.lock().push(queued);
        if given_up {
            let expired = Instant::now();
            let reply = crate::app::mcp::loop_call::wait_reply(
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
