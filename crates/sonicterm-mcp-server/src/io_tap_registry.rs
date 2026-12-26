//! One registry per control server. Only the registry owns subscriptions. Producers keep
//! pane-local connections to the rings. Transferring a pane does not transfer tap authority.

use super::{ring, Action};
use crate::{agents::AgentSessionId, LoopReply, LoopRequest, McpShared, PaneEntry, PaneSignal};
use arc_swap::ArcSwapOption;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

#[derive(Default)]
pub(crate) struct Output(ArcSwapOption<Tap>);

impl std::fmt::Debug for Output {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Output(..)")
    }
}

impl Output {
    pub(crate) fn record(&self, bytes: &[u8]) {
        if let Some(tap) = self.0.load().as_ref() {
            tap.record(false, bytes);
        }
    }
}

/// One session's byte stream of one pane.
pub struct Tap {
    pub(super) streams: Mutex<ring::Streams>,
    pub(super) server: Weak<McpShared>,
    pub(super) signal: Weak<PaneSignal>,
    pub(super) closed: Arc<AtomicBool>,
    pub(super) generation: u64,
    pub(super) stopped: AtomicBool,
}

impl Tap {
    // Ordering: closed, stopped and generation Acquire observe the connection and server fences.
    pub(super) fn live(&self, shared: &McpShared) -> bool {
        !self.closed.load(Ordering::Acquire)
            && !self.stopped.load(Ordering::Acquire)
            && self.generation == shared.generation.load(Ordering::Acquire)
            && !shared.is_stopped()
    }

    fn record(&self, input: bool, bytes: &[u8]) {
        if let Some(server) = self.server.upgrade() {
            let mut streams = self.streams.lock();
            if self.live(&server) {
                streams.record(input, bytes);
            }
        }
    }
}

struct Subscription {
    session: AgentSessionId,
    pane_id: u64,
    tap: Arc<Tap>,
    _input: Option<sonicterm_io::InputSubscription>,
}

// Lifecycle: Subscription drop stops both producers without taking the data or parser lock.
impl Drop for Subscription {
    // Ordering: stopped Release invalidates the tap before an outstanding callback checks it.
    fn drop(&mut self) {
        self.tap.stopped.store(true, Ordering::Release);
        if let Some(signal) = self.tap.signal.upgrade() {
            signal.tap.0.store(None);
        }
    }
}

/// Every live tap, at most four across the server.
#[derive(Default)]
pub struct Registry {
    slots: Mutex<Vec<Subscription>>,
}

impl Registry {
    pub(crate) fn disconnect(&self, session: AgentSessionId) {
        self.slots.lock().retain(|slot| slot.session != session);
    }

    /// Drop the tap of a pane that is being retired.
    pub fn retire(&self, signal: &Arc<PaneSignal>) {
        self.slots.lock().retain(|slot| slot.tap.signal.as_ptr() != Arc::as_ptr(signal));
    }

    /// Drop every tap whose connection, grant or server ended.
    pub fn prune(&self, shared: &McpShared) {
        self.slots.lock().retain(|slot| slot.tap.live(shared));
    }

    /// The bytes every live tap is charged for.
    pub fn bytes(&self) -> usize {
        self.slots.lock().len() * ring::CHARGE
    }
}

/// Copies each admitted input write while it is subscribed.
pub type InputObserver = Box<dyn Fn(&[u8]) + Send + Sync>;

/// Apply `action` to `entry`'s tap for the session that sent `request`; the host calls it on its
/// loop after it authorized the read. `enabled` is `[mcp] io_tap`. `observe_input` subscribes a
/// new tap to the pane's input writes, and gives `None` for a pane without a PTY.
pub fn on_loop(
    shared: &McpShared,
    request: &LoopRequest,
    entry: PaneEntry,
    action: &Action,
    enabled: bool,
    observe_input: impl FnOnce(InputObserver) -> Option<sonicterm_io::InputSubscription>,
) -> LoopReply {
    if !enabled {
        // When: `enabled` is false, no action may open or disclose a stream.
        return LoopReply::Refused(
            "io_tap_disabled",
            "enable [mcp] io_tap to inspect bytes".into(),
        );
    }
    let pane_id = entry.pane_id;
    let Some(server) = entry.server.as_ref() else {
        // When: server was removed, no new tap may survive the owner cleanup.
        return LoopReply::Refused("revoked", "server stopped".into());
    };
    let mut slots = shared.sessions.taps.slots.lock();
    slots.retain(|slot| slot.tap.live(shared));
    if let Some(index) = slots.iter().position(|slot| slot.pane_id == pane_id) {
        // When: slots already holds pane_id, only the same session can reuse or release it.
        if slots[index].session != request.session {
            // When: session differs, a shared read grant is not ownership of the byte stream.
            return LoopReply::Refused("tap_owned", "tap belongs to another session".into());
        }
        return match action {
            Action::Read => LoopReply::Tap(Some(slots[index].tap.clone())),
            Action::Stop => {
                slots.swap_remove(index);
                LoopReply::Tap(None)
            }
            Action::Start(_) => LoopReply::Tap(None),
        };
    }
    let Action::Start(prepared) = action else {
        // When: action is not Start, never create a tap to satisfy a read or stop.
        return LoopReply::Refused("no_tap", "no active tap".into());
    };
    if slots.len() >= 4 {
        // When: slots reaches the server-wide cap, keep every current subscription unchanged.
        return LoopReply::Refused("tap_limit", "four taps are active".into());
    }
    let Some(tap) = prepared else {
        // When: prepared is absent, return just the authorized handles to the worker for staging.
        return LoopReply::Pane(entry);
    };
    if !tap.live(server)
        || !Weak::ptr_eq(&tap.server, &Arc::downgrade(server))
        || !Weak::ptr_eq(&tap.signal, &Arc::downgrade(&entry.change_signal))
    {
        // When: the staged tap no longer belongs to this live pane, discard it without publication.
        return LoopReply::Refused("revoked", "pane or connection changed".into());
    }
    let weak = Arc::downgrade(tap);
    let input = observe_input(Box::new(move |bytes: &[u8]| {
        if let Some(tap) = weak.upgrade() {
            tap.record(true, bytes);
        }
    }));
    entry.change_signal.tap.0.store(Some(tap.clone()));
    slots.push(Subscription { session: request.session, pane_id, tap: tap.clone(), _input: input });
    LoopReply::Tap(None)
}
