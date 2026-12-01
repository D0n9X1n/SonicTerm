//! `focus_next_needs_you`: goes to the next tab whose agent is blocked or failed, in this window
//! after the active tab and wrapping, then in another window, which it focuses; makes the
//! waiting split active; falls back to bells and notifications when no tab has agent state; and
//! tells a connected reader where focus went.

use std::time::{Duration, Instant};

use sonicterm_cfg::config::Config;
use sonicterm_cfg::keymap::{Action, Direction, Keymap};
use sonicterm_cfg::theme::Theme;
use winit::window::WindowId;

use super::super::super::accessibility::AccessibilityRequest;
use super::*;

/// Hand `pane_id` an OSC 7501 report as its VT worker and the event loop do.
fn report(app: &mut App, pane_id: u64, bytes: &[u8]) {
    let summary = {
        let pane = app.registry.pane_mut(pane_id).expect("live pane");
        let events = pane.parser.lock().advance(bytes);
        events.into_iter().rev().find_map(|event| match event {
            sonicterm_vt::vt::VtEvent::ProgramStatus(summary) => Some(summary),
            _ => None,
        })
    };
    app.note_program_status(pane_id, summary.expect("a summary"));
}

/// An app that speaks English whatever the test process's locale.
fn english() -> App {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.i18n = sonicterm_ui::i18n::I18n::exactly("en");
    app
}

/// A child window of `titles` with tab 0 active, a window number in opening order, and its alert
/// settings applied.
fn window(app: &mut App, titles: &[&str]) -> WindowId {
    let id = app.__test_seed_child_window(titles);
    app.registry.window_keys.intern(id);
    app.registry.windows.get_mut(&id).unwrap().test_pane_viewport =
        Some((sonicterm_ui::pane::Rect { x: 0.0, y: 0.0, w: 800.0, h: 400.0 }, 10.0, 20.0));
    // The user is in SonicTerm: the first window holds keyboard focus.
    if app.keyboard_window().is_none() {
        app.handle_window_focus_changed(id, true);
        app.after_dispatch();
    }
    app.registry.windows.get_mut(&id).unwrap().tabs.activate(0);
    let _ = app.sync_status_line(Instant::now());
    id
}

fn active(app: &App, id: WindowId) -> usize {
    app.registry.windows[&id].tabs.active_index()
}

fn pane_of(app: &App, id: WindowId, tab: usize) -> u64 {
    app.registry.windows[&id].tab_states[tab].active_pane
}

const BLOCKED: &[u8] = b"\x1b]7501;state=blocked:kind=permission\x07";

#[test]
fn goes_to_the_next_tab_needing_you_after_the_active_one_and_wraps() {
    let mut app = english();
    let here = window(&mut app, &["a", "b", "c", "d"]);
    let pane = pane_of(&app, here, 0);
    report(&mut app, pane, BLOCKED);
    let pane = pane_of(&app, here, 2);
    report(&mut app, pane, b"\x1b]7501;state=error\x07");
    app.registry.windows.get_mut(&here).unwrap().tabs.activate(1);
    assert!(app.run_action_for_window(&Action::FocusNextNeedsYou, here));
    assert_eq!(active(&app, here), 2, "the next one after the active tab");
    assert!(app.run_action_for_window(&Action::FocusNextNeedsYou, here));
    assert_eq!(active(&app, here), 0, "wrapped");
    assert!(app.run_action_for_window(&Action::FocusNextNeedsYou, here));
    assert_eq!(active(&app, here), 2, "never stays on the active tab");
}

#[test]
fn done_and_finished_tabs_are_not_needing_you() {
    let mut app = english();
    let here = window(&mut app, &["a", "b", "c"]);
    let pane = pane_of(&app, here, 1);
    report(&mut app, pane, b"\x1b]7501;state=done\x07");
    let pane = pane_of(&app, here, 2);
    report(&mut app, pane, BLOCKED);
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    assert_eq!(active(&app, here), 2, "done is skipped");
}

