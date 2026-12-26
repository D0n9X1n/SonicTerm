//! What an agent puts in front of the user, before the event loop shows it: cleaned text, the
//! bounded queue of notices, and when a connection is announced or its departure reported.
//!
//! A connection is announced once, when its first admitted tool call starts, so a probe that only
//! initializes and lists tools shows nothing. Every connect and disconnect is still logged.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::Arc;
use std::time::Instant;

use unicode_general_category::{get_general_category, GeneralCategory};

use crate::agents::{AgentSessionId, Departure};
use crate::server::{LOOP_DEADLINE, MAX_PENDING_NOTICES};
use crate::{LoopCall, LoopRequest, McpShared, RequestClaim};

/// The most characters a tab title set by `set_title` keeps.
pub const TITLE_MAX_CHARS: usize = 64;
/// The most characters of an agent's message `notify` shows.
pub const NOTIFY_MAX_CHARS: usize = 200;

/// `text` without control characters (Unicode Cc) or format characters (Cf), which reorder or
/// hide text, cut to at most `max_chars` characters, so an agent cannot fake or hide what it shows.
/// The categories come from the Unicode tables, so no hand-kept list can miss a format character.
pub fn display_text(text: &str, max_chars: usize) -> String {
    text.chars()
        .filter(|character| {
            !matches!(
                get_general_category(*character),
                GeneralCategory::Control | GeneralCategory::Format
            )
        })
        .take(max_chars)
        .collect()
}

/// One agent message's place in the notice queue; dropping it, with its request, frees the place.
pub struct NoticeSlot {
    /// The server's pending-notice counter this slot holds one of.
    pending: Arc<AtomicU64>,
}

// Lifecycle: NoticeSlot drop frees its place in pending_notices however its request ends: shown,
// refused, revoked, or dropped with the inbox when the server stops.
impl Drop for NoticeSlot {
    // Ordering: pending AcqRel pairs with the admitting increment in `admit_notice`.
    fn drop(&mut self) {
        self.pending.fetch_sub(1, Ordering::AcqRel);
    }
}

impl McpShared {
    /// Take a place in the notice queue for an agent message; `None` when [`MAX_PENDING_NOTICES`]
    /// notices already wait, so messages cannot grow the inbox.
    // Ordering: pending_notices AcqRel makes the increment the single admission point, as `notify`'s.
    pub(crate) fn admit_notice(&self) -> Option<NoticeSlot> {
        if self.pending_notices.fetch_add(1, Ordering::AcqRel) >= MAX_PENDING_NOTICES {
            // When: `MAX_PENDING_NOTICES` already wait, the message is refused and nothing queued.
            self.pending_notices.fetch_sub(1, Ordering::AcqRel);
            return None;
        }
        Some(NoticeSlot { pending: Arc::clone(&self.pending_notices) })
    }
}

impl McpShared {
    /// Count `session`'s admitted tool call and, on its first, announce the client. The connection
    /// counts as announced only when its notice was admitted to the queue.
    pub(crate) fn announce_first_call(&self, session: AgentSessionId) {
        let Some(name) = self.sessions.record_call(session, Instant::now()) else {
            // When: `record_call` returns no name, this is not the session's first call.
            return;
        };
        if self.notify(format!("Agent connected: {name}")) {
            self.sessions.mark_announced(session);
        }
    }

    /// Log a closed connection and, unless the user disconnected it or the server stopped, ask
    /// the loop whether to show its departure. The request holds a notice slot like any notice.
    pub(crate) fn report_departure(&self, session: AgentSessionId, departure: Option<Departure>) {
        let Some(departure) = departure else {
            // When: the session left no `departure` record, it was never live and nothing is said.
            tracing::info!(target: "mcp", session = session.get(), "agent disconnected");
            return;
        };
        tracing::info!(
            target: "mcp",
            session = session.get(),
            client = departure.client.as_deref().unwrap_or("unknown"),
            announced = departure.announced,
            by_user = departure.user_disconnected,
            "agent disconnected"
        );
        if departure.user_disconnected || self.is_stopped() {
            // When: the user disconnected it, or the server `is_stopped`, no departure notice shows.
            return;
        }
        let Some(slot) = self.admit_notice() else {
            // When: `admit_notice` found the queue full, the departure is logged only.
            return;
        };
        self.queue_notice(LoopCall::AgentLeft { session, client: departure.client, _slot: slot });
    }

    /// Queue `call`, a notice nobody waits for, under the current generation and wake the loop.
    // Ordering: generation Acquire reads the value the loop compares.
    pub(crate) fn queue_notice(&self, call: LoopCall) {
        // The reply channel is dropped at once; the loop's `try_send` to it is ignored.
        let (reply, _answer) = sync_channel(1);
        self.inbox.lock().push(LoopRequest {
            call,
            generation: self.generation.load(Ordering::Acquire),
            deadline: Instant::now() + LOOP_DEADLINE,
            closed: Arc::new(AtomicBool::new(false)),
            // A notice reads no pane, so the session it carries is never checked.
            session: AgentSessionId::next(),
            claim: RequestClaim::default(),
            reply,
        });
        let _ = self.wake();
    }
}

#[cfg(test)]
#[path = "notices_tests.rs"]
mod notices_tests;
