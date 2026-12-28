use super::*;
use crate::tabs::{StatusMarker, Tab, TabBar, TabContent};
use std::time::Instant;

/// A bar of `count` tabs with the first active, so every later tab can take marks.
fn bar_of(count: usize) -> TabBar {
    let mut bar = TabBar::new();
    for index in 0..count {
        bar.push(Tab::new(format!("#{} tab", index + 1)));
    }
    bar.activate(0);
    bar
}

thread_local! {
    pub(super) static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A fresh walk is the oracle for every invalidation, including changes that set no new stamp.
fn check_summary(bar: &TabBar) {
    let expected: Vec<_> = bar
        .tabs()
        .iter()
        .enumerate()
        .filter(|(_, tab)| tab.marks.is_marked())
        .map(|(index, tab)| (index + 1, tab.marks))
        .collect();
    assert_eq!(bar.current_marks(), expected);
}

#[test]
fn quiet_summary_reads_do_not_revisit_tabs_or_share_mutations_between_clones() {
    // Warm both the empty and populated summaries; neither should scan on subsequent reads.
    let mut bar = bar_of(100);
    VISITS.set(0);
    check_summary(&bar);
    check_summary(&bar);
    assert_eq!(VISITS.get(), 100);
    bar.mark(99, |marks| marks.finished_secs = Some(4));
    check_summary(&bar);
    check_summary(&bar);
    assert_eq!(VISITS.get(), 200);
    let copy = bar.clone();
    let stamp = bar.last_mark();
    bar.mark(99, |marks| marks.finished_secs = Some(12));
    check_summary(&bar);
    bar.mark(99, |marks| marks.finished_secs = None);
    check_summary(&bar);
    assert_eq!(bar.last_mark(), stamp);
    check_summary(&copy);
    assert_eq!(copy.current_marks()[0].1.finished_secs, Some(4));
}

#[test]
fn numbered_summary_tracks_moves_insertions_visits_and_closure() {
    // A transferred tab can keep its marks on inactive insertion, but not on a visit.
    let mut source = bar_of(5);
    let mut target = bar_of(2);
    source.mark(1, |marks| marks.bell = true);
    source.mark(3, |marks| marks.notify = true);
    target.mark(1, |marks| marks.finished_secs = Some(3));
    check_summary(&source);
    check_summary(&target);
    source.reorder(1, 4);
    check_summary(&source);
    let moved = source.detach(source.tabs()[4].id).unwrap();
    check_summary(&source);
    target.insert_inactive(0, moved);
    check_summary(&target);
    target.prev();
    check_summary(&target);
    target.activate(2);
    check_summary(&target);
    source.insert(0, Tab::new("front"));
    check_summary(&source);
    source.close(source.tabs()[3].id);
    check_summary(&source);
    source.mark(1, |marks| marks.notify = true);
    check_summary(&source);
    source.next();
    check_summary(&source);
    // A pre-marked tab in an empty bar can be visited without a change of active id.
    let mut empty = TabBar::new();
    let mut marked = Tab::new("alone");
    marked.marks.bell = true;
    empty.insert_inactive(0, marked);
    check_summary(&empty);
    empty.activate(0);
    check_summary(&empty);
}

#[test]
fn unwinding_a_mark_callback_cannot_leave_a_stale_summary() {
    // A callback may edit the tab and unwind before the mark stamp can advance.
    let mut bar = bar_of(2);
    check_summary(&bar);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        bar.mark(1, |marks| {
            marks.notify = true;
            panic!("interrupted update");
        });
    }))
    .is_err());
    check_summary(&bar);
}

/// Each kind a tab newly gets is stamped where it is set, and a visit clears the marks but keeps
/// the stamps, so a reader asking "what was marked since" hears every kind, even one already
/// cleared, and a second notification, which marks nothing new, keeps its first stamp.
#[test]
fn every_new_mark_kind_is_stamped_and_a_visit_keeps_the_stamps() {
    let mut bar = bar_of(4);
    let since = MarkStamps::next();
    bar.mark(1, |marks| marks.finished_secs = Some(7));
    bar.mark(2, |marks| marks.bell = true);
    bar.mark(2, |marks| marks.notify = true);
    let notified = bar.tabs()[2].mark_stamps.notify;
    bar.mark(2, |marks| marks.notify = true);
    assert_eq!(bar.tabs()[2].mark_stamps.notify, notified, "a mark already set is not restamped");
    bar.activate(1);
    assert!(!bar.tabs()[1].marks.is_marked(), "the visit cleared the marks");
    let finished = bar.tabs()[1].mark_stamps.since(since);
    assert_eq!(finished, TabMarks { finished_secs: Some(7), ..TabMarks::default() });
    let rung = bar.tabs()[2].mark_stamps.since(since);
    assert_eq!(rung, TabMarks { bell: true, notify: true, finished_secs: None });
    assert!(!bar.tabs()[2].mark_stamps.since(MarkStamps::next()).is_marked(), "nothing later");
    assert!(!bar.tabs()[3].mark_stamps.since(since).is_marked(), "an unmarked tab has no stamp");
    let merged = rung.union(TabMarks { finished_secs: Some(2), ..TabMarks::default() });
    assert_eq!(merged, TabMarks { bell: true, notify: true, finished_secs: Some(2) });
}

/// A ring draws the bell on a tab the user is not looking at, before the command badge and after
/// the program status, once; a visit takes it away. It is not an alert mark, so nothing that lists
/// alerts sees it, and the active tab never shows it.
#[test]
fn a_ring_draws_a_bell_until_the_tab_is_visited() {
    let mut bar = TabBar::new();
    bar.push(Tab::new("#1 one"));
    bar.push(Tab::new("#2 two"));
    bar.activate(0);
    let now = Instant::now();
    let text = |bar: &TabBar, index: usize| {
        let active = bar.active_index() == index;
        TabContent::of(&bar.tabs()[index], now, active, false).display_text().into_owned()
    };
    assert!(!bar.ring(0), "the active tab is in view");
    assert!(!bar.ring(9), "a missing tab cannot ring");
    assert!(bar.ring(1));
    assert!(!bar.ring(1), "the sign is already there");
    assert_eq!(text(&bar, 0), "#1 one");
    assert_eq!(text(&bar, 1), "\u{F49A} #2 two");
    assert!(!bar.tabs()[1].marks.is_marked() && bar.current_marks().is_empty());
    bar.set_status_marker(1, Some(StatusMarker::Working));
    assert_eq!(text(&bar, 1), "\u{F4E3} \u{F49A} #2 two");
    let content = TabContent::of(&bar.tabs()[1], now, false, false);
    assert_eq!(content.status_slot(), Some((0, StatusMarker::Working)));
    bar.set_status_marker(1, None);
    bar.activate(1);
    assert_eq!(text(&bar, 1), "#2 two");
    bar.activate(0);
    assert_eq!(text(&bar, 1), "#2 two", "a seen ring does not come back");
}
