//! IME commits preserve source windows, read-only behavior and caret ownership.

use super::super::window_keyboard_tests::*;
use super::*;

/// IME and clipboard gestures keep source-window ownership while AllTabs skips READONLY receivers and preserves writable peers.
#[cfg(any(windows, unix))]
#[test]
fn real_pty_readonly_ime_paste_source_and_receiver_matrix() {
    use crate::app::{
        mod_tests::{input_test_windows, PtySubmissions},
        pty_test_support::{isolated, phase},
    };
    use sonicterm_cfg::keymap::BroadcastScope;
    use sonicterm_ui::{broadcast::BroadcastState, copy_mode::CopyModeState};
    use std::collections::BTreeSet;
    use winit::event::Ime;
    if isolated() {
        return;
    }
    for source_index in 0..3 {
        for source_readonly in [false, true] {
            for receiver_readonly in [false, true] {
                for ime in [false, true] {
                    let (mut app, windows) = input_test_windows();
                    let (source_window, source) = windows[source_index];
                    let (receiver_window, receiver) = windows[(source_index + 1) % 3];
                    let (_, peer) = windows[(source_index + 2) % 3];
                    app.registry.frontmost_window = Some(receiver_window);
                    app.registry.windows.get_mut(&source_window).unwrap().copy_mode =
                        source_readonly.then(|| CopyModeState::read_only_at((0, 0)));
                    app.registry.windows.get_mut(&receiver_window).unwrap().copy_mode =
                        receiver_readonly.then(|| CopyModeState::read_only_at((0, 0)));
                    app.interaction.broadcast =
                        BroadcastState::On { scope: BroadcastScope::AllTabs, source_pane: source };
                    app.__test_set_memory_clipboard("你好é");
                    app.wait_for_input_queues();
                    let submitted = PtySubmissions::start();
                    phase(source, if ime { "ime-commit" } else { "clipboard-paste" });
                    if ime {
                        app.handle_window_ime(source_window, Ime::Commit("你好é".into()));
                    } else {
                        assert!(
                            app.run_action_for_window(&Action::PasteFromClipboard, source_window)
                        );
                    }
                    let actual = submitted.take();
                    let expected = if source_readonly {
                        BTreeSet::new()
                    } else if receiver_readonly {
                        BTreeSet::from([source, peer])
                    } else {
                        BTreeSet::from([source, receiver, peer])
                    };
                    assert_eq!(actual.iter().map(|(pane, _)| *pane).collect::<BTreeSet<_>>(), expected, "source={source_index} source_readonly={source_readonly} receiver_readonly={receiver_readonly} ime={ime}");
                    assert_eq!(
                        actual.len(),
                        expected.len(),
                        "each destination receives exactly once"
                    );
                    assert!(actual.iter().all(|(_, bytes)| bytes == "你好é".as_bytes()));
                    assert_eq!(app.registry.frontmost_window, Some(receiver_window));
                }
            }
        }
    }
}

#[test]
fn keyboard_owner_precedence_is_source_scoped_for_main_and_child() {
    // Composition and search precede READONLY in both window roles, without borrowing a sibling's owner.
    use super::super::WindowKeyOwner;
    use sonicterm_ui::{copy_mode::CopyModeState, search::SearchState};
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child"]);
    for (owner, other) in [(main, child), (child, main)] {
        app.registry.frontmost_window = Some(other);
        assert_eq!(app.window_key_owner(owner), Some(WindowKeyOwner::Terminal));
        app.registry.windows.get_mut(&owner).unwrap().copy_mode =
            Some(CopyModeState::read_only_at((0, 0)));
        assert_eq!(app.window_key_owner(owner), Some(WindowKeyOwner::Copy));
        app.registry.windows.get_mut(&owner).unwrap().tab_states[0].search =
            Some(SearchState::new());
        assert_eq!(app.window_key_owner(owner), Some(WindowKeyOwner::Search));
        app.registry.windows.get_mut(&owner).unwrap().ime.handle_preedit("ni", None);
        assert_eq!(app.window_key_owner(owner), Some(WindowKeyOwner::Composition));
        app.run_action_for_window(&Action::OpenCommandPalette, owner);
        assert_eq!(app.window_key_owner(owner), Some(WindowKeyOwner::Palette));
        assert_eq!(app.window_key_owner(other), Some(WindowKeyOwner::Terminal));
        assert_eq!(app.registry.frontmost_window, Some(other));
        app.interaction.command_palette.close();
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.ime.cancel();
        window.tab_states[0].search = None;
        window.copy_mode = None;
    }
    assert_eq!(app.window_key_owner(winit::window::WindowId::from(0)), None);
}

