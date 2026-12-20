//! The read tools: `list_panes`, `read_pane` and `wait_for`; `search_pane` and `command_history`
//! live in `history.rs`.
//!
//! The event loop resolves panes and optional device diagnostics. The connection worker
//! performs bounded parser reads, regex matching and serialization.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use regex::RegexBuilder;
use serde_json::{json, Value};
use sonicterm_grid::grid::RowToken;

use super::agents::OwnerView;
use super::jsonrpc::{tool_error, tool_result};
use super::read::{read_pane, ReadLimits, ReadLine, ReadMode, ReadSnapshot, PARSER_WAIT};
use super::reply_budget::{omit, reply_bytes_limit, Omission, ReplyBudget};
use super::{CallScope, Caller, LoopCall, LoopReply, McpShared, PaneEntry, TabTitle};

/// How soon `wait_for` reads again while the parser was busy or a scan stopped at its budget:
/// that work is pending on the wait itself, so no pane change will announce it.
pub(crate) const WAIT_POLL: Duration = Duration::from_millis(50);
/// The longest an idle `wait_for` sleeps between checks. Output and exit wake it at once through
/// the pane's change signal; this bound is for revocation (a closed client, a stopped or changed
/// server), which the pane does not announce.
pub(crate) const WAIT_RECHECK: Duration = Duration::from_millis(250);
/// The total time `list_panes` spends waiting for busy parsers across every pane.
pub(crate) const LIST_BUDGET: Duration = Duration::from_millis(50);
/// How long a wait keeps scanning a closed pane's published output (a busy parser or a scan
/// backlog) before it reports `pane_closed` with the rest unscanned.
pub(crate) const CLOSE_DRAIN: Duration = Duration::from_secs(1);
/// The default and largest `wait_for` timeouts.
pub(crate) const DEFAULT_WAIT: Duration = Duration::from_secs(30);
/// The largest timeout a caller may ask for.
pub(crate) const MAX_WAIT: Duration = Duration::from_secs(120);
/// The compiled-size limit for a `wait_for` or `search_pane` regex.
pub(crate) const REGEX_SIZE_LIMIT: usize = 1 << 20;

/// Run one `tools/call`; every tool error comes back as a tool result with `isError`.
pub(crate) fn call(
    shared: &McpShared,
    caller: &Caller,
    params: &Value,
    scope: &CallScope,
) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let empty = json!({});
    let arguments = params.get("arguments").unwrap_or(&empty);
    let mut result = match name {
        "list_panes" => list_panes(shared, caller, scope, arguments["include_memory"] == true),
        "read_pane" => read_pane_tool(shared, arguments, scope),
        "wait_for" => wait_for(shared, arguments, scope),
        "search_pane" => history::search_pane_tool(shared, arguments, scope),
        "command_history" => history::command_history_tool(shared, arguments, scope),
        other => super::tools_control::call(shared, other, arguments, scope)
            .unwrap_or_else(|| tool_error("unknown_tool", &format!("no tool named {other:?}"))),
    };
    if scope.revoked(shared) {
        // A call revoked after its work ran returns no pane text, only the refusal.
        result = tool_error("revoked", "the server was disabled or changed during the call");
    }
    // The call's log line is written by the connection's worker, from the reply's wire length.
    result
}

/// The `pane_id` argument as a pane id, from a string or a number.
pub(crate) fn pane_id_arg(arguments: &Value) -> Option<u64> {
    match arguments.get("pane_id")? {
        Value::String(text) => text.parse().ok(),
        other => other.as_u64(),
    }
}

/// Resolve `pane_id` on the event loop, or the tool error explaining why it cannot be read.
pub(crate) fn resolve(
    shared: &McpShared,
    arguments: &Value,
    scope: &CallScope,
) -> Result<PaneEntry, Value> {
    let Some(pane_id) = pane_id_arg(arguments) else {
        // When: `pane_id_arg` finds no usable id, the call is refused before reaching the loop.
        return Err(tool_error("invalid_arguments", "pane_id is required"));
    };
    match shared.ask(LoopCall::ResolvePane { pane_id }, scope) {
        LoopReply::Pane(entry) => Ok(entry),
        LoopReply::Refused(code, message) => Err(tool_error(code, &message)),
        _ => Err(tool_error("internal", "unexpected reply")),
    }
}

