//! Pins one connection end to end over an in-memory transport: the handshake and tool list, the
//! preamble's self pane, JSON-RPC errors, one call at a time, bounded reads of a held parser, the
//! connection cap, and cancellation when the client leaves or the server stops.

use std::io;
use std::sync::mpsc::channel;

use serde_json::json;

use super::*;
use crate::test_support::{
    call, connection, fake_loop, test_entry, tool, wait_for_connections, Client,
};

/// `initialize` and `tools/list` round-trip; `ping` answers empty; unknown methods and a call
/// without a tool name get their JSON-RPC errors.
#[test]
fn the_handshake_and_errors_round_trip() {
    let shared = McpShared::new(McpControl::Agent, None);
    let (mut client, transport) = connection();
    spawn_connection(&shared, transport);
    client.send(&call(
        1,
        "initialize",
        json!({ "protocolVersion": "2025-06-18", "clientInfo": { "name": "test" } }),
    ));
    assert_eq!(client.reply()["result"]["protocolVersion"], "2025-06-18");
    client.send(&call(2, "tools/list", json!({})));
    let tools = client.reply()["result"]["tools"].as_array().unwrap().len();
    assert!(tools >= 3);
    client.send(&call(3, "ping", json!({})));
    assert_eq!(client.reply()["result"], json!({}));
    client.send(&call(4, "resources/list", json!({})));
    assert_eq!(client.reply()["error"]["code"], jsonrpc::METHOD_NOT_FOUND);
    client.send(&call(5, "tools/call", json!({ "arguments": {} })));
    assert_eq!(client.reply()["error"]["code"], jsonrpc::INVALID_PARAMS);
    shared.stop();
}

/// The bridge preamble names the agent's own pane, which `list_panes` reports while that pane
/// exists; it grants nothing else.
#[test]
fn the_preamble_names_the_self_pane() {
    let shared = McpShared::new(McpControl::Agent, None);
    let entry = test_entry(20, 4, 100);
    let pane_id = entry.pane_id;
    let looper = fake_loop(&shared, entry);
    let (mut client, transport) = connection();
    spawn_connection(&shared, transport);
    client.send(&json!({ "sonicterm_bridge": 1, "pane_id": pane_id.to_string() }));
    client.send(&tool(1, "list_panes", json!({})));
    let result = client.reply()["result"].clone();
    assert_eq!(result["structuredContent"]["self_pane_id"], pane_id.to_string());
    assert_eq!(result["structuredContent"]["panes"][0]["pane_id"], pane_id.to_string());
    shared.stop();
    looper.join().unwrap();
}

/// A read of a parser someone else holds returns busy and truncated within 50 ms instead of
/// waiting for the lock.
#[test]
fn a_held_parser_reads_busy_quickly() {
    let shared = McpShared::new(McpControl::Agent, None);
    let entry = test_entry(20, 4, 100);
    let parser = Arc::clone(&entry.parser);
    let pane_id = entry.pane_id;
    let looper = fake_loop(&shared, entry);
    let (mut client, transport) = connection();
    spawn_connection(&shared, transport);
    // Resolve once first so the timed call measures only the read.
    client.send(&tool(1, "read_pane", json!({ "pane_id": pane_id })));
    client.reply();
    let held = parser.lock();
    let started = Instant::now();
    client.send(&tool(2, "read_pane", json!({ "pane_id": pane_id })));
    let reply = client.reply();
    let elapsed = started.elapsed();
    drop(held);
    let structured = &reply["result"]["structuredContent"];
    assert_eq!(structured["busy"], true);
    assert_eq!(structured["truncated"], true);
    // The parser stays held for the whole call, so only the bounded wait can end it; the bound is
    // loose because CI runners stall for tens of milliseconds.
    assert!(elapsed < Duration::from_millis(500), "{elapsed:?}");
    shared.stop();
    looper.join().unwrap();
}

