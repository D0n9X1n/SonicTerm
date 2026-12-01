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

/// Rules 9 and 9a: a tab blocked before the reader connected gets no individual alert; it is said
/// once, in the connect summary after the first tree, and never again on its own.
#[test]
fn a_tab_blocked_before_the_reader_connected_is_said_only_in_the_summary() {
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
    assert_eq!(heard(&app, window_id).as_deref(), Some("Alerts: tab 2: needs you"), "the summary");
    let delivered = access(&app, window_id).delivered_count();
    let _ = app.flush_accessibility(start + Duration::from_secs(60));
    assert_eq!(access(&app, window_id).delivered_count(), delivered, "no individual alert follows");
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

/// Rule A3: a disconnect frees the words the tree last sent and everything that waited; only
/// the segments' last words stay, so a reconnect never says them twice.
#[test]
fn a_disconnect_frees_the_words_last_sent_and_keeps_only_the_last_words() {
    let (mut app, window_id, pane, start) = heard_window();
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert!(access(&app, window_id).spoken.is_some(), "the tree carried the words");
    assert_eq!(access(&app, window_id).retained_bytes(), allocated_bytes(access(&app, window_id)));
    app.handle_accessibility_request(window_id, AccessibilityRequest::Deactivated);
    let state = access(&app, window_id);
    assert!(state.spoken.is_none() && state.announcement.is_none(), "freed with the model");
    assert_eq!(state.queue.capacity(), 0, "nothing waits");
    assert_eq!(state.retained_bytes(), last_words_bytes(state), "only the last words stay");
    assert!(state.announced.len() <= 2, "bounded by the segments that spoke");
}

/// The bytes the segments' last words hold: their table and their strings.
fn last_words_bytes(state: &WindowAccessibility) -> usize {
    sonicterm_types::retained_hash_table_bytes::<StatusSegmentId, (Instant, String)>(
        state.announced.capacity(),
    ) + state.announced.values().map(|(_, said)| said.capacity()).sum::<usize>()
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

/// A needs-you heard in window A stays heard when its tab moves to window B: B's reader is not told
/// again.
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

#[test]
fn a_queued_needs_you_follows_its_tab_and_the_source_drops_it() {
    // Window A delivers one alert, so the next waits its interval. The agent blocks, A queues
    // its alert, and before it is delivered the tab moves to B: B says it under its new number,
    // and A, which no longer has the tab, says nothing about it.
    let (mut app, first, second, start) = two_heard_windows();
    app.registry.windows.get_mut(&first).unwrap().tabs.mark(1, |marks| marks.bell = true);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert_eq!(heard(&app, first).as_deref(), Some("Alerts tab 2: bell"));
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(1);
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
    let pane = app.registry.windows[&first].tab_states[1].active_pane;
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    let _ = app.flush_accessibility(start + Duration::from_secs(2));
    assert_eq!(heard(&app, first).as_deref(), Some("Alerts tab 2: bell"), "still waiting");
    app.transfer_tab(Some(first), 1, Some(second), 2).expect("the tab moves");
    app.after_dispatch();
    app.registry.windows.get_mut(&second).unwrap().tabs.activate(0);
    let _ = app.flush_accessibility(start + Duration::from_secs(60));
    assert_eq!(heard(&app, second).as_deref(), Some("Alerts tab 3: needs you"));
    assert_eq!(heard(&app, first).as_deref(), Some("Alerts tab 2: bell"), "A says nothing new");
}

#[test]
fn an_older_moved_mark_never_replaces_a_newer_queued_bell() {
    // The agent blocks in A (no reader there); a bell rings in B and B queues it while waiting
    // its interval; then the blocked tab moves to B. The newer bell is what B's reader hears.
    let (mut app, first, second, start) = two_heard_windows();
    app.handle_accessibility_request(first, AccessibilityRequest::Deactivated);
    app.registry.windows.get_mut(&second).unwrap().tabs.mark(1, |marks| marks.notify = true);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert_eq!(heard(&app, second).as_deref(), Some("Alerts tab 2: notification"));
    let pane = app.registry.windows[&first].tab_states[1].active_pane;
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    app.registry.windows.get_mut(&second).unwrap().tabs.activate(1);
    app.registry.windows.get_mut(&second).unwrap().tabs.activate(0);
    app.registry.windows.get_mut(&second).unwrap().tabs.mark(1, |marks| marks.bell = true);
    let _ = app.flush_accessibility(start + Duration::from_secs(2));
    app.transfer_tab(Some(first), 1, Some(second), 2).expect("the tab moves");
    app.after_dispatch();
    app.registry.windows.get_mut(&second).unwrap().tabs.activate(0);
    let _ = app.flush_accessibility(start + Duration::from_secs(60));
    assert_eq!(heard(&app, second).as_deref(), Some("Alerts tab 2: bell"));
}

/// Rules 9 and 9a: a tab that arrived before the reader connected is said only in the connect
/// summary; a mark made after the summary is said on its own.
#[test]
fn a_reader_that_connects_after_a_tab_arrives_hears_it_only_in_the_summary() {
    let (mut app, first, second, start) = two_heard_windows();
    app.handle_accessibility_request(second, AccessibilityRequest::Deactivated);
    let pane = app.registry.windows[&first].tab_states[1].active_pane;
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    app.transfer_tab(Some(first), 1, Some(second), 2).expect("the tab moves");
    app.after_dispatch();
    app.registry.windows.get_mut(&second).unwrap().tabs.activate(0);
    activate(&mut app, second, start + Duration::from_secs(1));
    let _ = app.flush_accessibility(start + Duration::from_secs(2));
    let summary = heard(&app, second);
    assert_eq!(summary.as_deref(), Some("Alerts: tab 3: needs you"), "already there: summed up");
    app.registry.windows.get_mut(&second).unwrap().tabs.mark(1, |marks| marks.bell = true);
    let _ = app.flush_accessibility(start + Duration::from_secs(60));
    assert_eq!(heard(&app, second).as_deref(), Some("Alerts tab 2: bell"));
}

#[test]
fn closing_the_tab_of_the_newest_mark_does_not_bring_back_an_older_one() {
    // One window: tab 2 rings, then tab 3 finishes; tab 3 closes before the flush. The newest
    // mark's tab is gone, so nothing is said; the older bell is not news in its place.
    let (mut app, window_id) = app_with_tabs(&["one", "two", "three"]);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.activate(0);
    let start = Instant::now();
    activate(&mut app, window_id, start);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(1, |marks| marks.bell = true);
    app.registry
        .windows
        .get_mut(&window_id)
        .unwrap()
        .tabs
        .mark(2, |marks| marks.finished_secs = Some(3));
    assert!(app.close_tab_at_in_child(window_id, 2));
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert_eq!(heard(&app, window_id), None);
}

/// Rule 13: only window A has a reader. A jump from A to the blocked tab in B is said in A once
/// B's focus gain comes within 2 s; when that tab then moves into A, its request was heard, so A
/// does not say it again.
#[test]
fn a_needs_you_heard_through_a_jump_is_not_repeated_after_its_tab_moves() {
    let (mut app, first, second, start) = two_heard_windows();
    app.handle_accessibility_request(second, AccessibilityRequest::Deactivated);
    let pane = app.registry.windows[&second].tab_states[1].active_pane;
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    app.handle_window_focus_changed(first, true);
    assert!(app.run_action_for_window(&sonicterm_cfg::keymap::Action::FocusNextNeedsYou, first));
    // B comes forward at once, well within the 2 s the jump waits for it.
    app.handle_window_focus_changed(first, false);
    app.handle_window_focus_changed(second, true);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    let said = heard(&app, first);
    assert!(said.as_deref().is_some_and(|text| text.contains("needs you")), "{said:?}");
    let delivered = access(&app, first).delivered_count();
    app.transfer_tab(Some(second), 1, Some(first), 2).expect("the tab moves");
    app.after_dispatch();
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
    let _ = app.flush_accessibility(start + Duration::from_secs(60));
    assert_eq!(access(&app, first).delivered_count(), delivered, "nothing new is said");
}

/// Rule 9a: a request that a tab brings into a spare after its reader connected, before the
/// connect summary is said, folds into that summary and gets no individual alert.
#[test]
fn a_request_torn_into_a_spare_after_its_reader_connected_is_heard_in_the_summary() {
    // B's reader connects while B is still a spare (no baseline yet). The agent then blocks in A
    // and its tab moves into B before B's first flush: it is news to B's reader, which connected
    // before it happened.
    let (mut app, first, second, start) = two_heard_windows();
    app.handle_accessibility_request(second, AccessibilityRequest::Deactivated);
    let spare = app.registry.remove_window(second).expect("window B");
    app.handle_accessibility_request(second, AccessibilityRequest::InitialTree);
    app.registry.insert_window(second, spare);
    let pane = app.registry.windows[&first].tab_states[1].active_pane;
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    app.transfer_tab(Some(first), 1, Some(second), 2).expect("the tab moves");
    app.after_dispatch();
    app.registry.windows.get_mut(&second).unwrap().tabs.activate(0);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    let _ = app.flush_accessibility(start + Duration::from_secs(60));
    assert_eq!(heard(&app, second).as_deref(), Some("Alerts: tab 3: needs you"), "folded in");
    let delivered = access(&app, second).delivered_count();
    let _ = app.flush_accessibility(start + Duration::from_secs(120));
    assert_eq!(access(&app, second).delivered_count(), delivered, "no individual alert follows");
}

/// Every announcement `window_id`'s reader hears from `start` through 60 seconds, in order.
fn heard_over_a_minute(app: &mut App, window_id: WindowId, start: Instant) -> Vec<String> {
    let mut said = Vec::new();
    let mut delivered = access(app, window_id).delivered_count();
    for second in 1..=60 {
        let _ = app.flush_accessibility(start + Duration::from_secs(second));
        let now = access(app, window_id).delivered_count();
        if now != delivered {
            // When: `delivered_count` moved, a new announcement was put on the node.
            said.extend(heard(app, window_id));
            delivered = now;
        }
    }
    said
}

#[test]
fn a_jump_not_yet_said_does_not_hear_its_tab() {
    // Readers in A and B. A jump to A's blocked tab is queued in A; before it is said, the tab
    // moves to B. B still says the request; A does not say the old tab number.
    let (mut app, first, second, start) = two_heard_windows();
    app.registry.windows.get_mut(&first).unwrap().tabs.mark(1, |marks| marks.bell = true);
    let _ = app.flush_accessibility(start);
    let pane = app.registry.windows[&first].tab_states[1].active_pane;
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(1);
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    app.handle_window_focus_changed(first, true);
    assert!(app.run_action_for_window(&sonicterm_cfg::keymap::Action::FocusNextNeedsYou, first));
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
    app.transfer_tab(Some(first), 1, Some(second), 2).expect("the tab moves");
    app.after_dispatch();
    app.registry.windows.get_mut(&second).unwrap().tabs.activate(0);
    let in_second = heard_over_a_minute(&mut app, second, start);
    assert!(in_second.iter().any(|said| said == "Alerts tab 3: needs you"), "{in_second:?}");
}

#[test]
fn a_jump_hears_only_the_tab_it_named() {
    // Only A has a reader. Tabs 2 and 3 of B block, in that order. A jump from A to B's tab 2
    // is said; then B's tab 3 moves into A, still unheard, and A says it.
    let (mut app, first, second, start) = two_heard_windows();
    app.handle_accessibility_request(second, AccessibilityRequest::Deactivated);
    let titles = ["one", "two", "three"];
    let third = app.__test_seed_child_window(&titles);
    app.registry.windows.get_mut(&third).unwrap().test_pane_viewport =
        Some((sonicterm_ui::pane::Rect { x: 0.0, y: 0.0, w: 200.0, h: 60.0 }, 10.0, 20.0));
    app.registry.windows.get_mut(&third).unwrap().tabs.activate(0);
    let _ = second;
    for index in [1, 2] {
        let pane = app.registry.windows[&third].tab_states[index].active_pane;
        report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    }
    app.handle_window_focus_changed(first, true);
    assert!(app.run_action_for_window(&sonicterm_cfg::keymap::Action::FocusNextNeedsYou, first));
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    app.registry.windows.get_mut(&third).unwrap().tabs.activate(0);
    let delivered = access(&app, first).delivered_count();
    app.transfer_tab(Some(third), 2, Some(first), 2).expect("tab 3 moves");
    app.after_dispatch();
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
    let said = heard_over_a_minute(&mut app, first, start + Duration::from_secs(1));
    assert!(access(&app, first).delivered_count() > delivered, "{said:?}");
    assert!(said.iter().any(|text| text == "Alerts tab 3: needs you"), "{said:?}");
}

#[test]
fn a_mark_never_tags_another_segments_announcement() {
    // Only health announces. Health goes wrong and recovers while a tab has a new mark, then the
    // tab moves away: the recovery is still said.
    let (mut app, first, second, start) = two_heard_windows();
    app.config.status_line.accessibility.announce = vec![StatusSegmentId::Health];
    let _ = app.sync_status_line(start);
    app.set_config_reload_error(Some(&anyhow::anyhow!("bad key")));
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    // The recovery waits its interval, queued on the same flush as a new mark.
    app.registry.windows.get_mut(&first).unwrap().tabs.mark(1, |marks| marks.bell = true);
    app.set_config_reload_error(None);
    let _ = app.flush_accessibility(start + Duration::from_secs(2));
    app.transfer_tab(Some(first), 1, Some(second), 2).expect("the tab moves");
    app.after_dispatch();
    let said = heard_over_a_minute(&mut app, first, start + Duration::from_secs(2));
    assert!(said.iter().any(|text| text.contains("recovered")), "{said:?}");
}

#[test]
fn a_queued_alert_whose_mark_is_no_longer_newest_is_not_said() {
    // A bell on tab 2 is queued while the interval runs; tab 3 then finishes and closes. The
    // bell was never the newest mark that remained, and the queued copy goes too.
    let (mut app, window_id) = app_with_tabs(&["one", "two", "three"]);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.activate(0);
    let start = Instant::now();
    activate(&mut app, window_id, start);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(2, |marks| marks.notify = true);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    let delivered = access(&app, window_id).delivered_count();
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(1, |marks| marks.bell = true);
    let _ = app.flush_accessibility(start + Duration::from_secs(2));
    app.registry
        .windows
        .get_mut(&window_id)
        .unwrap()
        .tabs
        .mark(2, |marks| marks.finished_secs = Some(3));
    assert!(app.close_tab_at_in_child(window_id, 2));
    let said = heard_over_a_minute(&mut app, window_id, start + Duration::from_secs(2));
    assert_eq!(access(&app, window_id).delivered_count(), delivered, "{said:?}");
}

/// A needs-you let go when its source is left out of `sources` is not said when the source is
/// listed again.
#[test]
fn a_request_left_out_and_listed_again_is_not_replayed() {
    let (mut app, window_id, pane, start) = heard_window();
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    app.__test_list_needs_you(false);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    app.__test_list_needs_you(true);
    let said = heard_over_a_minute(&mut app, window_id, start + Duration::from_secs(1));
    assert!(said.is_empty(), "nothing new happened: {said:?}");
}

#[test]
fn a_waiting_alert_keeps_its_place_ahead_of_newer_news() {
    // A second bell waits its interval; a polite health warning arrives just as it becomes due.
    // The older bell is said first.
    let (mut app, window_id) = app_with_tabs(&["one", "two", "three"]);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.activate(0);
    let start = Instant::now();
    activate(&mut app, window_id, start);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(1, |marks| marks.bell = true);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(2, |marks| marks.bell = true);
    let _ = app.flush_accessibility(start + Duration::from_secs(2));
    let said = heard_over_a_minute(&mut app, window_id, start + Duration::from_secs(2));
    assert_eq!(said.first().map(String::as_str), Some("Alerts tab 3: bell"), "{said:?}");
}

/// Closing the tab of the newest mark lets go of older marks only: a mark made after the close is
/// said.
#[test]
fn a_newer_request_after_closing_the_newest_marks_tab_is_still_said() {
    let (mut app, window_id) = app_with_tabs(&["one", "two", "three"]);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.activate(0);
    let start = Instant::now();
    activate(&mut app, window_id, start);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(2, |marks| marks.bell = true);
    assert!(app.close_tab_at_in_child(window_id, 2));
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(1, |marks| marks.bell = true);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert_eq!(heard(&app, window_id).as_deref(), Some("Alerts tab 2: bell"));
}

#[test]
fn a_request_from_a_reaped_window_is_said_where_its_tab_went() {
    // Only A has a reader. A jump from A to C's blocked tab is queued; before it is said, C's
    // tabs both move into A and C is reaped. The jump goes with C, and A says the request
    // under the number the tab has in A.
    let (mut app, first, second, start) = two_heard_windows();
    app.handle_accessibility_request(second, AccessibilityRequest::Deactivated);
    let third = app.__test_seed_child_window(&["one", "two"]);
    app.registry.windows.get_mut(&third).unwrap().test_pane_viewport =
        Some((sonicterm_ui::pane::Rect { x: 0.0, y: 0.0, w: 200.0, h: 60.0 }, 10.0, 20.0));
    app.registry.windows.get_mut(&third).unwrap().tabs.activate(0);
    let pane = app.registry.windows[&third].tab_states[1].active_pane;
    report(&mut app, pane, b"\x1b]7501;state=blocked:kind=permission\x07");
    app.handle_window_focus_changed(first, true);
    assert!(app.run_action_for_window(&sonicterm_cfg::keymap::Action::FocusNextNeedsYou, first));
    let tabs_in_first = app.registry.windows[&first].tabs.len();
    app.registry.windows.get_mut(&third).unwrap().tabs.activate(0);
    app.transfer_tab(Some(third), 1, Some(first), tabs_in_first).expect("the blocked tab moves");
    app.transfer_tab(Some(third), 0, Some(first), tabs_in_first + 1).expect("the last tab moves");
    app.after_dispatch();
    assert!(!app.registry.windows.contains_key(&third), "C is reaped");
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
    let said = heard_over_a_minute(&mut app, first, start);
    let expected = format!("Alerts tab {}: needs you", tabs_in_first + 1);
    assert_eq!(said, vec![expected]);
}
