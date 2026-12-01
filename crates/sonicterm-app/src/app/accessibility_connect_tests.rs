use super::super::accessibility_tests::*;
use super::*;

/// Connect a reader to a window whose tabs `marked` already carry a bell, then flush twice at
/// `start` and `start + 1 ms`, as two dispatches would: returns the app, the window and the
/// announcement each sent update carried.
fn connect_with_marks(marked: &[usize]) -> (App, WindowId, Vec<Option<String>>) {
    let (mut app, window_id) = app_with_tabs(&["one", "two", "three", "four", "five", "six"]);
    for tab in marked {
        app.registry
            .windows
            .get_mut(&window_id)
            .unwrap()
            .tabs
            .mark(*tab, |marks| marks.bell = true);
    }
    let start = Instant::now();
    activate(&mut app, window_id, start);
    let _ = app.flush_accessibility(start + Duration::from_millis(1));
    let said = sent_announcements(&app, window_id);
    (app, window_id, said)
}

/// What the announcement node said in each update the window sent, in order.
fn sent_announcements(app: &App, window_id: WindowId) -> Vec<Option<String>> {
    access(app, window_id)
        .sent
        .iter()
        .map(|update| {
            node(update, ANNOUNCEMENT_NODE).and_then(|node| node.value().map(str::to_owned))
        })
        .collect()
}

/// The first tree a reader receives is installed without change events, so it says nothing;
/// the tabs already marked are said in the next update, which the adapter sees as a change.
#[test]
fn the_tabs_already_marked_are_said_in_the_update_after_the_first_tree() {
    let (_app, _window_id, said) = connect_with_marks(&[0, 2]);
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[0].as_deref().unwrap_or_default().is_empty(), "first tree: {said:?}");
    let summary = said[1].clone().expect("the summary");
    assert!(summary.starts_with("Tabs already marked:"), "{summary}");
    assert!(summary.contains("tab 1: bell") && summary.contains("tab 3: bell"), "{summary}");
}

/// With nothing marked a connection says nothing: the silent first tree wakes one more dispatch
/// (anything that waited for it goes out then), and that dispatch has nothing to say or send.
#[test]
fn nothing_marked_says_nothing_on_connect() {
    let (mut app, window_id) = app_with_tabs(&["one", "two"]);
    let start = Instant::now();
    app.handle_accessibility_request(window_id, AccessibilityRequest::InitialTree);
    assert_eq!(app.flush_accessibility(start), Some(start), "the first tree wakes once");
    assert_eq!(app.flush_accessibility(start + Duration::from_millis(1)), None, "nothing is owed");
    assert_eq!(sent_announcements(&app, window_id).len(), 1, "one tree, nothing else");
}

/// The first tree is silent even when nothing is marked: a health error that arrives before it is
/// not put in that tree, where it would never be spoken, but said in the update after it.
#[test]
fn a_health_error_before_the_first_tree_is_said_after_it() {
    let (mut app, window_id) = app_with_tabs(&["one", "two"]);
    let start = Instant::now();
    app.handle_accessibility_request(window_id, AccessibilityRequest::InitialTree);
    app.set_config_reload_error(Some(&anyhow::anyhow!("bad key")));
    let wake = app.flush_accessibility(start).expect("a wake for what waits");
    let _ = app.flush_accessibility(wake);
    let said = sent_announcements(&app, window_id);
    assert!(said[0].as_deref().unwrap_or_default().is_empty(), "silent first tree: {said:?}");
    assert!(said.last().cloned().flatten().is_some_and(|text| text.starts_with("Error:")));
}

