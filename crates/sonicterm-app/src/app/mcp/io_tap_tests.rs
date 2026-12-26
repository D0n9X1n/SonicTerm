//! Session-owned, opt-in byte inspection. Only synthetic data enters these fixtures.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::{json, Value};
use sonicterm_cfg::config::{McpControl, McpRead};
use sonicterm_io::pty::PtyHandle;
use sonicterm_mcp_server::test_support::io_tap::{call, BEFORE_FORMAT};
use sonicterm_mcp_server::test_support::CallScope;
use sonicterm_mcp_server::test_support::{
    close_connection, dispatch, jsonrpc, Caller, ScopeInternals, SessionInternals, SharedInternals,
};
use sonicterm_mcp_server::LoopReply;
use sonicterm_types::{OwnerKind, ResourceClass};

use crate::app::input_dispatch::{MotionProfile, PtyInputSource};
use crate::app::mcp::agents::PaneOwner;
use crate::app::mcp::io_tap::fixture::{check_access, check_revocation, refused, success, Fixture};

const RING: usize = 256 * 1024;
const SYNTHETIC: &str = "0123456789abcdef0123456789abcdef";

fn action(fixture: &mut Fixture, verb: &str) -> Value {
    fixture.invoke(call, json!({"pane_id":fixture.pane,"action":verb}))
}

fn begin(fixture: &mut Fixture) {
    fixture.enable(true);
    success(&action(fixture, "start"));
}

fn read(fixture: &mut Fixture, maximum: usize) -> Value {
    fixture.invoke(call, json!({"action":"read","pane_id":fixture.pane,"max_bytes":maximum}))
}

/// Interpret the single text payload, never a second copy in structuredContent.
fn records(reply: &Value) -> Vec<Value> {
    let metadata = success(reply);
    assert!(!metadata.to_string().contains("base64"));
    let payload: Value =
        serde_json::from_str(reply["content"][0]["text"].as_str().unwrap()).unwrap();
    let records = payload["records"].as_array().expect("ordered records");
    let mut previous = 0;
    for record in records {
        assert!(matches!(record["direction"].as_str(), Some("in" | "out")));
        let stamp = record["ms"].as_u64().unwrap();
        assert!(stamp >= previous);
        previous = stamp;
        let preview = record["preview"].as_str().expect("escaped preview");
        assert!(!preview.chars().any(char::is_control));
    }
    records.clone()
}

fn bytes(reply: &Value, direction: &str) -> Vec<u8> {
    records(reply)
        .iter()
        .filter(|record| record["direction"] == direction)
        .flat_map(|record| STANDARD.decode(record["base64"].as_str().unwrap()).unwrap())
        .collect()
}

fn charged(fixture: &mut Fixture) -> usize {
    fixture.app.charge_mcp_connections();
    let owner = fixture.app.services.mcp_server.as_ref().unwrap().owner.as_ref().unwrap().id();
    let snapshot = fixture.app.governor.snapshot(owner).unwrap();
    assert_eq!(snapshot.owner_kind, OwnerKind::Mcp);
    snapshot.owner_class_bytes[ResourceClass::ControlConnection]
}

/// Use an isolated child that does not execute submitted bytes. No shell profile or clipboard.
fn attach(fixture: &mut Fixture) {
    #[cfg(unix)]
    let pty = PtyHandle::spawn_with_args("/bin/cat", &[], 80, 24).unwrap();
    #[cfg(windows)]
    let pty = PtyHandle::spawn_with_args("more.com", &[], 80, 24).unwrap();
    assert!(fixture.app.__test_set_pane_pty(fixture.pane, Some(pty)));
}

fn writer(fixture: &Fixture) -> &PtyHandle {
    fixture.app.registry.pane(fixture.pane).unwrap().pty.as_ref().unwrap()
}

/// Read access, not control or a caller-supplied pane identity, governs tap admission.
#[test]
fn io_tap_scope_and_isolation() {
    check_access(call, json!({"action":"start"}));
}