#[test]
fn goes_to_another_window_when_none_here_needs_you() {
    let mut app = english();
    let here = window(&mut app, &["a", "b"]);
    let other = window(&mut app, &["x", "y", "z"]);
    let pane = pane_of(&app, other, 2);
    report(&mut app, pane, BLOCKED);
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    assert_eq!(active(&app, here), 0, "nothing here moved");
    assert_eq!(active(&app, other), 2, "the other window's tab");
}

#[test]
fn the_waiting_split_becomes_the_active_pane() {
    let mut app = english();
    let here = window(&mut app, &["a", "b"]);
    app.registry.windows.get_mut(&here).unwrap().tabs.activate(1);
    assert!(app.__test_invoke_split_active_pane_in_child(here, Direction::Right));
    let leaves = app.registry.windows[&here].tab_states[1].tree.leaves();
    assert_eq!(leaves.len(), 2);
    let (waiting, other) = (leaves[0], leaves[1]);
    app.registry.windows.get_mut(&here).unwrap().tab_states[1].active_pane = other;
    report(&mut app, waiting, BLOCKED);
    app.registry.windows.get_mut(&here).unwrap().tabs.activate(0);
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    assert_eq!(active(&app, here), 1);
    assert_eq!(pane_of(&app, here, 1), waiting, "the split that asked");
}

#[test]
fn falls_back_to_bells_and_notifications_only_without_agent_state() {
    let mut app = english();
    let here = window(&mut app, &["a", "b", "c", "d"]);
    let tabs = &mut app.registry.windows.get_mut(&here).unwrap().tabs;
    tabs.mark(1, |marks| marks.bell = true);
    tabs.mark(2, |marks| marks.notify = true);
    tabs.mark(3, |marks| marks.finished_secs = Some(60));
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    assert_eq!(active(&app, here), 1, "a bell, with no agent state anywhere");
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    assert_eq!(active(&app, here), 2, "a notification");
    // Visiting cleared both marks; the finished command left is not one, so nothing moves.
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    assert_eq!(active(&app, here), 2, "a finished command is not followed");
    // Once an agent needs the user anywhere, marks are not followed.
    app.registry.windows.get_mut(&here).unwrap().tabs.mark(0, |marks| marks.bell = true);
    let other = window(&mut app, &["x", "y"]);
    let pane = pane_of(&app, other, 1);
    report(&mut app, pane, BLOCKED);
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    assert_eq!(active(&app, other), 1, "the agent, not this window's bell");
    assert_eq!(active(&app, here), 2, "the bell tab was not gone to");
}

#[test]
fn nothing_needing_you_moves_nothing_and_says_nothing() {
    let mut app = english();
    let here = window(&mut app, &["a", "b"]);
    let start = Instant::now();
    app.handle_accessibility_request(here, AccessibilityRequest::InitialTree);
    let _ = app.flush_accessibility(start);
    app.registry.windows.get_mut(&here).unwrap().tabs.activate(1);
    assert!(app.run_action_for_window(&Action::FocusNextNeedsYou, here));
    assert_eq!(active(&app, here), 1);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert_eq!(app.__test_announcement(here), None);
}

#[test]
fn a_reader_hears_where_focus_went() {
    let mut app = english();
    let here = window(&mut app, &["a", "b", "c"]);
    let start = Instant::now();
    app.handle_accessibility_request(here, AccessibilityRequest::InitialTree);
    let _ = app.flush_accessibility(start);
    let pane = pane_of(&app, here, 2);
    report(&mut app, pane, BLOCKED);
    // The report itself is heard first, then a bell elsewhere is the last thing said.
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    app.registry.windows.get_mut(&here).unwrap().tabs.mark(1, |marks| marks.bell = true);
    let _ = app.flush_accessibility(start + Duration::from_secs(10));
    assert_eq!(app.__test_announcement(here).as_deref(), Some("Alerts tab 2: bell"));
    // The jump says where focus went, after the alerts interval.
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    let _ = app.flush_accessibility(start + Duration::from_secs(30));
    assert_eq!(app.__test_announcement(here).as_deref(), Some("Alerts tab 3: needs you"));
}

