//! Broadcast-input state and pure pane-set selection helpers.

use std::collections::BTreeSet;

use sonicterm_types::BroadcastScope;

use crate::pane::{PaneId, PaneTree};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BroadcastState {
    #[default]
    Off,
    On {
        scope: BroadcastScope,
        source_pane: PaneId,
    },
}

impl BroadcastState {
    /// Toggle broadcasting for `source_pane`, disabling an identical active scope or replacing any other state.
    #[must_use]
    pub fn toggled(self, scope: BroadcastScope, source_pane: PaneId) -> Self {
        match self {
            Self::On { scope: active_scope, source_pane: active_source }
                if active_scope == scope && active_source == source_pane =>
            {
                Self::Off
            }
            _ => Self::On { scope, source_pane },
        }
    }

    /// Return panes receiving broadcast input, excluding the source and honoring the active scope.
    #[must_use]
    pub fn receiving_panes<T>(self, tabs: &[T], active_tab_idx: usize) -> BTreeSet<PaneId>
    where
        T: BroadcastTab,
    {
        let Self::On { scope, source_pane } = self else {
            // When: `scope` and `source_pane` are unavailable in `Off` state, no pane receives duplicated input.
            return BTreeSet::new();
        };
        receiving_panes(tabs, scope, source_pane, active_tab_idx)
    }
}

pub trait BroadcastTab {
    /// Expose the pane tree used to enumerate broadcast destinations.
    fn pane_tree(&self) -> &PaneTree;
}

impl BroadcastTab for PaneTree {
    fn pane_tree(&self) -> &PaneTree {
        self
    }
}

/// Collect destination pane ids for the requested broadcast scope, excluding `source_pane`.
#[must_use]
pub fn receiving_panes<T>(
    tabs: &[T],
    scope: BroadcastScope,
    source_pane: PaneId,
    active_tab_idx: usize,
) -> BTreeSet<PaneId>
where
    T: BroadcastTab,
{
    let mut out = BTreeSet::new();
    let selected = match scope {
        BroadcastScope::Tab => tabs.get(active_tab_idx).map_or(&[][..], std::slice::from_ref),
        BroadcastScope::AllTabs => tabs,
    };
    for tab in selected {
        // Zoom changes what is drawn, not which leaves receive broadcast input.
        tab.pane_tree().for_each_leaf(&mut |pane| {
            if pane != source_pane {
                out.insert(pane);
            }
        });
    }
    out
}

#[cfg(test)]
#[path = "broadcast_tests.rs"]
mod broadcast_tests;
