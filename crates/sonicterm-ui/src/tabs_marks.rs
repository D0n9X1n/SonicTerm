//! Tab marks: which tab newly needs the user, of what kind and in what order, and which of
//! those a reader has heard. All of it lives on the tab, so it travels with the tab to another
//! window.
//!
//! Each tab keeps its newest mark of each kind, stamped with a process-wide serial that only
//! increases, and a flag for whether a reader heard it. A reader is told about a mark at most
//! once, wherever its tab is when it is said, and a tab that leaves a window takes its marks.

use std::sync::atomic::{AtomicU64, Ordering};

use super::{MarkKind, TabBar, TabId, TabMarks};

/// Serial of the newest mark any tab got, process-wide, so marks keep their order when a tab
/// moves between windows.
static MARK_SERIAL: AtomicU64 = AtomicU64::new(0);

/// The next arrival stamp a tab takes when it enters a tab bar.
static ARRIVAL: AtomicU64 = AtomicU64::new(0);

/// The next mark serial.
// Ordering: MARK_SERIAL uses Relaxed; serials only need to increase, which the atomic increment
// alone gives, not publication of other memory.
fn next_mark_serial() -> u64 {
    MARK_SERIAL.fetch_add(1, Ordering::Relaxed) + 1
}

/// The next arrival stamp.
// Ordering: ARRIVAL uses Relaxed; a stamp only has to differ from every earlier one.
pub(super) fn next_arrival() -> u64 {
    ARRIVAL.fetch_add(1, Ordering::Relaxed) + 1
}

/// A new stamp from the same counter marks take theirs from, for a wait that must keep its place
/// among marks and other waits that began at the same instant.
pub fn next_wait_stamp() -> u64 {
    next_mark_serial()
}

/// The serial of the newest mark any tab has got so far; a mark made later has a higher one.
// Ordering: MARK_SERIAL uses Relaxed; a reader only compares serials it read itself.
#[must_use]
pub fn mark_serial_now() -> u64 {
    MARK_SERIAL.load(Ordering::Relaxed)
}

/// One mark a tab got: its kind, its serial, and whether a reader heard it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TabMark {
    /// What happened.
    pub kind: MarkKind,
    /// When, as a process-wide serial.
    pub serial: u64,
    /// A reader was told, or the mark was let go unsaid; either way it is never said later.
    pub heard: bool,
}

/// A tab's newest mark of each kind, a finish keeping the duration its mark recorded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KindMarks {
    /// The newest bell.
    pub bell: Option<TabMark>,
    /// The newest notification.
    pub notify: Option<TabMark>,
    /// The newest finished command.
    pub finished: Option<TabMark>,
    /// The newest time an agent in the tab came to need the user.
    pub needs_you: Option<TabMark>,
}

impl KindMarks {
    /// The slot for `kind`.
    fn slot(&mut self, kind: MarkKind) -> &mut Option<TabMark> {
        match kind {
            MarkKind::Bell => &mut self.bell,
            MarkKind::Notify => &mut self.notify,
            MarkKind::Finished(_) => &mut self.finished,
            MarkKind::NeedsYou => &mut self.needs_you,
        }
    }

    /// Every mark held, of any kind.
    pub fn all(&self) -> impl Iterator<Item = TabMark> {
        [self.bell, self.notify, self.finished, self.needs_you].into_iter().flatten()
    }

    /// The serial of the newest mark held, or 0.
    #[must_use]
    pub fn newest_serial(&self) -> u64 {
        self.all().map(|mark| mark.serial).max().unwrap_or(0)
    }

    /// Record a new `kind` mark as unheard, replacing an older one of that kind.
    fn note(&mut self, kind: MarkKind) {
        *self.slot(kind) = Some(TabMark { kind, serial: next_mark_serial(), heard: false });
    }
}