/// A revoked start must not acquire a ring when the event loop next drains its inbox.
#[test]
fn io_tap_revocation_and_drain() {
    check_revocation(call, json!({"action":"start"}));
}

/// A disabled tap creates no buffers. Opt-in starts at the current boundary, not history.
#[test]
fn io_tap_is_off_by_default_and_has_no_pre_start_history() {
    let mut fixture = Fixture::new();
    assert!(!fixture.app.config.mcp.io_tap);
    fixture.output(b"before");
    for verb in ["start", "read", "stop"] {
        refused(&action(&mut fixture, verb), "io_tap_disabled");
    }
    assert_eq!(charged(&mut fixture), 0);
    begin(&mut fixture);
    assert!(records(&action(&mut fixture, "read")).is_empty());
}

/// Unknown actions and nonpositive or nonintegral byte requests must not consume any bytes.
#[test]
fn io_tap_rejects_invalid_arguments_without_draining() {
    let mut fixture = Fixture::new();
    begin(&mut fixture);
    fixture.output(b"remain!");
    let pane = fixture.pane;
    for args in [
        json!({"pane_id":pane}),
        json!({"pane_id":pane,"action":"capture"}),
        json!({"pane_id":pane,"action":"read","max_bytes":-1}),
        json!({"pane_id":pane,"action":"read","max_bytes":0}),
        json!({"pane_id":pane,"action":"read","max_bytes":1.5}),
    ] {
        refused(&fixture.invoke(call, args), "invalid_arguments");
    }
    assert_eq!(bytes(&action(&mut fixture, "read"), "out"), b"remain!");
}

/// Even another session with read-any cannot read or stop this session's stream.
#[test]
fn io_tap_has_no_cross_session_read_or_stop() {
    let mut fixture = Fixture::new();
    fixture.app.config.mcp.read = Some(McpRead::Any);
    begin(&mut fixture);
    fixture.output(b"PRIVATE-PANE!");
    let closed = Arc::new(AtomicBool::new(false));
    let other = fixture.shared.sessions.open_connection(None, closed.clone());
    for verb in ["read", "stop"] {
        let scope = CallScope::admit_for(&fixture.shared, &closed, other);
        let args = json!({"pane_id":fixture.pane,"action":verb});
        let result = fixture.scoped(call, args, scope, None, || {});
        assert_eq!(result["isError"], true);
        assert!(!result.to_string().contains("PRIVATE-PANE"));
        assert!(!result.to_string().contains(&STANDARD.encode(b"PRIVATE-PANE!")));
    }
    assert_eq!(bytes(&action(&mut fixture, "read"), "out"), b"PRIVATE-PANE!");
}

/// The cap is shared across sessions and panes; an explicit stop makes a slot available again.
#[test]
fn io_tap_enforces_four_live_taps_and_returns_a_stopped_slot() {
    let mut fixture = Fixture::new();
    fixture.enable(true);
    for index in 0..4 {
        let pane = if index == 0 { fixture.pane } else { fixture.app.__test_seed_tab("other") };
        fixture.app.registry.pane_mut(pane).unwrap().creator = PaneOwner::Agent(fixture.session);
        success(&fixture.invoke(call, json!({"pane_id":pane,"action":"start"})));
    }
    let closed = Arc::new(AtomicBool::new(false));
    let other = fixture.shared.sessions.open_connection(None, closed.clone());
    let fifth = fixture.app.__test_seed_tab("fifth");
    fixture.app.registry.pane_mut(fifth).unwrap().creator = PaneOwner::Agent(other);
    let args = json!({"pane_id":fifth,"action":"start"});
    let scope = CallScope::admit_for(&fixture.shared, &closed, other);
    let denied = fixture.scoped(call, args.clone(), scope, None, || {});
    assert_eq!(denied["isError"], true);
    success(&action(&mut fixture, "stop"));
    let scope = CallScope::admit_for(&fixture.shared, &closed, other);
    success(&fixture.scoped(call, args, scope, None, || {}));
}