#[test]
fn readonly_allows_it() {
    let mut app = english();
    let here = window(&mut app, &["a", "b"]);
    let pane = pane_of(&app, here, 1);
    report(&mut app, pane, BLOCKED);
    app.registry.windows.get_mut(&here).unwrap().copy_mode =
        Some(sonicterm_ui::copy_mode::CopyModeState::read_only_at((0, 0)));
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    assert_eq!(active(&app, here), 1, "it only moves focus");
}

#[test]
fn the_active_tab_alone_needing_you_moves_nothing_here() {
    // The user is already there: with no other tab here or elsewhere, nothing moves and nothing
    // new is said.
    let mut app = english();
    let here = window(&mut app, &["a", "b"]);
    let start = Instant::now();
    app.handle_accessibility_request(here, AccessibilityRequest::InitialTree);
    let _ = app.flush_accessibility(start);
    let pane = pane_of(&app, here, 0);
    report(&mut app, pane, BLOCKED);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    let heard = app.__test_announcement(here);
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    let _ = app.flush_accessibility(start + Duration::from_secs(60));
    assert_eq!(active(&app, here), 0);
    assert_eq!(app.__test_announcement(here), heard, "no jump was announced");
    assert_eq!(app.accessibility[&here].delivered_count(), 1, "only the report was delivered");
}

/// Connect a reader to `id` and take its baseline.
fn listen(app: &mut App, id: WindowId, at: Instant) {
    app.handle_accessibility_request(id, AccessibilityRequest::InitialTree);
    let _ = app.flush_accessibility(at);
}

#[test]
fn a_zoomed_tab_is_unzoomed_to_show_the_waiting_split() {
    let mut app = english();
    let here = window(&mut app, &["a", "b"]);
    app.registry.windows.get_mut(&here).unwrap().tabs.activate(1);
    assert!(app.__test_invoke_split_active_pane_in_child(here, Direction::Right));
    let leaves = app.registry.windows[&here].tab_states[1].tree.leaves();
    let (shown, waiting) = (leaves[0], leaves[1]);
    let tab = &mut app.registry.windows.get_mut(&here).unwrap().tab_states[1];
    tab.active_pane = shown;
    assert!(tab.tree.toggle_zoom(shown));
    report(&mut app, waiting, BLOCKED);
    app.registry.windows.get_mut(&here).unwrap().tabs.activate(0);
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    let tab = &app.registry.windows[&here].tab_states[1];
    assert_eq!(tab.tree.zoomed_pane_id(), None, "unzoomed");
    assert_eq!(tab.active_pane, waiting, "the hidden split that asked");
}

#[test]
fn other_windows_are_searched_in_the_order_they_opened() {
    let mut app = english();
    let here = window(&mut app, &["a"]);
    let windows: Vec<WindowId> = (0..6).map(|_| window(&mut app, &["x", "y"])).collect();
    for id in &windows {
        let pane = pane_of(&app, *id, 1);
        report(&mut app, pane, BLOCKED);
    }
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    assert_eq!(active(&app, windows[0]), 1, "the first window opened");
    for id in &windows[1..] {
        assert_eq!(active(&app, *id), 0, "later windows untouched");
    }
    assert_eq!(*app.testing.test_focus_requests.borrow(), [windows[0]], "that window is focused");
}

#[test]
fn a_jump_within_the_window_focuses_no_window() {
    let mut app = english();
    let here = window(&mut app, &["a", "b"]);
    let pane = pane_of(&app, here, 1);
    report(&mut app, pane, BLOCKED);
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    assert!(app.testing.test_focus_requests.borrow().is_empty());
}