/// A second call while one runs is refused at once rather than queued behind it.
#[test]
fn one_tool_call_at_a_time() {
    let shared = McpShared::new(McpControl::Agent, None);
    let entry = test_entry(20, 4, 100);
    let pane_id = entry.pane_id;
    let looper = fake_loop(&shared, entry);
    let (mut client, transport) = connection();
    spawn_connection(&shared, transport);
    client.send(&tool(1, "wait_for", json!({ "pane_id": pane_id, "quiet_ms": 400 })));
    std::thread::sleep(Duration::from_millis(100));
    client.send(&tool(2, "read_pane", json!({ "pane_id": pane_id })));
    let first = client.reply();
    assert_eq!(first["id"], 2);
    assert_eq!(first["error"]["code"], jsonrpc::INVALID_REQUEST);
    let second = client.reply();
    assert_eq!(second["id"], 1);
    assert_eq!(second["result"]["structuredContent"]["reason"], "quiet");
    shared.stop();
    looper.join().unwrap();
}

/// A client that hangs up during a `wait_for` cancels it, and its slot is released.
#[test]
fn a_departing_client_cancels_its_wait() {
    let shared = McpShared::new(McpControl::Agent, None);
    let entry = test_entry(20, 4, 100);
    let pane_id = entry.pane_id;
    let looper = fake_loop(&shared, entry);
    let (mut client, transport) = connection();
    spawn_connection(&shared, transport);
    client.send(&tool(
        1,
        "wait_for",
        json!({ "pane_id": pane_id, "regex": "never", "timeout_ms": 60000 }),
    ));
    std::thread::sleep(Duration::from_millis(100));
    client.hang_up();
    assert!(wait_for_connections(&shared, 0), "the connection outlived its client");
    shared.stop();
    looper.join().unwrap();
}

/// A request queued for a loop that never answers is abandoned when its client leaves, and the
/// connection ends without the loop doing anything.
#[test]
fn a_departing_client_abandons_a_queued_request() {
    let shared = McpShared::new(McpControl::Agent, None);
    let (mut client, transport) = connection();
    spawn_connection(&shared, transport);
    client.send(&tool(1, "list_panes", json!({})));
    // The first call queues the connect notice before the worker queues the call itself, so the
    // wait is for the tool request: a client gone before it would leave nothing queued.
    let deadline = Instant::now() + Duration::from_secs(5);
    let tool_queued = |shared: &McpShared| {
        let inbox = shared.inbox.lock();
        inbox.iter().any(|request| !matches!(request.call, LoopCall::Notice { .. }))
    };
    while !tool_queued(&shared) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    client.hang_up();
    assert!(wait_for_connections(&shared, 0));
    // The loop wakes late: the request it finds is marked closed, so it will be refused unrun. The
    // connect and departure notices queued beside it are not tool requests.
    let queued: Vec<_> = shared
        .take_requests()
        .into_iter()
        .filter(|request| {
            !matches!(request.call, LoopCall::Notice { .. } | LoopCall::AgentLeft { .. })
        })
        .collect();
    assert_eq!(queued.len(), 1);
    assert!(queued[0].closed.load(Ordering::Acquire));
}

/// Stopping the server ends a running wait and closes the connection.
#[test]
fn stopping_ends_a_running_wait() {
    let shared = McpShared::new(McpControl::Agent, None);
    let entry = test_entry(20, 4, 100);
    let pane_id = entry.pane_id;
    let looper = fake_loop(&shared, entry);
    let (mut client, transport) = connection();
    spawn_connection(&shared, transport);
    client.send(&tool(
        1,
        "wait_for",
        json!({ "pane_id": pane_id, "regex": "never", "timeout_ms": 60000 }),
    ));
    std::thread::sleep(Duration::from_millis(100));
    shared.stop();
    let reply = client.reply();
    // The whole call is revoked, so it answers with the refusal rather than a wait result.
    assert_eq!(reply["result"]["structuredContent"]["error"], "revoked");
    assert!(client.sees_eof());
    looper.join().unwrap();
}

/// Past [`MAX_CONNECTIONS`] a new connection is closed at once.
#[test]
fn connections_are_capped() {
    let shared = McpShared::new(McpControl::Agent, None);
    let mut clients = Vec::new();
    for _ in 0..MAX_CONNECTIONS {
        let (client, transport) = connection();
        spawn_connection(&shared, transport);
        clients.push(client);
    }
    assert!(wait_for_connections(&shared, MAX_CONNECTIONS as u64));
    let (mut refused, transport) = connection();
    spawn_connection(&shared, transport);
    assert!(refused.sees_eof());
    assert_eq!(shared.connections.load(Ordering::Acquire), MAX_CONNECTIONS as u64);
    shared.stop();
}

