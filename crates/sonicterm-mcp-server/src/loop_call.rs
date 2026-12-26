//! The work a connection thread asks the event loop to do, and the loop's answer: the payload of
//! every [`LoopRequest`](crate::LoopRequest).

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sonicterm_types::CapturedFrame;

use crate::{claims, keys, run, PaneEntry};

/// Where a new helper pane goes, relative to its anchor pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// A split to the anchor's right, in the anchor's tab.
    Right,
    /// A split below the anchor, in the anchor's tab.
    Down,
    /// A new tab in the anchor's window.
    Tab,
}

/// What a helper pane runs: a program with arguments, or the configured shell when `argv` is
/// empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentLaunch {
    /// The program and its arguments; empty runs the configured shell.
    pub argv: Vec<OsString>,
    /// The working directory; `None` inherits the anchor pane's trusted OSC 7 directory.
    pub cwd: Option<PathBuf>,
    /// The tab title for a new tab; ignored for a split.
    pub title: Option<String>,
}

/// Whether the helper's process started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchOutcome {
    /// The PTY and its process started.
    Started,
    /// The process did not start; the pane is installed and held, showing why.
    Failed,
}

/// A helper pane an agent created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedPane {
    /// The new pane's id.
    pub pane_id: u64,
    /// Whether its process started.
    pub launch: LaunchOutcome,
}

/// A window's inner size in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelSize {
    /// Its width.
    pub width: u32,
    /// Its height.
    pub height: u32,
}

/// Work only the event loop may do, with the reply it owes.
pub enum LoopCall {
    /// A read of a single pane or a complete window, bounded by the worker's deadline.
    Screenshot {
        /// The pane or window to capture.
        target: crate::screenshot::Target,
    },
    /// Resolve a pane and its image store without waiting on either producer.
    Inspect {
        /// The pane to resolve.
        pane_id: u64,
    },
    /// Apply a session-owned tap action after rechecking the current pane and read grant.
    Tap {
        /// The target pane.
        pane_id: u64,
        /// What to do with its tap.
        action: crate::io_tap::Action,
    },
    /// Every pane in every window, with the handles a read needs.
    ListPanes {
        /// Also read the shared device's allocation counter on the event loop.
        include_memory: bool,
    },
    /// One pane's read handles, if it exists.
    ResolvePane {
        /// The pane to resolve.
        pane_id: u64,
    },
    /// Show `text` in the existing in-app notification; nobody waits for the reply.
    Notice {
        /// The sanitized, bounded message.
        text: String,
        /// The notice's place in the queue, freed when the request is dropped; held only for its drop.
        _slot: crate::NoticeSlot,
    },
    /// Open a helper pane beside `anchor`.
    CreatePane {
        /// The pane the helper opens beside.
        anchor: u64,
        /// A split or a new tab.
        placement: Placement,
        /// What the helper runs.
        launch: AgentLaunch,
    },
    /// Type `text` into a pane, then Enter when `submit` is set.
    SendText {
        /// The target pane.
        pane_id: u64,
        /// The text, at most 64 KiB.
        text: String,
        /// Whether to add `\r`.
        submit: bool,
    },
    /// Send parsed keys to a pane.
    SendKeys {
        /// The target pane.
        pane_id: u64,
        /// The keys, already parsed.
        keys: Vec<keys::KeySpec>,
    },
    /// Parsed pane-relative pointer input for native dispatch.
    SendMouse {
        /// The target pane.
        pane_id: u64,
        /// The steps, in order.
        events: Vec<crate::mouse::PointerStep>,
    },
    /// A whole-window inner size in one unit system.
    Resize {
        /// The window to resize, or a pane inside it.
        target: crate::screenshot::Target,
        /// The requested size.
        size: crate::resize::Size,
    },
    /// Only scroll actions may cross this boundary.
    RunAction {
        /// The target pane.
        pane_id: u64,
        /// The scroll to run.
        action: sonicterm_types::ScrollAction,
    },
    /// Start a command at a pane's shell prompt.
    RunStart {
        /// The target pane.
        pane_id: u64,
        /// The command line, without control characters.
        command: String,
    },
    /// Close one pane.
    ClosePane {
        /// The pane to close.
        pane_id: u64,
    },
    /// Select a pane's tab and the pane within it, raising its window only while SonicTerm is active.
    FocusPane {
        /// The pane to bring forward.
        pane_id: u64,
    },
    /// Set or clear the custom title of a pane's tab.
    SetTitle {
        /// A pane in the tab to retitle.
        pane_id: u64,
        /// The title, already free of control and format characters and capped; blank clears.
        title: String,
    },
    /// Show an agent's message, under SonicTerm's own prefix, in the in-app notification.
    Notify {
        /// The pane the message is about, which the session must be able to control.
        pane_id: u64,
        /// The message, already free of control and format characters and capped.
        text: String,
        /// The message's place in the notice queue, freed when the request is dropped; held only
        /// for its drop.
        _slot: crate::NoticeSlot,
    },
    /// A closed session's departure, shown only if it still owns panes when the loop handles it.
    AgentLeft {
        /// The session that left.
        session: crate::agents::AgentSessionId,
        /// Its sanitized, self-reported name, if it gave one.
        client: Option<String>,
        /// The notice's place in the queue, freed when the request is dropped; held only for its drop.
        _slot: crate::NoticeSlot,
    },
    /// Move a closed session's panes to the caller.
    ClaimPanes {
        /// The closed session's token.
        resume: claims::ResumeToken,
        /// The caller's own token, proving it received it.
        own: claims::ResumeToken,
    },
}