#[test]
fn the_jump_tells_the_programs_it_moved_focus_between() {
    let mut app = english();
    let here = window(&mut app, &["a", "b"]);
    let (from, to) = (pane_of(&app, here, 0), pane_of(&app, here, 1));
    for pane in [from, to] {
        app.registry.pane(pane).unwrap().parser.lock().advance(b"\x1b[?1004h");
    }
    app.handle_window_focus_changed(here, true);
    app.after_dispatch();
    report(&mut app, to, BLOCKED);
    let _ = app.__test_drain_pty_writes();
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    app.after_dispatch();
    let reports: Vec<(u64, Vec<u8>)> = app
        .__test_drain_pty_writes()
        .into_iter()
        .filter(|(_, bytes)| bytes == b"\x1b[I" || bytes == b"\x1b[O")
        .collect();
    assert_eq!(reports, [(from, b"\x1b[O".to_vec()), (to, b"\x1b[I".to_vec())]);
}

#[test]
fn a_jump_is_said_even_with_needs_you_left_out_of_the_passive_sources() {
    let mut app = english();
    let here = window(&mut app, &["a", "b"]);
    let start = Instant::now();
    listen(&mut app, here, start);
    // The sources as a reload applies them: the window's settings and the resolved configuration.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sonicterm.toml");
    std::fs::write(&path, "[status_line.segment.alerts]\nsources = [\"bell\"]\n").unwrap();
    let i18n = sonicterm_ui::i18n::I18n::exactly("en");
    app.config = sonicterm_cfg::config::Config::load_strict(&path).unwrap();
    let _ = app.sync_status_line(start);
    app.i18n = i18n;
    assert!(!app.needs_you_listed(), "needs_you is left out");
    let pane = pane_of(&app, here, 1);
    report(&mut app, pane, BLOCKED);
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    let _ = app.flush_accessibility(start + Duration::from_secs(30));
    assert_eq!(app.__test_announcement(here).as_deref(), Some("Alerts tab 2: needs you"));
}

#[test]
fn an_older_unheard_mark_never_replaces_where_focus_went() {
    let mut app = english();
    let here = window(&mut app, &["a", "b", "c"]);
    let start = Instant::now();
    listen(&mut app, here, start);
    let pane = pane_of(&app, here, 1);
    report(&mut app, pane, BLOCKED);
    app.registry.windows.get_mut(&here).unwrap().tabs.mark(2, |marks| marks.bell = true);
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    let _ = app.flush_accessibility(start + Duration::from_secs(30));
    assert_eq!(app.__test_announcement(here).as_deref(), Some("Alerts tab 2: needs you"));
}

/// Rules 11 and 13: a jump into a window without a reader is said where the key was pressed,
/// once the window it went to takes focus.
#[test]
fn a_jump_to_a_window_without_a_reader_is_said_where_the_key_was_pressed() {
    let mut app = english();
    let here = window(&mut app, &["a"]);
    let other = window(&mut app, &["x", "y"]);
    let start = Instant::now();
    listen(&mut app, here, start);
    let pane = pane_of(&app, other, 1);
    report(&mut app, pane, BLOCKED);
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    app.handle_window_focus_changed(here, false);
    app.handle_window_focus_changed(other, true);
    let _ = app.flush_accessibility(start + Duration::from_secs(30));
    assert_eq!(app.__test_announcement(here).as_deref(), Some("Alerts tab 2: needs you"));
}

#[test]
fn the_same_jump_twice_is_said_twice() {
    let mut app = english();
    let here = window(&mut app, &["a", "b"]);
    let start = Instant::now();
    listen(&mut app, here, start);
    let pane = pane_of(&app, here, 1);
    report(&mut app, pane, BLOCKED);
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    let _ = app.flush_accessibility(start + Duration::from_secs(30));
    let first = app.accessibility[&here].delivered_count();
    app.registry.windows.get_mut(&here).unwrap().tabs.activate(0);
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    let _ = app.flush_accessibility(start + Duration::from_secs(60));
    assert_eq!(app.__test_announcement(here).as_deref(), Some("Alerts tab 2: needs you"));
    assert_eq!(app.accessibility[&here].delivered_count(), first + 1, "said again");
}