/// Resolve panes on the loop, then read their live fields under a shared parser budget.
fn list_panes(shared: &McpShared, caller: &Caller, scope: &CallScope, memory: bool) -> Value {
    let (entries, metal) = match shared.ask(LoopCall::ListPanes { include_memory: memory }, scope) {
        LoopReply::Panes(entries, metal) => (entries, metal),
        LoopReply::Refused(code, message) => {
            // When: Refused carries the loop's reason, preserve its code and message for the client.
            return tool_error(code, &message);
        }
        _ => {
            // When: the ask answered with another LoopReply, it cannot supply a pane listing.
            return tool_error("internal", "unexpected reply");
        }
    };
    // One budget for every parser probe, so many busy panes cannot stretch the call: once it is
    // spent, later panes are listed without their live details.
    let budget_ends = Instant::now() + LIST_BUDGET;
    // One byte budget for every pane's program-supplied text, so many long values share it.
    let mut text_budget = ReplyBudget::new();
    let status_text = shared.program_status_text();
    // Use one scope for the reply budget, the reported permission and the optional field.
    let read = shared.read();
    let live = |session| shared.sessions.contains(session);
    let self_pane = caller.self_pane.filter(|id| entries.iter().any(|entry| entry.pane_id == *id));
    let listing = |panes: Vec<Value>, partial: bool, truncated_panes: usize| {
        let mut content = json!({
            "self_pane_id": self_pane.map(|id| id.to_string()),
            "instance_pid": std::process::id(),
            "control": super::lifecycle::control_name(shared.control()),
            "read": read.as_str(),
            "partial": partial,
            "truncated_panes": truncated_panes,
            "panes": panes,
        });
        if memory && read == super::McpRead::Any {
            content["metal_current_allocated_bytes"] = json!(metal);
        }
        tool_result(&format!("{} pane(s)", panes.len()), content)
    };
    // The whole result stays within its bound: the result without panes, with `false` and every
    // count at its widest (the summary's digits added), leaves the room the pane records may take.
    let envelope_bytes = listing(Vec::new(), false, entries.len()).to_string().len()
        + entries.len().to_string().len();
    let room_bytes = reply_bytes_limit().saturating_sub(envelope_bytes);
    let (mut used_bytes, mut panes) = (0, Vec::new());
    for entry in &entries {
        let mut pane = pane_summary(entry, budget_ends, &mut text_budget, status_text);
        pane["owner"] = json!(OwnerView::of(entry.creator, scope.session, live).as_str());
        // A record costs its serialized length and the comma before the next one.
        let cost_bytes = pane.to_string().len() + 1;
        if used_bytes + cost_bytes > room_bytes {
            // When: this record would carry the result past `room_bytes`, it and later panes are only counted.
            break;
        }
        used_bytes += cost_bytes;
        panes.push(pane);
    }
    let truncated_panes = entries.len() - panes.len();
    // Any budget omission, a pane left out or a skipped probe means the listing is incomplete.
    let partial = truncated_panes > 0
        || text_budget.omitted()
        || panes.iter().any(|pane| pane["details"] == "skipped");
    listing(panes, partial, truncated_panes)
}

/// One pane's entry in `list_panes`. Its parser is taken once, waiting at most until
/// `budget_ends` and never longer than [`PARSER_WAIT`]; a pane reached after the budget is listed
/// with `"details": "skipped"` and no live fields. Its titles, directory, user variables and
/// program status records are charged to `text_budget`; `status_text` adds the records' free text.
fn pane_summary(
    entry: &PaneEntry,
    budget_ends: Instant,
    text_budget: &mut ReplyBudget,
    status_text: bool,
) -> Value {
    // The loop always fills the position for `list_panes`; an entry without one lists nulls
    // rather than failing the whole call.
    let metadata = entry.metadata;
    let mut pane = json!({
        "pane_id": entry.pane_id.to_string(),
        "window_index": metadata.map(|position| position.window_index),
        "tab_index": metadata.map(|position| position.tab_index),
        "active": metadata.map(|position| position.active),
        "readonly": metadata.map(|position| position.readonly),
        "agent_owned": entry.creator.is_agent(),
    });
    match entry.tab_title.as_deref() {
        Some(TabTitle::Label { text, .. }) => {
            text_budget.place(&mut pane, "tab_title", json!(text))
        }
        Some(TabTitle::Unreadable) => omit(&mut pane, "tab_title", Omission::Unreadable),
        None => pane["tab_title"] = Value::Null,
    }
    let wait = budget_ends.saturating_duration_since(Instant::now()).min(PARSER_WAIT);
    if wait.is_zero() {
        // When: the `wait` is zero because the list's `budget_ends` passed, details are skipped.
        pane["details"] = json!("skipped");
        return pane;
    }
    let Some(guard) = entry.try_parser_for(wait) else {
        // When: `try_parser_for` misses, the pane is listed without its live details.
        pane["busy"] = json!(true);
        return pane;
    };
    // Only owned copies and the user-variable snapshot leave the guard; the JSON is built after
    // it is released, so serializing many panes never holds a parser.
    let grid = guard.grid();
    let (cols, rows, alt_screen) = (grid.cols, grid.rows, grid.is_alt());
    let shell_integration = grid.newest_prompt().is_some_and(|region| region.input_start.is_some());
    let title = guard.title().map(str::to_owned);
    let icon_title = guard.icon_title().map(str::to_owned);
    let cwd = guard.osc7_cwd().map(|cwd| cwd.path.clone());
    let shell_state = guard.shell_integration_state();
    let user_vars = guard.user_vars();
    let program_status = guard.program_status();
    drop(guard);
    #[cfg(test)]
    SUMMARY_HOOK.with_borrow(|hook| hook.as_ref().map(|hook| hook(entry)));
    text_budget.place(&mut pane, "title", json!(title));
    text_budget.place(&mut pane, "icon_title", json!(icon_title));
    // Oldest first, as a list: a JSON object would not keep the order they were set in.
    let user_vars: Vec<Value> =
        user_vars.iter().map(|(name, value)| json!({ "name": name, "value": value })).collect();
    text_budget.place(&mut pane, "user_vars", Value::Array(user_vars));
    // The most urgent state is fixed-size and outside the budget, so it stays when the list is
    // omitted; past the status sublimit only the records' free text is dropped, never cut.
    let top = program_status.summary().top;
    pane["program_state"] = json!(top.map(|top| top.state.as_str()));
    text_budget.place_status(
        &mut pane,
        "program_status",
        super::read::program_status_json(&program_status, status_text),
        super::read::program_status_json(&program_status, false),
    );
    text_budget.place(&mut pane, "cwd", json!(cwd));
    pane["cols"] = json!(cols);
    pane["rows"] = json!(rows);
    pane["alt_screen"] = json!(alt_screen);
    pane["shell_integration"] = json!(shell_integration);
    pane["shell_integration_state"] = json!(shell_state.as_str());
    pane["exited"] = json!(entry.exit_status.get().is_some());
    pane
}

