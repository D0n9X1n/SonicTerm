//! The work a connection thread asks the event loop to do, and the loop's answer: the payload of
//! every [`super::LoopRequest`].

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use super::{claims, keys, run, PaneEntry};

/// Work only the event loop may do, with the reply it owes.
pub(crate) enum LoopCall {
    /// A read of a single pane or a complete window, bounded by the worker's deadline.
    Screenshot { target: super::screenshot::Target },
    /// Resolve a pane and its image store without waiting on either producer.
    Inspect { pane_id: u64 },
    /// Apply a session-owned tap action after rechecking the current pane and read grant.
    Tap { pane_id: u64, action: super::io_tap::Action },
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
        _slot: super::control_loop_ui::NoticeSlot,
    },
    /// Open a helper pane beside `anchor`.
    CreatePane {
        /// The pane the helper opens beside.
        anchor: u64,
        /// A split or a new tab.
        placement: crate::app::pane_target::Placement,
        /// What the helper runs.
        launch: crate::app::pane_target::AgentLaunch,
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
    SendMouse { pane_id: u64, events: Vec<super::mouse::PointerStep> },
    /// A whole-window inner size in one unit system.
    Resize { target: super::resize::Target, size: super::resize::Size },
    /// Only scroll actions may cross this boundary.
    RunAction { pane_id: u64, action: sonicterm_cfg::keymap::ScrollAction },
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
        _slot: super::control_loop_ui::NoticeSlot,
    },
    /// A closed session's departure, shown only if it still owns panes when the loop handles it.
    AgentLeft {
        /// The session that left.
        session: super::agents::AgentSessionId,
        /// Its sanitized, self-reported name, if it gave one.
        client: Option<String>,
        /// The notice's place in the queue, freed when the request is dropped; held only for its drop.
        _slot: super::control_loop_ui::NoticeSlot,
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
pub(crate) enum LoopReply {
    /// The connection receives owned pixels only after a successful presentation.
    Screenshot(sonicterm_gpu::core::CapturedFrame),
    /// The handles needed to inspect a pane off the UI thread.
    Inspection(Box<super::inspect::Target>),
    /// Only a read lends its tap to the caller. Start and stop need no byte payload.
    Tap(Option<std::sync::Arc<super::io_tap::Tap>>),
    /// Readable panes and the optional Metal allocation in bytes, once per listing.
    Panes(Vec<PaneEntry>, Option<u64>),
    /// The pane [`LoopCall::ResolvePane`] found.
    Pane(PaneEntry),
    /// The request was refused, with a stable code and a message.
    Refused(&'static str, String),
    /// [`LoopCall::CreatePane`] opened this pane.
    Created(crate::app::pane_target::CreatedPane),
    /// A write queued this many bytes; `receipt` is its delivery ticket and the pane's probe, or
    /// `None` for a pane without a PTY.
    Written(usize, Option<(u64, sonicterm_io::pty::PtyDeliveryProbe)>),
    /// The owning window applied the authorized scroll.
    ActionRan,
    /// Pointer delivery has completed and any held buttons have been released.
    MouseSent,
    /// The native window accepted the request; only the connection thread waits for the applied size.
    Resizing(Receiver<winit::dpi::PhysicalSize<u32>>),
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

/// Wait for the loop's reply until `deadline`, giving up early when the client goes away.
// Ordering: closed Acquire pairs with the reader's Release store when it sees EOF.
pub(super) fn wait_reply(
    answer: &Receiver<LoopReply>,
    deadline: Instant,
    closed: &AtomicBool,
    screenshot: bool,
) -> LoopReply {
    loop {
        let now = Instant::now();
        if screenshot && now >= deadline {
            // When: the screenshot deadline expires, even an unresponsive loop must yield unavailable.
            return LoopReply::Refused("unavailable", "capture deadline expired".into());
        }
        if now >= deadline || closed.load(Ordering::Acquire) {
            // When: the `deadline` passed or the client is `closed`, the answer is no longer wanted.
            return LoopReply::Refused("revoked", "the request was dropped before it ran".into());
        }
        let wait = (deadline - now).min(Duration::from_millis(100));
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
                return LoopReply::Refused(
                    "revoked",
                    "the request was dropped before it ran".into(),
                );
            }
        }
    }
}
