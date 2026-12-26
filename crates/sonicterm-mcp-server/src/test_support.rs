//! What this crate's tests and the host's tests share: a resolved pane over a fresh parser, an
//! in-memory client connection, a stand-in event loop, and the internals the host's tests drive
//! directly. Compiled only for tests and under the `test-support` feature, which no shipped build
//! enables.

use std::io::{self, BufReader, ErrorKind, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use sonicterm_cfg::config::McpControl;
use sonicterm_vt::vt::Parser;

use serde_json::{json, Value};

use crate::agents::{self, AgentSessionId, LiveSessions};
use crate::claims::{ResumeRegistry, ResumeToken};
use crate::keys::{KeySpec, KeysError};
use crate::read::EntryGuard;
use crate::server::{Transport, WaiterGuard, READ_POLL};
use crate::tools_read::{wait_until, WaitCondition, WaitEvent, WaitReason, WAIT_OBSERVER};
use crate::{LoopCall, LoopReply, LoopRequest, McpShared, PaneEntry, PaneSignal, RequestClaim};

pub use crate::server::{
    close_connection, spawn_connection, CallScope, Caller, MAX_PENDING_NOTICES,
};

/// What a wait reads of a pane's [`PaneSignal`], which only the server itself does outside tests.
pub trait SignalProbe {
    /// How many changes were announced.
    fn sequence(&self) -> u64;
    /// Whether the pane was retired.
    fn is_closed(&self) -> bool;
    /// Sleep until the sequence moves past `seen`, the pane closes or `deadline` passes, and
    /// return the sequence then.
    fn wait_past(&self, seen: u64, deadline: Instant) -> u64;
}

impl SignalProbe for PaneSignal {
    fn sequence(&self) -> u64 {
        PaneSignal::sequence(self)
    }
    fn is_closed(&self) -> bool {
        PaneSignal::is_closed(self)
    }
    fn wait_past(&self, seen: u64, deadline: Instant) -> u64 {
        PaneSignal::wait_past(self, seen, deadline)
    }
}

/// One module per source module whose private items the host's tests drive below the wire.
macro_rules! internals {
    ($($module:ident: $($item:ident),+;)+) => {
        $(
            #[doc = concat!("What the host's tests use of `", stringify!($module), "`.")]
            pub mod $module {
                pub use crate::$module::{$($item),+};
            }
        )+
    };
}

internals! {
    jsonrpc: response, MAX_LINE_BYTES;
    loop_call: wait_reply;
    notices: display_text, NOTIFY_MAX_CHARS, TITLE_MAX_CHARS;
    read: read_pane, ReadLimits, ReadMode;
    reply_budget: REPLY_BYTES_LIMIT, REPLY_LIMIT_OVERRIDE;
    stream_wait: wait, StreamCondition, PASSES;
    tool_table: call, tool_list;
    tools_control: call;
    tools_read:
        encode_token, wait_until, wait_until_observed, WaitCondition, WaitEvent,
        WaitReason;
}

/// The drain's budget and wake state, and the logged call path.
pub mod dispatch {
    use std::time::Duration;

    use serde_json::Value;

    pub use crate::dispatch::{drain_budget, wake_pending, BUDGET_OVERRIDE};

    /// How long one drain answers requests when no test replaced it.
    pub const DRAIN_BUDGET: Duration = crate::dispatch::DRAIN_BUDGET;

    /// Run and log a call as a connection's worker does.
    pub fn run_logged(
        params: &Value,
        wire_bytes: usize,
        caller: &crate::server::Caller,
        call: impl FnOnce(&Value) -> Value,
        respond: impl FnOnce(Value) -> String,
    ) -> String {
        crate::dispatch::run_logged(params, wire_bytes, caller, call, respond)
    }
}

/// The two action tools' handlers and declarations.
pub mod actions {
    use serde_json::Value;

    use crate::{CallScope, McpShared};

    /// Run `list_actions`.
    pub fn list_call(shared: &McpShared, arguments: &Value, scope: &CallScope) -> Value {
        crate::actions::list_call(shared, arguments, scope)
    }

    /// Run `run_action`.
    pub fn run_call(shared: &McpShared, arguments: &Value, scope: &CallScope) -> Value {
        crate::actions::run_call(shared, arguments, scope)
    }

    /// The `list_actions` declaration.
    pub fn list_schema() -> Value {
        crate::actions::list_schema()
    }

    /// The `run_action` declaration.
    pub fn run_schema() -> Value {
        crate::actions::run_schema()
    }
}

/// One tool's handler, wrapped: its module is public to the host for its request types, while the
/// handler itself is not part of that surface.
macro_rules! handlers {
    ($($module:ident: $handler:ident, $schema:ident $(, $hook:ident)?;)+) => {
        $(
            #[doc = concat!("The `", stringify!($module), "` tool handler the host's tests call.")]
            pub mod $module {
                $(pub use crate::$module::$hook;)?

                /// Run the tool as a connection's worker does.
                pub fn $handler(
                    shared: &crate::McpShared,
                    arguments: &serde_json::Value,
                    scope: &crate::CallScope,
                ) -> serde_json::Value {
                    crate::$module::$handler(shared, arguments, scope)
                }

                /// The tool's declaration.
                pub fn schema() -> serde_json::Value {
                    crate::$module::$schema()
                }
            }
        )+
    };
}

handlers! {
    cells: call, schema, BEFORE_FORMAT;
    inspect: call, schema, BEFORE_FORMAT;
    io_tap: call, schema, BEFORE_FORMAT;
    mouse: call, schema;
    resize: call, schema;
}

#[cfg(unix)]
pub use crate::endpoint_unix::TEST_ENDPOINT_DIR;

/// The server's private state and steps, for a host test that queues work, revokes it or reads a
/// counter. Each method does what the same-named private item does; inside this crate the private
/// item is the one a call reaches.
pub trait SharedInternals {
    /// The generation a call is admitted under.
    fn generation(&self) -> u64;
    /// Revoke every admitted call, as a configuration change does.
    fn revoke_admitted(&self);
    /// Put `request` in the inbox without waking the host.
    fn queue(&self, request: LoopRequest);
    /// How many requests wait in the inbox.
    fn queued(&self) -> usize;
    /// Run `check` on the inbox under its lock.
    fn with_inbox(&self, check: &mut dyn FnMut(&[LoopRequest]));
    /// How many connect notices hold a place in the queue.
    fn pending_notices(&self) -> u64;
    /// The configured connection limit.
    fn connection_limit(&self) -> u64;
    /// The live connections.
    fn connections(&self) -> u64;
    /// Report `count` live connections.
    fn set_connections(&self, count: u64);
    /// Queue `call` and wait for the host's reply, as a tool call does.
    fn ask(&self, call: LoopCall, scope: &CallScope) -> LoopReply;
    /// Queue a notice.
    fn notify(&self, text: String) -> bool;
    /// Post one wake for queued requests.
    fn wake(&self) -> bool;
    /// Count `bytes` as buffered by a connection.
    fn hold_bytes(&self, bytes: usize);
    /// Uncount [`Self::hold_bytes`].
    fn release_bytes(&self, bytes: usize);
    /// Register `signal` as one a wait sleeps on.
    fn register_waiter(&self, signal: &Arc<PaneSignal>) -> WaiterGuard<'_>;
    /// Close `session` and queue its departure notice, as its connection's end does.
    fn depart(&self, session: AgentSessionId);
}

impl SharedInternals for McpShared {
    // Ordering: generation Acquire, as an admission reads it.
    fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    // Ordering: generation AcqRel, as a configuration change bumps it.
    fn revoke_admitted(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    fn queue(&self, request: LoopRequest) {
        self.inbox.lock().push(request);
    }

    fn queued(&self) -> usize {
        self.inbox.lock().len()
    }

    fn with_inbox(&self, check: &mut dyn FnMut(&[LoopRequest])) {
        check(&self.inbox.lock());
    }

    // Ordering: pending_notices Acquire pairs with the slot release.
    fn pending_notices(&self) -> u64 {
        self.pending_notices.load(Ordering::Acquire)
    }

    // Ordering: connection_limit Acquire, as the listener reads it.
    fn connection_limit(&self) -> u64 {
        self.connection_limit.load(Ordering::Acquire)
    }

    // Ordering: connections Acquire pairs with a closing connection's decrement.
    fn connections(&self) -> u64 {
        self.connections.load(Ordering::Acquire)
    }

    // Ordering: connections Release, as a new connection publishes it.
    fn set_connections(&self, count: u64) {
        self.connections.store(count, Ordering::Release);
    }

    fn ask(&self, call: LoopCall, scope: &CallScope) -> LoopReply {
        McpShared::ask(self, call, scope)
    }

    fn notify(&self, text: String) -> bool {
        McpShared::notify(self, text)
    }

    fn wake(&self) -> bool {
        McpShared::wake(self)
    }

    fn hold_bytes(&self, bytes: usize) {
        McpShared::hold_bytes(self, bytes);
    }

    fn release_bytes(&self, bytes: usize) {
        McpShared::release_bytes(self, bytes);
    }

    fn register_waiter(&self, signal: &Arc<PaneSignal>) -> WaiterGuard<'_> {
        McpShared::register_waiter(self, signal)
    }

    fn depart(&self, session: AgentSessionId) {
        let departure = self.sessions.close(session);
        self.report_departure(session, departure);
    }
}

/// The session steps a connection takes, for a host test that plays one.
pub trait SessionInternals {
    /// Start a connection's session.
    fn open_connection(
        &self,
        in_flight: Option<Arc<AtomicBool>>,
        closed: Arc<AtomicBool>,
    ) -> AgentSessionId;
    /// End `session`; whether it was live.
    fn close(&self, session: AgentSessionId) -> bool;
    /// Record the client's self-reported name.
    fn set_client(&self, session: AgentSessionId, client: Option<String>);
    /// Count one tool call at `now`.
    fn record_call(&self, session: AgentSessionId, now: Instant) -> Option<String>;
}

impl SessionInternals for LiveSessions {
    fn open_connection(
        &self,
        in_flight: Option<Arc<AtomicBool>>,
        closed: Arc<AtomicBool>,
    ) -> AgentSessionId {
        LiveSessions::open_connection(self, in_flight, closed)
    }

    fn close(&self, session: AgentSessionId) -> bool {
        LiveSessions::close(self, session).is_some()
    }

    fn set_client(&self, session: AgentSessionId, client: Option<String>) {
        LiveSessions::set_client(self, session, client);
    }

    fn record_call(&self, session: AgentSessionId, now: Instant) -> Option<String> {
        LiveSessions::record_call(self, session, now)
    }
}

/// The registry steps a session's connection takes.
pub trait ResumeInternals {
    /// Mint a token for `session`, whose calls hold `in_flight` while they run.
    fn connect(&self, session: AgentSessionId, in_flight: Option<Arc<AtomicBool>>);
    /// Mark `session` closed.
    fn disconnect(&self, session: AgentSessionId);
    /// The token `session` holds.
    fn token_of(&self, session: AgentSessionId) -> Option<ResumeToken>;
}

impl ResumeInternals for ResumeRegistry {
    fn connect(&self, session: AgentSessionId, in_flight: Option<Arc<AtomicBool>>) {
        ResumeRegistry::connect(self, session, in_flight);
    }

    fn disconnect(&self, session: AgentSessionId) {
        ResumeRegistry::disconnect(self, session);
    }

    fn token_of(&self, session: AgentSessionId) -> Option<ResumeToken> {
        ResumeRegistry::token_of(self, session)
    }
}

/// `token` as an agent holds it, to check that no log carries it.
pub fn token_hex(token: ResumeToken) -> String {
    token.to_hex()
}

/// How a pane of `owner` reads to `session`, as `list_panes` reports it.
pub fn owner_view(
    shared: &McpShared,
    owner: agents::PaneOwner,
    session: AgentSessionId,
) -> &'static str {
    agents::OwnerView::of(owner, session, |other| shared.sessions.contains(other)).as_str()
}