/// `read_pane`: resolves the pane under the read scope, then reads it.
fn read_pane_tool(shared: &McpShared, arguments: &Value, scope: &CallScope) -> Value {
    match resolve(shared, arguments, scope) {
        Ok(entry) => read_reply(&entry, arguments),
        // Resolving the pane failed: its tool error is the result.
        Err(error) => error,
    }
}

/// Read the resolved `entry` as `arguments` ask and build the tool result.
pub(crate) fn read_reply(entry: &PaneEntry, arguments: &Value) -> Value {
    let before = match history::before_row_arg(arguments) {
        Ok(before) => before,
        Err(error) => {
            // When: `before_row_arg` could not decode the token, its tool `error` is the result.
            return error;
        }
    };
    let seq = match history::seq_arg(arguments) {
        Ok(seq) => seq,
        Err(error) => {
            // When: `seq_arg` found a `seq` that is not an integer, its tool `error` is the result.
            return error;
        }
    };
    let mode = match arguments.get("mode").and_then(Value::as_str).unwrap_or("tail") {
        "history" if seq.is_none() => ReadMode::History { before },
        "last_command" if before.is_none() => ReadMode::LastCommand { seq },
        _ if before.is_some() => {
            // When: `before` was given for any mode but history, it has no page to bound.
            return tool_error("invalid_arguments", "before_row applies only to mode \"history\"");
        }
        _ if seq.is_some() => {
            // When: `seq` was given for any mode but last_command, it names no read.
            return tool_error("invalid_arguments", "seq applies only to mode \"last_command\"");
        }
        "screen" => ReadMode::Screen,
        "tail" => ReadMode::Tail,
        other => {
            // When: the requested mode, `other`, is not one of the four, the call is refused.
            return tool_error("invalid_arguments", &format!("unknown mode {other:?}"));
        }
    };
    let limits = ReadLimits::clamped(
        arguments.get("max_lines").and_then(Value::as_u64),
        arguments.get("max_bytes").and_then(Value::as_u64),
    );
    let (snapshot, structured) = read_with_generation(entry, mode, limits);
    if let Some(refusal) = snapshot.refused {
        // When: the history cursor or command `seq` was `refused`, its code is the result.
        return tool_error(refusal.as_str(), refusal.message());
    }
    let summary = format!(
        "{} line(s){}",
        snapshot.lines.len(),
        if snapshot.truncated { ", truncated" } else { "" }
    );
    tool_result(&summary, structured)
}

/// Read `entry` and build its structured result. The generation is loaded before the read: every
/// batch published up to it is in the snapshot. Parsing precedes publication, so the snapshot may
/// also hold later text: "at least", never "exactly".
// Ordering: output_generation Acquire pairs with the VT worker's Release publish after each batch.
pub(crate) fn read_with_generation(
    entry: &PaneEntry,
    mode: ReadMode,
    limits: ReadLimits,
) -> (ReadSnapshot, Value) {
    let generation = entry.output_generation.load(Ordering::Acquire);
    #[cfg(test)]
    READ_HOOK.with_borrow(|hook| hook.as_ref().map(|hook| hook()));
    let mut snapshot = read_pane(entry, mode, limits);
    // The JSON is built after the parser was released; each line's text moves into it, and the
    // snapshot keeps its row tokens and counts for the caller's summary.
    let lines = snapshot.lines.iter_mut().map(|line| std::mem::take(&mut line.text)).collect();
    let structured = snapshot_json(&snapshot, entry, generation, lines);
    (snapshot, structured)
}

/// A test's check, run with the pane `pane_summary` is building.
#[cfg(test)]
pub(crate) type SummaryHook = Box<dyn Fn(&PaneEntry)>;

#[cfg(test)]
thread_local! {
    /// Run where `pane_summary` starts building a pane's JSON, so a test can check that the
    /// parser guard is already released there.
    pub(crate) static SUMMARY_HOOK: std::cell::RefCell<Option<SummaryHook>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// Run between `read_pane_tool`'s generation load and its read, so a test can publish a batch
    /// at exactly that point.
    pub(crate) static READ_HOOK: std::cell::RefCell<Option<Box<dyn Fn()>>> =
        const { std::cell::RefCell::new(None) };
}

