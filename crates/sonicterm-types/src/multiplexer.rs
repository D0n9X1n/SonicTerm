//! The names of the terminal multiplexers SonicTerm recognises, written once.
//!
//! These are the only `tmux` and `rmux` string literals in first-party Rust, so code that
//! names a multiplexer (a tab title, an icon, a test's process table) reads them here, and
//! `scripts/check-scoped-multiplexer.py` can flag every other literal. Nothing here starts a
//! process: the test-only command builder in sonicterm-app names the private server first.

/// The tmux program name.
pub const TMUX: &str = "tmux";
/// The rmux program name.
pub const RMUX: &str = "rmux";
/// Both multiplexer program names.
pub const PROGRAMS: [&str; 2] = [TMUX, RMUX];

/// `program`'s multiplexer, read from its last path component (`/` or `\`) in any case, with
/// or without `.exe`; `None` when it names neither.
#[must_use]
pub fn program_name(program: &str) -> Option<&'static str> {
    let last = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let lower = last.to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    PROGRAMS.into_iter().find(|name| *name == stem)
}

#[cfg(test)]
#[path = "multiplexer_tests.rs"]
mod multiplexer_tests;
