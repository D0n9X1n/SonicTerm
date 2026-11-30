//! The final review's findings on the late-binding redesign, each as a named test, its three
//! smallest traces where the earlier reference model was wrong, and the connect summary and
//! raise-only jump fallback checks.

use super::super::accessibility_tests::*;
use super::accessibility_tree_late_binding_tests::*;
use super::*;
use crate::app::redraw::redraw_dispatch_tests::{fake_now, set_fake_now};
use sonicterm_cfg::status_line::AlertsSettings;
use std::time::{Duration, Instant};

#[test]
fn a_raise_only_jump_names_its_tab_even_after_a_reorder() {
    // From A, jump to B's already-active blocked tab 2; it is reordered to tab 3 before B gains
    // focus. B says tab 3, where focus went.
    let (mut app, first, second, start) = windows(&["front"], &["x", "agent", "y"], (true, true));
    app.registry.windows.get_mut(&second).unwrap().tabs.activate(1);
    block(&mut app, second, 1);
    let _ = heard_for_a_minute(&mut app, &[second], start);
    jump(&mut app, first);
    let window = app.registry.windows.get_mut(&second).unwrap();
    assert!(window.reorder_tab(1, 2));
    app.handle_window_focus_changed(first, false);
    app.handle_window_focus_changed(second, true);
    let heard = heard_for_a_minute(&mut app, &[second], start + Duration::from_secs(60));
    assert_eq!(words(&heard, 0), ["Alerts tab 3: needs you"]);
}

#[test]
fn an_echo_hears_only_its_own_tab() {
    // A says tab 2's bell. Tab 2 is visited and rings again inside the interval, while tab 3's
    // older finished command still waits: the bell's words echo the last alert, so the bell is
    // heard unsaid, but tab 3's finish is not heard by it and is still said.
    let (mut app, first, _, start) = windows(&["front", "one", "two"], &["x"], (true, false));
    ring(&mut app, first, 1);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(1);
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
    app.registry
        .windows
        .get_mut(&first)
        .unwrap()
        .tabs
        .mark(2, |marks| marks.finished_secs = Some(30));
    ring(&mut app, first, 1);
    let heard = heard_for_a_minute(&mut app, &[first], start + Duration::from_secs(1));
    assert_eq!(words(&heard, 0), ["Alerts tab 3: finished after 30s"], "{heard:?}");
}

#[test]
fn closing_a_tab_does_not_silence_a_mark_that_arrives_later() {
    // A's tab 2 blocks; B's tab 2 rings and closes; A's agent then moves into B before a flush. B
    // says the request: the close only let go of marks B held at the time.
    let (mut app, first, second, start) =
        windows(&["front", "agent"], &["x", "one"], (false, true));
    block(&mut app, first, 1);
    ring(&mut app, second, 1);
    assert!(app.close_tab_at_in_child(second, 1));
    move_tab(&mut app, first, 1, second, 1);
    let heard = heard_for_a_minute(&mut app, &[second], start);
    assert_eq!(words(&heard, 0), ["Alerts tab 2: needs you"]);
}

#[test]
fn a_source_removed_while_no_reader_watches_does_not_replay() {
    // A reader only in B. A's tab 2 blocks; needs_you is left out and restored; the tab then moves
    // into B. Nothing newly blocked, so B says nothing.
    let (mut app, first, second, start) = windows(&["front", "agent"], &["x"], (false, true));
    block(&mut app, first, 1);
    app.__test_list_needs_you(false);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    app.__test_list_needs_you(true);
    move_tab(&mut app, first, 1, second, 1);
    let heard = heard_for_a_minute(&mut app, &[second], start + Duration::from_secs(1));
    assert!(words(&heard, 0).is_empty(), "{heard:?}");
}

