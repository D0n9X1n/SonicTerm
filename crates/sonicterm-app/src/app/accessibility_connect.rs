//! The connect summary: what a screen reader hears about the tabs already marked when it connects.
//!
//! The first tree a reader receives is installed without change events, so anything said in it is
//! never spoken. The summary is therefore held back for the update after it, in its own slot: it
//! bypasses the alerts queue, its deduplication and its interval, so it neither delays nor
//! suppresses the next new mark. Marks that land before it are said in it, merged per tab: the tab
//! bar stamps each kind a tab newly gets, so the summary needs no copy of its own.

use super::*;
use sonicterm_ui::status_line::AlertsInput;
use sonicterm_ui::tabs::{MarkStamps, TabMarks};

/// Where a connection's summary of already-marked tabs stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ConnectSummary {
    /// No summary is owed: no reader is connected, or it was said or had nothing to say.
    #[default]
    Idle,
    /// A reader connected and the first tree has not been sent; it is sent with nothing said,
    /// whatever is waiting, since a first tree is installed without change events.
    TreeOwed {
        /// The mark stamp current at the connection: marks stamped at or after it land before the
        /// summary and are said in it, even when a visit has cleared them.
        since: u64,
    },
    /// The first tree was sent; the next flush says the summary of the tabs marked then.
    SummaryOwed {
        /// As in `TreeOwed`.
        since: u64,
    },
}

impl ConnectSummary {
    /// Whether new marks are said in a summary still to come rather than announced alone.
    pub(crate) fn folds_marks(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    /// The connection's mark stamp when this flush is the one that says the summary.
    pub(crate) fn summary_since(&self) -> Option<u64> {
        match self {
            Self::SummaryOwed { since } => Some(*since),
            Self::Idle | Self::TreeOwed { .. } => None,
        }
    }

    /// A summary owed from a connection made now.
    pub(crate) fn owed() -> Self {
        Self::TreeOwed { since: MarkStamps::next() }
    }
}

impl App {
    /// The words a reader hears about `window_id`'s marked tabs when it connected at mark stamp
    /// `since`: each tab once, with every kind it is marked by now or got since the connection, and
    /// the other windows with a tab marked by the same rule. `None` when there is nothing to say.
    pub(super) fn connect_summary_text(&self, window_id: WindowId, since: u64) -> Option<String> {
        let window = self.registry.windows.get(&window_id)?;
        let other_windows = self
            .registry
            .windows
            .iter()
            .filter(|(other, other_window)| {
                **other != window_id && !marked_since(other_window, since).is_empty()
            })
            .count();
        let alerts = AlertsInput { tabs: marked_since(window, since), other_windows };
        sonicterm_ui::status_line::spoken_alerts_summary(&alerts, &self.i18n)
    }
}

/// `window`'s tabs with a mark now or one stamped at `since` or later, as 1-based numbers in tab
/// order, each with every such kind.
fn marked_since(window: &crate::app::WindowState, since: u64) -> Vec<(usize, TabMarks)> {
    window
        .tabs
        .tabs()
        .iter()
        .enumerate()
        .map(|(index, tab)| (index + 1, tab.marks.union(tab.mark_stamps.since(since))))
        .filter(|(_, marks)| marks.is_marked())
        .collect()
}

impl WindowAccessibility {
    /// Advance the connect summary for this flush. The first tree always goes out with nothing
    /// said, and the next dispatch is woken. The update after it carries `summary` (the tabs marked
    /// now or since the connection); with none, or `announces` false (`alerts` not announced), it
    /// is an ordinary update. Returns `now` when another update must follow at once (after the
    /// first tree, and after a summary, so transitions that waited for the node go out next);
    /// otherwise `None`.
    pub(crate) fn advance_connect_summary(
        &mut self,
        summary: Option<String>,
        announces: bool,
        now: Instant,
    ) -> Option<Instant> {
        match std::mem::take(&mut self.connect_summary) {
            ConnectSummary::Idle => None,
            ConnectSummary::TreeOwed { since } => {
                // The first tree goes out silent, whatever waits; the next dispatch follows at once.
                self.connect_summary = ConnectSummary::SummaryOwed { since };
                Some(now)
            }
            ConnectSummary::SummaryOwed { .. } => {
                // The first tree is out: the summary takes the node, and what waited follows it.
                let text = summary.filter(|_| announces)?;
                self.announcement = Some(Announcement { text, assertive: false });
                Some(now)
            }
        }
    }

    /// Whether this flush's update belongs to the connect summary: always the first tree, and the
    /// next update only when the summary has something to say. Otherwise queued transitions may
    /// take the node.
    pub(crate) fn summary_holds_update(&self, summary: Option<&str>, announces: bool) -> bool {
        match &self.connect_summary {
            ConnectSummary::Idle => false,
            ConnectSummary::TreeOwed { .. } => true,
            ConnectSummary::SummaryOwed { .. } => announces && summary.is_some(),
        }
    }
}

#[cfg(test)]
#[path = "accessibility_connect_tests.rs"]
mod accessibility_connect_tests;