#[test]
fn fallback_jumps_say_bell_or_notification() {
    let mut app = english();
    let here = window(&mut app, &["a", "b", "c"]);
    let start = Instant::now();
    listen(&mut app, here, start);
    let tabs = &mut app.registry.windows.get_mut(&here).unwrap().tabs;
    tabs.mark(1, |marks| marks.bell = true);
    tabs.mark(2, |marks| marks.notify = true);
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    let _ = app.flush_accessibility(start + Duration::from_secs(30));
    assert_eq!(app.__test_announcement(here).as_deref(), Some("Alerts tab 2: bell"));
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    let _ = app.flush_accessibility(start + Duration::from_secs(60));
    assert_eq!(app.__test_announcement(here).as_deref(), Some("Alerts tab 3: notification"));
}

#[test]
fn a_jump_says_nothing_while_announce_leaves_out_alerts() {
    let mut app = english();
    app.config.status_line.accessibility.announce =
        vec![sonicterm_cfg::status_line::StatusSegmentId::Health];
    let here = window(&mut app, &["a", "b"]);
    let start = Instant::now();
    listen(&mut app, here, start);
    let pane = pane_of(&app, here, 1);
    report(&mut app, pane, BLOCKED);
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    let _ = app.flush_accessibility(start + Duration::from_secs(30));
    assert_eq!(active(&app, here), 1, "it still moves");
    assert_eq!(app.__test_announcement(here), None);
}

#[test]
fn a_fallback_jump_keeps_the_tabs_active_split() {
    let mut app = english();
    let here = window(&mut app, &["a", "b"]);
    app.registry.windows.get_mut(&here).unwrap().tabs.activate(1);
    assert!(app.__test_invoke_split_active_pane_in_child(here, Direction::Right));
    let leaves = app.registry.windows[&here].tab_states[1].tree.leaves();
    app.registry.windows.get_mut(&here).unwrap().tab_states[1].active_pane = leaves[0];
    let tabs = &mut app.registry.windows.get_mut(&here).unwrap().tabs;
    tabs.activate(0);
    tabs.mark(1, |marks| marks.bell = true);
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    assert_eq!(active(&app, here), 1);
    assert_eq!(pane_of(&app, here, 1), leaves[0], "the split already active stays");
}

#[test]
fn a_working_agent_is_not_needing_you_so_bells_are_followed() {
    let mut app = english();
    let here = window(&mut app, &["a", "b", "c"]);
    let pane = pane_of(&app, here, 1);
    report(&mut app, pane, b"\x1b]7501;state=working\x07");
    app.registry.windows.get_mut(&here).unwrap().tabs.mark(2, |marks| marks.bell = true);
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    assert_eq!(active(&app, here), 2, "the bell: no agent is blocked or in error");
}

/// The columns of `pane_id`'s grid.
fn cols(app: &App, pane_id: u64) -> u16 {
    app.registry.pane(pane_id).unwrap().parser.lock().grid().cols
}

#[test]
fn every_pane_an_unzoom_shows_again_takes_its_split_size() {
    let mut app = english();
    let here = window(&mut app, &["a", "b"]);
    app.registry.windows.get_mut(&here).unwrap().tabs.activate(1);
    assert!(app.__test_invoke_split_active_pane_in_child(here, Direction::Right));
    let leaves = app.registry.windows[&here].tab_states[1].tree.leaves();
    let (shown, waiting) = (leaves[0], leaves[1]);
    let split_cols = cols(&app, shown);
    app.registry.windows.get_mut(&here).unwrap().tab_states[1].active_pane = shown;
    assert!(app.toggle_active_pane_zoom_in_child(here));
    assert!(cols(&app, shown) > split_cols, "zoomed to the full width");
    report(&mut app, waiting, BLOCKED);
    app.registry.windows.get_mut(&here).unwrap().tabs.activate(0);
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    assert_eq!(cols(&app, shown), split_cols, "back to its half of the split");
}

#[test]
fn no_window_is_brought_forward_after_sonicterm_lost_focus() {
    let mut app = english();
    let here = window(&mut app, &["a"]);
    let other = window(&mut app, &["x", "y"]);
    let pane = pane_of(&app, other, 1);
    report(&mut app, pane, BLOCKED);
    app.handle_window_focus_changed(here, false);
    app.after_dispatch();
    assert_eq!(app.keyboard_window(), None, "SonicTerm is not the active app");
    // A deferred click still moves the tabs, but nothing is activated.
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    assert_eq!(active(&app, other), 1);
    assert!(app.testing.test_focus_requests.borrow().is_empty());
}

