use super::*;
use crate::tabs::{Tab, TabBar};

/// A bar of `count` tabs with the first active, so every later tab can take marks.
fn bar_of(count: usize) -> TabBar {
    let mut bar = TabBar::new();
    for index in 0..count {
        bar.push(Tab::new(format!("#{} tab", index + 1)));
    }
    bar.activate(0);
    bar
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