/// A read's structured result: `generation` was loaded before the read (the snapshot holds at
/// least every batch up to it) and `current_generation` after it. The line texts are passed in
/// already taken from the snapshot, so they move into the JSON instead of being copied.
// Ordering: output_generation Acquire pairs with the VT worker's Release publish after each batch.
fn snapshot_json(
    snapshot: &ReadSnapshot,
    entry: &PaneEntry,
    generation: u64,
    lines: Vec<String>,
) -> Value {
    let mut result = json!({
        "pane_id": entry.pane_id.to_string(),
        "end_row": snapshot.lines.last().map(|line| encode_token(line.row)),
        // The oldest covered row: a history page passes it as the next `before_row`.
        "first_row": snapshot.first_row.map(encode_token),
        "at_start": snapshot.at_start,
        // A returned line is only part of its logical line (history pages only).
        "cut": snapshot.lines.iter().any(|line| line.cut),
        "cursor": { "row": snapshot.cursor.0, "col": snapshot.cursor.1 },
        "size": { "cols": snapshot.size.0, "rows": snapshot.size.1 },
        "alt_screen": snapshot.alt_screen,
        "generation": generation,
        "current_generation": entry.output_generation.load(Ordering::Acquire),
        "truncated": snapshot.truncated,
        "busy": snapshot.busy,
        "exit_code": snapshot.exit_code,
        "output_truncated": snapshot.output_truncated,
        "no_command": snapshot.no_command,
        "shell_integration_state": snapshot.shell_state.map(|state| state.as_str()),
    });
    super::dispatch::insert_owned_lines(&mut result, lines);
    result
}

/// A row token as the opaque string a caller passes back as `after_row`.
pub(crate) fn encode_token(token: RowToken) -> String {
    format!("{}{}", if token.alt { "a" } else { "p" }, token.line)
}

/// Parse an `after_row` string back into a row token.
pub(crate) fn decode_token(text: &str) -> Option<RowToken> {
    let (screen, line) = text.split_at_checked(1)?;
    let alt = match screen {
        "a" => true,
        "p" => false,
        _ => {
            // When: the first character names neither screen, the token is malformed.
            return None;
        }
    };
    Some(RowToken { line: line.parse().ok()?, alt })
}

/// Why `wait_for` stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WaitReason {
    /// The regex matched an eligible row.
    Matched,
    /// The pane stayed quiet for `quiet_ms`.
    Quiet,
    /// The pane's process exited.
    Exited,
    /// The timeout passed first.
    Timeout,
    /// The client went away or the server stopped or changed.
    Revoked,
    /// The pane was closed before the condition was met; its earlier output was scanned first.
    PaneClosed,
}

impl WaitReason {
    /// Every reason, for the documentation check.
    #[cfg(test)]
    pub(crate) const ALL: [Self; 6] =
        [Self::Matched, Self::Quiet, Self::Exited, Self::Timeout, Self::Revoked, Self::PaneClosed];

    /// The reason's spelling in results.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Matched => "matched",
            Self::Quiet => "quiet",
            Self::Exited => "exited",
            Self::Timeout => "timeout",
            Self::Revoked => "revoked",
            Self::PaneClosed => "pane_closed",
        }
    }
}

/// `wait_for`: checks the pane's output counter and exit cell without any lock, reads a bounded
/// tail only when the counter moved, and sleeps on the pane's change signal in between.
// Ordering: output_generation Acquire pairs with the VT worker's Release publish after each batch.
fn wait_for(shared: &McpShared, arguments: &Value, scope: &CallScope) -> Value {
    let entry = match resolve(shared, arguments, scope) {
        Ok(entry) => entry,
        Err(error) => {
            // When: resolving the pane failed, its tool `error` is the result.
            return error;
        }
    };
    let regex = match regex_arg(arguments) {
        Ok(regex) => regex,
        Err(error) => {
            // When: `regex_arg` refused the pattern, its tool `error` is the result.
            return error;
        }
    };
    let stream = match super::stream_wait::wants_stream(arguments) {
        Ok(stream) => stream,
        Err(error) => {
            // When: `source` named neither screen nor stream, its tool `error` is the result.
            return error;
        }
    };
    if stream {
        // When: a `stream` wait was asked for, it runs on the output tap instead of the rows.
        return stream_wait_for(shared, &entry, arguments, regex, scope);
    }
    let after = match after_row_arg(arguments) {
        Ok(after) => after,
        Err(error) => {
            // When: `after_row_arg` could not decode the token, its tool `error` is the result.
            return error;
        }
    };
    let quiet = arguments.get("quiet_ms").and_then(Value::as_u64).map(Duration::from_millis);
    let watch_exit = arguments.get("exit").and_then(Value::as_bool).unwrap_or(false);
    if regex.is_none() && quiet.is_none() && !watch_exit {
        // When: no `regex`, `quiet` or `watch_exit` condition was given, there is nothing to wait on.
        return tool_error("invalid_arguments", "give regex, quiet_ms or exit");
    }
    let timeout = wait_timeout(arguments);
    #[cfg(test)]
    let recheck = shared.recheck_override.lock().unwrap_or(WAIT_RECHECK);
    #[cfg(not(test))]
    let recheck = WAIT_RECHECK;
    let condition = WaitCondition { regex, after, quiet, watch_exit, timeout, recheck };
    let outcome = wait_until(shared, &entry, &condition, scope);
    let mut structured = json!({
        "reason": outcome.reason.as_str(),
        // The counter the last inspection started from, and the counter when the wait answered: a
        // match or a timeout says nothing about batches after `generation`.
        "generation": outcome.inspected_generation,
        "current_generation": entry.output_generation.load(Ordering::Acquire),
        "missed_output": outcome.missed_output,
        "truncated": outcome.truncated,
        "screen_changed": outcome.screen_changed,
        "scan_complete": outcome.scan_complete,
        // Some output written during the wait was not checked, so a non-match proves nothing.
        "output_incomplete": outcome.missed_output || outcome.truncated || !outcome.scan_complete,
    });
    if let Some((line, row)) = outcome.matched {
        structured["line"] = json!(line);
        structured["row"] = json!(encode_token(row));
    }
    if let Some(code) = outcome.exit_code {
        structured["exit_code"] = json!(code);
    }
    if outcome.stale_row {
        // When: `stale_row` says `after_row` named the other screen, the token cannot apply.
        return tool_error("stale_row", "after_row belongs to the other screen");
    }
    tool_result(outcome.reason.as_str(), structured)
}

