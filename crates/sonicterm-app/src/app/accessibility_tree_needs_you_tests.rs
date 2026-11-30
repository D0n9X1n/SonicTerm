//! A connected reader hears each tab that newly needs the user, recorded when a pane's stored
//! status turns blocked or error, in the order it happened among bells and finishes; neither a
//! focus move before the report lands, nor alert settings applied after the reader connected, nor
//! having said the same words before can hide it.

use super::super::accessibility_tests::*;
use super::*;
use std::time::{Duration, Instant};

/// Hand `pane_id` an OSC 7501 report as its VT worker and the event loop do.
fn report(app: &mut App, pane_id: u64, bytes: &[u8]) {
    let summary = {
        let pane = app.registry.pane_mut(pane_id).unwrap();
        let events = pane.parser.lock().advance(bytes);
        events.into_iter().rev().find_map(|event| match event {
            sonicterm_vt::vt::VtEvent::ProgramStatus(summary) => Some(summary),
            _ => None,
        })
    };
    app.note_program_status(pane_id, summary.expect("a summary"));
}

/// Two tabs with tab 1 active and a reader connected; tab 2's pane.
fn heard_window() -> (App, WindowId, u64, Instant) {
    let (mut app, window_id) = app_with_tabs(&["one", "two"]);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.activate(0);
    let start = Instant::now();
    activate(&mut app, window_id, start);
    let pane = app.registry.windows[&window_id].tab_states[1].active_pane;
    (app, window_id, pane, start)
}

fn heard(app: &App, window_id: WindowId) -> Option<String> {
    announced(app, window_id).map(|said| said.text)
}

#[test]
fn a_blocked_tab_focused_before_its_report_lands_is_still_heard() {
    // done and blocked in one batch; the tab is visited, which acknowledges done and stores the
    // newer summary, so the queued one is stale when it arrives.
    let (mut app, window_id, pane, start) = heard_window();
    let summary = {
        let pane = app.registry.pane_mut(pane).unwrap();
        let events = pane
            .parser
            .lock()
            .advance(b"\x1b]7501;id=a:state=done\x07\x1b]7501;id=b:state=blocked\x07");
        events.into_iter().rev().find_map(|event| match event {
            sonicterm_vt::vt::VtEvent::ProgramStatus(summary) => Some(summary),
            _ => None,
        })
    };
    app.registry.pane_mut(pane).unwrap().acknowledge_program_status();
    app.note_program_status(pane, summary.expect("a summary"));
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert_eq!(heard(&app, window_id).as_deref(), Some("Alerts tab 2: needs you"));
}

#[test]
fn a_reader_hears_a_tab_listed_once_the_sync_applies_its_settings() {
    // No strip and no tab marks: alerts are recorded only for a reader, so a window gets its
    // settings at the sync after the reader connects.
    let mut config = sonicterm_cfg::config::Config::default();
    config.notifications.tab_marks = false;
    let mut app = App::new(
        sonicterm_cfg::theme::Theme::default(),
        config,
        sonicterm_cfg::keymap::Keymap::default(),
    );
    let window_id = app.__test_seed_child_window(&["one", "two"]);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.activate(0);
    let start = Instant::now();
    activate(&mut app, window_id, start);
    assert!(app.registry.windows[&window_id].alert_settings.is_none(), "not applied yet");
    let pane = app.registry.windows[&window_id].tab_states[1].active_pane;
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    let _ = app.sync_status_line(start + Duration::from_secs(1));
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert_eq!(heard(&app, window_id).as_deref(), Some("Alerts tab 2: needs you"));
}