/// What the loop answered.
pub enum LoopReply {
    /// The connection receives owned pixels only after a successful presentation.
    Screenshot(CapturedFrame),
    /// The handles needed to inspect a pane off the UI thread.
    Inspection(Box<crate::inspect::Target>),
    /// Only a read lends its tap to the caller. Start and stop need no byte payload.
    Tap(Option<std::sync::Arc<crate::io_tap::Tap>>),
    /// Readable panes and the optional Metal allocation in bytes, once per listing.
    Panes(Vec<PaneEntry>, Option<u64>),
    /// The pane [`LoopCall::ResolvePane`] found.
    Pane(PaneEntry),
    /// The request was refused, with a stable code and a message.
    Refused(&'static str, String),
    /// [`LoopCall::CreatePane`] opened this pane.
    Created(CreatedPane),
    /// A write queued this many bytes; `receipt` is its delivery ticket and the pane's probe, or
    /// `None` for a pane without a PTY.
    Written(usize, Option<(u64, sonicterm_io::pty::PtyDeliveryProbe)>),
    /// The owning window applied the authorized scroll.
    ActionRan,
    /// Pointer delivery has completed and any held buttons have been released.
    MouseSent,
    /// The native window accepted the request; only the connection thread waits for the applied size.
    Resizing(Receiver<PixelSize>),
    /// [`LoopCall::RunStart`] started a run.
    RunStarted(Box<run::RunStarted>),
    /// [`LoopCall::ClosePane`] closed the pane.
    Closed,
    /// [`LoopCall::FocusPane`] selected the pane; `raised` when its window was already in front.
    Focused {
        /// Whether the window was already the frontmost one; otherwise attention was requested.
        raised: bool,
    },
    /// [`LoopCall::SetTitle`] set this title, or cleared it (`None`).
    Titled(Option<String>),
    /// [`LoopCall::Notify`] showed the message.
    Notified,
    /// [`LoopCall::ClaimPanes`] moved this many panes.
    Claimed(usize),
}

/// Whether a request runs, decided once. The loop and the waiting connection both try to settle it,
/// so a client told that nothing ran is never wrong and may safely send the request again.
#[derive(Debug, Clone, Default)]
pub struct RequestClaim {
    state: Arc<AtomicU8>,
}

impl RequestClaim {
    const WAITING: u8 = 0;
    const STARTED: u8 = 1;
    const CANCELLED: u8 = 2;

    /// Start the request on the loop; `false` when the connection already gave it up.
    pub fn start(&self) -> bool {
        self.settle(Self::STARTED)
    }

    /// Give the request up; `false` when the loop already started it.
    pub(crate) fn cancel(&self) -> bool {
        self.settle(Self::CANCELLED)
    }

    // Ordering: state exchanges AcqRel, or loads Acquire when it lost, so one side decides.
    fn settle(&self, state: u8) -> bool {
        match self.state.compare_exchange(Self::WAITING, state, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => true,
            Err(settled) => settled == state,
        }
    }
}

/// How long past its deadline a request the loop already started is waited for, so a slow one still
/// reports its real result.
const STARTED_WAIT: Duration = Duration::from_secs(5);

/// Wait for the loop's reply until `deadline`, giving up early when the client goes away. A request
/// with a `claim` counts as unrun only if the loop has not started it; once started, its reply is
/// waited for a little longer. A screenshot has none: it changes nothing, so its deadline is final.
pub fn wait_reply(
    answer: &Receiver<LoopReply>,
    deadline: Instant,
    closed: &AtomicBool,
    claim: Option<&RequestClaim>,
) -> LoopReply {
    wait_reply_for(answer, deadline, closed, claim, STARTED_WAIT)
}

/// [`wait_reply`] with the time a started request is given past its deadline.
// Ordering: closed Acquire pairs with the reader's Release store when it sees EOF.
fn wait_reply_for(
    answer: &Receiver<LoopReply>,
    mut deadline: Instant,
    closed: &AtomicBool,
    claim: Option<&RequestClaim>,
    started_wait: Duration,
) -> LoopReply {
    let unrun = || LoopReply::Refused("revoked", "the request was dropped before it ran".into());
    let unanswered = || {
        if claim.is_none_or(RequestClaim::cancel) {
            unrun()
        } else {
            // When: `cancel` lost, the loop started the request and it may have taken effect.
            LoopReply::Refused(
                "outcome_unknown",
                "the request started but its result is unknown; check the pane before repeating it"
                    .into(),
            )
        }
    };
    let mut extended = false;
    loop {
        let now = Instant::now();
        let expired = now >= deadline;
        if expired && claim.is_none() {
            // When: a screenshot (no `claim`) has `expired`, even a stuck loop must yield unavailable.
            return LoopReply::Refused("unavailable", "capture deadline expired".into());
        }
        if closed.load(Ordering::Acquire) || (expired && extended) {
            // When: `closed` is set, or it `expired` after being `extended`, no answer is waited for.
            return unanswered();
        }
        if expired {
            // When: `expired`, the claim decides whether the request can still run.
            if claim.is_none_or(RequestClaim::cancel) {
                // When: `claim` is None or `cancel` won, the loop never starts the request.
                return unrun();
            }
            extended = true;
            deadline = now + started_wait;
        }
        let wait = deadline.saturating_duration_since(now).min(Duration::from_millis(100));
        match answer.recv_timeout(wait) {
            Ok(reply) => {
                // When: the loop sent a `reply`, it is the answer.
                return reply;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                // When: `Timeout` elapsed, the deadline and `closed` are rechecked.
                continue;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                // When: the loop dropped the reply sender (`Disconnected`), no answer will come.
                return unanswered();
            }
        }
    }
}

#[cfg(test)]
#[path = "loop_call_tests.rs"]
mod loop_call_tests;