impl TabBar {
    /// Mark the tab at `index` with `update` unless the user sees it: it is the active tab of a
    /// seen bar. Returns whether the tab's drawn mark appeared, the only change that repaints the
    /// tab bar.
    pub fn mark(&mut self, index: usize, update: impl FnOnce(&mut TabMarks)) -> bool {
        if index == self.active && !self.unseen {
            // When: index is the active tab of a seen bar, the user already sees it.
            return false;
        }
        let Some(tab) = self.tabs.get_mut(index) else {
            // When: no tab has index, there is nothing to mark.
            return false;
        };
        let before = tab.marks;
        update(&mut tab.marks);
        let after = tab.marks;
        // Each newly set mark is recorded, in one update the most specific kind last, so it is
        // the newest.
        if !before.bell && after.bell {
            tab.kind_marks.note(MarkKind::Bell);
        }
        if !before.notify && after.notify {
            tab.kind_marks.note(MarkKind::Notify);
        }
        if let (None, Some(secs)) = (before.finished_secs, after.finished_secs) {
            tab.kind_marks.note(MarkKind::Finished(secs));
        }
        !before.is_marked() && after.is_marked()
    }

    /// Whether the user sees this bar's active tab now, as the App decides it (Terms, visible). A
    /// bar that turns seen visits its active tab, so a tab activated unseen is visited only when
    /// it comes into view.
    pub fn set_seen(&mut self, seen: bool) {
        let turned_seen = self.unseen && seen;
        self.unseen = !seen;
        if turned_seen {
            self.visit_active();
        }
    }

    /// Visit the active tab: its drawn bell, notification and finished marks clear, so the next
    /// one is new.
    pub fn visit_active(&mut self) {
        let active = self.active;
        if let Some(tab) = self.tabs.get_mut(active) {
            tab.marks = TabMarks::default();
        }
    }

