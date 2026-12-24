//! OS-level cross-process tab drag — shared payload definitions.
//!
//! When the user drags a tab off a SonicTerm window and the cursor leaves
//! every SonicTerm-owned window (i.e. they're dropping it on a *different*
//! SonicTerm process, not just into another window of the same process —
//! that's handled by `tab_drag`), we fall through to the platform's
//! native drag-and-drop facility. This module defines the wire format
//! the source and destination processes agree on.
//!
//! ## Why this exists
//!
//! winit cross-process drag is not a thing. The current macOS path publishes
//! a typed payload through its own named `NSPasteboard` without an
//! `NSDraggingSession`; Windows uses OLE (`IDataObject` + `DoDragDrop`). Both
//! paths use a typed blob
//! identified by a stable, reverse-DNS-style format name. That name
//! and the payload schema must match between *whichever* two SonicTerm
//! processes happen to be involved — pinning v1 in the type name lets
//! us evolve the schema later without ambiguity.
//!
//! ## Live-PTY transfer is not in scope for v1
//!
//! Handing a live `pty(4)` master FD across processes is technically
//! possible on macOS (Unix-domain socket `SCM_RIGHTS`) and Windows
//! (`DuplicateHandle` across PIDs) but it's a huge correctness
//! surface — the child process is still parented to the source app,
//! the source app still has the controlling TTY, signals route to the
//! wrong place. v1 takes the pragmatic route: serialize *intent*
//! (cwd, cmd, env, scrollback as history). A source tab is detached only after
//! an explicit [`DragAck::Accepted`]; current platform handoffs do not provide
//! that acknowledgement, so they preserve the live source session. A process
//! that later consumes the payload spawns a fresh shell with the captured
//! intent/history rather than transferring the live PTY.
//!
//! ## Format ID stability
//!
//! [`PASTEBOARD_TYPE`] is the single source of truth. Both the macOS
//! `NSPasteboard.declareTypes:owner:` call and the Windows
//! `RegisterClipboardFormatW` call use this exact string. Tests pin
//! it so a rename never silently breaks the wire.

use serde::{Deserialize, Serialize};

/// Stable identifier for the custom pasteboard / clipboard type that
/// carries a serialized [`TabPayload`].
///
/// Reverse-DNS naming follows Apple's convention for custom UTIs and
/// is also a valid Windows clipboard format name (the latter has no
/// formal naming convention but is case-sensitive and process-global).
///
/// **Do not rename without bumping the version suffix** — both the
/// source and the destination process must agree on this exact byte
/// sequence or the drag silently no-ops.
pub const PASTEBOARD_TYPE: &str = "com.sonic-terminal.tab.v1";

/// JSON payload exchanged between SonicTerm processes during an
/// OS-level tab drag.
///
/// Field names are kebab-friendly snake_case to match the JSON wire
/// format directly (no `#[serde(rename)]` games). The schema is
/// versioned via the type name [`PASTEBOARD_TYPE`], so adding new
/// optional fields here is forward-compatible only if older readers
/// tolerate unknown keys — which `serde_json::from_str` does by
/// default.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabPayload {
    /// PID of the PTY child in the *source* process at the moment of
    /// drag. Purely informational on the destination side — used for
    /// the history banner ("torn from PID 12345") and for log
    /// correlation. The destination MUST NOT try to act on this PID; it
    /// always spawns a fresh shell from the payload rather than adopting the
    /// source process.
    pub pty_pid: i32,
    /// Human-readable tab title (typically the shell prompt or the
    /// last `OSC 0`/`OSC 2` title the source process saw).
    pub tab_title: String,
    /// Base64-encoded UTF-8 scrollback text. Encoded so the JSON
    /// stays single-byte-clean even if the buffer contains nulls or
    /// raw escape sequences (we strip CSI before serializing, but
    /// users sometimes paste arbitrary binary).
    pub scrollback_b64: String,
    /// Current working directory of the shell at drag time. Best
    /// effort — pulled from `OSC 7` if the shell advertised it,
    /// otherwise empty.
    pub cwd: String,
    /// Argv\[0\] (and only argv\[0\]) of the shell to respawn on the
    /// destination side. We deliberately do NOT carry argv\[1..\] —
    /// re-running an interactive shell with the source's flags is
    /// usually wrong (e.g. `--login` should only fire once per
    /// session).
    pub cmd: String,
    /// Subset of environment variables the source side believes the
    /// destination should inherit (e.g. `LANG`, `TERM`, `COLORTERM`,
    /// user-set `PROMPT_COMMAND`). Stored as `(key, value)` pairs to
    /// preserve order and allow duplicates if a wild shell ever sets
    /// them.
    pub env: Vec<(String, String)>,
}