/// A reader's hold on a pane's parser, whose release tells the host.
pub trait EntryInternals {
    /// Take the parser only if it is free.
    fn try_parser(&self) -> Option<EntryGuard<'_>>;
    /// Take the parser within `wait`.
    fn try_parser_for(&self, wait: Duration) -> Option<EntryGuard<'_>>;
}

impl EntryInternals for PaneEntry {
    fn try_parser(&self) -> Option<EntryGuard<'_>> {
        PaneEntry::try_parser(self)
    }

    fn try_parser_for(&self, wait: Duration) -> Option<EntryGuard<'_>> {
        PaneEntry::try_parser_for(self, wait)
    }
}

/// A scope of its own making, for a host test that queues requests without a connection.
pub trait ScopeInternals: Sized {
    /// A scope admitted under `generation` whose client is gone once `closed` is set.
    fn at(generation: u64, closed: Arc<AtomicBool>, session: AgentSessionId) -> Self;
    /// A scope admitted now for `session`, whose client is gone once `closed` is set.
    fn admit_for(shared: &McpShared, closed: &Arc<AtomicBool>, session: AgentSessionId) -> Self;
    /// The same client admitted again, under the current generation.
    fn readmit(&self, shared: &McpShared) -> Self;
    /// The scope's session.
    fn session(&self) -> AgentSessionId;
    /// Mark the client gone.
    fn close(&self);
    /// Whether `request` was queued under this scope.
    fn admitted(&self, request: &LoopRequest) -> bool;
    /// A request for `call` as this scope would queue it, and where its reply arrives.
    fn request(&self, call: LoopCall, deadline: Instant) -> (LoopRequest, Receiver<LoopReply>);
}