#[test]
fn source_focus_cleanup_preserves_peer_state_and_report_destinations() {
    // Blur releases the latched pointer pane before reporting focus on the active pane and leaves peer composition intact.
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main-pointer");
    app.__test_seed_tab("main-active");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child-pointer", "child-active"]);
    for (owner, other) in [(main, child), (child, main)] {
        let active = app.registry.windows[&owner].tab_states[1].active_pane;
        let pointer_pane = app.registry.windows[&owner].tab_states[0].active_pane;
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.tabs.activate(1);
        window.modifiers = ModifiersState::ALT;
        window.ime.handle_preedit("source", None);
        window.mouse_down = true;
        window.test_renderer_focus_marker = Some(true);
        window.pointer_gesture = begin_pointer_gesture(
            pointer_cell(pointer_pane, 2, 3),
            MouseTracking::ButtonMotion,
            sonicterm_vt::vt::MouseFormat::Sgr,
            false,
            ModifiersState::empty(),
            false,
        );
        let pane = &window.panes[&active];
        pane.parser.lock().advance(b"\x1b[?1004h");
        pane.__test_publish_input_modes(&pane.parser.lock());
        app.registry.windows.get_mut(&other).unwrap().ime.handle_preedit("peer", None);
        app.registry.frontmost_window = Some(other);
        app.__test_enable_pty_write_log();

        app.handle_window_focus_changed(owner, false);

        assert_eq!(
            app.__test_drain_pty_writes(),
            vec![(pointer_pane, b"\x1b[<8;4;3m".to_vec()), (active, b"\x1b[O".to_vec())]
        );
        let window = &app.registry.windows[&owner];
        assert!(!window.ime.is_composing());
        assert!(window.pointer_gesture.is_none());
        assert!(!window.mouse_down);
        assert_eq!(window.test_renderer_focus_marker, Some(false));
        assert_eq!(window.modifiers, ModifiersState::ALT);
        assert!(app.registry.windows[&other].ime.is_composing());
        assert_eq!(app.registry.frontmost_window, Some(other));

        app.handle_window_focus_changed(owner, true);
        assert_eq!(app.__test_drain_pty_writes(), vec![(active, b"\x1b[I".to_vec())]);
        assert_eq!(app.registry.frontmost_window, Some(owner));
        assert_eq!(app.registry.windows[&owner].test_renderer_focus_marker, Some(true));
        app.registry.windows.get_mut(&other).unwrap().ime.cancel();
    }
}

/// Focus moves between main and child windows: the newest focused window becomes frontmost, and a
/// late blur of a window that already lost focus leaves the current frontmost window in place.
#[test]
fn late_main_blur_keeps_the_newly_focused_child_frontmost() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child"]);
    app.handle_window_focus_changed(main, true);
    assert_eq!(app.registry.frontmost_window, Some(main));
    app.handle_window_focus_changed(child, true);
    assert_eq!(app.registry.frontmost_window, Some(child));
    app.handle_window_focus_changed(main, false);
    assert_eq!(app.registry.frontmost_window, Some(child));
}

