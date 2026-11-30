//! Tab marks: which tab newly needs the user and in what order, and which of those a reader
//! has heard. Both are kept on the tab, so they travel with it to another window.

use std::sync::atomic::{AtomicU64, Ordering};

use super::{MarkKind, TabBar, TabId, TabMarks};

/// Serial of the newest mark any tab got, process-wide, so marks keep their order when a tab
/// moves between windows.
static MARK_SERIAL: AtomicU64 = AtomicU64::new(0);

/// The next mark serial.
// Ordering: MARK_SERIAL uses Relaxed; serials only need to increase, which the atomic increment
// alone gives, not publication of other memory.
fn next_mark_serial() -> u64 {
    MARK_SERIAL.fetch_add(1, Ordering::Relaxed) + 1
}

/// The serial of the newest mark any tab has got so far; a mark made later has a higher one.
// Ordering: MARK_SERIAL uses Relaxed; a reader only compares serials it read itself.
#[must_use]
pub fn mark_serial_now() -> u64 {
    MARK_SERIAL.load(Ordering::Relaxed)
}

impl TabBar {
    /// Mark the tab at `index` with `update` unless it is the active tab. Returns whether the
    /// tab's drawn mark appeared, the only change that repaints the tab bar.
    pub fn mark(&mut self, index: usize, update: impl FnOnce(&mut TabMarks)) -> bool {
        if index == self.active {
            // When: index is the active tab, the user already sees it.
            return false;
        }
        let Some(tab) = self.tabs.get_mut(index) else {
            // When: no tab has index, there is nothing to mark.
            return false;
        };
        let before = tab.marks;
        update(&mut tab.marks);
        let after = tab.marks;
        // The newest mark is recorded where it is set, the most specific kind first.
        let newly = if let (None, Some(secs)) = (before.finished_secs, after.finished_secs) {
            Some(MarkKind::Finished(secs))
        } else if !before.notify && after.notify {
            // When: `notify` newly set and no finish did, the notification is the new mark.
            Some(MarkKind::Notify)
        } else if !before.bell && after.bell {
            // When: only `bell` newly set, the bell is the new mark.
            Some(MarkKind::Bell)
        } else {
            // When: neither `finished_secs`, `notify` nor `bell` newly set, nothing is recorded.
            None
        };
        if let Some(kind) = newly {
            tab.newest_mark = Some((next_mark_serial(), kind));
        }
        !before.is_marked() && after.is_marked()
    }

    /// Record that an agent in tab `index` newly needs the user, as the newest mark, so a reader
    /// hears it in the order it happened among bells and finishes. Nothing is stored on the tab,
    /// whose status marker shows it.
    pub fn note_needs_you(&mut self, index: usize) {
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.newest_mark = Some((next_mark_serial(), MarkKind::NeedsYou));
        }
    }

    /// The serial of the newest mark among the tabs this bar holds now, and that tab and kind.
    /// Serials are process-wide and increase, so marks keep their order when a tab moves.
    pub fn last_mark(&self) -> (u64, Option<(TabId, MarkKind)>) {
        self.tabs
            .iter()
            .filter_map(|tab| tab.newest_mark.map(|(serial, kind)| (serial, tab.id, kind)))
            .max_by_key(|(serial, _, _)| *serial)
            .map_or((0, None), |(serial, id, kind)| (serial, Some((id, kind))))
    }

    /// The newest mark here that no reader has heard, with its serial, tab and kind. A mark
    /// heard in another window before its tab moved here stays heard.
    pub fn newest_unheard_mark(&self) -> Option<(u64, TabId, MarkKind)> {
        self.tabs
            .iter()
            .filter_map(|tab| tab.newest_mark.map(|(serial, kind)| (serial, tab.id, kind)))
            .filter(|(serial, id, _)| self.heard_through(*id) < *serial)
            .max_by_key(|(serial, _, _)| *serial)
            .filter(|(serial, _, _)| *serial > self.closed_mark)
    }

    /// Record every mark here up to `serial` as heard, so it is never announced again, here or
    /// in a window its tab later moves to.
    pub fn hear_marks_through(&mut self, serial: u64) {
        for tab in &mut self.tabs {
            // A tab whose newest mark is no newer than `serial` has been heard through it.
            if tab.newest_mark.is_some_and(|(mark, _)| mark <= serial) {
                tab.heard_mark = tab.heard_mark.max(serial);
            }
        }
    }

    /// Tab number `index`'s id and the serial of its newest mark, if it has one.
    #[must_use]
    pub fn mark_of(&self, index: usize) -> Option<(TabId, u64)> {
        let tab = self.tabs.get(index)?;
        tab.newest_mark.map(|(serial, _)| (tab.id, serial))
    }

    /// Record tab `id`'s marks up to `serial` as heard, leaving every other tab's alone.
    pub fn hear_tab_through(&mut self, id: TabId, serial: u64) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.heard_mark = tab.heard_mark.max(serial);
        }
    }

    /// The serial through which tab `id`'s marks were heard.
    fn heard_through(&self, id: TabId) -> u64 {
        self.tabs.iter().find(|tab| tab.id == id).map_or(0, |tab| tab.heard_mark)
    }
}

#[cfg(test)]
#[path = "tabs_marks_tests.rs"]
mod tabs_marks_tests;
