//! Why a tab needs the user: the marks a visit clears, and the stamps of when each kind was set.

use std::sync::atomic::{AtomicU64, Ordering};

/// Octicon a tab draws after a program rang in it (oct-bell).
pub const BELL_GLYPH: char = '\u{F49A}';

/// Which kind of mark a tab newly got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MarkKind {
    /// A program rang the bell.
    Bell,
    /// A program posted a notification.
    Notify,
    /// A command finished after this many seconds, recorded when the tab got the mark.
    Finished(u64),
}

/// Why a tab needs the user, set while it is not the active tab and cleared when it is visited.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct TabMarks {
    /// A program rang the bell.
    pub bell: bool,
    /// A program posted a notification.
    pub notify: bool,
    /// A command that ran this many seconds finished.
    pub finished_secs: Option<u64>,
}

impl TabMarks {
    /// Whether any source marked the tab.
    #[must_use]
    pub fn is_marked(&self) -> bool {
        self.bell || self.notify || self.finished_secs.is_some()
    }

    /// Every source either set marks, one entry per kind; a finish keeps `self`'s duration.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self {
            bell: self.bell || other.bell,
            notify: self.notify || other.notify,
            finished_secs: self.finished_secs.or(other.finished_secs),
        }
    }
}

impl super::TabBar {
    /// Show that a program rang in the tab at `index`, unless it is the active tab. This sign needs
    /// no one to list alerts, and a visit clears it. Returns whether the tab newly shows it.
    pub fn ring(&mut self, index: usize) -> bool {
        let hidden = index != self.active;
        self.tabs
            .get_mut(index)
            .is_some_and(|tab| hidden && !std::mem::replace(&mut tab.rang, true))
    }

    /// Current marks in display order, paired with one-based tab numbers for the strip and reader.
    /// Unlike reconnect summaries, a visit removes the tab from this list.
    #[doc(hidden)]
    #[must_use]
    pub fn current_marks(&self) -> &[(usize, TabMarks)] {
        self.current_marks.get_or_init(|| {
            self.tabs
                .iter()
                .enumerate()
                .filter_map(|(index, tab)| {
                    #[cfg(test)]
                    tabs_marks_tests::VISITS.set(tabs_marks_tests::VISITS.get() + 1);
                    tab.marks.is_marked().then_some((index + 1, tab.marks))
                })
                .collect()
        })
    }
}

/// Source of mark stamps: process-wide and increasing, so a stamp a tab recorded in one window
/// compares with one read in another after the tab moves.
static NEXT_MARK_STAMP: AtomicU64 = AtomicU64::new(1);

/// When a tab last newly got each kind of mark, as stamps from one process-wide counter; zero is
/// never. A visit clears the tab's marks but not its stamps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct MarkStamps {
    /// The newest bell's stamp.
    pub bell: u64,
    /// The newest notification's stamp.
    pub notify: u64,
    /// The newest finish's stamp and how many seconds its command ran.
    pub finished: Option<(u64, u64)>,
}

impl MarkStamps {
    /// The stamp the next mark gets: every mark recorded from now on is stamped at least this.
    // Ordering: NEXT_MARK_STAMP is Relaxed; a stamp is compared only with other stamps, never
    // used to publish memory.
    #[must_use]
    pub fn next() -> u64 {
        NEXT_MARK_STAMP.load(Ordering::Relaxed)
    }

    /// The kinds of mark stamped at `since` or later, as marks.
    #[must_use]
    pub fn since(&self, since: u64) -> TabMarks {
        // A zero stamp is never, and `since` is at least one, so a kind never marked is excluded.
        let recent = |stamp: u64| stamp != 0 && stamp >= since;
        TabMarks {
            bell: recent(self.bell),
            notify: recent(self.notify),
            finished_secs: self.finished.filter(|(stamp, _)| recent(*stamp)).map(|(_, secs)| secs),
        }
    }

    /// Stamp each kind `after` newly has over `before` with one new stamp.
    // Ordering: NEXT_MARK_STAMP is Relaxed; uniqueness and increase need only the atomic add.
    pub(super) fn record(&mut self, before: TabMarks, after: TabMarks) {
        let stamp = NEXT_MARK_STAMP.fetch_add(1, Ordering::Relaxed);
        if !before.bell && after.bell {
            self.bell = stamp;
        }
        if !before.notify && after.notify {
            self.notify = stamp;
        }
        if let (None, Some(secs)) = (before.finished_secs, after.finished_secs) {
            // A finish keeps its duration beside the stamp, as the summary says it.
            self.finished = Some((stamp, secs));
        }
    }
}

#[cfg(test)]
#[path = "tabs_marks_tests.rs"]
mod tabs_marks_tests;