/// A mark that lands before the summary is said in it even when the user visits its tab, and so
/// clears its mark, before the summary goes out.
#[test]
fn a_mark_cleared_by_a_visit_before_the_summary_is_still_said() {
    let (mut app, window_id) = app_with_tabs(&["one", "two", "three"]);
    let start = Instant::now();
    // A tab already marked, so a summary is owed after the first tree.
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(1, |marks| marks.bell = true);
    activate(&mut app, window_id, start);
    // A finish lands while the summary is owed; the flush that sees it folds it in.
    let window = app.registry.windows.get_mut(&window_id).unwrap();
    window.tabs.mark(0, |marks| marks.finished_secs = Some(3));
    // The user visits that tab, clearing its mark, before the summary goes out.
    let window = app.registry.windows.get_mut(&window_id).unwrap();
    window.tabs.activate(0);
    let _ = app.flush_accessibility(start + Duration::from_millis(1));
    let said = sent_announcements(&app, window_id);
    let spoken: Vec<&str> = said.iter().flatten().map(String::as_str).collect();
    assert!(spoken.iter().any(|text| text.contains("tab 1: finished after")), "{said:?}");
}

/// Every mark between the connection and the summary is said, not only the newest: a finish whose
/// tab is visited, and so cleared, is still said when another tab rings afterwards.
#[test]
fn every_mark_before_the_summary_is_said_even_after_a_later_one() {
    let (mut app, window_id) = app_with_tabs(&["one", "two", "three"]);
    let start = Instant::now();
    app.handle_accessibility_request(window_id, AccessibilityRequest::InitialTree);
    let _ = app.flush_accessibility(start);
    let window = app.registry.windows.get_mut(&window_id).unwrap();
    window.tabs.mark(0, |marks| marks.finished_secs = Some(3));
    window.tabs.activate(0);
    window.tabs.mark(1, |marks| marks.bell = true);
    let _ = app.flush_accessibility(start + Duration::from_millis(1));
    let said = sent_announcements(&app, window_id);
    let summary = said.last().cloned().flatten().expect("the summary");
    assert!(summary.contains("tab 1: finished after"), "{summary}");
    assert!(summary.contains("tab 2: bell"), "{summary}");
}

/// Another window's mark that lands between the connection and the summary counts that window
/// even when its tab is visited, and so cleared, first: the summary still says one other window.
#[test]
fn another_windows_mark_cleared_before_the_summary_is_still_counted() {
    let (mut app, window_id) = app_with_tabs(&["one", "two"]);
    let other = app.__test_seed_child_window(&["three", "four"]);
    let start = Instant::now();
    app.handle_accessibility_request(window_id, AccessibilityRequest::InitialTree);
    let _ = app.flush_accessibility(start);
    // The seed leaves the last tab active, and an active tab takes no mark, so the first rings.
    let window = app.registry.windows.get_mut(&other).unwrap();
    assert!(window.tabs.mark(0, |marks| marks.bell = true), "the background tab is marked");
    window.tabs.activate(0);
    let _ = app.flush_accessibility(start + Duration::from_millis(1));
    let said = sent_announcements(&app, window_id);
    let summary = said.iter().flatten().find(|text| text.starts_with("Tabs already marked"));
    assert!(summary.is_some_and(|text| text.contains("1 other windows with alerts")), "{said:?}");
}

/// The summary names each tab once with every kind that marks it: a tab already ringing that gets
/// a notification before the summary is one entry, and a fifth tab marked after four is counted
/// among the rest, not named beside them.
#[test]
fn the_summary_names_each_tab_once_and_counts_the_rest() {
    let (mut app, window_id) = app_with_tabs(&["one", "two", "three", "four", "five", "six"]);
    let window = app.registry.windows.get_mut(&window_id).unwrap();
    for tab in 0..4 {
        window.tabs.mark(tab, |marks| marks.bell = true);
    }
    let start = Instant::now();
    activate(&mut app, window_id, start);
    let window = app.registry.windows.get_mut(&window_id).unwrap();
    window.tabs.mark(1, |marks| marks.notify = true);
    window.tabs.mark(4, |marks| marks.bell = true);
    let _ = app.flush_accessibility(start + Duration::from_millis(1));
    let said = sent_announcements(&app, window_id);
    let summary = said.last().cloned().flatten().expect("the summary");
    assert_eq!(summary.matches("tab 2").count(), 1, "{summary}");
    assert!(summary.contains("tab 2: bell, notification"), "{summary}");
    assert!(!summary.contains("tab 5"), "{summary}");
    assert!(summary.contains("1 more marked tabs"), "{summary}");
}