#[test]
fn a_later_passive_alert_never_replaces_a_jump_still_waiting() {
    let mut app = english();
    let here = window(&mut app, &["a", "b", "c"]);
    let start = Instant::now();
    listen(&mut app, here, start);
    let pane = pane_of(&app, here, 1);
    report(&mut app, pane, BLOCKED);
    // The blocked report is heard; the jump then waits for the alerts interval.
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    let _ = app.flush_accessibility(start + Duration::from_secs(2));
    app.registry.windows.get_mut(&here).unwrap().tabs.mark(2, |marks| marks.bell = true);
    let _ = app.flush_accessibility(start + Duration::from_secs(3));
    let _ = app.flush_accessibility(start + Duration::from_secs(30));
    assert_eq!(app.__test_announcement(here).as_deref(), Some("Alerts tab 2: needs you"));
}

#[test]
fn a_jump_and_a_later_passive_alert_are_both_said_the_jump_first() {
    for later in [Later::Bell, Later::Blocked] {
        let mut app = english();
        let here = window(&mut app, &["a", "b", "c"]);
        let start = Instant::now();
        listen(&mut app, here, start);
        let pane = pane_of(&app, here, 1);
        report(&mut app, pane, BLOCKED);
        let _ = app.flush_accessibility(start + Duration::from_secs(1));
        app.run_action_for_window(&Action::FocusNextNeedsYou, here);
        let _ = app.flush_accessibility(start + Duration::from_secs(2));
        match later {
            Later::Bell => {
                app.registry
                    .windows
                    .get_mut(&here)
                    .unwrap()
                    .tabs
                    .mark(2, |marks| marks.bell = true);
            }
            Later::Blocked => {
                let pane = pane_of(&app, here, 2);
                report(&mut app, pane, BLOCKED);
            }
        }
        let _ = app.flush_accessibility(start + Duration::from_secs(3));
        let mut heard = Vec::new();
        for at in [7, 13, 19, 25] {
            let _ = app.flush_accessibility(start + Duration::from_secs(at));
            if let Some(said) = app.__test_announcement(here) {
                if heard.last() != Some(&said) {
                    heard.push(said);
                }
            }
        }
        let latest = match later {
            Later::Bell => "Alerts tab 3: bell",
            Later::Blocked => "Alerts tab 3: needs you",
        };
        assert_eq!(heard, ["Alerts tab 2: needs you", latest], "{later:?}");
    }
}

#[derive(Debug, Clone, Copy)]
enum Later {
    Bell,
    Blocked,
}

#[test]
fn a_click_that_moves_nothing_says_nothing() {
    // SonicTerm lost focus before a deferred click; the other window's waiting tab and pane were
    // already active, so nothing moves and nothing may be said.
    let mut app = english();
    let here = window(&mut app, &["a"]);
    let other = window(&mut app, &["x", "y"]);
    app.registry.windows.get_mut(&other).unwrap().tabs.activate(1);
    let start = Instant::now();
    listen(&mut app, here, start);
    let pane = pane_of(&app, other, 1);
    report(&mut app, pane, BLOCKED);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    let delivered = app.accessibility[&here].delivered_count();
    app.handle_window_focus_changed(here, false);
    app.after_dispatch();
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    let _ = app.flush_accessibility(start + Duration::from_secs(30));
    assert_eq!(app.accessibility[&here].delivered_count(), delivered, "nothing said");
}

/// A jump into another window whose waiting tab and pane are already active only asks the
/// platform to focus that window, set up here with readers on both windows.
fn raise_only_jump() -> (App, WindowId, WindowId, Instant) {
    let mut app = english();
    let here = window(&mut app, &["a"]);
    let other = window(&mut app, &["x", "y"]);
    app.registry.windows.get_mut(&other).unwrap().tabs.activate(1);
    let start = Instant::now();
    listen(&mut app, here, start);
    listen(&mut app, other, start);
    let pane = pane_of(&app, other, 1);
    report(&mut app, pane, BLOCKED);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    assert_eq!(*app.testing.test_focus_requests.borrow(), [other], "the platform was asked");
    (app, here, other, start)
}

