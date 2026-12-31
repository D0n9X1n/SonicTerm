//! The tab close icon through the real window dispatcher: what a press arms, what a release closes,
//! and everything that disarms it, in every window role.

use super::*;
use crate::app::WindowRole;
use sonicterm_cfg::keymap::Action;
use sonicterm_cfg::{config::Config, keymap::Keymap, theme::Theme};
use sonicterm_ui::{pane::Rect, tabs::TabId};
use winit::{
    dpi::PhysicalPosition,
    event::{DeviceId, ElementState, MouseButton, WindowEvent},
    keyboard::{Key, NamedKey},
};

/// The pane viewport of every window here; its headless bar is the 40 px band right under it.
const VIEWPORT: Rect = Rect { x: 0.0, y: 0.0, w: 800.0, h: 240.0 };
/// A point over the pane.
const ON_PANE: (f32, f32) = (300.0, 100.0);

/// An app with a main window and, with `in_child`, a torn-out one, whose window under test holds
/// one tab per title, the last one active. Every pane tracks all pointer motion, so whatever
/// reaches a pane is in the write log.
fn app_window(in_child: bool, titles: &[&str]) -> (App, WindowId) {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.testing.test_running_programs = Some(Default::default());
    let window = if in_child {
        app.__test_seed_tab("main");
        app.__test_seed_child_window(titles)
    } else {
        for title in titles {
            app.__test_seed_tab(title);
        }
        app.registry.main_window_id.unwrap()
    };
    show(&mut app, window);
    app.registry.set_frontmost(Some(window));
    for pane in app.registry.windows[&window].panes.values() {
        let mut parser = pane.parser.lock();
        parser.advance(b"\x1b[?1003h\x1b[?1006h");
        pane.__test_publish_input_modes(&parser);
    }
    app.__test_enable_pty_write_log();
    (app, window)
}

/// Give `window` a headless viewport, and so a bar.
fn show(app: &mut App, window: WindowId) {
    if app.registry.main_window_id == Some(window) {
        assert!(app.__test_set_main_pane_viewport(VIEWPORT, 10.0, 10.0));
    } else {
        assert!(app.__test_set_child_pane_viewport(window, VIEWPORT, 10.0, 10.0));
    }
}

fn move_to(app: &mut App, window: WindowId, point: (f32, f32)) {
    let position = PhysicalPosition::new(f64::from(point.0), f64::from(point.1));
    let device_id = DeviceId::dummy();
    app.do_window_event(None, window, WindowEvent::CursorMoved { device_id, position });
}

fn button(app: &mut App, window: WindowId, state: ElementState) {
    let (device_id, button) = (DeviceId::dummy(), MouseButton::Left);
    app.do_window_event(None, window, WindowEvent::MouseInput { device_id, state, button });
}

fn press_at(app: &mut App, window: WindowId, point: (f32, f32)) {
    move_to(app, window, point);
    button(app, window, ElementState::Pressed);
}

fn release_at(app: &mut App, window: WindowId, point: (f32, f32)) {
    move_to(app, window, point);
    button(app, window, ElementState::Released);
}

/// The center of the close icon of the tab at `index` in `window`'s bar.
fn icon(app: &App, window: WindowId, index: usize) -> (f32, f32) {
    let tabs = &app.registry.windows[&window].tabs;
    let layout =
        TabBarLayout::compute_with_height(tabs, VIEWPORT.w, 40.0).with_top_offset(VIEWPORT.h);
    let rect = layout.tabs[index].close_x_rect;
    (rect.x + rect.w * 0.5, rect.y + rect.h * 0.5)
}

fn ids(app: &App, window: WindowId) -> Vec<TabId> {
    app.registry.windows[&window].tabs.tabs().iter().map(|tab| tab.id).collect()
}

/// A press on a background tab's icon selects nothing, drags nothing and sends nothing, and only
/// the release closes that tab. A press and release on the active tab's icon closes that one.
#[test]
fn a_click_on_the_icon_closes_that_tab_on_release_and_does_nothing_else() {
    for in_child in [false, true] {
        let (mut app, window) = app_window(in_child, &["one", "two", "three"]);
        let before = ids(&app, window);
        let target = icon(&app, window, 0);
        press_at(&mut app, window, target);
        assert_eq!(ids(&app, window), before, "the press closes nothing, child {in_child}");
        let state = &app.registry.windows[&window];
        assert_eq!(state.tabs.active_index(), 2, "and selects nothing");
        assert!(state.pressed_tab.is_none() && state.drag_session.is_none(), "and drags nothing");
        assert!(state.pointer_gesture.is_none() && state.selection.is_none());
        assert!(app.tab_gesture_active(), "every bar holds its tab widths meanwhile");

        release_at(&mut app, window, target);
        assert_eq!(ids(&app, window), before[1..], "the release closes it, child {in_child}");
        assert_eq!(app.registry.windows[&window].tabs.active().unwrap().id, before[2]);
        assert!(!app.tab_gesture_active() && !app.registry.windows[&window].mouse_down);

        let active = icon(&app, window, 1);
        press_at(&mut app, window, active);
        release_at(&mut app, window, active);
        assert_eq!(ids(&app, window), before[1..2]);
        assert!(app.__test_pty_write_log().is_empty(), "no pane saw the pointer");
    }
}