impl ScopeInternals for CallScope {
    fn at(generation: u64, closed: Arc<AtomicBool>, session: AgentSessionId) -> Self {
        Self { closed, generation, session }
    }

    fn admit_for(shared: &McpShared, closed: &Arc<AtomicBool>, session: AgentSessionId) -> Self {
        CallScope::admit_for(shared, closed, session)
    }

    fn readmit(&self, shared: &McpShared) -> Self {
        Self::admit_for(shared, &self.closed, self.session)
    }

    fn session(&self) -> AgentSessionId {
        self.session
    }

    // Ordering: closed Release pairs with the Acquire in `LoopRequest::revoked`.
    fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }

    fn admitted(&self, request: &LoopRequest) -> bool {
        request.generation == self.generation && Arc::ptr_eq(&request.closed, &self.closed)
    }

    fn request(&self, call: LoopCall, deadline: Instant) -> (LoopRequest, Receiver<LoopReply>) {
        let (reply, answer) = sync_channel(1);
        let request = LoopRequest {
            call,
            generation: self.generation,
            deadline,
            closed: Arc::clone(&self.closed),
            session: self.session,
            claim: RequestClaim::default(),
            reply,
        };
        (request, answer)
    }
}

/// `entry` as `list_panes` lists it to an agent that may read it, under a fresh budget.
pub fn pane_summary(entry: &PaneEntry) -> Value {
    let budget_ends = Instant::now() + crate::tools_read::LIST_BUDGET;
    let mut text_budget = crate::reply_budget::ReplyBudget::new();
    crate::tools_read::pane_summary(entry, budget_ends, &mut text_budget, false)
}

