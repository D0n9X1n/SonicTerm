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

/// A child window of `titles` with tab 0 active and its alert settings applied.
fn window(app: &mut App, titles: &[&str]) -> WindowId {
    let id = app.__test_seed_child_window(titles);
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
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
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
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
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
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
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
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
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
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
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
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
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
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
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
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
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
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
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
