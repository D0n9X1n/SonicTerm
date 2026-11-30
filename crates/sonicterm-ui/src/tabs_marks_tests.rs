use super::super::{MarkKind, Tab, TabBar};

/// A bar of `count` tabs with the first active.
fn marked_bar(count: usize) -> TabBar {
    let mut bar = TabBar::new();
    for index in 0..count {
        bar.push(Tab::new(format!("#{} tab", index + 1)));
    }
    bar.activate(0);
    let _ = bar.take_activation_log();
    bar
}

/// Each newly set mark is recorded on its tab, with its kind and a process-wide serial that only
/// increases, so a reader never compares remembered marks; a mark already set records nothing.
#[test]
fn each_new_mark_is_recorded_with_its_tab_and_kind() {
    let mut bar = marked_bar(4);
    assert_eq!(bar.last_mark(), (0, None));
    bar.mark(2, |marks| marks.bell = true);
    let ringing = bar.tabs()[2].id;
    let (first, newest) = bar.last_mark();
    assert_eq!(newest, Some((ringing, MarkKind::Bell)));
    bar.mark(2, |marks| marks.bell = true);
    assert_eq!(bar.last_mark().0, first, "a mark already set is not new");
    bar.mark(2, |marks| marks.finished_secs = Some(4));
    let (second, newest) = bar.last_mark();
    assert!(second > first);
    assert_eq!(newest, Some((ringing, MarkKind::Finished(4))));
    bar.mark(0, |marks| marks.notify = true);
    assert_eq!(bar.last_mark().0, second, "the active tab takes no mark");
}

/// A mark heard through a serial is not unheard again, and that travels with its tab to
/// another bar; a newer mark there is still unheard.
#[test]
fn a_heard_mark_stays_heard_when_its_tab_moves() {
    let mut first = marked_bar(3);
    first.mark(1, |marks| marks.bell = true);
    let (serial, _) = first.last_mark();
    assert!(first.newest_unheard_mark().is_some());
    first.hear_marks_through(serial);
    assert_eq!(first.newest_unheard_mark(), None);
    let moved = first.detach(first.tabs()[1].id).expect("the tab");
    let mut second = marked_bar(2);
    second.insert(2, moved);
    assert_eq!(second.newest_unheard_mark(), None, "heard before it moved");
    second.activate(0);
    second.mark(1, |marks| marks.notify = true);
    let notified = second.tabs()[1].id;
    assert_eq!(
        second.newest_unheard_mark().map(|(_, id, kind)| (id, kind)),
        Some((notified, MarkKind::Notify))
    );
}

/// Recording that an agent newly needs the user makes it the newest mark of its tab and stores
/// no drawn mark on the tab.
#[test]
fn noting_needs_you_is_the_newest_mark_and_stores_nothing() {
    let mut bar = TabBar::new();
    bar.push(Tab::new("front"));
    bar.push(Tab::new("agent"));
    let (start, _) = bar.last_mark();
    bar.note_needs_you(1);
    let agent = bar.tabs()[1].id;
    let (noted, newest) = bar.last_mark();
    assert!(noted > start);
    assert_eq!(newest, Some((agent, MarkKind::NeedsYou)));
    assert!(!bar.tabs()[1].marks.is_marked(), "no drawn mark is stored");
    bar.note_needs_you(9);
    assert_eq!(bar.last_mark().0, noted, "no such tab");
}

/// Hearing through a middle serial makes every older mark heard and leaves a newer one, on
/// another tab, unheard.
#[test]
fn hearing_through_a_serial_keeps_newer_marks_unheard() {
    let mut bar = marked_bar(4);
    bar.mark(1, |marks| marks.bell = true);
    bar.mark(2, |marks| marks.notify = true);
    let (middle, _) = bar.last_mark();
    bar.mark(3, |marks| marks.finished_secs = Some(2));
    bar.hear_marks_through(middle);
    let newest = bar.tabs()[3].id;
    let unheard = bar.newest_unheard_mark().map(|(_, id, kind)| (id, kind));
    assert_eq!(unheard, Some((newest, MarkKind::Finished(2))));
    bar.hear_marks_through(bar.last_mark().0);
    assert_eq!(bar.newest_unheard_mark(), None, "all heard");
}

/// Detaching the tab with the newest mark leaves the next newest unheard one, never a mark heard
/// before; the detached tab takes its mark along.
#[test]
fn detaching_the_newest_marks_tab_leaves_the_next_newest() {
    let mut bar = marked_bar(4);
    bar.mark(1, |marks| marks.bell = true);
    let (oldest, _) = bar.last_mark();
    bar.mark(2, |marks| marks.notify = true);
    bar.mark(3, |marks| marks.finished_secs = Some(5));
    bar.hear_marks_through(oldest);
    let newest = bar.tabs()[3].id;
    let moved = bar.detach(newest).expect("the tab");
    let middle = bar.tabs()[2].id;
    let unheard = bar.newest_unheard_mark().map(|(_, id, kind)| (id, kind));
    assert_eq!(unheard, Some((middle, MarkKind::Notify)));
    let mut other = marked_bar(1);
    other.insert(1, moved);
    let arrived = other.newest_unheard_mark().map(|(_, id, kind)| (id, kind));
    assert_eq!(arrived, Some((newest, MarkKind::Finished(5))));
}

/// Hearing one tab's kind leaves its other kinds and every other tab's marks unheard.
#[test]
fn hearing_one_tabs_kind_leaves_the_rest_unheard() {
    let mut bar = marked_bar(3);
    let (one, two) = (bar.tabs()[1].id, bar.tabs()[2].id);
    assert_eq!(bar.mark_of_kind(one, MarkKind::Bell), None);
    bar.mark(1, |marks| marks.bell = true);
    bar.note_needs_you(2);
    bar.mark(2, |marks| marks.bell = true);
    let request = bar.mark_of_kind(two, MarkKind::NeedsYou).expect("tab 3 needs you");
    bar.hear_tab_kind(two, MarkKind::NeedsYou, request.serial);
    let unheard = bar.newest_unheard_mark().map(|(_, id, kind)| (id, kind));
    assert_eq!(unheard, Some((two, MarkKind::Bell)), "tab 3's newer bell is not heard");
    let bell = bar.mark_of_kind(two, MarkKind::Bell).expect("tab 3 rang");
    bar.hear_tab_kind(two, MarkKind::Bell, bell.serial);
    let unheard = bar.newest_unheard_mark().map(|(_, id, kind)| (id, kind));
    assert_eq!(unheard, Some((one, MarkKind::Bell)), "tab 2's bell is not heard either");
}

/// A tab takes a new arrival stamp each time it enters a bar, so a tab that left and came back
/// is told apart from one that never left.
#[test]
fn a_tab_that_leaves_and_comes_back_has_a_new_arrival() {
    let mut bar = marked_bar(2);
    let id = bar.tabs()[1].id;
    let first = bar.arrival_of(id).expect("held");
    let tab = bar.detach(id).expect("the tab");
    assert_eq!(bar.arrival_of(id), None, "no longer held");
    bar.insert(1, tab);
    assert_ne!(bar.arrival_of(id), Some(first), "a new arrival");
}