/// The most keys one `send_keys` call takes.
pub const MAX_KEYS: usize = crate::keys::MAX_KEYS;

/// Every key `names` names, or why the call is refused whole.
pub fn parse_keys(names: &[String]) -> Result<Vec<KeySpec>, KeysError> {
    crate::keys::parse_keys(names)
}

/// The size a `resize` call's `arguments` name, or `None` when they are invalid.
pub fn parse_size(arguments: &Value) -> Option<crate::resize::Size> {
    crate::resize::parse_size(arguments)
}

/// The stamp a run compares typing at `at` with.
pub fn typing_stamp(at: Instant) -> u64 {
    crate::run::typing_stamp(at)
}

/// A resolved pane over a fresh parser with `scrollback` lines of history, as the loop hands one
/// to a connection.
pub fn test_entry(cols: u16, rows: u16, scrollback: usize) -> PaneEntry {
    let mut grid = sonicterm_grid::grid::Grid::new(cols, rows);
    grid.set_scrollback_limit(scrollback);
    PaneEntry {
        pane_id: 7,
        metadata: None,
        tab_title: None,
        creator: agents::PaneOwner::User,
        parser: Arc::new(Mutex::new(Parser::new_with_staging_pool(
            grid,
            None,
            sonicterm_vt::vt::CaptureStagingPool::new(),
        ))),
        server: None,
        output_generation: Arc::new(AtomicU64::new(0)),
        exit_status: Arc::new(OnceLock::new()),
        change_signal: Arc::default(),
        run_typed_at: Arc::new(AtomicU64::new(0)),
        agent_run: Arc::new(AtomicBool::new(false)),
    }
}

/// Lines of a `BufRead`, used by the Unix endpoint tests to read replies.
#[cfg(unix)]
pub fn read_reply_line(reader: &mut impl std::io::BufRead) -> Option<serde_json::Value> {
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    serde_json::from_str(line.trim_end()).ok()
}