/// Every announcement either window delivered so far.
fn delivered(app: &App, windows: &[WindowId]) -> u64 {
    windows.iter().map(|id| app.accessibility[id].delivered_count()).sum()
}

/// Rule 13: a jump that only raises another window is said once that window takes focus within
/// 2 s, never before.
#[test]
fn a_jump_that_only_raises_a_window_is_said_once_it_has_focus() {
    let (mut app, here, other, start) = raise_only_jump();
    let before = delivered(&app, &[here, other]);
    // Still inside the 2 s the jump waits for the window's focus.
    let _ = app.flush_accessibility(start + Duration::from_millis(1500));
    assert_eq!(delivered(&app, &[here, other]), before, "nothing said before focus came");
    app.handle_window_focus_changed(here, false);
    app.handle_window_focus_changed(other, true);
    let _ = app.flush_accessibility(start + Duration::from_secs(31));
    let _ = app.flush_accessibility(start + Duration::from_secs(60));
    assert_eq!(app.__test_announcement(other).as_deref(), Some("Alerts tab 2: needs you"));
    assert_eq!(delivered(&app, &[here, other]), before + 1, "said once, where focus is");
}

/// Rule 13 (A13): the platform ignored the request (Wayland, a minimized window). After 2 s the
/// pressed window hears the fallback once, never the jump's own words, and a late focus says
/// nothing more.
#[test]
fn a_jump_whose_window_never_took_focus_says_the_fallback_once() {
    let (mut app, here, other, start) = raise_only_jump();
    let before = delivered(&app, &[here, other]);
    app.__test_set_dispatch_clock(|| Instant::now() + Duration::from_secs(5));
    let _ = app.flush_accessibility(start + Duration::from_secs(30));
    let fallback = "Could not bring the window forward: tab 2 needs you";
    assert_eq!(app.__test_announcement(here).as_deref(), Some(fallback));
    app.handle_window_focus_changed(other, true);
    let _ = app.flush_accessibility(start + Duration::from_secs(60));
    assert_eq!(delivered(&app, &[here, other]), before + 1, "said once; a late focus says nothing");
}

/// A jump into another window that switches its selected tab, set up with a reader only where the
/// key is pressed: the tab moved there and the platform was asked to focus the window.
fn tab_switching_jump() -> (App, WindowId, WindowId, Instant) {
    let mut app = english();
    let here = window(&mut app, &["a"]);
    let other = window(&mut app, &["x", "y"]);
    let start = Instant::now();
    listen(&mut app, here, start);
    let pane = pane_of(&app, other, 1);
    report(&mut app, pane, BLOCKED);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    app.run_action_for_window(&Action::FocusNextNeedsYou, here);
    assert_eq!(active(&app, other), 1, "the other window's tab switched at the press");
    assert_eq!(*app.testing.test_focus_requests.borrow(), [other], "the platform was asked");
    (app, here, other, start)
}

/// Rule 13 (amended, S3): a jump that switches another window's selected tab is not said before
/// that window's focus, is said once the focus comes within 2 s, and without focus the pressed
/// window hears the fallback after 2 s instead.
#[test]
fn a_jump_that_switches_another_windows_tab_is_said_only_once_that_window_has_focus() {
    let (mut app, here, other, start) = tab_switching_jump();
    let before = app.accessibility[&here].delivered_count();
    let _ = app.flush_accessibility(start + Duration::from_millis(1500));
    assert_eq!(app.accessibility[&here].delivered_count(), before, "nothing before focus");
    app.handle_window_focus_changed(here, false);
    app.handle_window_focus_changed(other, true);
    let _ = app.flush_accessibility(start + Duration::from_secs(30));
    assert_eq!(app.__test_announcement(here).as_deref(), Some("Alerts tab 2: needs you"));
    assert_eq!(app.accessibility[&here].delivered_count(), before + 1, "said once");

    let (mut app, here, _, start) = tab_switching_jump();
    let _ = app.flush_accessibility(start + Duration::from_secs(30));
    let fallback = "Could not bring the window forward: tab 2 needs you";
    assert_eq!(app.__test_announcement(here).as_deref(), Some(fallback), "no focus came");
}