/// `wait_for` with `source: "stream"`: a regex is required and `after_row` is refused, since tap
/// offsets are not rows.
fn stream_wait_for(
    shared: &McpShared,
    entry: &PaneEntry,
    arguments: &Value,
    regex: Option<regex::Regex>,
    scope: &CallScope,
) -> Value {
    let Some(regex) = regex else {
        // When: no `regex` was given, a stream wait has nothing to look for.
        return tool_error("invalid_arguments", "source \"stream\" needs a regex");
    };
    if arguments.get("after_row").is_some() {
        // When: `after_row` `is_some`, its row token has no meaning in the printed stream.
        return tool_error("invalid_arguments", "after_row applies only to source \"screen\"");
    }
    let condition = super::stream_wait::StreamCondition {
        regex,
        watch_exit: arguments.get("exit").and_then(Value::as_bool).unwrap_or(false),
        quiet: arguments.get("quiet_ms").and_then(Value::as_u64).map(Duration::from_millis),
        timeout: wait_timeout(arguments),
        recheck: WAIT_RECHECK,
    };
    super::stream_wait::wait(shared, entry, &condition, scope)
}

/// The `timeout_ms` argument, defaulted and capped.
fn wait_timeout(arguments: &Value) -> Duration {
    arguments
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .map_or(DEFAULT_WAIT, |millis| Duration::from_millis(millis).min(MAX_WAIT))
}

/// The `regex` argument compiled within the size limits, `None` when absent.
pub(crate) fn regex_arg(arguments: &Value) -> Result<Option<regex::Regex>, Value> {
    let Some(pattern) = arguments.get("regex").and_then(Value::as_str) else {
        // When: no `regex` string was given, the wait has no pattern.
        return Ok(None);
    };
    RegexBuilder::new(pattern)
        .size_limit(REGEX_SIZE_LIMIT)
        .dfa_size_limit(REGEX_SIZE_LIMIT)
        .build()
        .map(Some)
        .map_err(|error| tool_error("invalid_arguments", &format!("bad regex: {error}")))
}

/// The `after_row` argument decoded, `None` when absent.
fn after_row_arg(arguments: &Value) -> Result<Option<RowToken>, Value> {
    let Some(text) = arguments.get("after_row").and_then(Value::as_str) else {
        // When: no after_row `text` was given, every row is eligible.
        return Ok(None);
    };
    decode_token(text)
        .map(Some)
        .ok_or_else(|| tool_error("invalid_arguments", "after_row is not a row token"))
}

/// What `wait_for` waits on.
pub(crate) struct WaitCondition {
    /// A pattern to match against eligible rows.
    pub(crate) regex: Option<regex::Regex>,
    /// Only rows after this one are eligible.
    pub(crate) after: Option<RowToken>,
    /// Stop when output has not changed for this long.
    pub(crate) quiet: Option<Duration>,
    /// Stop when the process exits.
    pub(crate) watch_exit: bool,
    /// Stop after this long regardless.
    pub(crate) timeout: Duration,
    /// The longest idle sleep between checks, [`WAIT_RECHECK`] outside tests. A test lengthens it
    /// so a wake that depends on it, rather than on the pane's change signal, misses its bound.
    pub(crate) recheck: Duration,
}

/// How a wait ended.
pub(crate) struct WaitOutcome {
    /// Why it stopped.
    pub(crate) reason: WaitReason,
    /// The matched line and its row, for `Matched`.
    pub(crate) matched: Option<(String, RowToken)>,
    /// The process's exit code, when it exited with one.
    pub(crate) exit_code: Option<i64>,
    /// `after_row` named the other screen.
    pub(crate) stale_row: bool,
    /// Rows written during the wait left the retained range before they were scanned, so a
    /// timeout is not proof that none of them matched.
    pub(crate) missed_output: bool,
    /// A line was too long to inspect whole and was not matched, so a timeout is not proof that
    /// it held no match.
    pub(crate) truncated: bool,
    /// The wait saw the screen switch. Text the program rewrote in place on a screen between two
    /// checks is outside the scan, so a match it overwrote may be missed.
    pub(crate) screen_changed: bool,
    /// Every row written so far was scanned. `false` when a wait ended (by a match, timeout, exit
    /// or revocation) with rows still unscanned on either screen, so those rows are unknown.
    pub(crate) scan_complete: bool,
    /// The output generation the wait's last completed regex inspection started from. Rows up to
    /// it may still be unscanned when `scan_complete` is false. `None` when no inspection completed
    /// (no regex, or the parser stayed busy).
    pub(crate) inspected_generation: Option<u64>,
}

/// Wait until `condition` holds, the client goes away, the server stops or changes since the
/// call was admitted, or the timeout passes. The first check runs immediately; quiet is measured
/// from the call. Between checks the wait sleeps on the pane's change signal, so output and exit
/// wake it at once; see [`wait_until_observed`] for the sleep bounds.
pub(crate) fn wait_until(
    shared: &McpShared,
    entry: &PaneEntry,
    condition: &WaitCondition,
    scope: &CallScope,
) -> WaitOutcome {
    wait_until_observed(shared, entry, condition, scope, || {})
}