/// The reading end of an in-memory byte pipe; an empty read waits [`READ_POLL`] then reports
/// `TimedOut`, and a dropped sender reads as end of stream, like the real endpoints.
struct ChannelReader {
    /// Chunks from the other end.
    chunks: Receiver<Vec<u8>>,
    /// The unread rest of the current chunk.
    pending: Vec<u8>,
}

impl Read for ChannelReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.pending.is_empty() {
            // When: `pending` is spent, the next chunk is awaited as long as a socket read would.
            match self.chunks.recv_timeout(READ_POLL) {
                Ok(chunk) => self.pending = chunk,
                Err(RecvTimeoutError::Timeout) => {
                    // When: a `Timeout` passed with no chunk, the read ends as a socket's does.
                    return Err(ErrorKind::TimedOut.into());
                }
                Err(RecvTimeoutError::Disconnected) => {
                    // When: the sender is `Disconnected`, the stream has ended.
                    return Ok(0);
                }
            }
        }
        let count = buffer.len().min(self.pending.len());
        buffer[..count].copy_from_slice(&self.pending[..count]);
        self.pending.drain(..count);
        Ok(count)
    }
}

/// The writing end of an in-memory byte pipe; writing after the reader is gone fails.
struct ChannelWriter(Sender<Vec<u8>>);

impl Write for ChannelWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.0.send(buffer.to_vec()).map_err(|_| io::Error::from(ErrorKind::BrokenPipe))?;
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The client's side of one in-memory connection.
pub struct Client {
    /// Bytes to the server; `None` once the client hung up.
    to_server: Option<ChannelWriter>,
    /// Replies from the server; `None` once the client stopped reading.
    from_server: Option<BufReader<ChannelReader>>,
}

impl Client {
    /// Close the client's end, as a bridge that exits does.
    pub fn hang_up(&mut self) {
        self.to_server = None;
    }

    /// Drop the reading end while still able to send, so the server's next write fails.
    pub fn stop_reading(&mut self) {
        self.from_server = None;
    }

    /// The reading end.
    fn reader(&mut self) -> &mut BufReader<ChannelReader> {
        self.from_server.as_mut().expect("still reading")
    }

    /// Send one JSON value as a line.
    pub fn send(&mut self, value: &Value) {
        let mut line = serde_json::to_vec(value).unwrap();
        line.push(b'\n');
        self.to_server.as_mut().expect("still connected").write_all(&line).unwrap();
    }

    /// The next reply, waiting through read timeouts for up to five seconds.
    pub fn reply(&mut self) -> Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let mut line = String::new();
            match std::io::BufRead::read_line(self.reader(), &mut line) {
                Ok(0) => panic!("the server closed the connection"),
                Ok(_) => {
                    // When: `Ok` carries bytes, the reader returned one whole reply line.
                    return serde_json::from_str(line.trim_end()).unwrap();
                }
                Err(error) if error.kind() == ErrorKind::TimedOut && Instant::now() < deadline => {
                    // When: `error` is `TimedOut` before `deadline`, the reply may still come.
                    continue;
                }
                Err(error) => panic!("no reply: {error}"),
            }
        }
    }

    /// Whether the server closed its end within five seconds.
    pub fn sees_eof(&mut self) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let mut line = String::new();
            // A late reply or a read timeout leaves the end still to come.
            let closed = matches!(std::io::BufRead::read_line(self.reader(), &mut line), Ok(0));
            if closed {
                // When: `closed`, the server's end of the stream was read.
                return true;
            }
        }
        false
    }
}

/// A connected client and the server-side transport for it.
pub fn connection() -> (Client, Transport) {
    let (client_tx, server_rx) = channel();
    let (server_tx, client_rx) = channel();
    let client = Client {
        to_server: Some(ChannelWriter(client_tx)),
        from_server: Some(BufReader::new(ChannelReader { chunks: client_rx, pending: Vec::new() })),
    };
    let transport = Transport {
        reader: Box::new(ChannelReader { chunks: server_rx, pending: Vec::new() }),
        writer: Box::new(ChannelWriter(server_tx)),
    };
    (client, transport)
}