    /// Give each tab `marks` names its drawn marks back, as they were before a change that is
    /// being undone.
    pub fn restore_marks(&mut self, marks: &[(TabId, TabMarks)]) {
        for (id, drawn) in marks {
            if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == *id) {
                tab.marks = *drawn;
            }
        }
    }

    /// Clear every tab's drawn marks of a kind `listed` rejects: a source left out draws nothing,
    /// and listing it again shows only marks made after that.
    pub fn clear_unlisted_marks(&mut self, listed: impl Fn(MarkKind) -> bool) {
        for tab in &mut self.tabs {
            if !listed(MarkKind::Bell) {
                tab.marks.bell = false;
            }
            if !listed(MarkKind::Notify) {
                tab.marks.notify = false;
            }
            if !listed(MarkKind::Finished(0)) {
                tab.marks.finished_secs = None;
            }
        }
    }

    /// Record that an agent in tab `index` newly needs the user, as the newest mark, so a reader
    /// hears it in the order it happened among bells and finishes. Nothing is stored on the tab,
    /// whose status marker shows it.
    pub fn note_needs_you(&mut self, index: usize) {
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.kind_marks.note(MarkKind::NeedsYou);
        }
    }

    /// The serial of the newest mark among the tabs this bar holds now, and that tab and kind.
    /// Serials are process-wide and increase, so marks keep their order when a tab moves.
    pub fn last_mark(&self) -> (u64, Option<(TabId, MarkKind)>) {
        self.tabs
            .iter()
            .flat_map(|tab| tab.kind_marks.all().map(move |mark| (mark.serial, tab.id, mark.kind)))
            .max_by_key(|(serial, _, _)| *serial)
            .map_or((0, None), |(serial, id, kind)| (serial, Some((id, kind))))
    }

    /// The newest mark here that no reader has heard, with its serial, tab and kind. A mark heard
    /// or let go in another window before its tab moved here stays so.
    pub fn newest_unheard_mark(&self) -> Option<(u64, TabId, MarkKind)> {
        self.tabs
            .iter()
            .flat_map(|tab| tab.kind_marks.all().map(move |mark| (mark, tab.id)))
            .filter(|(mark, _)| !mark.heard)
            .max_by_key(|(mark, _)| mark.serial)
            .map(|(mark, id)| (mark.serial, id, mark.kind))
    }

    /// Record every mark here up to `serial` as heard, so it is never said again, here or in a
    /// window its tab later moves to.
    pub fn hear_marks_through(&mut self, serial: u64) {
        for tab in &mut self.tabs {
            tab.kind_marks.hear(|mark| mark.serial <= serial);
        }
    }

    /// Record tab `id`'s marks of `kind` up to `serial` as heard, leaving every other mark alone.
    pub fn hear_tab_kind(&mut self, id: TabId, kind: MarkKind, serial: u64) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.kind_marks.hear(|mark| same_kind(mark.kind, kind) && mark.serial <= serial);
        }
    }

    /// Tab `id`'s arrival stamp, if this bar holds it: a queued jump compares it with the stamp it
    /// recorded to tell a tab that left and came back.
    #[must_use]
    pub fn arrival_of(&self, id: TabId) -> Option<u64> {
        self.tabs.iter().find(|tab| tab.id == id).map(|tab| tab.arrival)
    }

    /// Let go, unsaid, every unheard mark here of a kind `listed` rejects, wherever a reader is.
    pub fn let_go_unlisted(&mut self, listed: impl Fn(MarkKind) -> bool) {
        for tab in &mut self.tabs {
            tab.kind_marks.hear(|mark| !mark.heard && !listed(mark.kind));
        }
    }

    /// The newest unheard mark here made after serial `after` other than tab `skip`'s mark of
    /// kind `skip_kind`.
    #[must_use]
    pub fn newest_unheard_except(
        &self,
        skip: Option<(TabId, MarkKind)>,
        after: u64,
    ) -> Option<(u64, TabId, MarkKind)> {
        self.tabs
            .iter()
            .flat_map(|tab| tab.kind_marks.all().map(move |mark| (mark, tab.id)))
            .filter(|(mark, _)| !mark.heard && mark.serial > after)
            .filter(|(mark, id)| {
                skip.is_none_or(|(tab, kind)| !(tab == *id && same_kind(kind, mark.kind)))
            })
            .max_by_key(|(mark, _)| mark.serial)
            .map(|(mark, id)| (mark.serial, id, mark.kind))
    }

    /// Every unheard mark here, oldest first: each tab's newest of each kind, with its tab's index.
    #[must_use]
    pub fn unheard_marks_oldest_first(&self) -> Vec<(u64, usize, MarkKind)> {
        let mut marks: Vec<(u64, usize, MarkKind)> = self
            .tabs
            .iter()
            .enumerate()
            .flat_map(|(index, tab)| {
                tab.kind_marks
                    .all()
                    .filter(|mark| !mark.heard)
                    .map(move |mark| (mark.serial, index, mark.kind))
            })
            .collect();
        marks.sort_by_key(|(serial, _, _)| *serial);
        marks
    }

    /// Tab `id`'s newest mark of `kind`, if any.
    #[must_use]
    pub fn mark_of_kind(&self, id: TabId, kind: MarkKind) -> Option<TabMark> {
        let tab = self.tabs.iter().find(|tab| tab.id == id)?;
        tab.kind_marks.all().find(|mark| same_kind(mark.kind, kind))
    }
}

impl KindMarks {
    /// Let go, unsaid, every held mark up to `serial`.
    pub(super) fn let_go_through(&mut self, serial: u64) {
        self.hear(|mark| mark.serial <= serial);
    }

    /// Mark heard every held mark `which` selects.
    fn hear(&mut self, which: impl Fn(&TabMark) -> bool) {
        for slot in [&mut self.bell, &mut self.notify, &mut self.finished, &mut self.needs_you] {
            if let Some(mark) = slot.as_mut().filter(|mark| which(mark)) {
                mark.heard = true;
            }
        }
    }
}

/// Whether `left` and `right` are the same kind, a finish of any duration matching a finish.
fn same_kind(left: MarkKind, right: MarkKind) -> bool {
    std::mem::discriminant(&left) == std::mem::discriminant(&right)
}

#[cfg(test)]
#[path = "tabs_marks_tests.rs"]
mod tabs_marks_tests;
