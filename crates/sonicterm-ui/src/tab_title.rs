//! Wezterm-style tab title formatter.
//!
//! Produces a string of the form `#N {icon} {parent}/{leaf}` where:
//! - `N`  — 1-based tab index (the user-visible position in the bar).
//! - `{icon}` — a Nerd Font glyph picked from the foreground process name
//!   (Zsh, Vim/Neovim, SSH, Claude Code, Copilot CLI, …). Falls back to a
//!   folder glyph when the process is unknown but a cwd is reported.
//! - `{parent}/{leaf}` — the last two path components of the pane's cwd.
//!   A single-component path (e.g. `/tmp`) shows as just that component.
//!
//! OSC 0/2 titles take priority for rmux/tmux/screen/herdr sessions; other processes
//! use them only when no CWD is available. User title overrides live in the tab state.

use std::fmt::{self, Write};

/// Wezterm's "fancy mode" vertical separator drawn between tabs.
/// U+2502 BOX DRAWINGS LIGHT VERTICAL, followed by a single space of
/// padding (~6–8px at typical monospace cell widths) to keep the
/// separator visually clear of the next tab's title.
pub const TAB_SEPARATOR_PREFIX: &str = "\u{2502} ";

/// Build the on-screen label for a tab. Mirrors wezterm fancy-mode:
/// every tab except the first is prefixed by `│ ` so a thin divider
/// appears between adjacent tab titles. Callers that render the
/// separator in a distinct color should use [`TAB_SEPARATOR_PREFIX`]
/// directly and split the returned string on its length — or, more
/// commonly, look at the tab `index` themselves.
#[must_use]
pub fn tab_display_label(index: usize, title: &str) -> String {
    if index == 0 {
        title.to_string()
    } else {
        // When: `index` is nonzero, the tab is not first, so it carries the separator prefix.
        format!("{TAB_SEPARATOR_PREFIX}{title}")
    }
}

/// Format a tab title in wezterm style. See module docs for the contract.
///
/// All inputs are optional so that the function works regardless of which
/// signals the pty has produced so far. The return value is always a
/// non-empty `String` with `shell` as its fallback body.
#[must_use]
pub fn format_tab_title(
    index: usize,
    cwd: Option<&str>,
    process: Option<&str>,
    raw_title: Option<&str>,
) -> String {
    format_tab_title_launched(index, cwd, process, raw_title, None)
}

/// As [`format_tab_title`], for a tab whose program was launched directly: `launched`, its file
/// name, names the body only when there is no multiplexer title, folder or OSC title, in place of
/// `shell`, and the icon while no foreground process is known. It is never taken for an OSC
/// title or a multiplexer, so a folder still wins over it.
#[must_use]
pub fn format_tab_title_launched(
    index: usize,
    cwd: Option<&str>,
    process: Option<&str>,
    raw_title: Option<&str>,
    launched: Option<&str>,
) -> String {
    resolve_tab_title(index, cwd, process, raw_title, launched).to_string()
}

/// A generated title borrowing its body and retaining the icon from one policy lookup.
pub struct ResolvedTabTitle<'a> {
    number: usize,
    icon: char,
    parent: Option<&'a str>,
    body: &'a str,
}

impl fmt::Display for ResolvedTabTitle<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "#{} {} ", self.number, self.icon)?;
        if let Some(parent) = self.parent {
            write!(formatter, "{parent}/")?;
        }
        formatter.write_str(self.body)
    }
}

/// Consume the stored title as formatting emits each fragment, stopping at the first mismatch.
struct RemainingTitle<'a>(&'a str);

impl Write for RemainingTitle<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.0 = self.0.strip_prefix(text).ok_or(fmt::Error)?;
        Ok(())
    }
}

impl ResolvedTabTitle<'_> {
    /// Compare the entire generated label without materializing a second string.
    #[must_use]
    pub fn matches(&self, current: &str) -> bool {
        let mut remaining = RemainingTitle(current);
        write!(remaining, "{self}").is_ok() && remaining.0.is_empty()
    }
}

/// Resolve the same label as [`format_tab_title_launched`] for comparison before allocation.
#[must_use]
pub fn resolve_tab_title<'a>(
    index: usize,
    cwd: Option<&'a str>,
    process: Option<&str>,
    raw_title: Option<&'a str>,
    launched: Option<&'a str>,
) -> ResolvedTabTitle<'a> {
    let launched = launched.map(str::trim).filter(|name| !name.is_empty());
    // Only a launch filename needs normalization. A foreground key has already been normalized.
    let launched_key =
        launched.filter(|_| process.is_none()).map(sonicterm_types::normalize_proc_name);
    let icon = icon_for_process(process.or(launched_key.as_deref()), cwd.is_some());
    let raw_title = raw_title.map(str::trim).filter(|title| !title.is_empty());
    let multiplexer = process.is_some_and(|name| {
        ["rmux", "tmux", "screen", "herdr"].iter().any(|mux| name.eq_ignore_ascii_case(mux))
    });
    let (parent, body) = if let Some(title) = raw_title.filter(|_| multiplexer) {
        (None, title)
    } else if let Some(directory) = cwd {
        // When: cwd is available without a multiplexer title, the directory wins over OSC text.
        cwd_parts(directory)
    } else {
        // When: cwd is absent, a nonblank OSC title wins over the direct launch name.
        (None, raw_title.or(launched).unwrap_or("shell"))
    };
    ResolvedTabTitle { number: index + 1, icon, parent, body }
}

pub use crate::tab_icons::PROGRAM_ICONS;

/// Choose an executable icon from one immutable policy snapshot.
fn icon_for_process(process: Option<&str>, has_cwd: bool) -> char {
    crate::tab_icons::tab_icon_policy().icon_for_process(process, has_cwd)
}

/// Only the last two nonempty slash-separated components are displayed, even on Windows.
fn cwd_parts(cwd: &str) -> (Option<&str>, &str) {
    let mut parts = cwd.rsplit('/').filter(|part| !part.is_empty());
    let leaf = parts.next().unwrap_or("/");
    (parts.next(), leaf)
}

#[cfg(test)]
#[path = "tab_title_tests.rs"]
mod tab_title_tests;