/// A JSON-RPC request line.
pub fn call(id: u64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

/// A `tools/call` request for `name` with `arguments`.
pub fn tool(id: u64, name: &str, arguments: Value) -> Value {
    call(id, "tools/call", json!({ "name": name, "arguments": arguments }))
}

/// Play the event loop for `shared`: answer every queued request with `entry` until stopped.
pub fn fake_loop(shared: &Arc<McpShared>, entry: PaneEntry) -> std::thread::JoinHandle<()> {
    let shared = Arc::clone(shared);
    std::thread::spawn(move || {
        while !shared.is_stopped() {
            for request in shared.take_requests() {
                let reply = match request.call {
                    LoopCall::ListPanes { .. } => LoopReply::Panes(vec![entry.clone()], None),
                    LoopCall::ResolvePane { pane_id } if pane_id == entry.pane_id => {
                        LoopReply::Pane(entry.clone())
                    }
                    LoopCall::ResolvePane { pane_id } => {
                        LoopReply::Refused("pane_gone", format!("no pane {pane_id}"))
                    }
                    LoopCall::Notice { .. } => {
                        // When: a `Notice` wants no reply, the fake loop shows nothing.
                        continue;
                    }
                    // The read-path tests never send control calls.
                    _ => LoopReply::Refused(
                        "unavailable",
                        "the fake loop runs no control calls".into(),
                    ),
                };
                let _ = request.reply.try_send(reply);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    })
}

/// Wait until `shared` reports `count` live connections, for up to five seconds.
pub fn wait_for_connections(shared: &McpShared, count: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if SharedInternals::connections(shared) == count {
            // When: `connections` reached `count`, the wait is over.
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// A recheck no wake under test may rely on.
pub const LONG_RECHECK: Duration = Duration::from_secs(10);

/// The bound a signalled wake meets with room to spare on a loaded runner.
pub const WAKE_BOUND: Duration = Duration::from_secs(5);

/// A regex wait for `pattern` bounded by 20 s, sleeping up to `recheck` between checks.
pub fn regex_wait(pattern: &str, recheck: Duration) -> WaitCondition {
    WaitCondition {
        regex: Some(regex::Regex::new(pattern).unwrap()),
        after: None,
        quiet: None,
        watch_exit: false,
        timeout: Duration::from_secs(20),
        recheck,
    }
}

/// A wait running on its own thread: its result, and the events it reports as it runs.
pub struct SpawnedWait {
    /// The waiting thread.
    pub handle: std::thread::JoinHandle<(WaitReason, Duration)>,
    /// What it reported so far.
    pub events: std::sync::mpsc::Receiver<WaitEvent>,
}

impl SpawnedWait {
    /// Block until the wait reports `event`, so the test acts only once the wait is in that state.
    pub fn until(&self, event: WaitEvent) {
        loop {
            let seen = self.events.recv_timeout(WAKE_BOUND).expect("the wait reported its state");
            if seen == event {
                // When: `seen` is the awaited `event`, the wait is in that state.
                return;
            }
        }
    }

    /// The wait's reason and how long it ran from its first check.
    pub fn join(self) -> (WaitReason, Duration) {
        self.handle.join().unwrap()
    }
}

/// Run `condition` on another thread, reporting its `WaitEvent`s to the returned handle.
pub fn spawn_wait(entry: &PaneEntry, condition: WaitCondition) -> SpawnedWait {
    spawn_wait_on(&McpShared::new(McpControl::Agent, None), entry, condition)
}

/// [`spawn_wait`] on a given server, so a test can revoke the wait's call.
pub fn spawn_wait_on(
    shared: &Arc<McpShared>,
    entry: &PaneEntry,
    condition: WaitCondition,
) -> SpawnedWait {
    let (shared, entry) = (Arc::clone(shared), entry.clone());
    let (sender, events) = std::sync::mpsc::channel();
    let handle = std::thread::spawn(move || {
        // `Parked` comes from inside the signal's wait, with its mutex held, so a publication sent
        // after it must take that mutex after the waiter is registered and must notify it.
        let parked = sender.clone();
        crate::pane_signal::PARK_HOOK.with_borrow_mut(|hook| {
            *hook = Some(Box::new(move || {
                let _ = parked.send(WaitEvent::Parked);
            }));
        });
        WAIT_OBSERVER.with_borrow_mut(|observer| *observer = Some(sender));
        let started = Instant::now();
        let outcome = wait_until(
            &shared,
            &entry,
            &condition,
            &CallScope::admit(&shared, &Arc::new(AtomicBool::new(false))),
        );
        (outcome.reason, started.elapsed())
    });
    SpawnedWait { handle, events }
}
