//! Which keys ask their window for a frame. A key sent to a program waits for its echo.

use super::*;
use crate::app::{
    keyboard_protocol::{HeldKey, KeyRoutes},
    window_state::window_redraw_requests_for,
};
use sonicterm_cfg::{config::Config, keymap::Keymap, theme::Theme};
use sonicterm_ui::selection::Selection;
use winit::keyboard::{KeyCode, PhysicalKey, SmolStr};

const KEY_A: PhysicalKey = PhysicalKey::Code(KeyCode::KeyA);

fn owners() -> (App, [WindowId; 2]) {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child"]);
    (app, [main, child])
}

fn active_pane(app: &App, owner: WindowId) -> u64 {
    let window = &app.registry.windows[&owner];
    window.tab_states[window.tabs.active_index()].active_pane
}

/// An accepted press needs a frame only when it changed the window: it cleared a selection, or Enter
/// left history. A plain key, a key typed while scrolled back and a modifier change nothing; a
/// refused press keeps the view and still asks, so its notice is drawn.
#[test]
fn an_accepted_press_needs_a_frame_only_for_a_change_of_its_window() {
    let letter = Key::Character(SmolStr::new("a"));
    let enter = Key::Named(NamedKey::Enter);
    let shift = Key::Named(NamedKey::Shift);
    // (key, modifiers, accepted, selection, scrolled back), then whether a frame is needed.
    let cases = [
        (&letter, ModifiersState::empty(), true, false, false, false),
        (&letter, ModifiersState::empty(), true, true, false, true),
        (&letter, ModifiersState::empty(), true, false, true, false),
        (&enter, ModifiersState::empty(), true, false, false, false),
        (&enter, ModifiersState::empty(), true, false, true, true),
        (&enter, ModifiersState::SHIFT, true, false, true, false),
        (&shift, ModifiersState::empty(), true, true, false, false),
        (&letter, ModifiersState::empty(), false, true, true, true),
    ];
    let (mut app, windows) = owners();
    for owner in windows {
        let pane_id = active_pane(&app, owner);
        for (case, (key, modifiers, accepted, selected, scrolled, needed)) in
            cases.into_iter().enumerate()
        {
            let window = app.registry.windows.get_mut(&owner).unwrap();
            window.set_selection(selected.then(|| Selection::new(0, 0)));
            let pane = window.panes.get_mut(&pane_id).unwrap();
            pane.release_viewport();
            if scrolled {
                let mut parser = pane.parser.lock();
                for _ in 0..200 {
                    parser.advance(b"line\r\n");
                }
                drop(parser);
                pane.pin_viewport_top(Some(3));
            }
            let routes = if accepted {
                KeyRoutes::from_iter([(pane_id, HeldKey::Legacy)])
            } else {
                KeyRoutes::default()
            };
            let window = &app.registry.windows[&owner];
            let key_before = window.panes[&pane_id].display_key();
            let needs = app.settle_terminal_press(owner, pane_id, (KEY_A, key), modifiers, routes);
            assert_eq!(needs, needed, "case {case}");
            let window = &app.registry.windows[&owner];
            let kept = selected && (!accepted || *key == shift);
            assert_eq!(window.selection.is_some(), kept, "case {case}");
            // A replaced view costs a frame of its own, so only the Enter that left history has one.
            let replaced = window.panes[&pane_id].display_key() != key_before;
            assert_eq!(replaced, *key == enter && needed, "case {case}");
        }
    }
}

/// A modifier alone changes nothing on screen unless it lights a hovered target, so it must not
/// start a new software frame period just before the letter it is held for.
#[test]
fn a_modifier_change_without_a_hovered_target_asks_for_no_frame() {
    let (mut app, windows) = owners();
    for owner in windows {
        let before = window_redraw_requests_for(&app.registry.windows[&owner]);
        for modifiers in [ModifiersState::SHIFT, ModifiersState::empty()] {
            app.handle_window_modifiers_changed(owner, modifiers);
            assert_eq!(app.registry.windows[&owner].modifiers, modifiers);
        }
        assert_eq!(window_redraw_requests_for(&app.registry.windows[&owner]), before);
    }
}

/// Enter is new input, so it takes the view back from a scrollbar thumb held at the live tail.
#[test]
fn enter_at_the_tail_still_overrides_a_held_thumb() {
    use crate::app::scrollbar_input::ThumbBinding;
    let (mut app, [owner, _]) = owners();
    let pane_id = active_pane(&app, owner);
    let enter = Key::Named(NamedKey::Enter);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    assert!(window.panes[&pane_id].follows_tail());
    let binding =
        ThumbBinding::capture(window, pane_id, window.panes[&pane_id].parser.lock().grid());
    window.thumb_binding = binding;
    assert!(window.thumb_binding.is_some());
    let writes = window.panes[&pane_id].viewport_anchor.write_generation();
    let routes = KeyRoutes::from_iter([(pane_id, HeldKey::Legacy)]);
    app.settle_terminal_press(owner, pane_id, (KEY_A, &enter), ModifiersState::empty(), routes);
    let pane = &app.registry.windows[&owner].panes[&pane_id];
    assert!(pane.viewport_anchor.write_generation() > writes);
}