/// Leaving the icon before the release keeps the tab: on the rest of the tab, on another tab's icon,
/// over a pane, or outside the window. The held move and its release reach no pane.
#[test]
fn releasing_away_from_the_icon_closes_nothing() {
    for in_child in [false, true] {
        let (mut app, window) = app_window(in_child, &["one", "two"]);
        let before = ids(&app, window);
        let (target, other) = (icon(&app, window, 0), icon(&app, window, 1));
        for away in [(target.0 - 60.0, target.1), other, ON_PANE, (-5.0, -5.0), (900.0, 700.0)] {
            press_at(&mut app, window, target);
            release_at(&mut app, window, away);
            assert_eq!(ids(&app, window), before, "{away:?}, child {in_child}");
            assert_eq!(app.registry.windows[&window].tabs.active_index(), 1);
            assert!(!app.tab_gesture_active());
            // A second release on the icon belongs to no press.
            release_at(&mut app, window, target);
            assert_eq!(ids(&app, window), before);
        }
        let log = app.__test_pty_write_log();
        assert!(log.iter().all(|(_, bytes)| bytes.starts_with(b"\x1b[<35;")), "{log:?}");
    }
}

/// The release closes the tab that was pressed or nothing. A tab that closed, moved along the bar or
/// left for another window meanwhile leaves its place to a neighbour, which stays.
#[test]
fn a_tab_that_took_the_place_of_the_pressed_one_is_not_closed() {
    for in_child in [false, true] {
        for change in ["closed", "reordered", "transferred"] {
            let (mut app, window) = app_window(in_child, &["one", "two", "three"]);
            let before = ids(&app, window);
            let target = icon(&app, window, 0);
            press_at(&mut app, window, target);
            let left = match change {
                "closed" => {
                    app.close_tab_in_window(window, 0);
                    vec![before[1], before[2]]
                }
                "reordered" => {
                    app.registry.windows.get_mut(&window).unwrap().reorder_tab(0, 2);
                    vec![before[1], before[2], before[0]]
                }
                _ => {
                    let other = app.__test_seed_child_window(&["other"]);
                    show(&mut app, other);
                    app.transfer_tab(Some(window), 0, Some(other), 0).expect("transferred");
                    // The tab keeps its identity, and comes back while the button is still down.
                    app.transfer_tab(Some(other), 0, Some(window), 0).expect("returned");
                    before.clone()
                }
            };
            release_at(&mut app, window, target);
            assert_eq!(ids(&app, window), left, "{change}, child {in_child}");
        }
    }
}

/// Losing focus, hiding the bar and cancelling a drag while the icon is held close nothing, and a
/// later release does not either.
#[test]
fn a_held_icon_is_disarmed_by_focus_loss_a_hidden_bar_and_a_cancelled_drag() {
    for in_child in [false, true] {
        for reason in ["focus", "hidden", "cancelled"] {
            let (mut app, window) = app_window(in_child, &["one", "two"]);
            let before = ids(&app, window);
            let target = icon(&app, window, 0);
            press_at(&mut app, window, target);
            match reason {
                "focus" => app.do_window_event(None, window, WindowEvent::Focused(false)),
                "hidden" => app.toggle_tab_bar(),
                _ => {
                    app.cancel_drag_session();
                }
            }
            assert_eq!(app.tab_gesture_active(), reason == "hidden", "{reason}");
            release_at(&mut app, window, target);
            assert_eq!(ids(&app, window), before, "{reason}, child {in_child}");
            assert!(!app.tab_gesture_active());
        }
    }
}

/// Closing asks first while a program runs. The tab stays through the question, Cancel keeps it, and
/// Apply closes that tab, not the one that is active.
#[test]
fn a_running_program_is_asked_about_before_the_icon_closes_its_tab() {
    for in_child in [false, true] {
        let (mut app, window) = app_window(in_child, &["one", "two"]);
        let before = ids(&app, window);
        let pane = app.registry.windows[&window].tab_states[0].active_pane;
        app.testing.test_running_programs.as_mut().unwrap().insert(pane, "vim".into());
        for answer in [NamedKey::Escape, NamedKey::Enter] {
            let target = icon(&app, window, 0);
            press_at(&mut app, window, target);
            assert!(!app.interaction.command_palette.is_open(), "the press asks nothing");
            release_at(&mut app, window, target);
            assert!(app.interaction.command_palette.is_open(), "the question, child {in_child}");
            assert_eq!(ids(&app, window), before);
            if answer == NamedKey::Enter {
                app.command_palette_handle_logical_key(&Key::Named(NamedKey::ArrowUp));
            }
            app.command_palette_handle_logical_key(&Key::Named(answer));
        }
        assert_eq!(ids(&app, window), before[1..], "child {in_child}");
    }
}