#[test]
fn a_tab_that_needs_you_again_is_heard_again_even_between_flushes() {
    let (mut app, window_id, pane, start) = heard_window();
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    let first = announced(&app, window_id).expect("heard");
    assert_eq!(first.text, "Alerts tab 2: needs you");
    let sent = access(&app, window_id).sent.len();
    // Working and blocked again with no flush between them.
    report(&mut app, pane, b"\x1b]7501;state=working\x07");
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    let _ = app.flush_accessibility(start + Duration::from_secs(60));
    let second = announced(&app, window_id).expect("heard again");
    assert_eq!(second.text, first.text);
    assert_ne!(second.serial, first.serial, "a new delivery");
    // A platform reader announces a changed live label, so the label is cleared, then set.
    let labels: Vec<String> = access(&app, window_id).sent[sent..]
        .iter()
        .filter_map(|tree| node(tree, ANNOUNCEMENT_NODE))
        .map(|node| node.label().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(labels, ["", "Alerts tab 2: needs you"]);
}

#[test]
fn a_bell_after_a_tab_needs_you_is_the_one_heard() {
    // Marks are heard newest first: a bell that rang after the agent blocked is what the reader
    // hears next, as any newer mark would be.
    let (mut app, window_id) = app_with_tabs(&["one", "two", "three"]);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.activate(0);
    let start = Instant::now();
    activate(&mut app, window_id, start);
    let pane = app.registry.windows[&window_id].tab_states[1].active_pane;
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(2, |marks| marks.bell = true);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert_eq!(heard(&app, window_id).as_deref(), Some("Alerts tab 3: bell"));
}

#[test]
fn a_tab_blocked_before_the_reader_connected_is_not_news() {
    let mut config = sonicterm_cfg::config::Config::default();
    config.notifications.tab_marks = false;
    let mut app = App::new(
        sonicterm_cfg::theme::Theme::default(),
        config,
        sonicterm_cfg::keymap::Keymap::default(),
    );
    let window_id = app.__test_seed_child_window(&["one", "two"]);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.activate(0);
    let pane = app.registry.windows[&window_id].tab_states[1].active_pane;
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    let start = Instant::now();
    activate(&mut app, window_id, start);
    let _ = app.sync_status_line(start + Duration::from_secs(1));
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert_eq!(heard(&app, window_id), None, "it was blocked before the reader connected");
}

#[test]
fn an_error_tab_is_heard_and_a_baseline_does_not_repeat_what_was_there() {
    let (mut app, window_id, pane, start) = heard_window();
    report(&mut app, pane, b"\x1b]7501;state=error\x07");
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert_eq!(heard(&app, window_id).as_deref(), Some("Alerts tab 2: needs you"));
    // A reader that connects while the tab still needs you hears nothing about it.
    app.handle_accessibility_request(window_id, AccessibilityRequest::Deactivated);
    activate(&mut app, window_id, start + Duration::from_secs(2));
    let _ = app.flush_accessibility(start + Duration::from_secs(60));
    assert_eq!(heard(&app, window_id), None, "already there when the reader connected");
}

#[test]
fn needs_you_left_out_is_never_heard() {
    let (mut app, window_id, pane, start) = heard_window();
    app.__test_list_needs_you(false);
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert_eq!(heard(&app, window_id), None);
}

#[test]
fn another_pane_of_a_tab_that_already_needs_you_is_not_news() {
    // Tab 2 has a blocked pane; a bell rings in tab 3; then a second pane of tab 2 reports an
    // error. Tab 2 never stopped needing the user, so the bell is still the newest mark.
    let (mut app, window_id) = app_with_tabs(&["one", "two", "three"]);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.activate(1);
    assert!(app.__test_invoke_split_active_pane_in_child(
        window_id,
        sonicterm_cfg::keymap::Direction::Right
    ));
    app.registry.windows.get_mut(&window_id).unwrap().tabs.activate(0);
    let start = Instant::now();
    activate(&mut app, window_id, start);
    let leaves = app.registry.windows[&window_id].tab_states[1].tree.leaves();
    assert_eq!(leaves.len(), 2, "tab 2 has two panes");
    report(&mut app, leaves[0], b"\x1b]7501;state=blocked:kind=permission\x07");
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert_eq!(heard(&app, window_id).as_deref(), Some("Alerts tab 2: needs you"));
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(2, |marks| marks.bell = true);
    report(&mut app, leaves[1], b"\x1b]7501;state=error\x07");
    let _ = app.flush_accessibility(start + Duration::from_secs(60));
    assert_eq!(heard(&app, window_id).as_deref(), Some("Alerts tab 3: bell"));
}

#[test]
fn a_bell_stays_the_newest_mark_while_needs_you_is_left_out() {
    let (mut app, window_id, pane, start) = heard_window();
    app.__test_list_needs_you(false);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(1, |marks| marks.bell = true);
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    let (_, last) = app.registry.windows[&window_id].tabs.last_mark();
    assert_eq!(last.map(|(_, kind)| kind), Some(sonicterm_ui::tabs::MarkKind::Bell));
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert_eq!(heard(&app, window_id).as_deref(), Some("Alerts tab 2: bell"));
}

#[test]
fn a_blocked_tab_moved_to_another_window_is_not_news_there() {
    // Tab "agent" is blocked in window A; a bell rings in window B; the blocked tab moves to B
    // before B's next flush. It never stopped needing the user, so B's reader hears the bell.
    let mut app = App::new(
        sonicterm_cfg::theme::Theme::default(),
        sonicterm_cfg::config::Config::default(),
        sonicterm_cfg::keymap::Keymap::default(),
    );
    let first = app.__test_seed_child_window(&["front", "agent"]);
    let second = app.__test_seed_child_window(&["one", "two"]);
    app.registry.windows.get_mut(&second).unwrap().test_pane_viewport =
        Some((sonicterm_ui::pane::Rect { x: 0.0, y: 0.0, w: 200.0, h: 60.0 }, 10.0, 20.0));
    let _ = app.sync_status_line(Instant::now());
    app.registry.windows.get_mut(&second).unwrap().tabs.activate(0);
    let start = Instant::now();
    activate(&mut app, second, start);
    let pane = app.registry.windows[&first].tab_states[1].active_pane;
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    app.registry.windows.get_mut(&second).unwrap().tabs.mark(1, |marks| marks.bell = true);
    app.transfer_tab(Some(first), 1, Some(second), 2).expect("the tab moves");
    app.after_dispatch();
    app.registry.windows.get_mut(&second).unwrap().tabs.activate(0);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert_eq!(heard(&app, second).as_deref(), Some("Alerts tab 2: bell"));
}

#[test]
fn a_disconnect_frees_the_words_last_sent() {
    let (mut app, window_id, pane, start) = heard_window();
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert!(access(&app, window_id).spoken.is_some(), "the tree carried the words");
    assert_eq!(access(&app, window_id).retained_bytes(), allocated_bytes(access(&app, window_id)));
    app.handle_accessibility_request(window_id, AccessibilityRequest::Deactivated);
    assert!(access(&app, window_id).spoken.is_none(), "freed with the model");
    assert_eq!(access(&app, window_id).retained_bytes(), 0);
}

/// Two child windows with a reader on each; window A's tab 2 is `agent`, B has `one`.
fn two_heard_windows() -> (App, WindowId, WindowId, Instant) {
    let mut app = App::new(
        sonicterm_cfg::theme::Theme::default(),
        sonicterm_cfg::config::Config::default(),
        sonicterm_cfg::keymap::Keymap::default(),
    );
    let first = app.__test_seed_child_window(&["front", "agent"]);
    let second = app.__test_seed_child_window(&["one", "two"]);
    for window in [first, second] {
        app.registry.windows.get_mut(&window).unwrap().test_pane_viewport =
            Some((sonicterm_ui::pane::Rect { x: 0.0, y: 0.0, w: 200.0, h: 60.0 }, 10.0, 20.0));
        app.registry.windows.get_mut(&window).unwrap().tabs.activate(0);
    }
    let _ = app.sync_status_line(Instant::now());
    let start = Instant::now();
    activate(&mut app, first, start);
    activate(&mut app, second, start);
    (app, first, second, start)
}

#[test]
fn an_unheard_needs_you_follows_its_tab_to_another_window() {
    // The agent blocks in window A; before A's reader hears it, its tab moves to window B. B's
    // reader hears it there, under its new tab number; A's does not, as A no longer has it.
    let (mut app, first, second, start) = two_heard_windows();
    let pane = app.registry.windows[&first].tab_states[1].active_pane;
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    app.transfer_tab(Some(first), 1, Some(second), 2).expect("the tab moves");
    app.after_dispatch();
    app.registry.windows.get_mut(&second).unwrap().tabs.activate(0);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert_eq!(heard(&app, second).as_deref(), Some("Alerts tab 3: needs you"));
    assert_eq!(heard(&app, first), None, "window A no longer holds the tab");
}

#[test]
fn a_heard_needs_you_is_not_repeated_after_its_tab_moves() {
    let (mut app, first, second, start) = two_heard_windows();
    let pane = app.registry.windows[&first].tab_states[1].active_pane;
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert_eq!(heard(&app, first).as_deref(), Some("Alerts tab 2: needs you"));
    app.transfer_tab(Some(first), 1, Some(second), 2).expect("the tab moves");
    app.after_dispatch();
    app.registry.windows.get_mut(&second).unwrap().tabs.activate(0);
    let _ = app.flush_accessibility(start + Duration::from_secs(60));
    assert_eq!(heard(&app, second), None, "already heard in window A");
}

#[test]
fn a_newer_bell_in_the_destination_is_heard_before_an_older_moved_mark() {
    // Order is kept across windows: the agent blocked in A, then a bell rang in B; the blocked
    // tab moves to B before either flush. The bell is newer, so it is what B's reader hears.
    let (mut app, first, second, start) = two_heard_windows();
    let pane = app.registry.windows[&first].tab_states[1].active_pane;
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    app.registry.windows.get_mut(&second).unwrap().tabs.mark(1, |marks| marks.bell = true);
    app.transfer_tab(Some(first), 1, Some(second), 2).expect("the tab moves");
    app.after_dispatch();
    app.registry.windows.get_mut(&second).unwrap().tabs.activate(0);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert_eq!(heard(&app, second).as_deref(), Some("Alerts tab 2: bell"));
}

#[test]
fn a_moved_mark_newer_than_the_destinations_bell_is_heard() {
    // A bell rang in B, then the agent blocked in A, then its tab moved to B: the moved mark is
    // the newest, so B's reader hears it.
    let (mut app, first, second, start) = two_heard_windows();
    app.registry.windows.get_mut(&second).unwrap().tabs.mark(1, |marks| marks.bell = true);
    let pane = app.registry.windows[&first].tab_states[1].active_pane;
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    app.transfer_tab(Some(first), 1, Some(second), 2).expect("the tab moves");
    app.after_dispatch();
    app.registry.windows.get_mut(&second).unwrap().tabs.activate(0);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert_eq!(heard(&app, second).as_deref(), Some("Alerts tab 3: needs you"));
}
