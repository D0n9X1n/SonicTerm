//! Pins DECSET 1004 focus reports to the pane holding keyboard focus: a pane with focus reporting
//! on hears one `CSI O` when it stops holding it and one `CSI I` when it starts, whether a tab
//! switch, a split move, a closed pane or a native window focus edge moved it; a window marked for
//! commands without taking focus moves nothing; a pane without focus reporting hears nothing.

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

/// Closing the focused pane hands focus to the pane that takes over, which hears it gained focus;
/// the closing pane, though it asked for reports, is hung up without one.
#[test]
fn closing_the_focused_pane_reports_focus_in_to_its_successor() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let child = app.__test_seed_child_window(&["split"]);
    let first = app.registry.windows[&child].tab_states[0].active_pane;
    assert!(app.__test_child_split_active_right(child));
    let closing = app.registry.windows[&child].tab_states[0].active_pane;
    report_focus(&app, first);
    report_focus(&app, closing);
    app.handle_window_focus_changed(child, true);
    app.after_dispatch();
    let _ = app.__test_drain_pty_writes();
    assert!(app.__test_invoke_close_active_pane_in_child(child));
    app.after_dispatch();
    assert_eq!(reports(&app), vec![(first, "in")], "the closed pane is not written to");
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

/// A pane that turns focus reporting on while it already holds focus hears nothing until its next
/// edge: an ordinary event in between reports nothing, and the next blur reports one `CSI O`.
#[test]
fn a_late_opt_in_reports_only_the_next_edge() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let child = app.__test_seed_child_window(&["only"]);
    let pane = app.registry.windows[&child].tab_states[0].active_pane;
    app.handle_window_focus_changed(child, true);
    app.after_dispatch();
    report_focus(&app, pane);
    app.after_dispatch();
    assert_eq!(reports(&app), vec![], "turning reports on is not an edge");
    app.handle_window_focus_changed(child, false);
    assert_eq!(reports(&app), vec![(pane, "out")]);
}

/// When the new window's focus arrives before the old window's blur, the pane that lost focus
/// still hears it first, and the late blur adds nothing.
#[test]
fn focus_moving_between_windows_reports_the_loss_first_in_either_event_order() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let first = app.__test_seed_child_window(&["first"]);
    let second = app.__test_seed_child_window(&["second"]);
    let first_pane = app.registry.windows[&first].tab_states[0].active_pane;
    let second_pane = app.registry.windows[&second].tab_states[0].active_pane;
    report_focus(&app, first_pane);
    report_focus(&app, second_pane);
    app.handle_window_focus_changed(first, true);
    let _ = app.__test_drain_pty_writes();
    app.handle_window_focus_changed(second, true);
    app.handle_window_focus_changed(first, false);
    app.after_dispatch();
    assert_eq!(reports(&app), vec![(first_pane, "out"), (second_pane, "in")]);
}

/// A window recorded for commands without taking keyboard focus, as the About and Memory Usage
/// windows are when asked to come forward, moves no report: the pane that kept focus hears nothing.
#[test]
fn a_window_marked_frontmost_without_focus_moves_no_report() {
    let (mut app, child, _front, _back) = two_focused_tabs();
    let other = app.__test_seed_child_window(&["other"]);
    app.registry.frontmost_window = Some(other);
    app.after_dispatch();
    app.acknowledge_focused_status_in(child);
    assert_eq!(reports(&app), vec![]);
}

/// Focus that moves to another SonicTerm window before the old window's blur releases the old
/// window's held button first, so its program sees the release while it still has focus, and the
/// late blur releases nothing twice.
#[test]
fn a_held_button_is_released_before_a_cross_window_focus_loss() {
    use crate::app::{window_event::begin_pointer_gesture, PointerCell};
    let pointer_cell = |pane_id, row, col| PointerCell { pane_id, row, col, pixel: (0, 0) };
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let first = app.__test_seed_child_window(&["first"]);
    let second = app.__test_seed_child_window(&["second"]);
    let first_pane = app.registry.windows[&first].tab_states[0].active_pane;
    let second_pane = app.registry.windows[&second].tab_states[0].active_pane;
    report_focus(&app, first_pane);
    report_focus(&app, second_pane);
    app.handle_window_focus_changed(first, true);
    app.registry.windows.get_mut(&first).unwrap().pointer_gesture = begin_pointer_gesture(
        pointer_cell(first_pane, 2, 3),
        sonicterm_vt::vt::MouseTracking::ButtonMotion,
        sonicterm_vt::vt::MouseFormat::Sgr,
        false,
        winit::keyboard::ModifiersState::empty(),
        false,
    );
    let _ = app.__test_drain_pty_writes();
    app.handle_window_focus_changed(second, true);
    app.handle_window_focus_changed(first, false);
    assert_eq!(
        app.__test_drain_pty_writes(),
        vec![
            (first_pane, b"\x1b[<0;4;3m".to_vec()),
            (first_pane, b"\x1b[O".to_vec()),
            (second_pane, b"\x1b[I".to_vec()),
        ]
    );
}

