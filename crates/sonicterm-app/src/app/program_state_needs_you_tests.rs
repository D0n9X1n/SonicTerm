//! Pins what an agent's OSC 7501 state shows on its tab without the status line: done and error
//! show until the pane gains keyboard focus or is typed into; blocked stays marked across visits
//! until the program reports a new state; blocked and error count as needing the user.

use sonicterm_cfg::config::Config;
use sonicterm_cfg::keymap::Keymap;
use sonicterm_cfg::theme::Theme;
use sonicterm_ui::tabs::StatusMarker;
use sonicterm_vt::vt::VtEvent;
use winit::window::WindowId;

use super::*;

/// Feed `bytes` to `pane_id`'s parser and hand the batch's summary to the App, as the VT worker
/// and the event loop do.
fn feed(app: &mut App, pane_id: u64, bytes: &str) {
    let summary = {
        let pane = app.registry.pane_mut(pane_id).expect("live pane");
        let events = pane.parser.lock().advance(bytes.as_bytes());
        events.into_iter().rev().find_map(|event| match event {
            VtEvent::ProgramStatus(summary) => Some(summary),
            _ => None,
        })
    };
    if let Some(summary) = summary {
        app.note_program_status(pane_id, summary);
    }
}

/// Refresh `window`'s tab markers as a frame does and return them in tab order.
fn markers(app: &mut App, window: WindowId) -> Vec<Option<StatusMarker>> {
    let state = app.registry.windows.get_mut(&window).expect("window");
    crate::app::privilege::refresh_window_agent_tabs(
        &mut state.tabs,
        &state.tab_states,
        &state.panes,
    );
    state.tabs.tabs().iter().map(|tab| tab.status).collect()
}

/// A focused child window of two tabs with tab 0 active and its alert settings applied, and its
/// panes in tab order.
fn focused_two_tabs() -> (App, WindowId, u64, u64) {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let child = app.__test_seed_child_window(&["front", "back"]);
    let panes: Vec<u64> =
        app.registry.windows[&child].tab_states.iter().map(|tab| tab.active_pane).collect();
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(0);
    app.handle_window_focus_changed(child, true);
    app.after_dispatch();
    // A status sync gives the window its alert settings, as one does before a real window draws.
    let _ = app.sync_status_line(std::time::Instant::now());
    (app, child, panes[0], panes[1])
}

/// A done report from a background tab marks it until that tab is visited.
#[test]
fn done_in_a_background_tab_marks_until_visited() {
    let (mut app, child, _front, back) = focused_two_tabs();
    feed(&mut app, back, "\x1b]7501;state=done\x07");
    assert_eq!(markers(&mut app, child)[1], Some(StatusMarker::Done));
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(1);
    app.after_dispatch();
    assert_eq!(markers(&mut app, child)[1], None, "visited");
}

/// Done in an unfocused window marks even in its active tab: nobody was looking.
#[test]
fn done_in_an_unfocused_window_marks() {
    let (mut app, child, front, _back) = focused_two_tabs();
    app.handle_window_focus_changed(child, false);
    app.after_dispatch();
    feed(&mut app, front, "\x1b]7501;state=done\x07");
    assert_eq!(markers(&mut app, child)[0], Some(StatusMarker::Done));
}

/// Blocked needs you and stays marked across a visit while the program still reports it; a new
/// state from the program ends it.
#[test]
fn blocked_stays_marked_until_a_new_state() {
    let (mut app, child, _front, back) = focused_two_tabs();
    feed(&mut app, back, "\x1b]7501;state=blocked:kind=permission\x07");
    assert_eq!(markers(&mut app, child)[1], Some(StatusMarker::Blocked));
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(1);
    app.after_dispatch();
    assert_eq!(markers(&mut app, child)[1], Some(StatusMarker::Blocked), "still waiting");
    feed(&mut app, back, "\x1b]7501;state=working\x07");
    assert_eq!(markers(&mut app, child)[1], Some(StatusMarker::Working(None)));
}