/// Raw output includes invalid UTF-8 and escape sequences that no grid reconstruction retains.
/// The preview cannot inject a control byte, and the wire must contain the payload just once.
#[test]
fn io_tap_preserves_preparse_bytes_and_escapes_preview_once() {
    let mut fixture = Fixture::new();
    begin(&mut fixture);
    let raw = b"one\x1b[2J\x00\r\n\xffend!";
    fixture.output(raw);
    let reply = action(&mut fixture, "read");
    assert_eq!(bytes(&reply, "out"), raw);
    let events = records(&reply);
    assert_eq!(events.len(), 1);
    let preview = events[0]["preview"].as_str().unwrap();
    assert!(preview.contains("one") && preview.contains("\\x1b") && preview.contains("\\n"));
    let binary = STANDARD.encode(raw);
    assert_eq!(reply.to_string().matches(&binary).count(), 1);
    assert!(!success(&reply).to_string().contains(&binary));
    assert_eq!(success(&reply)["dropped_bytes"], 0);
    assert!(records(&action(&mut fixture, "read")).is_empty());
}

/// Every split of prefix, hex value and naked pane token is safe, including a read between chunks.
/// The known value and its prefixes must never become visible through either representation.
#[test]
fn io_tap_redacts_even_when_a_read_splits_the_token() {
    let mut fixture = Fixture::new();
    fixture.parser().lock().set_shell_token(Some(SYNTHETIC.into()));
    begin(&mut fixture);
    for (input, expected) in [
        ("A:sonicterm_token=aBcD09!".to_owned(), "A:sonicterm_token=<redacted>!"),
        (format!("A:{SYNTHETIC}!"), "A:<redacted>!"),
        (format!("A:sonicterm_token={SYNTHETIC}!"), "A:sonicterm_token=<redacted>!"),
    ] {
        for split in 1..input.len() {
            fixture.output(&input.as_bytes()[..split]);
            let first = action(&mut fixture, "read");
            let mut actual = bytes(&first, "out");
            assert!(expected.as_bytes().starts_with(&actual), "early release at split {split}");
            fixture.output(&input.as_bytes()[split..]);
            let second = action(&mut fixture, "read");
            actual.extend(bytes(&second, "out"));
            assert_eq!(actual, expected.as_bytes(), "split {split}");
            for result in [first, second] {
                for record in records(&result) {
                    let preview = record["preview"].as_str().unwrap();
                    let decoded = STANDARD.decode(record["base64"].as_str().unwrap()).unwrap();
                    assert_eq!(
                        preview.as_bytes(),
                        decoded,
                        "short printable preview must be redacted too"
                    );
                    assert!(!preview.contains(SYNTHETIC) && !preview.contains("aBcD09"));
                }
            }
        }
    }
}

/// Hex matching ends at the first non-hex byte or after 64 digits. Similar labels stay intact.
#[test]
fn io_tap_limits_redaction_without_swallowing_adjacent_bytes() {
    let mut fixture = Fixture::new();
    begin(&mut fixture);
    let raw =
        format!("sonicterm_token=Fz;sonicterm_token={}A!sonicterm_tokX=abcd!", "9".repeat(64));
    for piece in raw.as_bytes().chunks(3) {
        fixture.output(piece);
    }
    let result = action(&mut fixture, "read");
    assert_eq!(
        bytes(&result, "out"),
        b"sonicterm_token=<redacted>z;sonicterm_token=<redacted>A!sonicterm_tokX=abcd!"
    );
}

/// The default page is 64 KiB. Reads consume only returned bytes, even inside one large record.
#[test]
fn io_tap_default_and_small_reads_are_lossless() {
    let mut fixture = Fixture::new();
    begin(&mut fixture);
    fixture.output(&vec![b'Q'; 65536 + 9]);
    assert_eq!(bytes(&action(&mut fixture, "read"), "out"), vec![b'Q'; 65536]);
    assert_eq!(bytes(&read(&mut fixture, 3), "out"), b"QQQ");
    assert_eq!(bytes(&read(&mut fixture, 16), "out"), b"QQQQQQ");
    assert!(records(&action(&mut fixture, "read")).is_empty());
}