/// How the app stands after a close: which windows are left, whether main is hidden, which window is
/// frontmost, and whether the app quits.
fn outcome(app: &App, main: WindowId, window: WindowId) -> [bool; 5] {
    [
        app.registry.windows.contains_key(&window),
        app.registry.windows[&main].hidden,
        app.registry.frontmost_window == Some(main),
        app.pending_exit,
        app.should_exit(),
    ]
}

/// The icon of the last tab ends its window exactly as the close action does: the main window alone
/// or beside a child, a child, and both report windows, answered at once or through the question.
#[test]
fn closing_the_last_tab_ends_the_window_as_the_close_action_does() {
    for case in ["main", "main beside a child", "child", "about", "memory"] {
        for asks in [false, true] {
            let run = |by_icon: bool| {
                let (mut app, mut window) = app_window(case == "child", &["one"]);
                let main = app.registry.main_window_id.unwrap();
                match case {
                    "main beside a child" => {
                        app.__test_seed_child_window(&["other"]);
                    }
                    "about" => window = app.__test_open_about_window(),
                    "memory" => window = app.__test_open_memory_report_window(),
                    _ => {}
                }
                show(&mut app, window);
                app.registry.set_frontmost(Some(window));
                let pane = app.registry.windows[&window].tab_states[0].active_pane;
                if asks {
                    app.testing.test_running_programs.as_mut().unwrap().insert(pane, "vim".into());
                }
                if by_icon {
                    let target = icon(&app, window, 0);
                    press_at(&mut app, window, target);
                    assert!(app.registry.windows.contains_key(&window), "{case}: not on the press");
                    release_at(&mut app, window, target);
                } else {
                    app.run_action_for_window(&Action::CloseActivePaneOrTab, window);
                }
                let asked = app.interaction.command_palette.is_open();
                assert_eq!(asked, asks && !matches!(case, "about" | "memory"), "{case}");
                if asked {
                    app.command_palette_handle_logical_key(&Key::Named(NamedKey::ArrowUp));
                    app.command_palette_handle_logical_key(&Key::Named(NamedKey::Enter));
                }
                assert!(app.registry.windows.get(&window).is_none_or(|left| left.tabs.is_empty()));
                outcome(&app, main, window)
            };
            assert_eq!(run(true), run(false), "{case}, asks {asks}");
        }
    }
}

/// On a report window the icon arms like anywhere else, and the rest of its tab still starts no drag.
#[test]
fn a_report_window_arms_its_icon_and_never_drags_its_tab() {
    let (mut app, _) = app_window(false, &["one"]);
    let about = app.__test_open_about_window();
    show(&mut app, about);
    assert_eq!(app.registry.windows[&about].role, WindowRole::About);
    let target = icon(&app, about, 0);
    press_at(&mut app, about, (target.0 - 60.0, target.1));
    assert!(!app.tab_gesture_active(), "a report tab is not dragged");
    release_at(&mut app, about, target);
    assert!(app.registry.windows.contains_key(&about), "the press was not on the icon");
    press_at(&mut app, about, target);
    assert!(app.tab_gesture_active());
    release_at(&mut app, about, ON_PANE);
    assert!(app.registry.windows.contains_key(&about));
}

/// Pressing a tab beside its icon still selects it and starts a drag, which a release on the icon
/// finishes as a click: only a press that began on the icon closes.
#[test]
fn a_press_beside_the_icon_still_selects_and_drags_the_tab() {
    for in_child in [false, true] {
        let (mut app, window) = app_window(in_child, &["one", "two"]);
        let before = ids(&app, window);
        let target = icon(&app, window, 0);
        press_at(&mut app, window, (target.0 - 13.0, target.1));
        let state = &app.registry.windows[&window];
        assert_eq!((state.tabs.active_index(), state.pressed_tab), (0, Some(0)));
        assert!(state.drag_session.is_some());
        release_at(&mut app, window, (target.0 - 10.0, target.1));
        assert_eq!(ids(&app, window), before, "child {in_child}");
    }
}

/// Every redraw hands its renderer the held icon right before it draws, the only way the held state
/// reaches a frame, so arming and disarming need no renderer of their own.
#[test]
fn the_shared_redraw_hands_the_held_icon_to_the_renderer() {
    let source = include_str!("frame_projection.rs");
    let held = source.find("renderer.set_held_tab_close(window.pressed_close);").expect("handed");
    assert!(held < source.find(".render_snapshot_releasing(").expect("render call"));
}