/// Error needs you until you look at its pane: a visit ends it.
#[test]
fn error_in_a_background_tab_marks_until_visited() {
    let (mut app, child, _front, back) = focused_two_tabs();
    feed(&mut app, back, "\x1b]7501;state=error\x07");
    assert_eq!(markers(&mut app, child)[1], Some(StatusMarker::Error));
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(1);
    app.after_dispatch();
    assert_eq!(markers(&mut app, child)[1], None);
}

/// With the default alert settings, a tab whose agent is blocked is listed as needing you, and
/// the next-alert action goes to it; listing `sources` without `needs_you` leaves it out.
#[test]
fn a_blocked_agent_counts_as_an_alert_and_is_jumped_to() {
    let (mut app, child, _front, back) = focused_two_tabs();
    feed(&mut app, back, "\x1b]7501;state=blocked:kind=permission\x07");
    let _ = markers(&mut app, child);
    let listed = app.accessible_inputs(child).expect("a terminal window").alerts.tabs;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].0, 2, "tab 2");
    assert!(listed[0].1.needs_you);

    let window = app.registry.windows.get_mut(&child).unwrap();
    let defaults = window.alert_settings.expect("tab_marks gives alert settings");
    window.alert_settings =
        Some(sonicterm_cfg::status_line::AlertsSettings { needs_you: false, ..defaults });
    assert!(app.accessible_inputs(child).unwrap().alerts.tabs.is_empty(), "source not listed");
    app.activate_next_alert(child);
    assert_eq!(app.registry.windows[&child].tabs.active_index(), 0, "nothing to jump to");

    app.registry.windows.get_mut(&child).unwrap().alert_settings = Some(defaults);
    app.activate_next_alert(child);
    assert_eq!(app.registry.windows[&child].tabs.active_index(), 1, "jumped to the agent");
}

/// A window recorded for commands without taking keyboard focus does not see its active pane:
/// an error there stays until the user actually looks.
#[test]
fn a_window_marked_frontmost_without_focus_does_not_acknowledge() {
    let (mut app, child, _front, _back) = focused_two_tabs();
    let other = app.__test_seed_child_window(&["other"]);
    let other_pane = app.registry.windows[&other].tab_states[0].active_pane;
    feed(&mut app, other_pane, "\x1b]7501;state=error\x07");
    app.registry.frontmost_window = Some(other);
    app.after_dispatch();
    // The frame path settles each window it draws, the recorded command window included.
    app.acknowledge_focused_status_in(other);
    assert_eq!(markers(&mut app, other)[0], Some(StatusMarker::Error));
    let _ = child;
}

/// The next-alert action never stays on the active tab: with the active tab's agent blocked and an
/// alert in another window, it goes to that window.
#[test]
fn next_alert_leaves_a_blocked_active_tab_for_another_window() {
    let (mut app, child, front, _back) = focused_two_tabs();
    app.handle_window_focus_changed(child, false);
    app.after_dispatch();
    feed(&mut app, front, "\x1b]7501;state=blocked:kind=permission\x07");
    let other = app.__test_seed_child_window(&["other-a", "other-b"]);
    let _ = app.sync_status_line(std::time::Instant::now());
    app.registry.windows.get_mut(&other).unwrap().tabs.activate(0);
    app.registry.windows.get_mut(&other).unwrap().tabs.mark(1, |marks| marks.bell = true);
    app.activate_next_alert(child);
    assert_eq!(app.registry.windows[&other].tabs.active_index(), 1, "went to the other window");
    assert_eq!(app.registry.windows[&child].tabs.active_index(), 0, "the blocked tab stays put");
}

/// A reload that leaves `needs_you` out of the sources lists the blocked tab no more in the same
/// sync that applies it.
#[test]
fn a_reload_without_needs_you_lists_the_tab_no_more_at_once() {
    let (mut app, child, _front, back) = focused_two_tabs();
    feed(&mut app, back, "\x1b]7501;state=blocked:kind=permission\x07");
    assert_eq!(app.accessible_inputs(child).unwrap().alerts.tabs.len(), 1);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sonicterm.toml");
    std::fs::write(&path, "[status_line.segment.alerts]\nsources = [\"bell\"]\n").unwrap();
    app.config = sonicterm_cfg::config::Config::load_strict(&path).unwrap();
    let _ = app.sync_status_line(std::time::Instant::now());
    assert!(app.accessible_inputs(child).unwrap().alerts.tabs.is_empty());
}