/// Every main-window cursor move is recorded, so the live cursor position ends at the last
/// reported point after a run of moves.
#[test]
fn repeated_main_cursor_moves_keep_the_latest_position() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    for step in 0..20 {
        let position = winit::dpi::PhysicalPosition::new(10.0 + f64::from(step), 15.0);
        app.handle_main_cursor_moved(position);
    }
    assert_eq!(app.main().unwrap().cursor_pos, (29.0, 15.0));
}

#[test]
fn unknown_focus_and_modifiers_never_mutate_main_or_emit_input() {
    // Late events for a removed window cannot cancel main composition, alter modifiers, or write a focus report.
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let removed = app.__test_seed_child_window(&["removed"]);
    app.registry.remove_window(removed);
    app.registry.frontmost_window = Some(main);
    app.registry.windows.get_mut(&main).unwrap().ime.handle_preedit("keep", None);
    app.__test_enable_pty_write_log();
    app.handle_window_focus_changed(removed, false);
    app.handle_window_focus_changed(removed, true);
    app.handle_window_modifiers_changed(removed, ModifiersState::SUPER);
    assert_eq!(app.window_key_owner(removed), None);
    assert_eq!(app.registry.windows[&main].ime.preedit(), "keep");
    assert_eq!(app.registry.windows[&main].modifiers, ModifiersState::empty());
    assert_eq!(app.registry.frontmost_window, Some(main));
    assert!(app.__test_drain_pty_writes().is_empty());
}

#[test]
fn source_modifiers_do_not_follow_frontmost() {
    // Modifier updates belong only to their originating window, including when focus bookkeeping points elsewhere.
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child"]);
    app.registry.frontmost_window = Some(child);
    app.handle_window_modifiers_changed(main, ModifiersState::SUPER);
    assert_eq!(app.registry.windows[&main].modifiers, ModifiersState::SUPER);
    assert_eq!(app.registry.windows[&child].modifiers, ModifiersState::empty());
    app.registry.frontmost_window = Some(main);
    app.handle_window_modifiers_changed(child, ModifiersState::ALT);
    assert_eq!(app.registry.windows[&main].modifiers, ModifiersState::SUPER);
    assert_eq!(app.registry.windows[&child].modifiers, ModifiersState::ALT);
    assert_eq!(app.registry.frontmost_window, Some(main));
}

#[test]
fn copy_navigation_keeps_unicode_and_missing_source_state() {
    // Shared copy navigation preserves Unicode extraction and restores its state when a tab or pane is temporarily absent.
    use sonicterm_ui::copy_mode::CopyModeState;
    use winit::keyboard::{Key, NamedKey};
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child"]);
    for (owner, other) in [(main, child), (child, main)] {
        app.__test_set_memory_clipboard("unchanged");
        let pane_id = app.registry.windows[&owner].tab_states[0].active_pane;
        app.registry.windows[&owner].panes[&pane_id].parser.lock().advance("é你".as_bytes());
        let mut copy = CopyModeState::new_at((0, 0));
        copy.start_select();
        copy.cursor = (2, 0);
        app.registry.windows.get_mut(&owner).unwrap().copy_mode = Some(copy.clone());
        app.registry.frontmost_window = Some(other);
        app.handle_window_copy_key(owner, &Key::Named(NamedKey::Enter));
        assert_eq!(app.__test_memory_clipboard().as_deref(), Some("é你"));
        assert!(app.registry.windows[&owner].copy_mode.is_none());
        assert_eq!(app.registry.frontmost_window, Some(other));

        app.registry.windows.get_mut(&owner).unwrap().copy_mode = Some(copy.clone());
        let tabs = std::mem::take(&mut app.registry.windows.get_mut(&owner).unwrap().tab_states);
        app.handle_window_copy_key(owner, &Key::Named(NamedKey::ArrowLeft));
        assert_eq!(app.registry.windows[&owner].copy_mode.as_ref(), Some(&copy));
        app.registry.windows.get_mut(&owner).unwrap().tab_states = tabs;
        let pane =
            app.registry.windows.get_mut(&owner).unwrap().panes.remove_for_test(&pane_id).unwrap();
        app.handle_window_copy_key(owner, &Key::Named(NamedKey::ArrowLeft));
        assert_eq!(app.registry.windows[&owner].copy_mode.as_ref(), Some(&copy));
        app.registry.windows.get_mut(&owner).unwrap().panes.insert_for_test(pane_id, pane);
    }
}