/// The oldest excess output bytes, not whole records, are lost. Repeated reads retain order.
#[test]
fn io_tap_overflow_reports_exact_loss_and_preserves_newest_bytes() {
    let mut fixture = Fixture::new();
    begin(&mut fixture);
    fixture.output(b"discard!");
    fixture.output(&vec![b'X'; RING - 1]);
    fixture.output(b"!");
    let first = action(&mut fixture, "read");
    assert_eq!(success(&first)["dropped_bytes"], 8);
    let mut retained = bytes(&first, "out");
    for _ in 0..3 {
        retained.extend(bytes(&action(&mut fixture, "read"), "out"));
    }
    assert_eq!(retained, [vec![b'X'; RING - 1], vec![b'!']].concat());
    assert!(records(&action(&mut fixture, "read")).is_empty());
}

/// Account for JSON quoting, base64 and many tiny records; budget truncation is not overflow.
#[test]
fn io_tap_serialized_reply_limit_keeps_unreturned_records() {
    let mut fixture = Fixture::new();
    begin(&mut fixture);
    let input = b"\"\\\x00!!";
    for _ in 0..500 {
        fixture.output(input);
    }
    let args = json!({"action":"read", "pane_id":fixture.pane, "max_bytes":262144});
    let first = fixture.scoped(call, args, fixture.scope(), Some(2048), || {});
    let mut retained = bytes(&first, "out");
    assert!(!retained.is_empty() && retained.len() < 500 * input.len());
    assert_eq!(success(&first)["dropped_bytes"], 0);
    retained.extend(bytes(&action(&mut fixture, "read"), "out"));
    assert_eq!(retained, input.repeat(500));
}

/// Both directions reserve independent storage under the actual MCP governor owner. Stopping
/// frees that charge while unrelated connection buffers stay charged at their original size.
#[test]
fn io_tap_governor_tracks_both_rings_and_preserves_unrelated_charges() {
    let mut fixture = Fixture::new();
    fixture.shared.hold_bytes(123);
    let initial = charged(&mut fixture);
    assert_eq!(initial, 123);
    begin(&mut fixture);
    assert!(charged(&mut fixture) >= initial + 2 * RING);
    success(&action(&mut fixture, "stop"));
    assert_eq!(charged(&mut fixture), initial);
    fixture.shared.release_bytes(123);
    assert_eq!(charged(&mut fixture), 0);
}

/// Lifecycle transitions must release storage without the former owner polling or reading again.
fn stop_path(stop: impl FnOnce(&mut Fixture)) {
    let mut fixture = Fixture::new();
    begin(&mut fixture);
    fixture.output(b"PRIVATE-PANE!");
    assert!(charged(&mut fixture) >= 2 * RING);
    stop(&mut fixture);
    fixture.app.drain_mcp_requests();
    assert_eq!(charged(&mut fixture), 0);
    if fixture.app.registry.pane(fixture.pane).is_some() {
        fixture.output(b"unobserved!");
        assert_eq!(charged(&mut fixture), 0);
    }
}

/// Explicit stop discards unread bytes and a fresh start cannot resurrect them.
#[test]
fn io_tap_explicit_stop_forgets_unread_data() {
    stop_path(|fixture| {
        success(&action(fixture, "stop"));
        assert_eq!(action(fixture, "read")["isError"], true);
        begin(fixture);
        assert!(records(&action(fixture, "read")).is_empty());
        success(&action(fixture, "stop"));
    });
}