/// S1: a done reported by the pane the user is looking at (the active pane of the active tab of
/// the focused, shown window) is seen as it arrives, so it marks nothing.
#[test]
fn done_in_the_focused_visible_pane_marks_nothing() {
    let (mut app, child, front, _back) = focused_two_tabs();
    feed(&mut app, front, "\x1b]7501;state=done\x07");
    assert_eq!(markers(&mut app, child)[0], None, "seen as it arrived");
}

/// A focused child window of one tab split in two, the right split active; its panes left to
/// right.
fn focused_split() -> (App, WindowId, u64, u64) {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let child = app.__test_seed_child_window(&["split"]);
    assert!(app.__test_child_split_active_right(child));
    let leaves = app.registry.windows[&child].tab_states[0].tree.leaves();
    app.handle_window_focus_changed(child, true);
    app.after_dispatch();
    (app, child, leaves[0], leaves[1])
}

/// S1 (B): an inactive split of the visible tab is not looked at, so its done marks [done];
/// focusing that split clears it.
#[test]
fn done_in_an_inactive_split_marks_until_that_split_is_focused() {
    let (mut app, child, left, right) = focused_split();
    feed(&mut app, left, "\x1b]7501;state=done\x07");
    assert_eq!(markers(&mut app, child), vec![Some(StatusMarker::Done)], "the left split marks");
    let _ = right;
    let direction = sonicterm_cfg::keymap::Direction::Left;
    assert!(app.__test_invoke_focus_pane_dir_in_child(child, direction));
    app.after_dispatch();
    assert_eq!(markers(&mut app, child), vec![None], "focused");
}

/// S1: a pane hidden by another pane's zoom is not visible, so its done marks [done]; unzooming
/// and focusing it clears it. The zoomed pane itself is visible, so its done marks nothing.
#[test]
fn done_in_a_pane_hidden_by_zoom_marks_and_the_zoomed_pane_does_not() {
    let (mut app, child, left, right) = focused_split();
    assert!(app.__test_invoke_toggle_active_pane_zoom_in_child(child));
    app.after_dispatch();
    feed(&mut app, right, "\x1b]7501;state=done\x07");
    assert_eq!(markers(&mut app, child), vec![None], "the zoomed pane is looked at");
    feed(&mut app, left, "\x1b]7501;state=done\x07");
    assert_eq!(markers(&mut app, child), vec![Some(StatusMarker::Done)], "hidden by the zoom");
    assert!(app.__test_invoke_toggle_active_pane_zoom_in_child(child));
    let direction = sonicterm_cfg::keymap::Direction::Left;
    assert!(app.__test_invoke_focus_pane_dir_in_child(child, direction));
    app.after_dispatch();
    assert_eq!(markers(&mut app, child), vec![None], "unzoomed and focused");
}

/// S1: a covered window is not looked at, so a done in its active pane marks [done]; once the
/// window shows again and takes focus, the focus clears it.
#[test]
fn done_in_a_covered_window_marks_until_focus_returns() {
    let (mut app, child, front, _back) = focused_two_tabs();
    app.handle_window_occlusion(child, true);
    app.after_dispatch();
    feed(&mut app, front, "\x1b]7501;state=done\x07");
    assert_eq!(markers(&mut app, child)[0], Some(StatusMarker::Done), "covered");
    app.handle_window_occlusion(child, false);
    app.handle_window_focus_changed(child, false);
    app.after_dispatch();
    app.handle_window_focus_changed(child, true);
    app.after_dispatch();
    assert_eq!(markers(&mut app, child)[0], None, "focus returned");
}