impl TabPayload {
    /// Encode the payload as a JSON string ready to drop on a
    /// pasteboard / clipboard.
    ///
    /// Returns a `Result` rather than panicking so a future change to
    /// the struct (e.g. adding a non-string-serializable field) is
    /// caught at the call site instead of crashing a UI handler.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    /// Decode a JSON string read off the pasteboard / clipboard back
    /// into a [`TabPayload`].
    ///
    /// Tolerant of unknown trailing fields (default `serde_json`
    /// behavior) so a newer source can drop on an older destination
    /// without the destination outright rejecting the drag.
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }

    /// Convenience: encode arbitrary bytes (e.g. raw scrollback) as
    /// base64 suitable for [`Self::scrollback_b64`].
    ///
    /// Hand-rolled to avoid pulling in a `base64` crate just for this
    /// one use site — the algorithm is RFC 4648 standard alphabet
    /// (`A-Z a-z 0-9 + /`) with `=` padding.
    pub fn encode_scrollback(raw: &[u8]) -> String {
        const ALPH: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(raw.len().div_ceil(3) * 4);
        let mut offset = 0;
        while offset + 3 <= raw.len() {
            let group = ((raw[offset] as u32) << 16)
                | ((raw[offset + 1] as u32) << 8)
                | (raw[offset + 2] as u32);
            out.push(ALPH[((group >> 18) & 0x3F) as usize] as char);
            out.push(ALPH[((group >> 12) & 0x3F) as usize] as char);
            out.push(ALPH[((group >> 6) & 0x3F) as usize] as char);
            out.push(ALPH[(group & 0x3F) as usize] as char);
            offset += 3;
        }
        let rem = raw.len() - offset;
        if rem == 1 {
            let group = (raw[offset] as u32) << 16;
            out.push(ALPH[((group >> 18) & 0x3F) as usize] as char);
            out.push(ALPH[((group >> 12) & 0x3F) as usize] as char);
            out.push('=');
            out.push('=');
        } else if rem == 2 {
            // When: rem is 2 the tail emits three alphabet characters plus one
            // '=' so the output still ends on a whole quartet.
            let group = ((raw[offset] as u32) << 16) | ((raw[offset + 1] as u32) << 8);
            out.push(ALPH[((group >> 18) & 0x3F) as usize] as char);
            out.push(ALPH[((group >> 12) & 0x3F) as usize] as char);
            out.push(ALPH[((group >> 6) & 0x3F) as usize] as char);
            out.push('=');
        }
        out
    }
}

/// Outcome of a single OS-drag handoff attempt.
///
/// The load-bearing contract against data loss: the source tab is *only*
/// detached or killed when the sink reports [`Accepted`](Self::Accepted).
/// Anything else — including "we wrote the payload to a pasteboard
/// but have not heard back from a receiver" — leaves the source tab
/// alive, because there is no cross-process consumption-ack channel
/// and the alternative (kill-on-write-success) destroys user
/// sessions when no second SonicTerm.app is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragAck {
    /// A destination has positively acknowledged the handoff and is
    /// now the owner of the tab's intent (cwd/cmd/env/scrollback).
    /// Source MUST kill its local copy to maintain at-most-one-live
    /// semantics. v1 has no transport that yields this on the macOS
    /// or Windows path; reserved for v2 once we add a heartbeat /
    /// reply-pasteboard-key protocol.
    Accepted,
    /// The sink published the payload (e.g. pasteboard write returned
    /// YES) OR it failed outright. In either case no receiver has
    /// confirmed adoption, so the source MUST NOT detach its local
    /// tab — that's the data-loss path Haiku flagged.
    /// Callers should log/observe but otherwise behave as if the OS
    /// handoff did not happen.
    NotAcknowledged,
}

/// Trait implemented by platform-specific OS-drag senders.
///
/// `sonicterm-app` knows when a tab has been dragged outside every
/// SonicTerm-owned window — that's the trigger for an OS-level handoff.
/// The macOS binary publishes to NSPasteboard; the Windows binary performs
/// OLE `DoDragDrop`. The platform binary installs an
/// `OsDragSink` impl at startup; the app dispatches into it.
pub trait OsDragSink: Send + Sync {
    /// Hand the payload off to the OS. On macOS this writes it to
    /// a dedicated `NSPasteboard`, never the clipboard, under [`PASTEBOARD_TYPE`]. On Windows it
    /// delegates to the installed OLE path. Unsupported platforms log a
    /// warning.
    ///
    /// Returns [`DragAck::Accepted`] *only* when the sink is certain
    /// a destination has taken ownership; otherwise
    /// [`DragAck::NotAcknowledged`] so the caller keeps the source
    /// tab alive.
    fn begin_drag(&self, payload: &TabPayload) -> DragAck;
}