/// A keyboard window that closes without a blur is forgotten at the next settle, so a window
/// created later is not taken as focused until the platform reports it.
#[test]
fn a_closed_keyboard_window_is_forgotten() {
    let (mut app, child, _front, _back) = two_focused_tabs();
    let _ = app.registry.remove_window(child);
    app.after_dispatch();
    assert_eq!(app.focus_report_keyboard_window(), None);
}

/// A tab moved to a new window is settled at each event, as production dispatches them: after the
/// move the source's remaining pane holds focus, a new window's first blur moves nothing, and the
/// destination's focus hands it back to the moved pane.
#[test]
fn a_tab_moved_to_a_new_window_reports_at_each_event() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let source = app.__test_seed_child_window(&["moving", "staying"]);
    let target = app.__test_seed_child_window(&["resident"]);
    let moving = app.registry.windows[&source].tab_states[0].active_pane;
    let staying = app.registry.windows[&source].tab_states[1].active_pane;
    report_focus(&app, moving);
    report_focus(&app, staying);
    app.registry.windows.get_mut(&source).unwrap().tabs.activate(0);
    app.handle_window_focus_changed(source, true);
    app.after_dispatch();
    let _ = app.__test_drain_pty_writes();
    let viewport = sonicterm_ui::pane::Rect::new(0.0, 0.0, 400.0, 200.0);
    assert!(app.__test_set_child_pane_viewport(target, viewport, 10.0, 10.0));
    app.transfer_tab(Some(source), 0, Some(target), 1).expect("the tab moves");
    app.registry.windows.get_mut(&target).unwrap().tabs.activate(1);
    app.after_dispatch();
    assert_eq!(reports(&app), vec![(moving, "out"), (staying, "in")]);
    // A new window's initial blur, before it ever had focus, moves nothing.
    app.handle_window_focus_changed(target, false);
    app.after_dispatch();
    assert_eq!(reports(&app), vec![]);
    app.handle_window_focus_changed(target, true);
    app.handle_window_focus_changed(source, false);
    app.after_dispatch();
    assert_eq!(reports(&app), vec![(staying, "out"), (moving, "in")]);
}

/// Focus that moves to another SonicTerm window before the old window's blur releases the old
/// window's held native (Win32 input mode) key first, as its blur does, so its program sees the
/// key-up before `CSI O`, and the late blur sends nothing twice.
#[cfg(windows)]
#[test]
fn a_held_native_key_is_released_before_a_cross_window_focus_loss() {
    use crate::app::keyboard_protocol::HeldKey;
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let first = app.__test_seed_child_window(&["first"]);
    let second = app.__test_seed_child_window(&["second"]);
    let first_pane = app.registry.windows[&first].tab_states[0].active_pane;
    let second_pane = app.registry.windows[&second].tab_states[0].active_pane;
    report_focus(&app, first_pane);
    report_focus(&app, second_pane);
    app.__test_advance_child_pane_parser(first, first_pane, b"\x1b[?9001h");
    app.handle_window_focus_changed(first, true);
    let epoch = app.registry.pane(first_pane).unwrap().parser.lock().keyboard_protocol_epoch();
    app.registry.windows.get_mut(&first).unwrap().pty_pressed_keys.insert(
        winit::keyboard::PhysicalKey::Code(winit::keyboard::KeyCode::KeyA),
        std::collections::BTreeMap::from([(
            first_pane,
            HeldKey::Win32 { epoch, virtual_key: 65, scan_code: 30, control_key_state: 16 },
        )]),
    );
    let _ = app.__test_drain_pty_writes();
    app.handle_window_focus_changed(second, true);
    app.handle_window_focus_changed(first, false);
    assert_eq!(
        app.__test_drain_pty_writes(),
        vec![
            (first_pane, b"\x1b[65;30;0;0;0;1_".to_vec()),
            (first_pane, b"\x1b[O".to_vec()),
            (second_pane, b"\x1b[I".to_vec()),
        ]
    );
}