/// A thumb held in another pane is none of Enter's business: the active pane keeps its view.
#[test]
fn enter_at_the_tail_ignores_the_thumb_of_another_pane() {
    use crate::app::scrollbar_input::ThumbBinding;
    let (mut app, [_, owner]) = owners();
    assert!(app.__test_child_split_active_right(owner));
    let pane_id = active_pane(&app, owner);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let sibling = *window.panes.keys().find(|id| **id != pane_id).unwrap();
    let binding =
        ThumbBinding::capture(window, sibling, window.panes[&sibling].parser.lock().grid());
    window.thumb_binding = binding;
    let key = window.panes[&pane_id].display_key();
    let enter = Key::Named(NamedKey::Enter);
    let routes = KeyRoutes::from_iter([(pane_id, HeldKey::Legacy)]);
    let empty = ModifiersState::empty();
    assert!(!app.settle_terminal_press(owner, pane_id, (KEY_A, &enter), empty, routes));
    assert_eq!(app.registry.windows[&owner].panes[&pane_id].display_key(), key);
}

/// Settle every marked cause of `owner`, as a presented frame does.
fn present(app: &mut App, owner: WindowId) {
    let now = std::time::Instant::now();
    let snapshot = app.snapshot_window_redraw_at(owner, now).unwrap();
    app.finish_window_redraw(owner, &snapshot, crate::app::redraw::FrameSettlement::Presented, now);
}

/// Input that shows nothing asks for no frame and owes none, so an idle window may still give its
/// image atlas back, yet it stays pending for the echo's immediate frame. Input that asks is owed
/// one, and later quiet input does not take that back.
#[test]
fn input_that_shows_nothing_leaves_no_frame_owed() {
    use winit::event::{Ime, WindowEvent};
    let shift = || WindowEvent::ModifiersChanged(ModifiersState::SHIFT.into());
    let moved = || WindowEvent::CursorMoved {
        device_id: winit::event::DeviceId::dummy(),
        position: (3.0, 4.0).into(),
    };
    let commit = || WindowEvent::Ime(Ime::Commit("a".into()));
    let preedit = || WindowEvent::Ime(Ime::Preedit("n".into(), None));
    let (mut app, windows) = owners();
    for owner in windows {
        // Each follows the one before with no frame between, so none may leave a debt behind.
        present(&mut app, owner);
        for quiet in [moved(), shift(), commit()] {
            app.do_window_event(None, owner, quiet);
            let window = &app.registry.windows[&owner];
            assert!(window.redraw.input_pending() && !window.redraw.frame_owed());
            assert!(window.image_atlas_release_collectable());
        }
        app.do_window_event(None, owner, preedit());
        app.do_window_event(None, owner, shift());
        assert!(app.registry.windows[&owner].redraw.frame_owed(), "the preedit is not drawn yet");
        present(&mut app, owner);
        assert!(!app.registry.windows[&owner].redraw.has_pending());
    }
}

/// Native key events through the window's dispatcher: pressing, holding and releasing a letter sent
/// to a program each wait for the echo, and a bare Shift changes nothing. The first press after a
/// selection was made clears it, so that one is drawn.
#[cfg(windows)]
#[test]
fn native_keys_sent_to_a_program_wait_for_their_echo() {
    use super::window_keyboard_tests::native_key_downs;
    use crate::app::{
        mod_tests::{input_test_app, PtySubmissions},
        pty_test_support::isolated,
    };
    use winit::event::ElementState;
    if isolated() {
        return;
    }
    // The letter is posted last: Windows queues its character behind the messages already posted,
    // and winit pairs a key only with the character that directly follows it.
    let mut keys = native_key_downs(&[(0x10, 1 | (0x2a << 16)), (0x41, 1 | (0x1e << 16))]);
    let mut letter = keys.pop().unwrap();
    let mut shift = keys.pop().unwrap();
    assert_eq!(shift.logical_key, Key::Named(NamedKey::Shift));
    let (mut app, owner, pane_id) = input_test_app();
    app.registry.frontmost_window = Some(owner);
    let submitted = PtySubmissions::start();
    let asks_of = |app: &mut App, owner: WindowId, key: &winit::event::KeyEvent| {
        let before = window_redraw_requests_for(&app.registry.windows[&owner]);
        let _dispatch = app.frame_dispatch_scope();
        let device_id = winit::event::DeviceId::dummy();
        let event = key.clone();
        app.do_window_event(
            None,
            owner,
            winit::event::WindowEvent::KeyboardInput { device_id, event, is_synthetic: false },
        );
        window_redraw_requests_for(&app.registry.windows[&owner]) - before
    };
    let typed = || vec![(pane_id, b"a".to_vec())];
    for (state, repeat, sent) in [
        (ElementState::Pressed, false, typed()),
        (ElementState::Pressed, true, typed()),
        (ElementState::Released, false, Vec::new()),
    ] {
        app.wait_for_input_queues();
        (letter.state, letter.repeat) = (state, repeat);
        assert_eq!(asks_of(&mut app, owner, &letter), 0, "{letter:?}");
        assert_eq!(submitted.take(), sent, "{letter:?}");
        (shift.state, shift.repeat) = (state, repeat);
        assert_eq!(asks_of(&mut app, owner, &shift), 0, "{shift:?}");
        assert!(submitted.take().is_empty(), "a bare modifier sends nothing");
    }
    app.wait_for_input_queues();
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.set_selection(Some(Selection::new(0, 0)));
    (letter.state, letter.repeat) = (ElementState::Pressed, false);
    assert_eq!(asks_of(&mut app, owner, &letter), 1, "the selection is cleared");
    assert_eq!(submitted.take(), typed());
}