#[test]
fn copy_quick_select_owns_hints_before_safe_bindings() {
    // A quick-select label remains local even when the same key is bound to a READONLY-safe action.
    use sonicterm_ui::copy_mode::{CopyModeState, QuickSelectHint, QuickSelectState};
    use winit::keyboard::Key;
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child"]);
    app.keymap.bindings.push(sonicterm_cfg::keymap::Binding {
        keys: "f".into(),
        action: sonicterm_cfg::keymap::ActionWrapper(Action::OpenSearch),
    });
    for owner in [main, child] {
        app.__test_set_memory_clipboard("unchanged");
        let mut copy = CopyModeState::new_at((0, 0));
        copy.quick_select = Some(QuickSelectState {
            hints: vec![QuickSelectHint {
                hint: "f".into(),
                row: 0,
                col_start: 0,
                col_end: 3,
                text: "hint".into(),
            }],
            typed: String::new(),
            scrollback_evicted: 0,
        });
        app.registry.windows.get_mut(&owner).unwrap().copy_mode = Some(copy);
        assert!(!app.copy_mode_allows_keymap(owner));
        app.handle_window_copy_key(owner, &Key::Character("f".into()));
        assert_eq!(app.__test_memory_clipboard().as_deref(), Some("hint"));
        assert!(app.registry.windows[&owner].copy_mode.is_none());
        app.registry.windows.get_mut(&owner).unwrap().copy_mode =
            Some(CopyModeState::read_only_at((0, 0)));
        assert!(app.copy_mode_allows_keymap(owner));
        app.registry.windows.get_mut(&owner).unwrap().copy_mode =
            Some(CopyModeState::new_at((0, 0)));
        assert!(app.copy_mode_allows_keymap(owner));
    }
}

#[test]
fn window_ime_commit_keeps_its_source_through_focus_changes() {
    // Main, child, and sibling composition must never follow the frontmost window or leak preedit bytes.
    use winit::event::Ime;
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child"]);
    let sibling = app.__test_seed_child_window(&["sibling"]);
    for (owner, other) in [(main, child), (child, main), (sibling, child)] {
        let pane = app.registry.windows[&owner].tab_states[0].active_pane;
        app.registry.frontmost_window = Some(other);
        app.__test_enable_pty_write_log();
        app.handle_window_ime(owner, Ime::Enabled);
        app.handle_window_ime(owner, Ime::Preedit("ni".into(), Some((0, 2))));
        assert_eq!(app.registry.windows[&owner].ime.preedit(), "ni");
        assert_eq!(app.registry.windows[&owner].ime.cursor(), Some((0, 2)));
        assert!(app.registry.windows[&owner].ime.is_composing());
        assert!(!app.registry.windows[&other].ime.is_composing());
        assert!(app.__test_drain_pty_writes().is_empty());
        app.handle_window_ime(owner, Ime::Commit("你好é".into()));
        assert_eq!(app.__test_drain_pty_writes(), vec![(pane, "你好é".as_bytes().to_vec())]);
        assert!(!app.registry.windows[&owner].ime.is_composing());
        assert!(app.registry.windows.get_mut(&owner).unwrap().ime.take_commits().is_empty());
        app.handle_window_ime(owner, Ime::Commit(String::new()));
        app.handle_window_ime(owner, Ime::Preedit("discard".into(), None));
        app.handle_window_ime(owner, Ime::Disabled);
        assert!(app.registry.windows[&owner].ime.preedit().is_empty());
        assert!(!app.registry.windows[&owner].ime.is_composing());
        assert!(app.__test_drain_pty_writes().is_empty());
        assert_eq!(app.registry.frontmost_window, Some(other));
    }
}