/// A summary still owed keeps no text of its own, only a stamp (`Copy`, so it can hold no heap
/// storage): the marks it will say live in the tab bar, and the window's charge equals the
/// model's estimate before and after the summary.
#[test]
fn a_summary_still_owed_holds_no_storage_and_is_charged_as_the_model() {
    fn holds_no_heap_storage<T: Copy>(_: &T) {}
    let (mut app, window_id) = app_with_tabs(&["one", "two", "three"]);
    let owner =
        app.registry.windows[&window_id].owner.as_ref().map(|guard| guard.id()).expect("owner");
    let charged = |app: &App| {
        app.__test_owner_snapshot(owner).unwrap().owner_class_bytes
            [ResourceClass::AccessibilityTree]
    };
    let start = Instant::now();
    activate(&mut app, window_id, start);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(1, |marks| marks.bell = true);
    let owed = &access(&app, window_id).connect_summary;
    assert!(owed.folds_marks(), "the summary is still owed");
    holds_no_heap_storage(owed);
    assert_eq!(charged(&app), access(&app, window_id).retained_bytes());
    let _ = app.flush_accessibility(start + Duration::from_millis(1));
    assert_eq!(charged(&app), access(&app, window_id).retained_bytes());
}

/// The first flush asks for the next dispatch at once, so the summary never waits for input.
#[test]
fn the_first_flush_wakes_the_next_dispatch_for_the_summary() {
    let (mut app, window_id) = app_with_tabs(&["one", "two", "three"]);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(0, |marks| marks.bell = true);
    let start = Instant::now();
    app.handle_accessibility_request(window_id, AccessibilityRequest::InitialTree);
    assert_eq!(app.flush_accessibility(start), Some(start));
}

/// A mark that lands between the connection and the summary is folded into the summary and is
/// not said again on its own.
#[test]
fn a_mark_before_the_summary_is_folded_in() {
    let (mut app, window_id) = app_with_tabs(&["one", "two", "three", "four"]);
    let start = Instant::now();
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(0, |marks| marks.bell = true);
    activate(&mut app, window_id, start);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(1, |marks| marks.notify = true);
    let _ = app.flush_accessibility(start + Duration::from_millis(1));
    let _ = app.flush_accessibility(start + Duration::from_secs(10));
    let said = sent_announcements(&app, window_id);
    let summary = said[1].clone().expect("the summary");
    assert!(summary.contains("tab 2: notification"), "{summary}");
    assert_eq!(said.len(), 2, "the folded mark is not said again: {said:?}");
}

/// The summary has its own slot: a new mark right after it is said at once, with neither the
/// alerts interval nor the announcement spacing, and the summary does not count as an alert.
#[test]
fn a_mark_after_the_summary_is_said_at_once() {
    let (mut app, window_id, said) = connect_with_marks(&[0]);
    assert_eq!(said.len(), 2);
    let after = access(&app, window_id).last_delivery;
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(2, |marks| marks.bell = true);
    let next = after.unwrap_or_else(Instant::now) + Duration::from_millis(1);
    let _ = app.flush_accessibility(next);
    let said = sent_announcements(&app, window_id);
    assert_eq!(said.len(), 3, "{said:?}");
    assert!(said[2].as_deref().is_some_and(|text| text.contains("tab 3")), "{said:?}");
}

