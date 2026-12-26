//! Pins the text a notice may show and its place in the queue: control and format characters are
//! dropped, text is capped by characters, and a notice dropped at stop frees its slot.

use std::sync::atomic::Ordering;

use sonicterm_cfg::config::McpControl;

use super::*;
use crate::McpShared;

/// A connect notice holds a notice slot like every other notice: one still queued when the server
/// stops is dropped with the inbox, and dropping it frees its slot, so no place stays taken.
#[test]
fn a_connect_notice_dropped_at_stop_frees_its_slot() {
    let shared = McpShared::new(McpControl::Agent, None);
    assert!(shared.notify("Agent connected: claude".into()));
    assert_eq!(shared.pending_notices.load(Ordering::Acquire), 1);
    shared.stop();
    drop(shared.take_requests());
    assert_eq!(shared.pending_notices.load(Ordering::Acquire), 0, "the dropped notice freed it");
}

/// Display text loses every control character and the invisible format characters that reorder
/// or hide text (bidi overrides, zero-width marks, BOM, soft hyphen), then is capped by
/// characters, never splitting one.
#[test]
fn display_text_drops_control_and_format_characters_then_caps_characters() {
    let text = "a\u{202E}b\u{1b}[2J\u{200B}c\u{FEFF}\u{AD}\u{2066}d\u{7f}\u{85}e\ny";
    assert_eq!(display_text(text, 64), "ab[2Jcdey");
    assert_eq!(display_text(&"é".repeat(100), TITLE_MAX_CHARS).chars().count(), 64);
    assert_eq!(display_text("\u{200B}\u{1b}", 64), "");
}

/// Every Unicode format character (Cf) is dropped, not only a listed subset: the prepended
/// number mark U+0890, the Kaithi number sign U+110BD, the shorthand format overlap U+1BCA0 and
/// the musical begin-beam U+1D173 vanish, and format-only text becomes blank.
#[test]
fn display_text_drops_every_format_character() {
    let text = "a\u{0890}b\u{110BD}c\u{1BCA0}d\u{1D173}e";
    assert_eq!(display_text(text, 64), "abcde");
    assert_eq!(display_text("\u{0890}\u{110BD}\u{1BCA0}\u{1D173}", 64), "");
}
