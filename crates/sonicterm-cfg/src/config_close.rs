//! When SonicTerm asks before closing something.

use serde::{Deserialize, Serialize};

/// When closing a pane, tab or window, or quitting, asks first.
#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ConfirmClose {
    /// Only when a program other than an idle shell would end with it.
    #[default]
    Running,
    /// Never: what closes ends at once.
    Never,
    /// Every time, even for an idle shell.
    Always,
}
