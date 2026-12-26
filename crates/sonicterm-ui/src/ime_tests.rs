//! Coverage for the IME composition state machine. The renderer reads
//! `preedit()` and `cursor()` to draw inline composition with the cursor
//! block at the current caret byte offset.

use super::*;

#[test]
fn cursor_throttle_keys_pane_position_and_size_independently() {
    // Same-cell focus, resize, and overlay-return updates must not disappear behind native call coalescing.
    let mut throttle = ImeCursorThrottle::new();
    let area = ImeCursorArea { pane_id: 1, position: (20, 40), size: (10, 20) };
    assert!(throttle.should_update(area));
    assert!(!throttle.should_update(area));
    let focused = ImeCursorArea { pane_id: 2, ..area };
    assert!(throttle.should_update(focused));
    let moved = ImeCursorArea { position: (420, 40), ..focused };
    assert!(throttle.should_update(moved));
    let resized = ImeCursorArea { size: (12, 24), ..moved };
    assert!(throttle.should_update(resized));
    assert!(!throttle.should_update(resized));
    throttle.reset();
    assert!(throttle.should_update(resized));
}

/// Enabling an IME does not begin composition until non-empty preedit arrives.
#[test]
fn enabled_alone_is_not_composing() {
    let mut ime = ImeState::new();
    ime.handle_enabled();

    assert!(!ime.is_composing());
    assert_eq!(ime.preedit(), "");
    assert_eq!(ime.cursor(), None);
}

/// Preedit retains the latest text and byte-range caret for inline rendering.
#[test]
fn preedit_tracks_text_and_caret_offset() {
    let mut ime = ImeState::new();
    ime.handle_enabled();
    // IME reports caret at byte 6 of a 9-byte preedit (e.g. "ni hao|wo").
    ime.handle_preedit("nihaowo", Some((6, 6)));
    assert_eq!(ime.preedit(), "nihaowo");
    assert_eq!(ime.cursor(), Some((6, 6)), "caret offset must be retained for the cursor block");
    assert!(ime.is_composing());
}

/// Successive preedit updates move the renderer caret to the latest byte offset.
#[test]
fn caret_moves_as_composition_grows() {
    let mut ime = ImeState::new();
    ime.handle_preedit("ni", Some((2, 2)));
    assert_eq!(ime.cursor().map(|(_, caret_end)| caret_end), Some(2));
    ime.handle_preedit("niha", Some((4, 4)));
    assert_eq!(
        ime.cursor().map(|(_, caret_end)| caret_end),
        Some(4),
        "caret must follow as more is typed"
    );
}

/// Empty preedit ends composition and clears its renderer caret.
#[test]
fn empty_preedit_ends_composition() {
    let mut ime = ImeState::new();
    ime.handle_preedit("ni", Some((2, 2)));
    assert!(ime.is_composing());
    // IME panel closed without commit → empty preedit ends the session.
    ime.handle_preedit("", None);
    assert!(!ime.is_composing());
    assert_eq!(ime.preedit(), "");
    assert_eq!(ime.cursor(), None, "caret must clear when composition ends");
}

/// Commit clears transient composition while preserving one drainable PTY payload.
#[test]
fn commit_clears_preedit_and_caret_and_buffers_text() {
    let mut ime = ImeState::new();
    ime.handle_preedit("nihao", Some((5, 5)));
    ime.handle_commit("你好");
    assert!(!ime.is_composing());
    assert_eq!(ime.preedit(), "", "commit clears the inline preedit");
    assert_eq!(ime.cursor(), None, "commit clears the caret");
    assert_eq!(ime.take_commits(), "你好", "committed text is buffered for the PTY");
    assert_eq!(ime.take_commits(), "", "drain is one-shot");
}

/// Cancel drops only transient preedit and keeps an earlier undrained commit.
#[test]
fn cancel_drops_preedit_without_committing() {
    let mut ime = ImeState::new();
    ime.handle_commit("已提交"); // a prior commit the host hasn't drained
    ime.handle_preedit("wip", Some((3, 3)));
    ime.cancel();
    assert!(!ime.is_composing());
    assert_eq!(ime.preedit(), "");
    assert_eq!(ime.cursor(), None);
    // cancel must NOT eat an already-received commit.
    assert_eq!(ime.take_commits(), "已提交", "cancel preserves undrained commits");
}

/// Disabling the IME clears all transient composition state.
#[test]
fn disabled_clears_composition_state() {
    let mut ime = ImeState::new();
    ime.handle_preedit("ni", Some((2, 2)));
    ime.handle_disabled();
    assert!(!ime.is_composing());
    assert_eq!(ime.preedit(), "");
    assert_eq!(ime.cursor(), None);
}

/// Only a preedit with a glyph is drawn: empty and whitespace-only ones, on macOS a side effect of
/// ordinary typing, are not, although they still count as composing.
#[test]
fn only_a_preedit_with_a_glyph_is_visible() {
    let mut ime = ImeState::new();
    for (text, visible) in [("", false), (" \t", false), ("ni", true), ("a b", true), ("你", true)]
    {
        ime.handle_preedit(text, None);
        assert_eq!(ime.has_visible_preedit(), visible, "{text:?}");
        assert_eq!(ime.is_composing(), !text.is_empty(), "{text:?}");
    }
}
