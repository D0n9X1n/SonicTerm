use super::App;
use sonicterm_cfg::config::Config;
use sonicterm_cfg::keymap::{Action, Keymap};
use sonicterm_cfg::theme::Theme;
use sonicterm_ui::command_palette::PaletteEntry;
use winit::keyboard::{Key, NamedKey};

#[cfg(target_os = "macos")]
#[test]
fn native_mac_deletion_stays_in_the_attached_palette_editor() {
    // Command, Option and Control edits follow the source editor, including rename modes and Unicode decomposition.
    use winit::keyboard::ModifiersState;
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child"]);
    app.__test_enable_pty_write_log();
    for (owner, other) in [(main, child), (child, main)] {
        for rename in [false, true] {
            for (mods, before, after) in [
                (ModifiersState::SUPER, "alpha beta", ""),
                (ModifiersState::ALT, "alpha beta", "alpha "),
                (ModifiersState::CONTROL, "alpha é", "alpha e"),
            ] {
                app.run_action_for_window(&Action::OpenCommandPalette, owner);
                if rename {
                    app.interaction.command_palette.start_rename_tab(before);
                } else {
                    app.interaction.command_palette.set_query(before);
                }
                app.registry.windows.get_mut(&owner).unwrap().modifiers = mods;
                app.registry.frontmost_window = Some(other);
                assert!(app.command_palette_handle_logical_key(&Key::Named(NamedKey::Backspace)));
                assert_eq!(app.interaction.command_palette.query(), after);
                assert_eq!(app.registry.frontmost_window, Some(other));
                assert!(app.__test_drain_pty_writes().is_empty());
                app.interaction.command_palette.close();
            }
        }
    }
}

#[test]
fn modified_backspace_never_falls_through_to_plain_palette_deletion() {
    // Unsupported extra modifiers and active composition cannot erase already committed palette or rename text.
    use winit::keyboard::ModifiersState;
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child"]);
    app.__test_enable_pty_write_log();
    for owner in [main, child] {
        for rename in [false, true] {
            app.run_action_for_window(&Action::OpenCommandPalette, owner);
            if rename {
                app.interaction.command_palette.start_rename_tab("keep é");
            } else {
                app.interaction.command_palette.set_query("keep é");
            }
            app.registry.windows.get_mut(&owner).unwrap().modifiers =
                ModifiersState::CONTROL | ModifiersState::ALT;
            assert!(app.command_palette_handle_logical_key(&Key::Named(NamedKey::Backspace)));
            assert_eq!(app.interaction.command_palette.query(), "keep é");
            app.registry.windows.get_mut(&owner).unwrap().modifiers = ModifiersState::CONTROL;
            app.registry.windows.get_mut(&owner).unwrap().ime.handle_preedit("ni", None);
            assert!(app.command_palette_handle_logical_key(&Key::Named(NamedKey::Backspace)));
            assert_eq!(app.interaction.command_palette.query(), "keep é");
            assert!(app.__test_drain_pty_writes().is_empty());
            app.registry.windows.get_mut(&owner).unwrap().ime.cancel();
            // Shift alone retains plain deletion when the modifier outlives a typed capital.
            app.registry.windows.get_mut(&owner).unwrap().modifiers = ModifiersState::SHIFT;
            assert!(app.command_palette_handle_logical_key(&Key::Named(NamedKey::Backspace)));
            assert_eq!(app.interaction.command_palette.query(), "keep ");
            assert!(app.__test_drain_pty_writes().is_empty());
            app.interaction.command_palette.close();
        }
    }
}