#[test]
fn window_ime_ignores_other_window_search_and_readonly_state() {
    // A sibling's input owner cannot swallow a terminal commit in either routing direction.
    use sonicterm_ui::{copy_mode::CopyModeState, search::SearchState};
    use winit::event::Ime;
    for owner_is_child in [false, true] {
        for other_has_search in [false, true] {
            let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
            app.__test_seed_tab("main");
            let main = app.registry.main_window_id.unwrap();
            let child = app.__test_seed_child_window(&["child"]);
            let (owner, other) = if owner_is_child { (child, main) } else { (main, child) };
            let pane = app.registry.windows[&owner].tab_states[0].active_pane;
            let other_window = app.registry.windows.get_mut(&other).unwrap();
            if other_has_search {
                other_window.tab_states[0].search = Some(SearchState::new());
            } else {
                other_window.copy_mode = Some(CopyModeState::read_only_at((0, 0)));
            }
            app.registry.frontmost_window = Some(other);
            app.__test_enable_pty_write_log();
            app.handle_window_ime(owner, Ime::Commit("source".into()));
            assert_eq!(app.__test_drain_pty_writes(), vec![(pane, b"source".to_vec())]);
            assert_eq!(app.registry.frontmost_window, Some(other));
            if other_has_search {
                assert!(app.registry.windows[&other].tab_states[0]
                    .search
                    .as_ref()
                    .unwrap()
                    .query
                    .is_empty());
            }
        }
    }
}

#[test]
fn window_ime_overlay_owners_take_precedence_over_readonly_and_broadcast() {
    // Palette precedes search; search precedes READONLY; none of these commits may reach any PTY.
    use sonicterm_cfg::keymap::BroadcastScope;
    use sonicterm_ui::{broadcast::BroadcastState, copy_mode::CopyModeState, search::SearchState};
    use winit::event::Ime;
    for owner_is_child in [false, true] {
        for owner_kind in ["palette", "search", "readonly"] {
            let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
            app.__test_seed_tab("main");
            let main = app.registry.main_window_id.unwrap();
            let child = app.__test_seed_child_window(&["child"]);
            let (owner, other) = if owner_is_child { (child, main) } else { (main, child) };
            let pane = app.registry.windows[&owner].tab_states[0].active_pane;
            app.interaction.broadcast =
                BroadcastState::On { scope: BroadcastScope::AllTabs, source_pane: pane };
            app.registry.windows.get_mut(&owner).unwrap().copy_mode =
                Some(CopyModeState::read_only_at((0, 0)));
            if owner_kind != "readonly" {
                app.registry.windows.get_mut(&owner).unwrap().tab_states[0].search =
                    Some(SearchState::new());
            }
            if owner_kind == "palette" {
                app.run_action_for_window(&Action::OpenCommandPalette, owner);
            }
            app.registry.frontmost_window = Some(other);
            app.__test_enable_pty_write_log();
            app.handle_window_ime(owner, Ime::Preedit("ni".into(), Some((0, 2))));
            app.handle_window_ime(owner, Ime::Commit("你好".into()));
            assert!(app.__test_drain_pty_writes().is_empty(), "{owner_kind}");
            assert!(app.registry.windows.get_mut(&owner).unwrap().ime.take_commits().is_empty());
            assert!(!app.registry.windows[&owner].ime.is_composing());
            assert!(app.registry.windows[&owner].copy_mode.is_some());
            match owner_kind {
                "palette" => {
                    assert_eq!(app.interaction.command_palette.query(), "你好");
                    assert!(app.registry.windows[&owner].tab_states[0]
                        .search
                        .as_ref()
                        .unwrap()
                        .query
                        .is_empty());
                }
                "search" => {
                    assert_eq!(
                        app.registry.windows[&owner].tab_states[0].search.as_ref().unwrap().query,
                        "你好"
                    );
                }
                _ => assert!(app.registry.windows[&owner].tab_states[0].search.is_none()),
            }
            app.interaction.command_palette.close();
            app.registry.windows.get_mut(&owner).unwrap().tab_states[0].search = None;
            app.registry.windows.get_mut(&owner).unwrap().copy_mode = None;
            app.interaction.broadcast = BroadcastState::Off;
            app.handle_window_ime(owner, Ime::Commit("next".into()));
            assert_eq!(app.__test_drain_pty_writes(), vec![(pane, b"next".to_vec())]);
        }
    }
}