/// A reader that leaves before the summary is sent cancels it; a later reader gets its own.
#[test]
fn a_disconnect_cancels_the_summary_and_a_reconnect_says_it_again() {
    let (mut app, window_id) = app_with_tabs(&["one", "two", "three"]);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(0, |marks| marks.bell = true);
    let start = Instant::now();
    activate(&mut app, window_id, start);
    app.handle_accessibility_request(window_id, AccessibilityRequest::Deactivated);
    let _ = app.flush_accessibility(start + Duration::from_millis(1));
    assert_eq!(sent_announcements(&app, window_id).len(), 1, "nothing after the disconnect");
    activate(&mut app, window_id, start + Duration::from_millis(2));
    let _ = app.flush_accessibility(start + Duration::from_millis(3));
    let said = sent_announcements(&app, window_id);
    assert!(said.last().cloned().flatten().is_some_and(|text| text.contains("tab 1")), "{said:?}");
}

/// A reader that reached a warm spare before its promotion hears the spare's marked tabs right
/// after the first tree it gets as a terminal window.
#[test]
fn a_warm_spare_promoted_with_marks_says_its_summary() {
    let (mut app, window_id) = app_with_tabs(&["one", "two", "three"]);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(0, |marks| marks.bell = true);
    let promoted = app.registry.remove_window(window_id).expect("the seeded window");
    app.handle_accessibility_request(window_id, AccessibilityRequest::InitialTree);
    app.registry.insert_window(window_id, promoted);
    let start = Instant::now();
    let _ = app.flush_accessibility(start);
    let _ = app.flush_accessibility(start + Duration::from_millis(1));
    let said = sent_announcements(&app, window_id);
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[1].as_deref().is_some_and(|text| text.contains("tab 1: bell")), "{said:?}");
}

/// The summary obeys the announce list: with `alerts` not announced, marked tabs stay silent on
/// connect, and nothing is owed after the first tree.
#[test]
fn the_summary_is_silent_when_alerts_are_not_announced() {
    let (mut app, window_id) = app_with_tabs(&["one", "two", "three"]);
    app.config.status_line.accessibility.announce = vec![StatusSegmentId::Health];
    let start = Instant::now();
    let _ = app.sync_status_line(start);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(0, |marks| marks.bell = true);
    activate(&mut app, window_id, start);
    let wake = app.flush_accessibility(start + Duration::from_millis(1));
    let said = sent_announcements(&app, window_id);
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(wake, None);
}

/// The node says one thing per update: a health error that arrives after the connection is never
/// put in the silent first tree, never overwritten by the summary, and is said in the update
/// after the summary, which the summary's own wake schedules.
#[test]
fn a_health_error_after_connecting_waits_for_the_summary_and_is_not_lost() {
    let (mut app, window_id) = app_with_tabs(&["one", "two", "three"]);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(0, |marks| marks.bell = true);
    let start = Instant::now();
    app.handle_accessibility_request(window_id, AccessibilityRequest::InitialTree);
    app.set_config_reload_error(Some(&anyhow::anyhow!("bad key")));
    let first = app.flush_accessibility(start);
    assert_eq!(first, Some(start), "the first tree wakes the next dispatch for the summary");
    let second = app.flush_accessibility(start + Duration::from_millis(1));
    let third_at = second.expect("the summary wakes the next dispatch for what waited");
    let _ = app.flush_accessibility(third_at);
    let _ = app.flush_accessibility(third_at + Duration::from_secs(1));
    let said = sent_announcements(&app, window_id);
    assert!(said[0].as_deref().unwrap_or_default().is_empty(), "silent first tree: {said:?}");
    assert!(said[1].as_deref().is_some_and(|text| text.starts_with("Tabs already marked")));
    assert!(said[2].as_deref().is_some_and(|text| text.starts_with("Error:")), "{said:?}");
    let summaries = said.iter().flatten().filter(|text| text.starts_with("Tabs already")).count();
    assert_eq!(summaries, 1, "the summary is said once: {said:?}");
}
