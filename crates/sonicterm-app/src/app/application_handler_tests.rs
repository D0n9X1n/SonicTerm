use std::time::Duration;

use super::*;

/// A wake without an event keeps the armed wait, so it costs almost nothing. An event, a deadline that
/// passed, or a loop that polls runs the whole turn.
#[test]
fn a_wake_without_a_reason_changes_nothing() {
    let now = Instant::now();
    let later = ControlFlow::WaitUntil(now + Duration::from_millis(1));
    for armed in [ControlFlow::Wait, later] {
        assert!(wait_stands(false, armed, now));
        assert!(!wait_stands(true, armed, now), "an event can change what is due");
    }
    assert!(!wait_stands(false, ControlFlow::WaitUntil(now), now));
    assert!(!wait_stands(false, ControlFlow::Poll, now));
}

/// Every callback that brings an event marks the turn, and only `about_to_wait` clears the mark.
#[test]
fn every_event_callback_marks_its_turn() {
    // A Windows checkout can have CRLF line ends.
    let source = include_str!("application_handler.rs").replace("\r\n", "\n");
    let body = |name: &str| {
        let start = source.find(&format!("    fn {name}(")).expect(name);
        let end = source[start..].find("\n    }\n").expect(name);
        &source[start..start + end]
    };
    for callback in ["resumed", "user_event", "window_event"] {
        assert!(body(callback).contains("self.turn_had_event = true;"), "{callback}");
    }
    assert!(!body("new_events").contains("turn_had_event"));
    assert!(body("about_to_wait").contains("std::mem::take(&mut self.turn_had_event)"));
}