#[test]
fn window_ime_broadcasts_only_from_its_recorded_source_once() {
    // IME fan-out retains source identity, excludes a duplicate source write, and ignores unrelated focus.
    use sonicterm_cfg::keymap::BroadcastScope;
    use sonicterm_ui::broadcast::BroadcastState;
    use winit::event::Ime;
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let main_pane = app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child"]);
    let child_pane = app.registry.windows[&child].tab_states[0].active_pane;
    let sibling = app.__test_seed_child_window(&["sibling"]);
    let sibling_pane = app.registry.windows[&sibling].tab_states[0].active_pane;
    for (owner, pane, other) in [(main, main_pane, child), (child, child_pane, main)] {
        app.interaction.broadcast =
            BroadcastState::On { scope: BroadcastScope::AllTabs, source_pane: pane };
        app.registry.frontmost_window = Some(other);
        app.__test_enable_pty_write_log();
        app.handle_window_ime(owner, Ime::Commit("é".into()));
        let mut writes = app.__test_drain_pty_writes();
        writes.sort_by_key(|(id, _)| *id);
        let mut expected: Vec<_> = [main_pane, child_pane, sibling_pane]
            .into_iter()
            .map(|id| (id, "é".as_bytes().to_vec()))
            .collect();
        expected.sort_by_key(|(id, _)| *id);
        assert_eq!(writes, expected);
        let other_pane = app.registry.windows[&other].tab_states[0].active_pane;
        app.handle_window_ime(other, Ime::Commit("local".into()));
        assert_eq!(app.__test_drain_pty_writes(), vec![(other_pane, b"local".to_vec())]);
    }
}

#[test]
fn window_ime_missing_owner_or_search_pane_never_falls_back() {
    // Stale window events do nothing, while an open search retains ownership even after its pane disappears.
    use sonicterm_ui::search::SearchState;
    use winit::{event::Ime, window::WindowId};
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let removed = app.__test_seed_child_window(&["removed"]);
    app.registry.remove_window(removed);
    app.run_action_for_window(&Action::OpenCommandPalette, main);
    app.__test_enable_pty_write_log();
    for target in [removed, WindowId::from(0)] {
        app.handle_window_ime(target, Ime::Preedit("ignored".into(), None));
        app.handle_window_ime(target, Ime::Commit("ignored".into()));
    }
    assert!(app.interaction.command_palette.query().is_empty());
    assert!(app.registry.windows[&main].ime.preedit().is_empty());
    assert!(app.__test_drain_pty_writes().is_empty());
    app.interaction.command_palette.close();
    let child = app.__test_seed_child_window(&["child"]);
    for owner in [main, child] {
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.tab_states[0].search = Some(SearchState::new());
        let pane_id = window.tab_states[0].active_pane;
        let pane = window.panes.remove_for_test(&pane_id).unwrap();
        app.handle_window_ime(owner, Ime::Commit("retain".into()));
        assert!(app.registry.windows[&owner].tab_states[0]
            .search
            .as_ref()
            .unwrap()
            .query
            .is_empty());
        assert!(app.registry.windows.get_mut(&owner).unwrap().ime.take_commits().is_empty());
        assert!(app.__test_drain_pty_writes().is_empty());
        app.registry.windows.get_mut(&owner).unwrap().panes.insert_for_test(pane_id, pane);
        app.handle_window_ime(owner, Ime::Commit("next".into()));
        assert_eq!(
            app.registry.windows[&owner].tab_states[0].search.as_ref().unwrap().query,
            "next"
        );
        assert!(app.__test_drain_pty_writes().is_empty());
    }
}