/// About opens the About window from whichever window the palette was opened in, even if focus
/// moves before activation, and shows no notification.
#[test]
fn about_palette_opens_the_about_window() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child"]);
    for (owner, other) in [(main, child), (child, main)] {
        app.reports.about.open_requested = false;
        app.__test_set_frontmost_window(Some(owner));
        app.run_action_for_window(&Action::OpenCommandPalette, owner);
        app.__test_set_palette_query("About SonicTerm");
        assert_eq!(app.interaction.command_palette.current(), Some(&PaletteEntry::About));
        app.__test_set_frontmost_window(Some(other));
        assert!(app.command_palette_handle_logical_key(&Key::Named(NamedKey::Enter)));
        assert!(!app.interaction.command_palette.is_open());
        assert_eq!(app.interaction.palette_attached_window, None);
        assert!(
            app.reports.about.open_requested,
            "the About window opens on the next event-loop turn"
        );
        assert!(app.registry.windows[&owner].notification.is_none());
        assert!(app.__test_drain_pty_writes().is_empty());
    }
}

/// About remains available in READONLY and opens the About window without changing terminal mode
/// or input.
#[test]
fn about_palette_preserves_readonly_and_reopens_normally() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let window_id = app.registry.main_window_id.unwrap();
    app.registry.windows.get_mut(&window_id).unwrap().copy_mode =
        Some(sonicterm_ui::copy_mode::CopyModeState::read_only_at((0, 0)));
    app.run_action_for_window(&Action::OpenCommandPalette, window_id);
    app.__test_set_palette_query("version");
    app.refresh_command_palette_context();
    let index = app
        .interaction
        .command_palette
        .visible()
        .iter()
        .position(|entry| **entry == PaletteEntry::About)
        .unwrap();
    assert!(app.interaction.command_palette.select_visible_index(index));
    assert_eq!(app.interaction.command_palette.current(), Some(&PaletteEntry::About));
    app.command_palette_handle_logical_key(&Key::Named(NamedKey::Enter));
    assert!(!app.interaction.command_palette.is_open());
    assert!(app.reports.about.open_requested);
    assert_eq!(app.__test_main_notification_message(), None);
    assert!(app.registry.windows[&window_id].copy_mode.as_ref().unwrap().is_read_only());
    assert!(app.__test_drain_pty_writes().is_empty());
    app.run_action_for_window(&Action::OpenCommandPalette, window_id);
    assert!(app.interaction.command_palette.is_open());
    app.command_palette_handle_logical_key(&Key::Character("a".into()));
    assert_eq!(app.interaction.command_palette.query(), "a");
    app.command_palette_handle_logical_key(&Key::Named(NamedKey::Escape));
    assert!(!app.interaction.command_palette.is_open());
    assert!(app.__test_drain_pty_writes().is_empty());
}

/// Go to Tab resolves the same child TabId after reorder even when another window is frontmost.
#[test]
fn go_to_tab_activates_stable_identity_in_its_attached_window() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("target");
    let child = app.__test_seed_child_window(&["target", "peer"]);
    let target = app.registry.windows[&child].tabs.tabs()[0].id;
    app.__test_set_frontmost_window(Some(child));
    assert!(app.run_action(&Action::OpenCommandPalette));
    app.__test_set_palette_query("target");
    assert!(
        app.interaction.command_palette.current().is_some(),
        "the tab target must be searchable"
    );
    let child_state = app.registry.windows.get_mut(&child).unwrap();
    child_state.tabs.reorder(0, 1);
    child_state.tab_states.swap(0, 1);
    child_state.tabs.activate(0);
    app.__test_set_frontmost_window(app.registry.main_window_id);
    assert!(app.__test_command_palette_handle_key(&Key::Named(NamedKey::Enter)));
    assert_eq!(app.registry.windows[&child].tabs.active().unwrap().id, target);
    assert_eq!(app.main_tabs().unwrap().tabs()[0].title, "target");
    assert!(!app.__test_palette_open());
}

