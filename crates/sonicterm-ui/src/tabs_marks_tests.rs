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

/// Hearing one tab through its mark leaves an older mark on another tab unheard, and `mark_of`
/// names a tab's newest mark by its number.
#[test]
fn hearing_one_tab_leaves_the_others_unheard() {
    let mut bar = marked_bar(3);
    assert_eq!(bar.mark_of(1), None);
    bar.mark(1, |marks| marks.bell = true);
    bar.mark(2, |marks| marks.notify = true);
    let (named, serial) = bar.mark_of(2).expect("tab 3 is marked");
    assert_eq!(named, bar.tabs()[2].id);
    bar.hear_tab_through(named, serial);
    let older = bar.tabs()[1].id;
    let unheard = bar.newest_unheard_mark().map(|(_, id, kind)| (id, kind));
    assert_eq!(unheard, Some((older, MarkKind::Bell)));
    assert_eq!(bar.mark_of(9), None, "no such tab");
}