/// [`wait_until`], calling `after_first_look` once, right after the wait's own first completed
/// inspection and before its next check; tests use it to write output at exactly that point.
///
/// Each check reads the change signal's sequence *before* it inspects the pane, then sleeps only
/// while that sequence is unchanged, so a change during the inspection is never slept through.
/// The sleep ends at the earliest of a change, the quiet deadline (only once every row was
/// scanned), the timeout and `recheck`. Pending work on the wait's own side (a busy parser, a
/// generation not yet inspected, a scan stopped at its budget) has no announcement, so it is
/// retried after [`WAIT_POLL`] instead.
// Ordering: output_generation Acquire pairs with the VT worker's Release publish; read alone.
pub(crate) fn wait_until_observed(
    shared: &McpShared,
    entry: &PaneEntry,
    condition: &WaitCondition,
    scope: &CallScope,
    after_first_look: impl FnOnce(),
) -> WaitOutcome {
    let mut after_first_look = Some(after_first_look);
    let started = Instant::now();
    // Registered for the whole wait, so a revocation wakes it rather than its next recheck.
    let _waiter = shared.register_waiter(&entry.change_signal);
    // Output movement and regex inspection are tracked apart: a busy parser defers the match, but
    // the movement still resets the quiet timer.
    let mut observed_generation = None;
    let mut inspected_generation = None;
    let mut last_change = started;
    // Where the forward scan resumes once the first inspection has read the tail.
    let mut cursor = super::scan::ScanCursors::default();
    let mut flags = ScanFlags::default();
    // When the wait first saw the pane closed; the final drain is bounded from then.
    let mut closed_since: Option<Instant> = None;
    let outcome = |reason, flags: ScanFlags, backlog: bool, inspected: Option<u64>| WaitOutcome {
        reason,
        matched: None,
        exit_code: None,
        stale_row: false,
        missed_output: flags.missed,
        truncated: flags.truncated,
        screen_changed: flags.screen_changed,
        scan_complete: !backlog,
        inspected_generation: inspected,
    };
    let pending = |inspected: Option<u64>, cursor: &super::scan::ScanCursors| {
        let current = entry.output_generation.load(Ordering::Acquire);
        scan_pending(condition.regex.is_some(), cursor.any_backlog(), inspected, current)
    };
    loop {
        #[cfg(test)]
        WAIT_CHECKS.with(|checks| checks.set(checks.get() + 1));
        // Read before anything is inspected, so a change during the checks below moves past it.
        let seen = entry.change_signal.sequence();
        // Read before the generation: output published before this close was seen is below the
        // generation loaded next, so it is scanned before `pane_closed` can be reported.
        let closed = entry.change_signal.is_closed();
        if closed && closed_since.is_none() {
            closed_since = Some(Instant::now());
        }
        if scope.revoked(shared) {
            // When: the call `scope` was `revoked` (closed, stopped or changed), the wait stops.
            let unscanned = pending(inspected_generation, &cursor);
            return outcome(WaitReason::Revoked, flags, unscanned, inspected_generation);
        }
        let exit_status = entry.exit_status.get().filter(|_| condition.watch_exit);
        if let Some(status) = exit_status {
            // When: `watch_exit` is on and the `exit_status` cell is set, the process exited.
            let unscanned = pending(inspected_generation, &cursor);
            let mut done = outcome(WaitReason::Exited, flags, unscanned, inspected_generation);
            done.exit_code = match status {
                sonicterm_types::PaneExitStatus::Code(code) => Some(i64::from(*code)),
                _ => None,
            };
            return done;
        }
        let generation = entry.output_generation.load(Ordering::Acquire);
        if observed_generation.is_some_and(|observed| observed != generation) {
            last_change = Instant::now();
        }
        observed_generation = Some(generation);
        // A scan that stopped at its budget continues on the next check without new output.
        let backlog = cursor.any_backlog();
        if inspected_generation != Some(generation) || backlog {
            // When: `generation` is new or a `backlog` remains, unscanned output may match.
            let checked = condition
                .regex
                .as_ref()
                .map(|regex| inspect(entry, regex, condition.after, &mut cursor, &mut flags));
            if let Some(TailCheck::Done(mut done)) = checked {
                // When: the inspection found a match or a stale token, the wait is `Done`.
                done.missed_output |= flags.missed;
                done.truncated |= flags.truncated;
                done.screen_changed |= flags.screen_changed;
                done.inspected_generation = Some(generation);
                return done;
            }
            // A busy parser leaves the generation uninspected, so the next check reads again.
            #[cfg(test)]
            if matches!(checked, Some(TailCheck::Busy)) {
                observe_wait(WaitEvent::Busy);
            }
            if !matches!(checked, Some(TailCheck::Busy)) {
                // A wait without a regex inspects nothing, so it reports no generation.
                inspected_generation = checked.is_some().then_some(generation);
                if let Some(observer) = after_first_look.take() {
                    observer();
                }
            }
        }
        let now = Instant::now();
        // Quiet means output stopped and every row was checked: rows a regex has not checked yet
        // hold it off, so a match still being scanned is not reported as quiet.
        let unscanned = pending(inspected_generation, &cursor);
        // Between computing `unscanned` and the close decision, a test publishes and closes here.
        #[cfg(test)]
        CLOSE_CHECK_HOOK.with_borrow(|hook| hook.as_ref().map(|hook| hook()));
        let drained = closed_since.is_some_and(|since| now.duration_since(since) >= CLOSE_DRAIN);
        if closed && (!unscanned || drained) {
            // When: the pane was `closed` before this check and its output is scanned, or the
            // `CLOSE_DRAIN` ran out with rows still `unscanned`, no condition can still be met.
            return outcome(WaitReason::PaneClosed, flags, unscanned, inspected_generation);
        }
        if !unscanned
            && condition.quiet.is_some_and(|quiet| now.duration_since(last_change) >= quiet)
        {
            // When: no output arrived for `quiet` and nothing is left to scan, the pane is quiet.
            return outcome(WaitReason::Quiet, flags, false, inspected_generation);
        }
        if now.duration_since(started) >= condition.timeout {
            // When: the `timeout` passed first, the wait ends without a match.
            return outcome(WaitReason::Timeout, flags, unscanned, inspected_generation);
        }
        let timeout_at = started + condition.timeout;
        if unscanned {
            // When: rows are still `unscanned` (busy parser or budget stop), nothing announces
            // them, so the wait reads again after the short retry.
            std::thread::sleep(WAIT_POLL.min(timeout_at.saturating_duration_since(now)));
            continue;
        }
        // Quiet is due `quiet` after the last change; every row is scanned here, so it can fire.
        let quiet_at = condition.quiet.map(|quiet| last_change + quiet);
        let wake_at = [Some(timeout_at), Some(now + condition.recheck), quiet_at]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(timeout_at);
        entry.change_signal.wait_past(seen, wake_at);
    }
}