/// Rule 10 (amended, S3): a waiting sibling split of the active tab comes first. The jump stays
/// in the tab, makes that split the active pane, and asks no window for focus.
#[test]
fn a_waiting_sibling_split_in_the_active_tab_is_reached_and_becomes_the_active_pane() {
    let mut app = english();
    let here = window(&mut app, &["a", "b"]);
    assert!(app.__test_invoke_split_active_pane_in_child(here, Direction::Right));
    let leaves = app.registry.windows[&here].tab_states[0].tree.leaves();
    let (waiting, current) = (leaves[0], leaves[1]);
    assert_eq!(pane_of(&app, here, 0), current, "the new split is active");
    let other = pane_of(&app, here, 1);
    report(&mut app, other, BLOCKED);
    report(&mut app, waiting, BLOCKED);
    assert!(app.run_action_for_window(&Action::FocusNextNeedsYou, here));
    assert_eq!(active(&app, here), 0, "the active tab, before later tabs");
    assert_eq!(pane_of(&app, here, 0), waiting, "the sibling split that asked");
    assert!(app.testing.test_focus_requests.borrow().is_empty());
}

/// A focus request restores a minimized window first, which the platform otherwise leaves
/// unfocused, and always asks for attention, so a backend that cannot move focus (Wayland) still
/// shows where the keys go.
#[test]
fn a_focus_request_restores_a_minimized_window_and_asks_for_attention() {
    use super::{focus_steps, FocusSteps};
    assert_eq!(focus_steps(Some(true)), FocusSteps { unminimize: true, attention: true });
    assert_eq!(focus_steps(Some(false)), FocusSteps { unminimize: false, attention: true });
    assert_eq!(focus_steps(None), FocusSteps { unminimize: false, attention: true });
}

/// A window that records the native calls a focus request makes, in order.
struct RecordedWindow {
    minimized: Option<bool>,
    calls: std::cell::RefCell<Vec<&'static str>>,
}

impl super::FocusTarget for RecordedWindow {
    fn is_minimized(&self) -> Option<bool> {
        self.minimized
    }
    fn set_minimized(&self, minimized: bool) {
        self.calls.borrow_mut().push(if minimized { "minimize" } else { "restore" });
    }
    fn focus_window(&self) {
        self.calls.borrow_mut().push("focus");
    }
    fn request_attention(&self) {
        self.calls.borrow_mut().push("attention");
    }
}

/// Bringing a window forward makes the native calls in order: restore a minimized one, focus it,
/// then ask for attention; a window that is not minimized is not restored.
#[test]
fn bringing_a_window_forward_restores_focuses_and_asks_for_attention() {
    for (minimized, expected) in [
        (Some(true), &["restore", "focus", "attention"][..]),
        (Some(false), &["focus", "attention"][..]),
        (None, &["focus", "attention"][..]),
    ] {
        let window = RecordedWindow { minimized, calls: std::cell::RefCell::default() };
        super::bring_forward(&window);
        assert_eq!(*window.calls.borrow(), expected, "{minimized:?}");
    }
}

/// A focus request on a real window goes through `bring_forward`, so the restore, focus and
/// attention calls checked above are the ones the platform gets.
#[test]
fn a_focus_request_on_a_native_window_brings_it_forward() {
    let source = include_str!("status_line_actions.rs");
    let (_, body) = source
        .split_once("pub(in crate::app) fn request_window_focus(")
        .expect("request_window_focus");
    let body = body.split("\n    }\n").next().unwrap_or(body);
    assert!(body.contains("bring_forward(native.as_ref());"), "{body}");
}