/// Closing the selected target before Enter must not activate the tab that inherits its numeric slot.
#[test]
fn go_to_tab_closed_target_does_not_activate_a_replacement() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let child = app.__test_seed_child_window(&["same", "same", "other"]);
    let target = app.registry.windows[&child].tabs.tabs()[0].id;
    let active = app.registry.windows[&child].tabs.active().unwrap().id;
    app.__test_set_frontmost_window(Some(child));
    assert!(app.run_action(&Action::OpenCommandPalette));
    app.__test_set_palette_query("Go to Tab 1: same");
    assert!(app.interaction.command_palette.current().is_some());
    let child_state = app.registry.windows.get_mut(&child).unwrap();
    child_state.tabs.close(target);
    child_state.tab_states.remove(0);
    app.refresh_command_palette_context();
    assert!(
        app.interaction.command_palette.current().is_none(),
        "a redraw-equivalent refresh leaves no replacement selected"
    );
    assert!(app.__test_command_palette_handle_key(&Key::Named(NamedKey::Enter)));
    assert!(app.__test_palette_open());
    assert_eq!(app.registry.windows[&child].tabs.active().unwrap().id, active);
    assert!(app.interaction.command_palette.current().is_none());
}

/// A closed host window removes its tab targets without borrowing matching titles from main.
#[test]
fn go_to_tab_vanished_child_never_activates_main() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("same target");
    let main_tab = app.main_tabs().unwrap().active().unwrap().id;
    let child = app.__test_seed_child_window(&["same target"]);
    let child_tab = app.registry.windows[&child].tabs.active().unwrap().id;
    app.__test_set_frontmost_window(Some(child));
    assert!(app.run_action(&Action::OpenCommandPalette));
    app.__test_set_palette_query("same target");
    assert!(
        matches!(app.interaction.command_palette.current(), Some(PaletteEntry::Tab { id, .. }) if *id == child_tab)
    );
    assert!(app.__test_remove_window(child));
    assert!(app.__test_command_palette_handle_key(&Key::Named(NamedKey::Enter)));
    assert!(app.__test_palette_open());
    assert_eq!(app.main_tabs().unwrap().active().unwrap().id, main_tab);
    assert!(!app
        .interaction
        .command_palette
        .visible()
        .iter()
        .any(|entry| matches!(entry, PaletteEntry::Tab { .. })));
}

/// A command run with Enter leads the next palette opened in any window, and one started from its
/// shortcut is not remembered.
#[test]
fn commands_run_from_the_palette_are_recent_in_every_window() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child"]);
    app.run_action_for_window(&Action::OpenCommandPalette, main);
    app.interaction.command_palette.set_query("Toggle Tab Bar");
    assert!(app.command_palette_handle_logical_key(&Key::Named(NamedKey::Enter)));
    assert!(!app.interaction.command_palette.is_open());
    app.run_action_for_window(&Action::ToggleStatusLine, main);
    app.run_action_for_window(&Action::OpenCommandPalette, child);
    let palette = &app.interaction.command_palette;
    assert_eq!(app.interaction.palette_attached_window, Some(child));
    assert_eq!(palette.current(), Some(&PaletteEntry::Command(Action::ToggleTabBar)));
    assert!(palette.is_recent_row(0) && !palette.is_recent_row(1), "only the palette's own run");
}

/// Enter on a command that cannot run here keeps the palette open and remembers nothing.
#[test]
fn a_disabled_command_is_not_remembered() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    assert!(app.run_action(&Action::OpenCommandPalette));
    app.interaction.command_palette.set_query("Copy to Clipboard");
    assert!(app.command_palette_handle_logical_key(&Key::Named(NamedKey::Enter)));
    assert!(app.interaction.command_palette.is_open());
    app.interaction.command_palette.set_query("");
    assert!(!app.interaction.command_palette.is_recent_row(0));
}

/// Page Down and Page Up move the highlight by the rows on screen and leave the query alone.
#[test]
fn page_keys_move_the_highlight_through_the_command_list() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    assert!(app.run_action(&Action::OpenCommandPalette));
    let row_height = sonicterm_ui::command_palette::ROW_HEIGHT;
    app.interaction.command_palette.set_list_height(5 * row_height);
    app.command_palette_handle_logical_key(&Key::Named(NamedKey::PageDown));
    assert_eq!(app.interaction.command_palette.selected(), 5);
    app.command_palette_handle_logical_key(&Key::Named(NamedKey::PageUp));
    assert_eq!(app.interaction.command_palette.selected(), 0);
    assert_eq!(app.interaction.command_palette.query(), "");
}