#[cfg(test)]
thread_local! {
    /// Run between a check's `unscanned` computation and its close decision, so a test can publish
    /// and close a pane at exactly that point.
    pub(crate) static CLOSE_CHECK_HOOK: std::cell::RefCell<Option<Box<dyn Fn()>>> =
        const { std::cell::RefCell::new(None) };
    /// How many checks this thread's waits ran, so a test counts an idle wait's wakeups.
    pub(crate) static WAIT_CHECKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Where this thread's waits report their events, so a test synchronizes on them, not sleeps.
    pub(crate) static WAIT_OBSERVER: std::cell::RefCell<Option<std::sync::mpsc::Sender<WaitEvent>>> =
        const { std::cell::RefCell::new(None) };
}

/// What a wait reports to its test observer.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WaitEvent {
    /// A check found the parser held and left the generation uninspected.
    Busy,
    /// The wait is registered on the pane's change signal: it holds the signal's mutex, found the
    /// sequence unchanged, and is entering the condition-variable wait (see `PaneSignal::wait_past`).
    Parked,
}

/// Send `event` to this thread's observer, if a test installed one.
#[cfg(test)]
fn observe_wait(event: WaitEvent) {
    WAIT_OBSERVER.with_borrow(|observer| {
        if let Some(sender) = observer {
            // When: a test installed a `sender`; one that stopped listening only loses later events.
            let _ = sender.send(event);
        }
    });
}

/// Whether a wait still has rows to check: it has a regex and either a screen's scan stopped at
/// its budget or the `current` output generation was never `inspected`, as when the parser was
/// busy or the wait ended before its first look. Quiet waits while this holds, and a wait that
/// ends while it holds reports `scan_complete: false`.
pub(crate) fn scan_pending(
    has_regex: bool,
    any_backlog: bool,
    inspected: Option<u64>,
    current: u64,
) -> bool {
    has_regex && (any_backlog || inspected != Some(current))
}

/// What one read of the tail found.
pub(crate) enum TailCheck {
    /// The wait ends with this outcome.
    Done(WaitOutcome),
    /// The parser was held; read again on the next check.
    Busy,
    /// Nothing matched.
    NoMatch,
}

/// What a wait learned about rows it could not inspect; once set, a flag stays set.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ScanFlags {
    /// Rows left the retained range before they were scanned.
    pub(crate) missed: bool,
    /// A line too long to inspect whole was skipped.
    pub(crate) truncated: bool,
    /// The wait saw the screen switch.
    pub(crate) screen_changed: bool,
    /// The screen the wait last looked at; `None` before its first look.
    pub(crate) last_alt: Option<bool>,
}