/// S1: error is unchanged, it clears on focus: one reported in the looked-at pane stays until a
/// focus edge, and a blur and refocus ends it.
#[test]
fn error_in_the_focused_pane_clears_on_focus() {
    let (mut app, child, front, _back) = focused_two_tabs();
    feed(&mut app, front, "\x1b]7501;state=error\x07");
    assert_eq!(markers(&mut app, child)[0], Some(StatusMarker::Error), "waits for a look");
    app.handle_window_focus_changed(child, false);
    app.after_dispatch();
    app.handle_window_focus_changed(child, true);
    app.after_dispatch();
    assert_eq!(markers(&mut app, child)[0], None, "focus cleared it");
}

/// Rule 1 (visible): the active tab of a window without keyboard focus is not visible, so a bell
/// there marks it like a background tab; the window's focus gain visits it.
#[test]
fn a_bell_on_the_active_tab_of_an_unfocused_window_marks_until_it_takes_focus() {
    let (mut app, child, _front, _back) = focused_two_tabs();
    app.handle_window_focus_changed(child, false);
    app.after_dispatch();
    let tabs = &mut app.registry.windows.get_mut(&child).unwrap().tabs;
    assert!(tabs.mark(0, |marks| marks.bell = true), "the active tab is marked");
    app.handle_window_focus_changed(child, true);
    app.after_dispatch();
    assert!(!app.registry.windows[&child].tabs.tabs()[0].marks.bell, "visited on focus");
}

/// Blocked and error each count as needing the user, listed while reported; left out of the
/// sources, neither is listed and a bell still is.
#[test]
fn blocked_and_error_are_listed_only_while_needs_you_is_a_source() {
    let (mut app, child, _front, back) = focused_two_tabs();
    let listed = |app: &App| app.accessible_inputs(child).unwrap().alerts.tabs;
    feed(&mut app, back, "\x1b]7501;state=error\x07");
    assert_eq!(listed(&app).len(), 1, "error needs you");
    assert!(listed(&app)[0].1.needs_you);
    feed(&mut app, back, "\x1b]7501;state=working\x07");
    assert!(listed(&app).is_empty(), "working does not");
    feed(&mut app, back, "\x1b]7501;state=blocked:kind=permission\x07");
    assert!(listed(&app)[0].1.needs_you, "blocked needs you");
    let window = app.registry.windows.get_mut(&child).unwrap();
    let defaults = window.alert_settings.unwrap();
    window.alert_settings =
        Some(sonicterm_cfg::status_line::AlertsSettings { needs_you: false, ..defaults });
    assert!(listed(&app).is_empty(), "needs_you left out");
    app.registry.windows.get_mut(&child).unwrap().tabs.mark(1, |marks| marks.bell = true);
    let tabs = listed(&app);
    assert!(tabs.len() == 1 && tabs[0].1.bell && !tabs[0].1.needs_you, "the bell still lists");
}

/// The next-alert action wraps to a mark before the active tab, and in another window goes to its
/// first marked tab, not its last.
#[test]
fn next_alert_wraps_here_and_takes_another_windows_first_mark() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let here = app.__test_seed_child_window(&["one", "two", "three"]);
    let _ = app.sync_status_line(std::time::Instant::now());
    app.registry.windows.get_mut(&here).unwrap().tabs.activate(2);
    app.registry.windows.get_mut(&here).unwrap().tabs.mark(0, |marks| marks.bell = true);
    app.activate_next_alert(here);
    assert_eq!(app.registry.windows[&here].tabs.active_index(), 0, "wrapped to tab 1");
    let other = app.__test_seed_child_window(&["a", "b", "c"]);
    let _ = app.sync_status_line(std::time::Instant::now());
    let window = app.registry.windows.get_mut(&other).unwrap();
    window.tabs.activate(0);
    window.tabs.mark(1, |marks| marks.bell = true);
    window.tabs.mark(2, |marks| marks.notify = true);
    app.registry.windows.get_mut(&here).unwrap().tabs.activate(0);
    app.activate_next_alert(here);
    assert_eq!(app.registry.windows[&other].tabs.active_index(), 1, "the first marked tab");
}