/// Focus changes reach the renderer as a damage class, so the handler dirties no pane and
/// never locks a peer pane: with the peer's parser held by another thread, blur and focus both
/// complete promptly, the peer's dirt is unchanged, and each call takes at most one counted
/// parser lock, the active pane's focus-reporting read. Main and child windows share the handler.
#[test]
fn focus_change_adds_no_pane_dirt_and_never_locks_a_peer_pane() {
    use crate::app::frame_counters::{DispatchScope, DispatchTotals};
    use std::sync::{atomic::Ordering, mpsc, Arc};
    use std::time::{Duration, Instant};
    for in_child in [false, true] {
        let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
        let (window_id, active, peer) = split_focus_window(&mut app, in_child);
        assert_ne!(active, peer);
        // The split spawned a real shell in the active pane, whose prompt may still be arriving, so
        // its dirt says nothing about focus. The peer runs no new output here; focus must not dirty it.
        let window = &app.registry.windows[&window_id];
        window.panes[&peer].parser.lock().grid_mut().clear_dirty();
        let dirt = |app: &App| -> usize {
            app.registry.windows[&window_id].panes[&peer].parser.lock().grid().dirty_count()
        };
        let before = dirt(&app);

        // The helper holds the peer's parser until released, or for at most five seconds, so a
        // handler that locks the peer is detected by its delay instead of hanging the suite.
        let peer_parser = Arc::clone(&app.registry.windows[&window_id].panes[&peer].parser);
        let (held_sender, held) = mpsc::channel();
        let (release, release_receiver) = mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            let _guard = peer_parser.lock();
            held_sender.send(()).expect("the test waits for the hold");
            let _ = release_receiver.recv_timeout(Duration::from_secs(5));
        });
        held.recv().expect("the peer parser is held");

        for focused in [false, true] {
            let totals = Arc::new(DispatchTotals::default());
            let started = Instant::now();
            {
                let _scope = DispatchScope::enter(Some(Arc::clone(&totals)));
                app.handle_window_focus_changed(window_id, focused);
            }
            let elapsed = started.elapsed();
            assert!(
                elapsed < Duration::from_secs(2),
                "in_child={in_child} focused={focused}: blocked on the peer for {elapsed:?}"
            );
            let locks = totals.locks.load(Ordering::Relaxed);
            assert!(locks <= 1, "in_child={in_child} focused={focused}: {locks} parser locks");
        }
        release.send(()).expect("the holder is waiting");
        holder.join().expect("the holder exits");
        assert_eq!(dirt(&app), before, "in_child={in_child}: focus dirtied the peer pane");
    }
}

/// A native key refused because the pane's win32-input protocol epoch is exhausted sends nothing
/// and records `key not sent` for the pane's window at the next status-line sync.
#[cfg(windows)]
#[test]
fn real_pty_refused_native_key_records_key_not_sent() {
    use crate::app::pty_test_support::isolated;
    use std::sync::atomic::Ordering;
    if isolated() {
        return;
    }
    let native = native_key_downs(&[(0x41, 1 | (0x1e << 16))]).remove(0);
    let mut config = Config::default();
    config.status_line.enabled = true;
    let mut app = App::new(Theme::default(), config, Keymap::default());
    let pane_id = app.__test_seed_tab("main");
    let main_id = app.registry.main_window_id.unwrap();
    let _ = app.sync_status_line(std::time::Instant::now());
    // win32-input requested, with the protocol epoch at its last value.
    let modes = sonicterm_vt::vt::KeyboardModes::new(false, false, false, false, 0)
        .with_win32_input(true)
        .bits();
    let exhausted = u64::from(modes) | (((1u64 << 48) - 1) << 16);
    app.pane_by_id(pane_id).unwrap().keyboard_input.store(exhausted, Ordering::Relaxed);
    let targets = std::collections::BTreeSet::from([pane_id]);
    let writes =
        app.encoded_terminal_key_writes(&native, ModifiersState::empty(), &targets, None, false);
    assert!(writes.is_empty(), "a refused key sends nothing");
    let _ = app.sync_status_line(std::time::Instant::now());
    assert_eq!(
        app.__test_input_record(main_id),
        Some(sonicterm_ui::status_line::InputState::KeyNotSent)
    );
}