/// Unchanged settings retain a live stream; opting out drops it before a later opt-in.
#[test]
fn io_tap_reload_turning_off_disposes_of_the_stream() {
    stop_path(|fixture| {
        fixture.app.reconcile_mcp();
        assert!(charged(fixture) >= 2 * RING);
        fixture.enable(false);
        refused(&action(fixture, "read"), "io_tap_disabled");
        assert_eq!(charged(fixture), 0);
        fixture.enable(true);
        assert_eq!(action(fixture, "read")["isError"], true);
    });
}

/// The session-close path owns cleanup even when no departure notification is displayed.
#[test]
fn io_tap_disconnect_and_user_revocation_drop_the_stream() {
    stop_path(|fixture| {
        close_connection(&fixture.shared, &fixture.closed);
        fixture.shared.depart(fixture.session);
    });
    stop_path(|fixture| assert!(fixture.shared.disconnect_agent(fixture.session)));
}

/// A generation bump invalidates the ring even if the same pane remains in read scope.
#[test]
fn io_tap_generation_change_revokes_pending_bytes() {
    stop_path(|fixture| {
        fixture.shared.set_program_status_text(true);
        assert_eq!(action(fixture, "read")["isError"], true);
    });
}

/// Closing the pane must release the ring even when the worker still owns other pane handles.
#[test]
fn io_tap_retirement_releases_the_stream() {
    stop_path(|fixture| {
        let held = fixture.app.mcp_resolve_pane(fixture.pane).unwrap();
        fixture.app.__test_seed_tab("survivor");
        fixture.app.close_tab_at(0);
        assert!(fixture.app.registry.pane(fixture.pane).is_none());
        assert_eq!(charged(fixture), 0);
        drop(held);
    });
}

/// Server shutdown releases the owner and buffers even while a worker retains shared state.
#[test]
fn io_tap_server_shutdown_deallocates_taps() {
    let mut fixture = Fixture::new();
    begin(&mut fixture);
    let owner = fixture.app.services.mcp_server.as_ref().unwrap().owner.as_ref().unwrap().id();
    assert!(charged(&mut fixture) >= 2 * RING);
    fixture.app.config.mcp.enabled = false;
    fixture.app.reconcile_mcp();
    assert!(fixture.shared.has_stopped());
    assert_eq!(fixture.shared.buffered(), 0);
    assert!(fixture.app.governor.snapshot(owner).is_err());
}