/// A server stopped after the loop resolved the pane, but before the read returned, answers with
/// the refusal and no pane text.
#[test]
fn a_read_revoked_after_resolution_returns_no_text() {
    let shared = McpShared::new(McpControl::Agent, None);
    let entry = test_entry(20, 4, 100);
    entry.parser.lock().advance(b"secret");
    let pane_id = entry.pane_id;
    let looper = {
        let shared = Arc::clone(&shared);
        std::thread::spawn(move || loop {
            let requests = shared.take_requests();
            if let Some(request) = requests.into_iter().next() {
                // The server stops while the loop holds the resolved pane, so the stop is in place
                // before the worker can read; stopping after the reply raced the worker's recheck.
                shared.stop();
                let _ = request.reply.try_send(LoopReply::Pane(entry.clone()));
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        })
    };
    let (mut client, transport) = connection();
    spawn_connection(&shared, transport);
    client.send(&tool(1, "read_pane", json!({ "pane_id": pane_id })));
    let reply = client.reply();
    looper.join().unwrap();
    assert_eq!(reply["result"]["isError"], true);
    assert!(!reply.to_string().contains("secret"), "no pane text after revocation");
}

/// A call queued before a control change carries the generation it was accepted under, so the
/// change revokes it even though the worker starts it afterwards.
#[test]
fn a_queued_call_keeps_its_acceptance_generation() {
    let shared = McpShared::new(McpControl::Agent, None);
    let closed = Arc::new(AtomicBool::new(false));
    let call = AdmittedCall::admit(&shared, &closed, json!(1), json!({ "name": "list_panes" }));
    assert!(shared.buffered() > 0, "accepted arguments are charged at once");
    shared.set_control(McpControl::Off);
    assert!(call.scope.revoked(&shared));
    drop(call);
    assert_eq!(shared.buffered(), 0, "the charge goes with the call");
}

/// Repeated `initialize` on one connection is answered and announces nothing (a connection is
/// announced on its first admitted tool call), and connection churn never queues more than
/// `MAX_PENDING_NOTICES` notices.
#[test]
fn notices_are_bounded() {
    let shared = McpShared::new(McpControl::Agent, None);
    let (mut client, transport) = connection();
    spawn_connection(&shared, transport);
    for id in 0..5 {
        client.send(&call(id, "initialize", json!({ "clientInfo": { "name": "spam" } })));
        assert_eq!(client.reply()["id"], id);
    }
    assert!(shared.inbox.lock().is_empty(), "initialize announces nothing");
    for _ in 0..100 {
        shared.notify("churn".into());
    }
    assert_eq!(shared.inbox.lock().len() as u64, MAX_PENDING_NOTICES);
    shared.stop();
}

/// A writer that records whether the call slot was still taken at each write.
struct SlotWatchingWriter {
    /// The connection's call slot flag.
    in_flight: Arc<AtomicBool>,
    /// One entry per write: the slot's state while the reply was going out.
    taken_at_write: Arc<Mutex<Vec<bool>>>,
}

impl Write for SlotWatchingWriter {
    // Ordering: in_flight Acquire pairs with the worker's Release store that frees the slot.
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.taken_at_write.lock().push(self.in_flight.load(Ordering::Acquire));
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The worker frees the call slot before any byte of the reply goes out, so a client that sends
/// its next call as soon as it reads a reply is never refused with "one tool call at a time".
// Ordering: in_flight Release marks the slot taken, as `CallSlot::claim` does at admission.
#[test]
fn the_call_slot_is_free_before_the_reply_is_written() {
    let shared = McpShared::new(McpControl::Agent, None);
    let closed = Arc::new(AtomicBool::new(false));
    let in_flight = Arc::new(AtomicBool::new(true));
    let taken_at_write = Arc::new(Mutex::new(Vec::new()));
    let writer: Mutex<Box<dyn Write + Send>> = Mutex::new(Box::new(SlotWatchingWriter {
        in_flight: Arc::clone(&in_flight),
        taken_at_write: Arc::clone(&taken_at_write),
    }));
    let (queue, call_queue) = sync_channel(1);
    // An unknown tool answers at once without the event loop, so only the slot order is tested.
    let params = json!({ "name": "no_such_tool", "arguments": {} });
    queue.send(AdmittedCall::admit(&shared, &closed, json!(1), params)).unwrap();
    drop(queue);
    run_calls(&shared, &call_queue, &writer, &Mutex::new(Caller::default()), &closed, &in_flight);
    let writes = taken_at_write.lock().clone();
    assert!(!writes.is_empty(), "the worker wrote the reply");
    assert!(writes.iter().all(|taken| !taken), "the slot was still taken while the reply went out");
    assert!(!in_flight.load(Ordering::Acquire));
}

/// Start a `wait_for` that never matches on `shared` with a 10 s recheck, through a real connection
/// and a fake loop, and return once its worker is parked on the pane's signal; the waiter count
/// tells when it ends. Every end-to-end close below must beat the recheck, so it can only come from a wake.
pub(crate) fn sleeping_wait() -> (Arc<McpShared>, Client, std::thread::JoinHandle<()>) {
    sleeping_wait_with(json!({}))
}

/// [`sleeping_wait`] with `extra` arguments merged into the `wait_for` call, such as a stream
/// `source`.
pub(crate) fn sleeping_wait_with(
    extra: Value,
) -> (Arc<McpShared>, Client, std::thread::JoinHandle<()>) {
    let shared = McpShared::new(McpControl::Agent, None);
    *shared.recheck_override.lock() = Some(Duration::from_secs(10));
    let entry = test_entry(20, 4, 100);
    let (notifier, parked) = channel();
    *entry.change_signal.park_notifier.lock() = Some(notifier);
    let pane_id = entry.pane_id;
    let looper = fake_loop(&shared, entry);
    let (mut client, transport) = connection();
    spawn_connection(&shared, transport);
    let mut arguments = json!({ "pane_id": pane_id, "regex": "never", "timeout_ms": 60000 });
    if let (Some(arguments), Some(extra)) = (arguments.as_object_mut(), extra.as_object()) {
        arguments.extend(extra.clone());
    }
    client.send(&tool(1, "wait_for", arguments));
    // Parked means the worker's wait holds the signal's mutex and found nothing changed, so only a
    // wake can end it before its 10 s recheck.
    parked.recv_timeout(Duration::from_secs(5)).expect("the connection's wait parked");
    (shared, client, looper)
}

/// Whether the connection's wait ended (unregistered) within five seconds, well under its 10 s
/// recheck.
pub(crate) fn wait_ended(shared: &McpShared) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if shared.waiter_count() == 0 {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

/// The client hanging up ends the connection's running wait at once through the reader's close.
#[test]
fn a_reader_disconnect_wakes_the_running_wait() {
    let (shared, mut client, looper) = sleeping_wait();
    let hung_up = Instant::now();
    client.hang_up();
    assert!(wait_ended(&shared), "the wait outlived its client by {:?}", hung_up.elapsed());
    assert!(wait_for_connections(&shared, 0), "the connection outlived its client");
    shared.stop();
    looper.join().unwrap();
}

/// A reply the client no longer reads fails to write, which closes the connection and wakes its
/// running wait at once, though the client never hung up its sending side.
#[test]
fn a_writer_failure_wakes_the_running_wait() {
    let (shared, mut client, looper) = sleeping_wait();
    client.stop_reading();
    let failed = Instant::now();
    // The reader answers `ping` itself; writing that answer fails because nobody reads it.
    client.send(&call(2, "ping", json!({})));
    assert!(wait_ended(&shared), "the wait outlived its failed writer by {:?}", failed.elapsed());
    assert!(wait_for_connections(&shared, 0), "the connection outlived its failed writer");
    client.hang_up();
    shared.stop();
    looper.join().unwrap();
}

/// A configured limit replaces the default: with `max_connections = 2` the third connection is
/// closed at once.
#[test]
fn a_configured_connection_limit_is_enforced() {
    let shared = McpShared::new(McpControl::Agent, None);
    shared.set_connection_limit(2);
    let mut clients = Vec::new();
    for _ in 0..2 {
        let (client, transport) = connection();
        spawn_connection(&shared, transport);
        clients.push(client);
    }
    assert!(wait_for_connections(&shared, 2));
    let (mut refused, transport) = connection();
    spawn_connection(&shared, transport);
    assert!(refused.sees_eof());
    assert_eq!(shared.connections.load(Ordering::Acquire), 2);
    shared.stop();
}