#[test]
fn a_waiting_bell_keeps_its_place_when_a_jumps_tab_moves_away() {
    // A bell waits its interval; another tab blocks and is jumped to; that tab then moves away. A
    // polite health warning comes as the bell is due: the older bell is said first. The waiting
    // bell is on another tab than the first, so it is news, not an echo of the words just said.
    let (mut app, first, second, start) =
        windows(&["front", "one", "two", "agent"], &["x"], (true, false));
    app.config.status_line.accessibility.announce =
        vec![StatusSegmentId::Alerts, StatusSegmentId::Health];
    let _ = app.sync_status_line(start);
    ring(&mut app, first, 1);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(1);
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
    ring(&mut app, first, 2);
    let _ = app.flush_accessibility(start + Duration::from_secs(2));
    block(&mut app, first, 3);
    jump(&mut app, first);
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
    let _ = app.flush_accessibility(start + Duration::from_secs(3));
    move_tab(&mut app, first, 3, second, 1);
    let interval = app.status_accessibility().announce_min_interval_ms;
    let due = start + Duration::from_secs(1) + Duration::from_millis(interval);
    app.status_line.render_override = Some(sonicterm_ui::status_line::RenderHealth::SoftwareForced);
    let _ = app.flush_accessibility(due);
    assert_eq!(announced(&app, first).map(|said| said.text).as_deref(), Some("Alerts tab 3: bell"));
}

#[test]
fn a_failed_tear_out_keeps_a_waiting_jump() {
    // Tab 2's request is heard, a jump to it waits, and a tear-out of it fails and rolls back: the
    // same tab is still there, so the jump is said.
    let (mut app, first, _, start) = windows(&["front", "agent"], &["x"], (true, false));
    block(&mut app, first, 1);
    let _ = heard_for_a_minute(&mut app, &[first], start);
    jump(&mut app, first);
    assert!(app.tear_out_from_child_with_installer(
        first,
        1,
        crate::app::tear_out::fail_without_destination,
    ));
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
    let heard = heard_for_a_minute(&mut app, &[first], start + Duration::from_secs(60));
    assert_eq!(words(&heard, 0), ["Alerts tab 2: needs you"]);
}

#[test]
fn an_agent_on_the_active_tab_that_needs_you_is_said() {
    // The earlier model's smallest miss: tab 1 is active and its agent blocks. It is news.
    let (mut app, first, _, start) = windows(&["front", "x"], &["y", "z"], (true, false));
    block(&mut app, first, 0);
    let heard = heard_for_a_minute(&mut app, &[first], start);
    assert_eq!(words(&heard, 0), ["Alerts tab 1: needs you"]);
}

#[test]
fn a_jump_to_a_blocked_tab_after_a_visit_is_said() {
    // The trace, flushed after each step: tab 2 blocks and is said; a visit leaves it blocked; a
    // jump to it says where focus went.
    let (mut app, first, _, start) = windows(&["front", "agent"], &["y", "z"], (true, false));
    block(&mut app, first, 1);
    let mut heard = heard_for_a_minute(&mut app, &[first], start);
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(1);
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
    app.after_dispatch();
    jump(&mut app, first);
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
    heard.extend(heard_for_a_minute(&mut app, &[first], start + Duration::from_secs(60)));
    assert_eq!(words(&heard, 0), ["Alerts tab 2: needs you", "Alerts tab 2: needs you"]);
}

#[test]
fn two_jumps_to_a_tab_that_still_needs_you_are_both_said() {
    // The trace, flushed after each step: the request, then each jump to it, is said.
    let (mut app, first, _, start) = windows(&["front", "agent"], &["y", "z"], (true, false));
    block(&mut app, first, 1);
    let mut heard = heard_for_a_minute(&mut app, &[first], start);
    for round in 1..=2 {
        jump(&mut app, first);
        app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
        heard.extend(heard_for_a_minute(
            &mut app,
            &[first],
            start + Duration::from_secs(60 * round),
        ));
    }
    assert_eq!(words(&heard, 0), ["Alerts tab 2: needs you"; 3]);
}

#[test]
fn a_reaped_sources_tab_leaves_the_destinations_older_bell_unheard_until_said() {
    // Repro 12's stated guarantee, checked before delivery: right after B is reaped, A's older
    // bell is still unheard.
    let (mut app, first, second, start) = windows(&["front", "one"], &["agent"], (true, true));
    ring(&mut app, first, 1);
    block(&mut app, second, 0);
    let tab_id = app.tab_id_at(second, 0).expect("B's tab");
    app.drain_pending_tear_out_with_installer(
        crate::app::PendingTearOut {
            source_window: second,
            source_tab_idx: 0,
            source_tab_id: Some(tab_id),
            drop_screen_pos: None,
        },
        |app, transaction, _, _| transaction.attach(app, first, 2).ok().map(|()| first),
    );
    app.after_dispatch();
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
    let bell_tab = app.registry.windows[&first].tabs.tabs()[1].id;
    let bell = app.registry.windows[&first]
        .tabs
        .mark_of_kind(bell_tab, sonicterm_ui::tabs::MarkKind::Bell)
        .expect("A's bell");
    assert!(!bell.heard, "the reap heard nothing in A");
    let _ = (start, AlertsSettings::default(), Instant::now());
}