/// Input capture sees admitted keyboard, paste, script draft, agent and ordinary VT replies.
/// A clone obtained before start must participate; output is interleaved in arrival order.
#[test]
fn io_tap_records_every_admission_source_and_cross_direction_order() {
    let mut fixture = Fixture::new();
    fixture.app.config.mcp.control = McpControl::Agent;
    attach(&mut fixture);
    let input = writer(&fixture).input_sender();
    let replies = writer(&fixture).reply_sender();
    begin(&mut fixture);
    let pane = fixture.pane;
    assert!(fixture.app.write_to_pane(pane, b"KEY!".to_vec(), PtyInputSource::Keyboard));
    fixture.output(b"OUT!");
    assert!(fixture.app.write_to_pane(pane, b"PASTE!".to_vec(), PtyInputSource::Paste));
    writer(&fixture).send_draft_nonblocking(b"DRAFT!".to_vec()).unwrap();
    input.send(b"CLONE!".to_vec()).unwrap();
    // The four admissions can fill the entire queue before its writer runs. Drain them
    // before the fifth so this tests byte order, not the writer's scheduling latency.
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    while input.input_progress() != sonicterm_io::pty::PtyInputProgress::Idle {
        assert!(Instant::now() < deadline, "PTY input did not drain: {:?}", input.diagnostics());
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let reply =
        fixture.app.mcp_send_text(fixture.shared.access(fixture.session), pane, "AGENT!", false);
    match reply {
        LoopReply::Written(count, _) => {
            assert_eq!(count, 6, "expected Written(6), got Written({count})")
        }
        LoopReply::Refused(code, message) => {
            panic!("expected Written(6), got Refused({code}, {message})")
        }
        other => panic!("expected Written(6), got {:?}", std::mem::discriminant(&other)),
    }
    replies.send(b"\x1b[1;1R".to_vec()).unwrap();
    let result = action(&mut fixture, "read");
    let events = records(&result);
    assert_eq!(events[0]["direction"], "in");
    assert_eq!(events[1]["direction"], "out");
    assert_eq!(bytes(&result, "out"), b"OUT!");
    assert_eq!(bytes(&result, "in"), b"KEY!PASTE!DRAFT!CLONE!AGENT!\x1b[1;1R");
}

/// The pointer slot is not a write: superseded, repeated and stale reports must never be recorded.
#[test]
fn io_tap_ignores_dropped_and_coalesced_motion_offers() {
    let mut fixture = Fixture::new();
    attach(&mut fixture);
    fixture.output(b"\x1b[?1003h\x1b[?1016h");
    begin(&mut fixture);
    let pane = fixture.pane;
    let profile =
        MotionProfile::of(fixture.app.registry.pane(pane).unwrap().pointer_modes(), false);
    for position in [1, 2] {
        fixture.app.write_pointer_motion(
            pane,
            profile,
            format!("\x1b[<35;{position};2M").into_bytes(),
        );
    }
    assert!(records(&action(&mut fixture, "read")).is_empty());
    assert_eq!(fixture.app.flush_pointer_motion(Instant::now()), None);
    fixture.app.write_pointer_motion(pane, profile, b"\x1b[<35;2;2M".to_vec());
    assert_eq!(fixture.app.flush_pointer_motion(Instant::now()), None);
    fixture.app.write_pointer_motion(pane, profile, b"\x1b[<35;3;2M".to_vec());
    fixture.output(b"\x1b[?1003l");
    assert_eq!(fixture.app.flush_pointer_motion(Instant::now()), None);
    let result = action(&mut fixture, "read");
    assert_eq!(bytes(&result, "in"), b"\x1b[<35;2;2M");
}

/// The input direction has its own bounded ring and redaction state; output cannot complete
/// an input prefix or evict the newest input. Use synthetic bytes only.
#[test]
fn io_tap_input_and_output_have_independent_limits_and_redactors() {
    let mut fixture = Fixture::new();
    fixture.parser().lock().set_shell_token(Some(SYNTHETIC.into()));
    attach(&mut fixture);
    begin(&mut fixture);
    let input = writer(&fixture).input_sender();
    input.send(b"sonicterm_to".to_vec()).unwrap();
    fixture.output(b"unrelated!");
    input.send(format!("ken=FF!{}", &SYNTHETIC[..11]).into_bytes()).unwrap();
    input.send(format!("{}!", &SYNTHETIC[11..]).into_bytes()).unwrap();
    let first = action(&mut fixture, "read");
    assert_eq!(bytes(&first, "in"), b"sonicterm_token=<redacted>!<redacted>!");
    assert_eq!(bytes(&first, "out"), b"unrelated!");
    input.send(vec![b'Q'; RING + 9]).unwrap();
    fixture.output(&vec![b'X'; RING + 3]);
    let mut incoming = Vec::new();
    let mut outgoing = Vec::new();
    for turn in 0..8 {
        let result = action(&mut fixture, "read");
        if turn == 0 {
            assert_eq!(success(&result)["dropped_bytes"], 12);
        }
        incoming.extend(bytes(&result, "in"));
        outgoing.extend(bytes(&result, "out"));
    }
    assert_eq!(incoming, vec![b'Q'; RING]);
    assert_eq!(outgoing, vec![b'X'; RING]);
}

struct Log(Arc<parking_lot::Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Capture both the producer thread and worker subscriber. The ordinary tool log is a positive
/// control, but neither its fields nor other traces may contain bytes, previews or encoded data.
#[test]
fn io_tap_never_logs_payloads() {
    let mut fixture = Fixture::new();
    let log = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let sink = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || Log(sink.clone()))
        .finish();
    let marker = "synthetic-byte-preview!";
    let input = "synthetic-input-preview!";
    attach(&mut fixture);
    sonicterm_logging::test_capture::with_default(subscriber, || {
        begin(&mut fixture);
        fixture.output(marker.as_bytes());
        writer(&fixture).send_input_nonblocking(input.as_bytes().to_vec()).unwrap();
        let params = json!({"name":"io_tap","arguments":{"pane_id":fixture.pane,"action":"read"}});
        let reply = dispatch::run_logged(
            &params,
            100,
            &Caller::default(),
            |params| fixture.invoke(call, params["arguments"].clone()),
            |result| jsonrpc::response(&json!(7), result),
        );
        let wire: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(bytes(&wire["result"], "out"), marker.as_bytes());
        assert_eq!(bytes(&wire["result"], "in"), input.as_bytes());
    });
    let text = String::from_utf8(log.lock().clone()).unwrap();
    assert!(text.contains("tool call"));
    assert!(!text.contains(marker) && !text.contains(&STANDARD.encode(marker)));
    assert!(!text.contains(input) && !text.contains(&STANDARD.encode(input)));
}

/// Revoke after lookup and copying. Only the standard refusal may cross the worker boundary.
#[test]
fn io_tap_revoked_while_formatting_never_returns_the_snapshot() {
    let mut fixture = Fixture::new();
    begin(&mut fixture);
    fixture.output(b"PRIVATE-PANE!");
    let shared = fixture.shared.clone();
    let params = json!({"name":"io_tap","arguments":{"pane_id":fixture.pane,"action":"read"}});
    let reply = fixture.scoped(
        |server, request, scope| {
            sonicterm_mcp_server::test_support::tool_table::call(
                server,
                &sonicterm_mcp_server::test_support::Caller::default(),
                request,
                scope,
            )
        },
        params,
        fixture.scope(),
        None,
        move || {
            BEFORE_FORMAT.set(Some(Box::new(move || shared.set_program_status_text(true))));
        },
    );
    crate::app::mcp::io_tap::fixture::refused(&reply, "revoked");
    assert!(!reply.to_string().contains(&STANDARD.encode(b"PRIVATE-PANE!")));
}

/// A repeat start preserves unread data and the same charge; another reader cannot take it over.
#[test]
fn io_tap_repeat_start_is_idempotent_only_for_the_owner() {
    let mut fixture = Fixture::new();
    begin(&mut fixture);
    let before = charged(&mut fixture);
    fixture.output(b"retained!");
    for _ in 0..5 {
        success(&action(&mut fixture, "start"));
    }
    assert_eq!(charged(&mut fixture), before);
    let closed = Arc::new(AtomicBool::new(false));
    let other = fixture.shared.sessions.open_connection(None, closed.clone());
    let scope = CallScope::admit_for(&fixture.shared, &closed, other);
    let args = json!({"pane_id":fixture.pane,"action":"start"});
    assert_eq!(fixture.scoped(call, args, scope, None, || {})["isError"], true);
    assert_eq!(charged(&mut fixture), before);
    assert_eq!(bytes(&action(&mut fixture, "read"), "out"), b"retained!");
}

/// Only ordinary replies enter the stream. The sensitive slot must bypass every observer.
#[test]
fn io_tap_never_observes_a_sensitive_reply() {
    let mut fixture = Fixture::new();
    attach(&mut fixture);
    begin(&mut fixture);
    let sentinel = b"synthetic-clipboard!";
    writer(&fixture)
        .try_send_reply(sonicterm_io::pty::SensitiveReply::new(sentinel.to_vec(), Box::new(())))
        .unwrap();
    writer(&fixture).reply_sender().send(b"ordinary!".to_vec()).unwrap();
    let reply = action(&mut fixture, "read");
    assert_eq!(bytes(&reply, "in"), b"ordinary!");
    assert!(!reply.to_string().contains("synthetic-clipboard"));
    assert!(!reply.to_string().contains(&STANDARD.encode(sentinel)));
}
