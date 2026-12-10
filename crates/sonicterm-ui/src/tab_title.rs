//! Wezterm-style tab title formatter.
//!
//! Produces a string of the form `#N{icon} {parent}/{leaf}` where:
//! - `N`  — 1-based tab index (the user-visible position in the bar).
//! - `{icon}` — a Nerd Font glyph picked from the foreground process name
//!   (Zsh, Vim/Neovim, SSH, Claude Code, Copilot CLI, …). Falls back to a
//!   folder glyph when the process is unknown but a cwd is reported.
//! - `{parent}/{leaf}` — the last two path components of the pane's cwd.
//!   A single-component path (e.g. `/tmp`) shows as just that component.
//!
//! OSC 0/2 titles take priority for rmux/tmux/screen/herdr sessions; other processes
//! use them only when no CWD is available. User title overrides live in the tab state.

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
/// non-empty `String` (a bare `#N` shell fallback is the worst case).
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
    let launched = launched.map(str::trim).filter(|name| !name.is_empty());
    let tab_number = index + 1;
    let launched_key = launched.map(sonicterm_types::normalize_proc_name);
    let icon = icon_for_process(process.or(launched_key.as_deref()), cwd.is_some());

    let raw_title = raw_title.map(str::trim).filter(|trimmed| !trimmed.is_empty());
    let multiplexer = process.is_some_and(|name| {
        ["rmux", "tmux", "screen", "herdr"].iter().any(|mux| name.eq_ignore_ascii_case(mux))
    });
    let body = if let Some(title) = raw_title.filter(|_| multiplexer) {
        title.to_string()
    } else if let Some(directory) = cwd {
        // When: cwd is available without a multiplexer title, preserve the ordinary shell's directory label.
        cwd_two_components(directory)
    } else if let Some(osc_title) = raw_title {
        // When: `cwd` is absent but `raw_title` has text, the OSC title names the session.
        osc_title.to_string()
    } else if let Some(program) = launched {
        // When: neither `cwd` nor `raw_title` is set, a direct launch is named by its program.
        program.to_string()
    } else {
        // When: neither `cwd`, `raw_title` nor a launched program is set, the body is a bare shell label.
        "shell".to_string()
    };

    format!("#{tab_number} {icon} {body}")
}

pub use crate::tab_icons::PROGRAM_ICONS;

/// Choose an executable icon from one immutable policy snapshot.
fn icon_for_process(process: Option<&str>, has_cwd: bool) -> char {
    crate::tab_icons::tab_icon_policy().icon_for_process(process, has_cwd)
}

/// Take the trailing two components of a cwd, separated by `/`. Trailing
/// slashes are stripped. A single-component path returns just that
/// component. The empty / root path returns `/`.
fn cwd_two_components(cwd: &str) -> String {
    let trimmed = cwd.trim_end_matches('/');
    if trimmed.is_empty() {
        // When: `trimmed` is empty, the path was only slashes, so the root marker stands in.
        return "/".to_string();
    }
    let comps: Vec<&str> = trimmed.split('/').filter(|component| !component.is_empty()).collect();
    match comps.as_slice() {
        [] => "/".to_string(),
        [only] => (*only).to_string(),
        [.., parent, leaf] => format!("{parent}/{leaf}"),
    }
}

#[cfg(test)]
#[path = "tab_title_tests.rs"]
mod tab_title_tests;
