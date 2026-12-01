//! The terminal multiplexers SonicTerm recognises, named by kind.
//!
//! A caller names a multiplexer as [`Multiplexer::Tmux`] or [`Multiplexer::Rmux`], never by a
//! program-name string, so there is no exported name constant to hand to a process spawn. The
//! kind's [`Multiplexer::name`] is its program and process name, written only here, for code
//! that recognises a running multiplexer (a tab title, an icon, a test's process table), and
//! `scripts/check-scoped-multiplexer.py` can flag every other literal. Nothing here starts a
//! process: the test-only command builder in sonicterm-app maps the kind to its program and
//! names the private server first.

/// A terminal multiplexer, named without its program-name string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Multiplexer {
    /// tmux.
    Tmux,
    /// rmux.
    Rmux,
}

impl Multiplexer {
    /// Both multiplexers.
    pub const ALL: [Self; 2] = [Self::Tmux, Self::Rmux];

    /// The program and process name of this multiplexer, in lowercase.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Tmux => "tmux",
            Self::Rmux => "rmux",
        }
    }

    /// The multiplexer whose process name is exactly `name` in any case; `None` for a path, a
    /// suffix such as `.exe`, a longer name or another program.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name().eq_ignore_ascii_case(name))
    }
}

#[cfg(test)]
#[path = "multiplexer_tests.rs"]
mod multiplexer_tests;