/// Inspect the pane once. The first look without `after` reads the bounded tail; with `after` the
/// scan starts on the row after it. Later looks scan every row since `cursor`, which this
/// advances. `backlog` reports that a scan stopped at its budget; `flags` gather what it could not
/// inspect. Tests drive it a step at a time, so their output and inspections interleave exactly.
pub(crate) fn inspect(
    entry: &PaneEntry,
    regex: &regex::Regex,
    after: Option<RowToken>,
    cursors: &mut super::scan::ScanCursors,
    flags: &mut ScanFlags,
) -> TailCheck {
    use super::scan::{scan_from, ScanCursor};
    let ended = |reason| WaitOutcome {
        reason,
        matched: None,
        exit_code: None,
        stale_row: false,
        missed_output: false,
        truncated: false,
        screen_changed: false,
        scan_complete: true,
        inspected_generation: None,
    };
    if cursors.is_empty() && after.is_none() {
        // When: no cursor yet and no `after`, the first look reads the tail, then starts the scan.
        let (check, start) = match_tail(entry, regex, None);
        if let Some(start) = start {
            cursors.set(start.resume.alt, Some(start));
            flags.last_alt = Some(start.resume.alt);
        }
        return check;
    }
    let Some(guard) = entry.try_parser_for(super::read::PARSER_WAIT) else {
        // When: `try_parser_for` misses within `PARSER_WAIT`, the scan waits for the next check.
        return TailCheck::Busy;
    };
    let grid = guard.grid();
    if after.is_some_and(|after| after.alt != grid.is_alt()) {
        // When: the caller's `after` names the other screen, it cannot bound this screen's rows.
        let mut stale = ended(WaitReason::Timeout);
        stale.stale_row = true;
        return TailCheck::Done(stale);
    }
    let alt = grid.is_alt();
    if flags.last_alt.is_some_and(|last| last != alt) {
        // The screen switched since the last look; the screen just left is either kept pending
        // or, when it was the discarded alternate screen, retired.
        flags.screen_changed = true;
        if alt {
            // The saved primary screen may hold output written just before the switch, which no
            // scan read yet: it stays pending until scanned.
            cursors.set_backlog(false, true);
        } else {
            // When: `alt` is false again, the alternate screen was discarded: rows its scan had
            // not reached are lost, and a later alternate screen is read from its start.
            flags.missed |= cursors.backlog(true);
            cursors.set_backlog(true, false);
            cursors.set(true, None);
        }
    }
    flags.last_alt = Some(alt);
    // Each screen keeps its own cursor. An explicit `after` starts its screen on the next row; a
    // screen the wait has not looked at yet is read from its oldest retained row, so output
    // written there before this look is still scanned.
    let start = cursors.get(alt).unwrap_or_else(|| match after {
        Some(after) => ScanCursor::at(RowToken { line: after.line.saturating_add(1), alt }),
        None => ScanCursor::at(grid.row_token(0)),
    });
    let step = scan_from(grid, start);
    drop(guard);
    cursors.set_backlog(alt, step.more);
    cursors.set(alt, step.next);
    flags.missed |= step.missed;
    // The regex runs after the parser is released, and never on a cut line.
    let eligible = |line: &&super::scan::ScannedLine| {
        after.is_none_or(|after| line.first_row.line > after.line)
    };
    for line in step.lines.iter().filter(eligible) {
        if line.cut {
            // When: the line is `cut`, its prefix cannot stand for it; it is reported, not matched,
            // even when that prefix is blank.
            flags.truncated = true;
            continue;
        }
        if line.text.is_empty() {
            // When: the line is blank, it is never matched, on this path or the tail's.
            continue;
        }
        if regex.is_match(&line.text) {
            // When: the line's text matched, the wait ends with it.
            let mut done = ended(WaitReason::Matched);
            done.matched = Some((line.text.clone(), line.row));
            // A match can come before a backlog on this screen or the other is scanned.
            done.scan_complete = !cursors.any_backlog();
            return TailCheck::Done(done);
        }
    }
    TailCheck::NoMatch
}

/// Read a bounded tail and look for `regex` on rows after `after`; also where the forward scan
/// starts: the first row of the tail's newest line, which output may still extend.
fn match_tail(
    entry: &PaneEntry,
    regex: &regex::Regex,
    after: Option<RowToken>,
) -> (TailCheck, Option<super::scan::ScanCursor>) {
    let snapshot = read_pane(entry, ReadMode::Tail, ReadLimits::clamped(None, None));
    // The scan rereads the tail's newest line, which output may still extend; a pane with no text
    // yet reads from its oldest row, so output written anywhere on the screen is scanned. Rows
    // above the cursor were examined and can no longer change; the cursor's row and below may.
    let resume = snapshot.lines.last().map(|line| line.first_row).or(snapshot.oldest_row);
    let start = resume
        .zip(snapshot.writable_row)
        .map(|(resume, writable)| super::scan::ScanCursor { resume, frontier: writable.line });
    let ended = |reason| WaitOutcome {
        reason,
        matched: None,
        exit_code: None,
        stale_row: false,
        missed_output: false,
        truncated: false,
        screen_changed: false,
        scan_complete: true,
        inspected_generation: None,
    };
    if after.is_some_and(|after| snapshot.alt_screen != after.alt && !snapshot.busy) {
        // When: `after` names the other screen than `alt_screen`, the token cannot apply.
        let mut stale = ended(WaitReason::Timeout);
        stale.stale_row = true;
        return (TailCheck::Done(stale), start);
    }
    // A line counts only when it began after `after`: text appended to an older wrapped line does
    // not make the old text new.
    let eligible = |line: &ReadLine| after.is_none_or(|after| line.first_row.line > after.line);
    // Blank lines are never matched, as on the forward scan, so `^$` cannot match a blank row.
    let found = snapshot
        .lines
        .iter()
        .find(|line| eligible(line) && !line.text.is_empty() && regex.is_match(&line.text));
    if let Some(line) = found {
        // When: an eligible line was `found`, the wait matched.
        let mut done = ended(WaitReason::Matched);
        done.matched = Some((line.text.clone(), line.row));
        return (TailCheck::Done(done), start);
    }
    if snapshot.busy {
        // A busy read leaves no cursor, so the next check reads the tail again.
        (TailCheck::Busy, None)
    } else {
        // When: the read was not `busy` and nothing matched, the wait goes on.
        (TailCheck::NoMatch, start)
    }
}

#[path = "history.rs"]
mod history;

#[cfg(test)]
#[path = "tools_read_tests.rs"]
mod tools_read_tests;

#[cfg(test)]
#[path = "tools_read_wake_tests.rs"]
mod tools_read_wake_tests;