/// A reader that connects to a window with ten marked tabs hears one summary, oldest
/// first, the first four by tab and the rest as a count; a mark made right after is said on its
/// own at once, since the summary does not hold the alerts interval.
#[test]
fn ten_marked_tabs_are_one_summary_and_the_next_mark_is_said_at_once() {
    let titles = ["front", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k"];
    let (mut app, first, _, start) = windows(&titles, &["x"], (false, false));
    for tab in 1..=10 {
        ring(&mut app, first, tab);
    }
    activate(&mut app, first, start);
    let mut heard = heard_for_a_minute(&mut app, &[first], start);
    assert_eq!(
        words(&heard, 0),
        ["Alerts: tab 2: bell, tab 3: bell, tab 4: bell, tab 5: bell +6"],
        "one summary: {heard:?}"
    );
    let said = start + Duration::from_secs(60);
    ring(&mut app, first, 11);
    let _ = app.flush_accessibility(said + Duration::from_millis(600));
    heard.extend(announced(&app, first).map(|said| (0, said.text)));
    assert_eq!(words(&heard, 0).last(), Some(&"Alerts tab 12: bell"), "said at once: {heard:?}");
    let more = heard_for_a_minute(&mut app, &[first], said + Duration::from_secs(1));
    assert!(more.is_empty(), "nothing is said twice: {more:?}");
}

/// A13: a jump into another window whose tab was already active only asks for that window;
/// with no focus within 2 s, the pressed window hears the fallback once and never the jump's own
/// words.
#[test]
fn a_raise_only_jump_without_focus_says_the_fallback_exactly_once() {
    let (mut app, first, second, start) = windows(&["front"], &["x", "agent"], (true, true));
    app.registry.windows.get_mut(&second).unwrap().tabs.activate(1);
    block(&mut app, second, 1);
    let _ = heard_for_a_minute(&mut app, &[first, second], start);
    let pressed = start + Duration::from_secs(60);
    jump(&mut app, first);
    let heard = heard_for_a_minute(&mut app, &[first, second], pressed);
    assert_eq!(
        words(&heard, 0),
        ["Could not bring the window forward: tab 2 needs you"],
        "the pressed window: {heard:?}"
    );
    assert!(words(&heard, 1).is_empty(), "the target says nothing: {heard:?}");
    assert!(
        heard.iter().all(|(_, text)| !text.starts_with("Alerts tab 2")),
        "never the jump's words: {heard:?}"
    );
}

/// A reconnect is a connect. A reader hears tab 2's bell in the first summary, leaves,
/// and tab 3 rings while nobody listens; on its return it hears a summary again, naming only the
/// mark still unheard, since saying the first summary heard tab 2's.
#[test]
fn a_reconnect_hears_a_summary_again_for_marks_still_unheard() {
    let (mut app, first, _, start) = windows(&["front", "one", "two"], &["x"], (false, false));
    ring(&mut app, first, 1);
    activate(&mut app, first, start);
    let heard = heard_for_a_minute(&mut app, &[first], start);
    assert_eq!(words(&heard, 0), ["Alerts: tab 2: bell"], "the first connect: {heard:?}");
    app.handle_accessibility_request(first, AccessibilityRequest::Deactivated);
    ring(&mut app, first, 2);
    let back = start + Duration::from_secs(61);
    activate(&mut app, first, back);
    let heard = heard_for_a_minute(&mut app, &[first], back);
    assert_eq!(words(&heard, 0), ["Alerts: tab 3: bell"], "the reconnect: {heard:?}");
}

/// A window with no unheard mark when its reader connects says no summary, so a mark made
/// right after the connect is news and is said on its own, never folded into a summary.
#[test]
fn a_window_with_no_unheard_marks_hears_nothing_on_connect() {
    let (mut app, first, _, start) = windows(&["front", "one"], &["x"], (false, false));
    activate(&mut app, first, start);
    assert!(announced(&app, first).is_none(), "nothing in the first tree");
    ring(&mut app, first, 1);
    let heard = heard_for_a_minute(&mut app, &[first], start);
    assert_eq!(words(&heard, 0), ["Alerts tab 2: bell"], "no summary: {heard:?}");
}

/// Marks made after the reader connected but before the summary is said fold into it,
/// oldest first, and none is said on its own: one rings before the first flush, while the summary
/// is held out of the first tree, and one after it.
#[test]
fn marks_made_between_connect_and_the_summary_fold_into_it() {
    let titles = ["front", "one", "two", "three"];
    let (mut app, first, _, start) = windows(&titles, &["x"], (false, false));
    ring(&mut app, first, 1);
    app.handle_accessibility_request(first, AccessibilityRequest::InitialTree);
    ring(&mut app, first, 2);
    let _ = app.flush_accessibility(start);
    ring(&mut app, first, 3);
    let heard = heard_for_a_minute(&mut app, &[first], start);
    let summary = "Alerts: tab 2: bell, tab 3: bell, tab 4: bell";
    assert_eq!(words(&heard, 0), [summary], "one summary: {heard:?}");
}

/// The 2 s wait for a raise-only jump's focus is inclusive. Focus that arrives exactly at
/// the deadline says the normal jump words in the window that came forward, and no fallback.
#[test]
fn focus_at_exactly_two_seconds_says_the_normal_jump() {
    let (mut app, first, second, start) = windows(&["front"], &["x", "agent"], (true, true));
    set_fake_now(start);
    app.__test_set_dispatch_clock(fake_now);
    app.registry.windows.get_mut(&second).unwrap().tabs.activate(1);
    block(&mut app, second, 1);
    let _ = heard_for_a_minute(&mut app, &[first, second], start);
    let pressed = start + Duration::from_secs(60);
    set_fake_now(pressed);
    jump(&mut app, first);
    set_fake_now(pressed + Duration::from_secs(2));
    app.handle_window_focus_changed(first, false);
    app.handle_window_focus_changed(second, true);
    let heard = heard_for_a_minute(&mut app, &[first, second], pressed);
    assert_eq!(words(&heard, 1), ["Alerts tab 2: needs you"], "the target: {heard:?}");
    assert!(words(&heard, 0).is_empty(), "no fallback: {heard:?}");
}

/// A raise-only jump whose tab leaves its window while the jump waits for focus is
/// dropped silently: no fallback and no jump words, even when the tab comes back before the
/// deadline, since it is then a new arrival.
#[test]
fn a_raise_only_jump_whose_tab_moves_away_while_waiting_says_nothing() {
    let (mut app, first, second, start) = windows(&["front"], &["x", "agent"], (true, true));
    set_fake_now(start);
    app.__test_set_dispatch_clock(fake_now);
    app.registry.windows.get_mut(&second).unwrap().tabs.activate(1);
    block(&mut app, second, 1);
    let _ = heard_for_a_minute(&mut app, &[first, second], start);
    let pressed = start + Duration::from_secs(60);
    set_fake_now(pressed);
    jump(&mut app, first);
    move_tab(&mut app, second, 1, first, 1);
    move_tab(&mut app, first, 1, second, 1);
    let heard = heard_for_a_minute(&mut app, &[first, second], pressed);
    assert!(heard.is_empty(), "nothing is said: {heard:?}");
    // The flush also drops a stale fallback before it is said, so the wait itself must be gone.
    assert!(app.focus_report.awaiting_focus.is_none(), "the wait is dropped");
}

/// The connect summary keeps only the half-second spacing, never the alerts interval. A
/// reader that heard a bell a second before it reconnects hears the summary at once, not when
/// the alerts interval after that bell ends.
#[test]
fn the_summary_does_not_wait_for_the_alerts_interval() {
    let (mut app, first, _, start) = windows(&["front", "one", "two"], &["x"], (true, false));
    ring(&mut app, first, 1);
    let rang = start + Duration::from_secs(1);
    let _ = app.flush_accessibility(rang);
    let said = announced(&app, first).map(|said| said.text);
    assert_eq!(said.as_deref(), Some("Alerts tab 2: bell"), "the bell first");
    app.handle_accessibility_request(first, AccessibilityRequest::Deactivated);
    ring(&mut app, first, 2);
    let back = rang + Duration::from_secs(1);
    activate(&mut app, first, back);
    let _ = app.flush_accessibility(back + Duration::from_millis(600));
    let said = announced(&app, first).map(|said| said.text);
    assert_eq!(said.as_deref(), Some("Alerts: tab 3: bell"), "the summary at once");
}
