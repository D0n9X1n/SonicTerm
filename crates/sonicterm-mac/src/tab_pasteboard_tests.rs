//! The tab handoff stays off the user's clipboard and hands over only fresh, valid payloads.

use super::*;
use crate::os_drag_mac::MacOsDragSink;
use crate::tab_drag_os::publish_session;
use sonicterm_app::os_drag::DragAck;
use std::sync::{Mutex, MutexGuard, PoisonError};

fn payload(title: &str) -> TabPayload {
    TabPayload {
        pty_pid: 7,
        tab_title: title.to_owned(),
        scrollback_b64: String::new(),
        cwd: "/tmp".to_owned(),
        cmd: "/bin/sh".to_owned(),
        env: Vec::new(),
    }
}

/// `NSPasteboard` is not safe to use from two threads at once, and the test harness runs each test on
/// its own thread, so a test holds this lock for as long as it uses any pasteboard.
static PASTEBOARD_TURN: Mutex<()> = Mutex::new(());

fn pasteboard_turn() -> MutexGuard<'static, ()> {
    // The lock guards no data, so a test that failed while holding it must not fail the others.
    PASTEBOARD_TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A private pasteboard, released when the test ends so the login session keeps none.
struct ScratchPasteboard {
    pasteboard: Retained<NSPasteboard>,
    /// Declared last, so the pasteboard is released while the turn is still held.
    _turn: MutexGuard<'static, ()>,
}

impl ScratchPasteboard {
    fn new() -> Self {
        let turn = pasteboard_turn();
        Self { pasteboard: NSPasteboard::pasteboardWithUniqueName(), _turn: turn }
    }

    fn holds_payload(&self) -> bool {
        self.pasteboard.stringForType(&NSString::from_str(PASTEBOARD_TYPE)).is_some()
    }
}

// Lifecycle: dropping ScratchPasteboard clears what the test published on its uniquely named pasteboard.
impl Drop for ScratchPasteboard {
    fn drop(&mut self) {
        let _ = self.pasteboard.clearContents();
    }
}

/// A published payload is taken exactly once, as published.
#[test]
fn a_fresh_payload_is_taken_once() {
    let board = ScratchPasteboard::new();
    let now = SystemTime::now();
    let sent = payload("build");
    assert!(publish_on(&board.pasteboard, &sent.to_json().unwrap(), now));
    // The published time drops its fraction of a millisecond, so the last whole one is inside.
    let just_before_expiry = now + HANDOFF_LIFETIME - Duration::from_millis(1);
    let taken =
        take_from(&board.pasteboard, just_before_expiry).expect("a payload inside its lifetime");
    assert_eq!(taken.to_json().unwrap(), sent.to_json().unwrap());
    assert!(!board.holds_payload());
    assert!(take_from(&board.pasteboard, now).is_none());
}

/// A payload past its lifetime, from the future, or without a publication time belongs to a drag
/// that ended; it is discarded so no later launch opens its tab.
#[test]
fn an_expired_payload_is_discarded() {
    let now = SystemTime::now();
    let json = payload("old").to_json().unwrap();
    for published_at in
        [now - HANDOFF_LIFETIME - Duration::from_secs(1), now + Duration::from_secs(5)]
    {
        let board = ScratchPasteboard::new();
        assert!(publish_on(&board.pasteboard, &json, published_at));
        assert!(take_from(&board.pasteboard, now).is_none());
        assert!(!board.holds_payload(), "an expired payload must not wait for the next launch");
    }
    let board = ScratchPasteboard::new();
    let payload_type = NSString::from_str(PASTEBOARD_TYPE);
    let types = NSArray::from_retained_slice(std::slice::from_ref(&payload_type));
    // SAFETY: the retained pasteboard and types outlive this synchronous declaration; owner is nil.
    unsafe { board.pasteboard.declareTypes_owner(&types, None) };
    assert!(board.pasteboard.setString_forType(&NSString::from_str(&json), &payload_type));
    assert!(take_from(&board.pasteboard, now).is_none());
    assert!(!board.holds_payload());
}

/// Data that is no tab payload is neither adopted nor consumed.
#[test]
fn a_malformed_payload_is_left_in_place() {
    let board = ScratchPasteboard::new();
    let now = SystemTime::now();
    assert!(publish_on(&board.pasteboard, "{not json", now));
    assert!(take_from(&board.pasteboard, now).is_none());
    assert!(board.holds_payload());
}

/// The production sink, the publisher both drag paths share and the startup reader meet on the
/// handoff pasteboard and leave the general one, the user's clipboard, alone. Only the clipboard's change count is read: a test must
/// not overwrite what the user copied.
#[test]
fn a_handoff_never_touches_the_general_pasteboard() {
    let _turn = pasteboard_turn();
    let general = NSPasteboard::generalPasteboard();
    let source_window = sonicterm_app::app::os_drag::BackendWindowId::from(1);
    // Another app may copy while this runs, so one round without an outside copy is the proof.
    let untouched = (0..5).any(|_| {
        let before = general.changeCount();
        assert_eq!(
            sonicterm_app::os_drag::OsDragSink::begin_drag(&MacOsDragSink, &payload("sink")),
            DragAck::NotAcknowledged,
            "publication never retires the source tab"
        );
        assert_eq!(take_pending().expect("the sink's payload").tab_title, "sink");
        assert!(publish_session(source_window, 0, payload("backend").to_json().unwrap()));
        assert_eq!(take_pending().expect("the backend's payload").tab_title, "backend");
        assert!(take_pending().is_none());
        general.changeCount() == before
    });
    assert!(untouched, "every handoff changed the general pasteboard");
}

/// Neither drag path names the general pasteboard, so no publisher can bypass the shared one.
#[test]
fn no_drag_path_uses_the_general_pasteboard() {
    for source in [
        include_str!("os_drag_mac.rs"),
        include_str!("tab_drag_os.rs"),
        include_str!("tab_pasteboard.rs"),
    ] {
        assert!(!source.contains("generalPasteboard"));
    }
    for publisher in [include_str!("os_drag_mac.rs"), include_str!("tab_drag_os.rs")] {
        assert!(publisher.contains("crate::tab_pasteboard::publish("));
    }
}
