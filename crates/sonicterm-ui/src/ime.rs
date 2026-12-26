//! IME (Input Method Editor) composition state.
//!
//! Owns the state machine for CJK and other multi-key input methods that
//! send a stream of `Preedit` events (the in-progress, not-yet-committed
//! text shown by the OS IME panel) followed by zero or one `Commit` events
//! (the finalized text the user picked).
//!
//! This module is intentionally render-agnostic: [`ImeState::preedit`] and
//! [`ImeState::cursor`] are exposed so a renderer can paint a composition
//! overlay from them. The only consumer today is `app::App`, which feeds the
//! drained commits straight into the active pane's PTY.

/// Physical terminal caret identity used to coalesce native IME notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImeCursorArea {
    /// Stable pane receiving terminal input.
    pub pane_id: u64,
    /// Window-relative physical pixel position.
    pub position: (i32, i32),
    /// Physical pixel extent of the caret cell.
    pub size: (u32, u32),
}

/// Coalesce identical native IME anchors without hiding focus or physical geometry changes.
#[derive(Debug, Default, Clone)]
pub struct ImeCursorThrottle {
    last: Option<ImeCursorArea>,
}

impl ImeCursorThrottle {
    /// Construct a throttle with no recorded position. The first call to
    /// [`Self::should_update`] always returns `true` so the IME learns
    /// the initial cursor location.
    #[must_use]
    pub fn new() -> Self {
        Self { last: None }
    }

    /// Record a changed pane or physical rectangle and report whether the native setter should run.
    pub fn should_update(&mut self, area: ImeCursorArea) -> bool {
        if self.last == Some(area) {
            // When: `last` matches the same pane and physical rectangle, suppress duplicate native IME traffic.
            return false;
        }
        self.last = Some(area);
        true
    }

    /// The last area reported to the native IME, if any.
    #[must_use]
    pub fn last(&self) -> Option<ImeCursorArea> {
        self.last
    }

    /// Forget the last terminal anchor after native focus or an overlay changes the text-input owner.
    pub fn reset(&mut self) {
        self.last = None;
    }
}

/// Whether an inline composition overlay draws anything for `preedit`: its glyphs and an underline
/// at least one cell wide.
///
/// An empty or whitespace-only preedit has no glyph, so its underline alone would be a stray mark at
/// the cursor. macOS can deliver a single marked space during ordinary typing. A real composition
/// always carries a visible character. The renderer draws by this rule, and the app asks for a
/// frame by it.
#[must_use]
pub fn preedit_has_visible_ink(preedit: &str) -> bool {
    preedit.chars().any(|character| !character.is_whitespace())
}

/// Pure state machine driven by `winit::event::Ime` events.
#[derive(Debug, Default, Clone)]
pub struct ImeState {
    /// True only while a non-empty preedit string is in flight. `Enabled`
    /// alone leaves this false; while true, callers suppress regular
    /// `KeyboardInput` forwarding so composition text is not typed twice.
    composing: bool,
    /// The current preedit string from the IME. Empty when not composing.
    preedit: String,
    /// Optional (start, end) byte cursor inside `preedit`, as reported by
    /// the OS IME.
    cursor: Option<(usize, usize)>,
    /// Accumulates committed strings until the host drains them via
    /// [`Self::take_commits`].
    commit_buffer: String,
}

impl ImeState {
    /// Construct an empty, non-composing state.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Called for `Ime::Enabled`.
    pub fn handle_enabled(&mut self) {
        // Enabled by itself does not mean "actively composing" — that only
        // begins once a non-empty Preedit arrives. But we treat the IME
        // session as live so callers can decide policy.
        self.preedit.clear();
        self.cursor = None;
    }

    /// Called for `Ime::Disabled`. Clears the preedit; does not touch the
    /// commit buffer (the host may not have drained yet).
    pub fn handle_disabled(&mut self) {
        self.composing = false;
        self.preedit.clear();
        self.cursor = None;
    }

    /// Called for `Ime::Preedit { text, cursor }`. An empty `text` ends
    /// the composition (the IME panel was closed without a commit).
    pub fn handle_preedit(&mut self, text: &str, cursor: Option<(usize, usize)>) {
        self.preedit.clear();
        self.preedit.push_str(text);
        self.cursor = cursor;
        self.composing = !self.preedit.is_empty();
    }

    /// Called for `Ime::Commit { text }`. Appends to the commit buffer and
    /// ends the composition; the host should call [`Self::take_commits`]
    /// to forward the bytes to the PTY.
    pub fn handle_commit(&mut self, text: &str) {
        self.commit_buffer.push_str(text);
        self.preedit.clear();
        self.cursor = None;
        self.composing = false;
    }

    /// Drain the pending committed text. Returns an empty string if there
    /// is nothing to send.
    #[must_use]
    pub fn take_commits(&mut self) -> String {
        std::mem::take(&mut self.commit_buffer)
    }

    /// Cancel an in-flight composition (Esc pressed, or focus lost). Drops
    /// the preedit WITHOUT promoting it to the commit buffer, so no bytes
    /// reach the PTY. Idempotent.
    pub fn cancel(&mut self) {
        self.preedit.clear();
        self.cursor = None;
        self.composing = false;
        // Note: commit_buffer is left intact — a host may have already
        // received a commit it hasn't drained yet, and cancel must not
        // eat that.
    }

    /// True while a non-empty preedit is in flight. The host should
    /// ignore regular `KeyboardInput` text events while this is true so
    /// the in-flight composition isn't typed twice.
    #[must_use]
    pub fn is_composing(&self) -> bool {
        self.composing
    }

    /// Read-only access to the current preedit string (for a future
    /// composition overlay).
    #[must_use]
    pub fn preedit(&self) -> &str {
        &self.preedit
    }

    /// Whether the current preedit draws anything, by [`preedit_has_visible_ink`].
    #[must_use]
    pub fn has_visible_preedit(&self) -> bool {
        preedit_has_visible_ink(&self.preedit)
    }

    /// Read-only access to the preedit cursor.
    #[must_use]
    pub fn cursor(&self) -> Option<(usize, usize)> {
        self.cursor
    }
}

#[cfg(test)]
#[path = "ime_tests.rs"]
mod ime_tests;
