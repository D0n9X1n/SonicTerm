//! Canonical palette actions retain discoverability and default availability.

use super::*;
use crate::i18n::test_translator as translator;
use PaletteEntry::Command;

/// The default catalog excludes parameterized placeholder commands that cannot execute meaningfully.
#[test]
fn palette_defaults_do_not_expose_placeholder_parameter_actions() {
    let actions = palette_actions();
    assert!(!actions.iter().any(|action| matches!(action, Action::ApplyTheme(_))));
    assert!(actions.iter().any(|action| matches!(action, Action::OpenCommandPalette)));
    assert!(actions.iter().any(|action| matches!(action, Action::UpdateTabColor)));
    assert!(actions.iter().any(|action| matches!(action, Action::MoveTabToNewWindow)));
    assert!(actions.iter().any(|action| {
        matches!(action, Action::ResizePane { dir: Direction::Left, amount: 5 })
    }));
    assert!(covers_every_variant_kind());
}

/// Tear-out remains discoverable without inventing a default shortcut.
#[test]
fn move_tab_to_new_window_is_searchable_and_unbound_by_default() {
    let mut palette = CommandPalette::new();
    palette.set_keymap(&Keymap::default(), &translator("en"));
    palette.set_query("detach");

    let visible = palette.visible();
    let index = visible
        .iter()
        .position(|action| matches!(action, Command(Action::MoveTabToNewWindow)))
        .expect("detach should find Move Tab to New Window");
    assert_eq!(palette.label_for_visible_index(index), Some("Move Tab to New Window"));
    assert_eq!(palette.shortcut_hint_for_visible_index(index), None);
}

/// The weight commands exist so `weight_scale` is reachable without editing
/// `sonicterm.toml`. Searching the words a user would actually type has to
/// surface them, or the feature is invisible.
#[test]
fn font_weight_commands_are_searchable_by_bolder_and_thinner() {
    for (query, expected, label) in [
        ("bolder", Action::IncreaseFontWeight, "Increase Font Weight (Bolder)"),
        ("thinner", Action::DecreaseFontWeight, "Decrease Font Weight (Thinner)"),
    ] {
        let mut palette = CommandPalette::new();
        palette.set_keymap(&Keymap::default(), &translator("en"));
        palette.set_query(query);

        let visible = palette.visible();
        let index = visible
            .iter()
            .position(|action| **action == Command(expected.clone()))
            .unwrap_or_else(|| panic!("{query:?} should find {label}"));
        assert_eq!(palette.label_for_visible_index(index), Some(label));
    }
}

/// Alternate wordings people reach for, so the commands are not findable only
/// by their exact label.
#[test]
fn font_weight_commands_are_searchable_by_synonyms() {
    for (query, expected) in [
        ("heavier", Action::IncreaseFontWeight),
        ("thicker", Action::IncreaseFontWeight),
        ("bolder font", Action::IncreaseFontWeight),
        ("bold font", Action::IncreaseFontWeight),
        ("lighter", Action::DecreaseFontWeight),
        ("slimmer", Action::DecreaseFontWeight),
        ("thinner font", Action::DecreaseFontWeight),
    ] {
        let mut palette = CommandPalette::new();
        palette.set_keymap(&Keymap::default(), &translator("en"));
        palette.set_query(query);
        assert!(
            palette.visible().iter().any(|action| **action == Command(expected.clone())),
            "{query:?} should surface {expected:?}"
        );
    }
}

/// Reset font weight remains a discoverable canonical action.
#[test]
fn reset_font_weight_is_in_the_palette() {
    let mut palette = CommandPalette::new();
    palette.set_keymap(&Keymap::default(), &translator("en"));
    palette.set_query("reset font weight");
    let visible = palette.visible();
    let index = visible
        .iter()
        .position(|action| matches!(action, Command(Action::ResetFontWeight)))
        .expect("reset font weight should be searchable");
    assert_eq!(palette.label_for_visible_index(index), Some("Reset Font Weight to Config"));
}

/// The integrated titlebar toggle is a palette command on macOS, whose titlebar can switch, next
/// to the status line's sensitive-content toggle; elsewhere the palette leaves it out, but it stays
/// bindable through `all_actions`.
#[test]
fn the_titlebar_toggle_is_listed_only_where_the_titlebar_switches() {
    let palette = palette_actions();
    let listed = palette.contains(&Action::ToggleIntegratedTitlebar);
    assert_eq!(listed, cfg!(target_os = "macos"));
    if listed {
        // When: listed on macOS, it sits right after the sensitive-content toggle.
        let after = palette.iter().position(|action| *action == Action::ToggleStatusLineSensitive);
        let at = palette.iter().position(|action| *action == Action::ToggleIntegratedTitlebar);
        assert_eq!(at, after.map(|index| index + 1));
    }
    assert!(all_actions().contains(&Action::ToggleIntegratedTitlebar), "always bindable");
}

/// Clearing the scrollback is a palette command under its usual words. Text to send is listed only
/// when a key is bound to it, and its row shows the key, never the text.
#[test]
fn clear_scrollback_is_listed_and_bound_text_hides_its_content() {
    use sonicterm_cfg::keymap::{ActionWrapper, Binding, Meta};
    let send = Action::SendText(sonicterm_types::TypedText("hunter2".into()));
    let mut keymap =
        Keymap { meta: Meta { name: "test".into(), version: "1".into() }, bindings: Vec::new() };
    let mut palette = CommandPalette::new();
    palette.set_keymap(&keymap, &translator("en"));
    palette.set_query("clear history");
    assert!(palette.visible().iter().any(|entry| **entry == Command(Action::ClearScrollback)));
    palette.set_query("send text");
    assert!(!palette.visible().iter().any(|entry| matches!(entry, Command(Action::SendText(_)))));

    keymap.bindings.push(Binding { keys: "f8".into(), action: ActionWrapper(send.clone()) });
    for (locale, label) in [("en", "Send Text"), ("zh-CN", "发送文字"), ("ja", "テキストを送信")]
    {
        palette.set_keymap(&keymap, &translator(locale));
        palette.set_query("send text");
        let index = palette
            .visible()
            .iter()
            .position(|entry| **entry == Command(send.clone()))
            .expect("a bound text is listed");
        assert_eq!(palette.label_for_visible_index(index), Some(label));
        assert_eq!(palette.shortcut_hint_for_visible_index(index), Some("F8"));
    }
    assert!(!action_display_name(&send).contains("hunter2"));
}
