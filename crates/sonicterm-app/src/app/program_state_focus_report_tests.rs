//! Pins DECSET 1004 focus reports to the focused pane: a pane with focus reporting on hears one
//! `CSI O` when it stops being the focused pane of the focused window and one `CSI I` when it
//! becomes it, whether a tab switch, a split move, a closed pane or a window focus edge moved
//! focus; a pane without focus reporting hears nothing.

use sonicterm_cfg::config::Config;
use sonicterm_cfg::keymap::{Direction, Keymap};
use sonicterm_cfg::theme::Theme;
use winit::window::WindowId;

use super::*;

/// Turn DECSET 1004 focus reporting on in `pane_id`, as a program does.
fn report_focus(app: &App, pane_id: u64) {
    let pane = app.registry.pane(pane_id).expect("live pane");
    pane.parser.lock().advance(b"\x1b[?1004h");
}

/// The focus reports written so far, as `(pane, bytes)`, oldest first; other writes are dropped.
fn reports(app: &App) -> Vec<(u64, &'static str)> {
    app.__test_drain_pty_writes()
        .into_iter()
        .filter_map(|(pane_id, bytes)| match bytes.as_slice() {
            b"\x1b[I" => Some((pane_id, "in")),
            b"\x1b[O" => Some((pane_id, "out")),
            _ => None,
        })
        .collect()
}

/// A child window of two tabs with tab 0 active and focused, both panes reporting focus, and the
/// reports of getting there drained.
fn two_focused_tabs() -> (App, WindowId, u64, u64) {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let child = app.__test_seed_child_window(&["front", "back"]);
    let panes: Vec<u64> =
        app.registry.windows[&child].tab_states.iter().map(|tab| tab.active_pane).collect();
    report_focus(&app, panes[0]);
    report_focus(&app, panes[1]);
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(0);
    app.handle_window_focus_changed(child, true);
    app.after_dispatch();
    let _ = app.__test_drain_pty_writes();
    (app, child, panes[0], panes[1])
}

/// A tab switch in the focused window tells the pane that lost focus, then the one that gained it,
/// once each; switching back reverses it.
#[test]
fn a_tab_switch_reports_focus_out_then_in() {
    let (mut app, child, front, back) = two_focused_tabs();
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(1);
    app.after_dispatch();
    assert_eq!(reports(&app), vec![(front, "out"), (back, "in")]);
    app.after_dispatch();
    assert_eq!(reports(&app), vec![], "an unchanged focus reports nothing");
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(0);
    app.after_dispatch();
    assert_eq!(reports(&app), vec![(back, "out"), (front, "in")]);
}

/// A pane that never turned focus reporting on hears nothing when focus moves to or from it.
#[test]
fn a_pane_without_focus_reporting_hears_nothing() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let child = app.__test_seed_child_window(&["front", "back"]);
    let back = app.registry.windows[&child].tab_states[1].active_pane;
    report_focus(&app, back);
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(0);
    app.handle_window_focus_changed(child, true);
    app.after_dispatch();
    let _ = app.__test_drain_pty_writes();
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(1);
    app.after_dispatch();
    assert_eq!(reports(&app), vec![(back, "in")], "only the reporting pane hears its edge");
}

/// Moving between the splits of one tab through the keymap's pane-focus path reports each edge.
#[test]
fn a_split_move_reports_focus_out_then_in() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let child = app.__test_seed_child_window(&["split"]);
    let first = app.registry.windows[&child].tab_states[0].active_pane;
    assert!(app.__test_child_split_active_right(child));
    let second = app.registry.windows[&child].tab_states[0].active_pane;
    report_focus(&app, first);
    report_focus(&app, second);
    app.handle_window_focus_changed(child, true);
    app.after_dispatch();
    let _ = app.__test_drain_pty_writes();
    assert!(app.__test_invoke_focus_pane_dir_in_child(child, Direction::Left));
    app.after_dispatch();
    assert_eq!(reports(&app), vec![(second, "out"), (first, "in")]);
}

/// Closing the focused pane hands focus to the pane that takes over, which hears it gained focus.
#[test]
fn closing_the_focused_pane_reports_focus_in_to_its_successor() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let child = app.__test_seed_child_window(&["split"]);
    let first = app.registry.windows[&child].tab_states[0].active_pane;
    assert!(app.__test_child_split_active_right(child));
    report_focus(&app, first);
    app.handle_window_focus_changed(child, true);
    app.after_dispatch();
    let _ = app.__test_drain_pty_writes();
    assert!(app.__test_invoke_close_active_pane_in_child(child));
    app.after_dispatch();
    assert_eq!(reports(&app), vec![(first, "in")]);
}

/// A window focus edge reports once to the focused pane, as before: blur sends one `CSI O`, focus
/// one `CSI I`, and the settle that follows each edge adds nothing.
#[test]
fn a_window_focus_edge_reports_once() {
    let (mut app, child, front, _) = two_focused_tabs();
    app.handle_window_focus_changed(child, false);
    app.after_dispatch();
    assert_eq!(reports(&app), vec![(front, "out")]);
    app.handle_window_focus_changed(child, true);
    app.after_dispatch();
    assert_eq!(reports(&app), vec![(front, "in")]);
}

/// While the window is not focused no pane has focus, so a tab switch there reports nothing; the
/// pane active when the window regains focus hears it.
#[test]
fn a_switch_in_an_unfocused_window_reports_nothing_until_focus() {
    let (mut app, child, _front, back) = two_focused_tabs();
    app.handle_window_focus_changed(child, false);
    app.after_dispatch();
    let _ = app.__test_drain_pty_writes();
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(1);
    app.after_dispatch();
    assert_eq!(reports(&app), vec![]);
    app.handle_window_focus_changed(child, true);
    app.after_dispatch();
    assert_eq!(reports(&app), vec![(back, "in")]);
}

/// A focused pane moved into another window that becomes focused with it, as a tear-out does,
/// keeps its focus throughout, so the move alone reports nothing.
#[test]
fn a_focused_pane_moved_to_another_window_reports_nothing() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let source = app.__test_seed_child_window(&["moving", "staying"]);
    let target = app.__test_seed_child_window(&["resident"]);
    let moving = app.registry.windows[&source].tab_states[0].active_pane;
    report_focus(&app, moving);
    app.registry.windows.get_mut(&source).unwrap().tabs.activate(0);
    app.handle_window_focus_changed(source, true);
    app.after_dispatch();
    let _ = app.__test_drain_pty_writes();
    // A destination needs presentation geometry before it accepts a tab.
    let viewport = sonicterm_ui::pane::Rect::new(0.0, 0.0, 400.0, 200.0);
    assert!(app.__test_set_child_pane_viewport(target, viewport, 10.0, 10.0));
    app.transfer_tab(Some(source), 0, Some(target), 1).expect("the tab moves");
    app.registry.windows.get_mut(&target).unwrap().tabs.activate(1);
    // The destination gains focus before the source's blur arrives, as a tear-out's windows do.
    app.handle_window_focus_changed(target, true);
    app.handle_window_focus_changed(source, false);
    app.after_dispatch();
    assert_eq!(reports(&app), vec![], "the pane held focus the whole time");
}