/// A focus change reads the pane's published modes, so a pane whose parser is busy neither delays
/// it nor changes what it reports, in the order the changes happened.
#[test]
fn a_focus_change_never_waits_for_a_busy_parser() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane = app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let parser = std::sync::Arc::clone(&app.main().unwrap().panes[&pane].parser);
    for reporting in [false, true] {
        parser.lock().advance(if reporting { b"\x1b[?1004h" } else { b"\x1b[?1004l" });
        app.main().unwrap().panes[&pane].__test_publish_input_modes(&parser.lock());
        app.__test_enable_pty_write_log();
        // This thread holds the lock across the calls, so any wait for it would never end.
        let held = parser.lock();
        for focused in [true, false, true] {
            app.handle_window_focus_changed(main, focused);
        }
        drop(held);
        let reports = [b"\x1b[I", b"\x1b[O", b"\x1b[I"].map(|bytes| (pane, bytes.to_vec()));
        let expected = if reporting { reports.to_vec() } else { Vec::new() };
        assert_eq!(app.__test_drain_pty_writes(), expected);
    }
}

/// Text committed to a pane asks for no frame of its own: nothing has changed until its echo, and
/// under software pacing that frame would delay the echo. A commit that clears a shown preedit, or
/// that search or copy mode takes, still draws at once.
#[test]
fn only_a_commit_that_changes_the_screen_asks_for_a_frame() {
    use crate::app::window_state::window_redraw_requests;
    use sonicterm_ui::{copy_mode::CopyModeState, search::SearchState};
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child"]);
    for owner in [main, child] {
        let asks = |app: &mut App, event: Ime| {
            // Each native event is one dispatch, which asks a window for at most one frame.
            let _dispatch = app.frame_dispatch_scope();
            let before = window_redraw_requests();
            app.handle_window_ime(owner, event);
            window_redraw_requests() - before
        };
        let commit = || Ime::Commit("a".into());
        assert_eq!(asks(&mut app, commit()), 0, "plain text waits for its echo");
        assert_eq!(asks(&mut app, Ime::Commit(String::new())), 0, "an empty commit");
        // The order input methods deliver a commit in, with nothing composed before it.
        let native = [Ime::Enabled, Ime::Preedit(String::new(), None), commit(), Ime::Disabled];
        let requests: u64 = native.into_iter().map(|event| asks(&mut app, event)).sum();
        assert_eq!(requests, 0, "a native commit without a composition");
        assert_eq!(asks(&mut app, Ime::Preedit(" ".into(), None)), 0, "blank draws nothing");
        assert_eq!(asks(&mut app, commit()), 0, "a blank preedit left nothing to clear");
        assert_eq!(asks(&mut app, Ime::Preedit("ni".into(), None)), 1, "a preedit is drawn");
        assert_eq!(asks(&mut app, commit()), 1, "the shown preedit is cleared");
        assert_eq!(asks(&mut app, commit()), 0, "nothing is shown any more");
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.copy_mode = Some(CopyModeState::read_only_at((0, 0)));
        assert_eq!(asks(&mut app, commit()), 1, "copy mode reports the dropped text");
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.copy_mode = None;
        window.tab_states[0].search = Some(SearchState::new());
        assert!(asks(&mut app, commit()) >= 1, "search shows its query");
        app.registry.windows.get_mut(&owner).unwrap().tab_states[0].search = None;
    }
}
