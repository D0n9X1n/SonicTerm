use super::*;
use crate::i18n::test_translator as translator;
use sonicterm_cfg::keymap::{ActionWrapper, Binding, Keymap, Meta};
use PaletteEntry::Command;

/// About has its own identity, with English and localized aliases surviving every keymap refresh.
#[test]
fn about_command_is_searchable_after_keymap_refresh() {
    let mut tabs = TabBar::new();
    let id = tabs.push(crate::tabs::Tab::new("work"));
    let keymap = Keymap {
        meta: Meta { name: "about-refresh".into(), version: "1.0".into() },
        bindings: vec![Binding {
            keys: "ctrl+alt+y".into(),
            action: ActionWrapper(Action::ApplyTheme("custom-theme".into())),
        }],
    };
    for (locale, title, aliases) in [
        ("en", "About SonicTerm", ["about", "version", "build"]),
        ("zh-CN", "关于 SonicTerm", ["关于", "版本", "构建"]),
        ("ja", "SonicTerm について", ["について", "バージョン", "ビルド"]),
    ] {
        let mut palette = CommandPalette::new();
        assert_eq!(palette.all.last(), Some(&PaletteEntry::About));
        palette.set_query("About SonicTerm");
        assert_eq!(palette.highlighted(), Some(&PaletteEntry::About));
        palette.set_context(CommandContext { window_available: true, ..Default::default() });
        let i18n = translator(locale);
        palette.set_tabs(&tabs, &i18n);
        palette.open();
        for _ in 0..3 {
            palette.set_keymap(&keymap, &i18n);
            let about = palette.all.iter().position(|entry| *entry == PaletteEntry::About).unwrap();
            assert_eq!(about, palette_actions().len() + 1);
            assert_eq!(
                palette.all.iter().filter(|entry| **entry == PaletteEntry::About).count(),
                1
            );
            assert!(
                matches!(palette.all[about + 1], PaletteEntry::Tab { id: target, .. } if target == id)
            );
            assert_eq!(palette.all.len(), about + 2);
            for query in [title, "About SonicTerm", "about", "SonicTerm", "version", "build"]
                .into_iter()
                .chain(aliases)
            {
                palette.set_query(query);
                let index = palette
                    .visible()
                    .iter()
                    .position(|entry| **entry == PaletteEntry::About)
                    .unwrap_or_else(|| panic!("locale={locale} query={query}"));
                assert_eq!(palette.label_for_visible_index(index), Some(title));
                assert_eq!(palette.shortcut_hint_for_visible_index(index), None);
                assert!(palette.select_visible_index(index));
                assert_eq!(palette.current(), Some(&PaletteEntry::About));
            }
        }
        palette.open_tabs();
        assert_eq!(palette.len(), 1);
        assert!(palette.visible().iter().all(|entry| matches!(entry, PaletteEntry::Tab { .. })));
        palette.set_query("about");
        assert!(palette.is_empty());
    }
}

/// About requires only a window, remains available in terminal READONLY, and is not a keymap action.
#[test]
fn about_entry_identity_and_availability_are_ui_only() {
    assert!(PaletteEntry::About.same_identity(&PaletteEntry::About));
    assert!(!PaletteEntry::About.same_identity(&Command(Action::OpenCommandPalette)));
    assert_eq!(PaletteEntry::About.category(), CommandCategory::Settings);
    let mut palette = CommandPalette::new();
    palette.open();
    palette.set_query("About SonicTerm");
    assert_eq!(palette.highlighted(), Some(&PaletteEntry::About));
    assert_eq!(palette.current(), None);
    assert_eq!(palette.disabled_reason_for_visible_index(0), Some(DisabledReason::NoWindow));
    palette.set_context(CommandContext {
        window_available: true,
        read_only: true,
        ..Default::default()
    });
    assert_eq!(palette.current(), Some(&PaletteEntry::About));
    assert_eq!(palette.disabled_reason_for_visible_index(0), None);
    assert_eq!(palette.detail_for_visible_index(0).as_deref(), Some("Settings"));
}

/// Pointer highlighting validates display indices without bypassing disabled commands or other picker modes.
#[test]
fn pointer_selection_is_bounded_and_preserves_command_availability() {
    let mut palette = CommandPalette::new();
    palette.open();
    palette.set_query("Copy to Clipboard");
    assert!(palette.select_visible_index(0));
    assert_eq!(palette.highlighted(), Some(&Command(Action::CopyToClipboard)));
    assert!(palette.current().is_none());
    assert!(!palette.select_visible_index(usize::MAX));
    assert_eq!(palette.selected(), 0);
    palette.set_query("");
    palette.set_visible_rows(2);
    let last = palette.len() - 1;
    assert!(palette.select_visible_index(last));
    assert_eq!(palette.scroll_offset(), last - 1);
    palette.start_rename_tab("literal title");
    assert!(!palette.select_visible_index(0));
    assert_eq!(palette.query(), "literal title");
    palette.start_tab_color_picker(
        "title",
        vec![TabColorChoice { name: "default".into(), hex: None }],
    );
    assert!(!palette.select_visible_index(0));
    assert_eq!(palette.selected(), 0);
}

/// Entry identity distinguishes action parameters and tab IDs while ignoring tab presentation changes.
#[test]
fn pointer_entry_identity_ignores_only_tab_presentation() {
    let mut tabs = TabBar::new();
    let id = tabs.push(crate::tabs::Tab::new("original"));
    let other = tabs.push(crate::tabs::Tab::new("original"));
    let entry = PaletteEntry::Tab { id, title: "original".into(), position: 0 };
    assert!(entry.same_identity(&PaletteEntry::Tab { id, title: "renamed".into(), position: 1 }));
    assert!(!entry.same_identity(&PaletteEntry::Tab {
        id: other,
        title: "original".into(),
        position: 0
    }));
    assert!(!entry.same_identity(&Command(Action::ActivateTab(0))));
    assert!(!Command(Action::ActivateTab(0)).same_identity(&Command(Action::ActivateTab(1))));
}

/// The overflow selector exposes every live tab in order and never includes commands or a closed target.
#[test]
fn tab_selector_keeps_only_live_targets_reachable_by_arrows() {
    let mut tabs = TabBar::new();
    for index in 0..24 {
        tabs.push(crate::tabs::Tab::new(format!("terminal {index}")));
    }
    let mut palette = CommandPalette::new();
    palette.set_tabs(&tabs, &translator("en"));
    palette.set_context(CommandContext {
        window_available: true,
        tab_count: tabs.len(),
        ..CommandContext::default()
    });
    palette.open_tabs();
    palette.set_visible_rows(3);
    assert_eq!(palette.len(), tabs.len());
    for tab in tabs.tabs() {
        assert!(matches!(palette.current(), Some(PaletteEntry::Tab { id, .. }) if *id == tab.id));
        assert!(palette.selected() >= palette.scroll_offset());
        assert!(palette.selected() < palette.scroll_offset() + 3);
        palette.move_selection_down();
    }
    assert_eq!(palette.selected(), 0);
    palette.set_query("new window");
    assert!(palette.is_empty());
    palette.set_query("terminal 23");
    let target = tabs.tabs()[23].id;
    let position = palette
        .visible()
        .iter()
        .position(|entry| matches!(entry, PaletteEntry::Tab { id, .. } if *id == target))
        .unwrap();
    assert!(palette.select_visible_index(position));
    assert!(matches!(palette.current(), Some(PaletteEntry::Tab { id, .. }) if *id == target));
    tabs.close(target);
    palette.set_tabs(&tabs, &translator("en"));
    assert!(palette.current().is_none());
    palette.close();
    palette.open();
    palette.set_query("new window");
    assert_eq!(palette.current(), Some(&Command(Action::NewWindow)));
}

/// Go to Tab rows use runtime identity across duplicate titles, reorder, rename, and replacement.
#[test]
fn go_to_tab_tracks_identity_instead_of_title_or_position() {
    use crate::tabs::{Tab, TabBar};
    let mut tabs = TabBar::new();
    let first = tabs.push(Tab::new("duplicate"));
    let second = tabs.push(Tab::new("duplicate"));
    let mut palette = CommandPalette::new();
    palette.set_context(CommandContext {
        window_available: true,
        tab_count: 2,
        ..CommandContext::default()
    });
    palette.set_tabs(&tabs, &translator("en"));
    palette.open();
    palette.set_query("Go to Tab");
    palette.set_visible_rows(1);
    assert_eq!(
        palette.visible().iter().filter(|entry| matches!(entry, PaletteEntry::Tab { .. })).count(),
        2
    );
    assert!(
        matches!(palette.current(), Some(PaletteEntry::Tab { id, position: 0, .. }) if *id == first)
    );
    palette.move_selection_down();
    assert!(matches!(palette.current(), Some(PaletteEntry::Tab { id, .. }) if *id == second));
    let hash = palette.presentation_hash();
    palette.set_tabs(&tabs, &translator("en"));
    assert_eq!(palette.presentation_hash(), hash);
    tabs.reorder(1, 0);
    tabs.set_title(second, "renamed");
    palette.set_tabs(&tabs, &translator("en"));
    assert!(
        matches!(palette.current(), Some(PaletteEntry::Tab { id, position: 0, title }) if *id == second && title == "renamed")
    );
    tabs.close(second);
    let replacement = tabs.push(Tab::new("renamed"));
    palette.set_tabs(&tabs, &translator("en"));
    assert!(
        palette.current().is_none(),
        "a replacement cannot inherit selection from a closed tab"
    );
    palette.set_context(CommandContext {
        window_available: true,
        tab_count: 2,
        read_only: true,
        ..CommandContext::default()
    });
    assert!(palette.current().is_none(), "later refresh cannot select an unchosen replacement");
    palette.move_selection_down();
    assert!(palette.current().is_some());
    palette.set_query("renamed");
    assert!(matches!(palette.current(), Some(PaletteEntry::Tab { id, .. }) if *id == replacement));
    assert_eq!(palette.shortcut_hint_for_visible_index(palette.selected()), None);
}

#[test]
fn changing_one_tab_title_retains_other_presentations() {
    // Unchanged tab entries keep their owned label/search allocations during a peer's title refresh.
    let mut tabs = TabBar::new();
    let first = tabs.push(crate::tabs::Tab::new("first"));
    let second = tabs.push(crate::tabs::Tab::new("second"));
    let i18n = translator("en");
    let mut palette = CommandPalette::new();
    palette.set_tabs(&tabs, &i18n);
    let index = palette
        .all
        .iter()
        .position(|entry| matches!(entry, PaletteEntry::Tab { id, .. } if *id == first))
        .unwrap();
    let label = palette.presentation[index].label.as_ptr();
    let search = palette.presentation[index].search.as_ptr();
    tabs.set_title(second, "renamed");
    palette.set_tabs(&tabs, &i18n);
    assert_eq!(palette.presentation[index].label.as_ptr(), label);
    assert_eq!(palette.presentation[index].search.as_ptr(), search);
    assert!(palette.presentation[index + 1].label.contains("renamed"));
}

/// Same-title replacement invalidates retained frame identity even when rendered strings are identical.
#[test]
fn go_to_tab_same_title_replacement_changes_identity_and_keeps_refresh_coherent() {
    let mut tabs = TabBar::new();
    let original = tabs.push(crate::tabs::Tab::new("same"));
    let i18n = translator("en");
    let mut palette = CommandPalette::new();
    palette.set_context(CommandContext {
        window_available: true,
        tab_count: 1,
        ..CommandContext::default()
    });
    palette.set_tabs(&tabs, &i18n);
    palette.open();
    palette.set_query("Go to Tab");
    let old_hash = palette.presentation_hash();
    let old_label = palette.label_for_visible_index(palette.selected()).unwrap().to_string();
    tabs.close(original);
    let replacement = tabs.push(crate::tabs::Tab::new("same"));
    palette.set_tabs(&tabs, &i18n);
    assert_ne!(palette.presentation_hash(), old_hash);
    assert!(palette.current().is_none());
    palette.set_keymap(&Keymap::default(), &i18n);
    palette.set_locale(&translator("ja"));
    assert!(palette.current().is_none());
    palette.set_locale(&i18n);
    palette.move_selection_up();
    assert!(palette.current().is_some());
    palette.set_query("Go to Tab");
    assert_eq!(palette.label_for_visible_index(0), Some(old_label.as_str()));
    assert!(matches!(palette.current(), Some(PaletteEntry::Tab { id, .. }) if *id == replacement));
    palette.start_rename_tab("unchanged");
    tabs.set_title(replacement, "changed");
    palette.set_tabs(&tabs, &i18n);
    assert_eq!(palette.query(), "unchanged");
    palette.open();
    palette.set_query("changed");
    assert!(matches!(palette.current(), Some(PaletteEntry::Tab { id, .. }) if *id == replacement));
}

/// Disabled rows stay searchable and highlighted while only live context can make them executable.
#[test]
fn disabled_commands_preserve_identity_and_never_become_current() {
    let mut palette = CommandPalette::new();
    palette.open();
    palette.set_query("Copy to Clipboard");
    assert_eq!(palette.highlighted(), Some(&Command(Action::CopyToClipboard)));
    assert_eq!(palette.current(), None);
    assert_eq!(
        palette.disabled_reason_for_visible_index(palette.selected()),
        Some(DisabledReason::NoWindow)
    );
    let mut context = CommandContext {
        window_available: true,
        tab_count: 2,
        pane_available: true,
        ..CommandContext::default()
    };
    palette.move_cursor_left();
    let caret = palette.cursor();
    let before = palette.presentation_hash();
    palette.set_context(context);
    assert_ne!(palette.presentation_hash(), before);
    assert_eq!(
        palette.disabled_reason_for_visible_index(palette.selected()),
        Some(DisabledReason::NoSelection)
    );
    let unchanged = palette.presentation_hash();
    palette.set_context(context);
    assert_eq!(palette.presentation_hash(), unchanged);
    context.selection_available = true;
    palette.set_context(context);
    assert_eq!(palette.current(), Some(&Command(Action::CopyToClipboard)));
    context.selection_available = false;
    palette.set_context(context);
    assert_eq!(palette.highlighted(), Some(&Command(Action::CopyToClipboard)));
    assert_eq!(palette.current(), None);
    assert_eq!(palette.query(), "Copy to Clipboard");
    assert_eq!(palette.cursor(), caret);
    palette.set_locale(&translator("ja"));
    assert_eq!(palette.highlighted(), Some(&Command(Action::CopyToClipboard)));
    assert_eq!(palette.current(), None);
}

/// Empty results are grouped stably without changing canonical fuzzy-score ties or command reachability.
#[test]
fn categories_group_empty_query_and_keep_search_order() {
    let mut expected: Vec<_> = palette_actions().into_iter().map(Command).collect();
    expected.push(PaletteEntry::About);
    expected.sort_by_key(PaletteEntry::category);
    let mut palette = CommandPalette::new();
    assert_eq!(palette.visible().into_iter().cloned().collect::<Vec<_>>(), expected);
    let pattern = Pattern::parse("create", CaseMatching::Ignore, Normalization::Smart);
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut scratch = Vec::new();
    let canonical = palette_actions();
    let mut scored: Vec<_> = canonical
        .iter()
        .enumerate()
        .filter_map(|(index, action)| {
            let label = search_haystack(action);
            let score = pattern.score(Utf32Str::new(&label, &mut scratch), &mut matcher)?;
            Some((index, score))
        })
        .collect();
    scored.sort_by(|left, right| right.1.cmp(&left.1).then(left.0.cmp(&right.0)));
    let expected: Vec<_> =
        scored.iter().map(|(index, _)| Command(canonical[*index].clone())).collect();
    palette.set_query("create");
    assert_eq!(palette.visible().into_iter().cloned().collect::<Vec<_>>(), expected);
    assert_eq!(
        palette.visible().get(..2),
        Some([&Command(Action::NewTab), &Command(Action::NewWindow)].as_slice())
    );
}

/// Context refresh cannot replace color-choice indices or reset a noncommand selection.
#[test]
fn context_refresh_keeps_color_picker_indices_and_selection() {
    let mut palette = CommandPalette::new();
    palette.start_tab_color_picker(
        "title",
        vec![
            TabColorChoice { name: "one".into(), hex: None },
            TabColorChoice { name: "two".into(), hex: Some("#123456".into()) },
        ],
    );
    palette.move_selection_down();
    palette.set_context(CommandContext {
        window_available: true,
        tab_count: 4,
        pane_available: true,
        ..CommandContext::default()
    });
    assert_eq!(palette.len(), 2);
    assert_eq!(palette.selected(), 1);
    assert_eq!(palette.selected_tab_color().unwrap().name, "two");
    assert!(palette.current().is_none());
    assert!(palette.highlighted().is_none());
    palette.move_selection_down();
    assert_eq!(palette.selected(), 0);
}

#[test]
fn save_current_settings_is_present_exhaustively_labeled_and_unbound_by_default() {
    // Contract: the save action is fully represented in the palette but has no default shortcut.
    let actions = palette_actions();
    assert!(actions.contains(&Action::SaveCurrentSettings));
    assert!(covers_every_variant_kind());
    assert_eq!(crate::command_label::label(&Action::SaveCurrentSettings), "Save Current Settings");
    assert_eq!(action_display_name(&Action::SaveCurrentSettings), "SaveCurrentSettings");

    let mut palette = CommandPalette::new();
    palette.set_keymap(&Keymap::default(), &translator("en"));
    let index = palette
        .visible()
        .iter()
        .position(|action| matches!(action, Command(Action::SaveCurrentSettings)))
        .expect("Save Current Settings should be in the default palette");
    assert_eq!(palette.shortcut_hint_for_visible_index(index), None);
}

#[test]
fn save_current_settings_is_searchable_by_expected_terms() {
    // Contract: common persistence and font-setting terms all discover the save action.
    for query in ["save", "persist", "save font", "current settings"] {
        let mut palette = CommandPalette::new();
        palette.set_keymap(&Keymap::default(), &translator("en"));
        palette.set_query(query);
        assert!(
            palette
                .visible()
                .iter()
                .any(|action| matches!(action, Command(Action::SaveCurrentSettings))),
            "{query:?} should find Save Current Settings"
        );
    }
}

/// A concrete user-bound theme action joins the palette with its native shortcut hint.
#[test]
fn palette_imports_concrete_keymap_theme_actions_and_shortcuts() {
    let keymap = Keymap {
        meta: Meta { name: "test".into(), version: "1.0".into() },
        bindings: vec![Binding {
            keys: "super+shift+y".into(),
            action: ActionWrapper(Action::ApplyTheme("wezterm".into())),
        }],
    };
    let mut palette = CommandPalette::new();
    palette.set_keymap(&keymap, &translator("en"));
    let visible = palette.visible();
    let theme_idx = visible
        .iter()
        .position(|entry| matches!(entry, Command(Action::ApplyTheme(name)) if name == "wezterm"))
        .expect("concrete keymap theme action should be visible");
    let expected = if cfg!(target_os = "macos") {
        "⌘⇧Y"
    } else if cfg!(target_os = "windows") {
        "Win+Shift+Y"
    } else {
        "Super+Shift+Y"
    };
    assert_eq!(palette.shortcut_hint_for_visible_index(theme_idx), Some(expected));
}

/// Search and display follow the first live binding while existing semantic aliases remain searchable.
#[test]
fn palette_searches_the_first_live_native_shortcut_hint() {
    let action = Action::ApplyTheme("custom-user-theme".into());
    let keymap = Keymap {
        meta: Meta { name: "live-shortcut".into(), version: "1.0".into() },
        bindings: vec![
            Binding { keys: "ctrl+alt+y".into(), action: ActionWrapper(action.clone()) },
            Binding { keys: "super+shift+x".into(), action: ActionWrapper(action.clone()) },
        ],
    };
    let expected = if cfg!(target_os = "macos") { "⌃⌥Y" } else { "Ctrl+Alt+Y" };
    let mut palette = CommandPalette::new();
    palette.set_keymap(&keymap, &translator("en"));
    palette.set_query(expected);
    let visible = palette.visible();
    let index = visible
        .iter()
        .position(|candidate| **candidate == Command(action.clone()))
        .expect("the live shortcut must find its concrete action");
    assert_eq!(palette.shortcut_hint_for_visible_index(index), Some(expected));
    assert_eq!(palette.current(), Some(&Command(action.clone())));
    palette.open();
    palette.set_query(expected);
    let layout = crate::overlays::PaletteLayout::compute(&mut palette, 1200.0, 800.0, 0.0, 1.0)
        .expect("open palette produces the renderer's display model");
    let row = layout
        .row_labels
        .iter()
        .position(|label| label == "Apply Theme: custom-user-theme")
        .expect("the live action remains in the displayed rows");
    assert_eq!(layout.row_shortcuts[row].as_deref(), Some(expected));
    palette.set_query("cmd+q");
    assert!(palette
        .visible()
        .iter()
        .any(|candidate| matches!(candidate, Command(Action::QuitApp))));
}

#[test]
fn palette_disables_activate_tab_entries_beyond_current_tab_count() {
    // Missing tab targets remain searchable with a reason, but are never executable.
    let keymap = Keymap {
        meta: Meta { name: "test".into(), version: "1.0".into() },
        bindings: vec![
            Binding { keys: "super+1".into(), action: ActionWrapper(Action::ActivateTab(0)) },
            Binding { keys: "super+2".into(), action: ActionWrapper(Action::ActivateTab(1)) },
            Binding { keys: "super+3".into(), action: ActionWrapper(Action::ActivateTab(2)) },
        ],
    };
    let mut palette = CommandPalette::new();
    palette.set_keymap(&keymap, &translator("en"));
    palette.set_context(CommandContext {
        window_available: true,
        tab_count: 2,
        ..CommandContext::default()
    });
    let visible = palette.visible();
    assert!(visible.iter().any(|entry| matches!(entry, Command(Action::ActivateTab(0)))));
    assert!(visible.iter().any(|entry| matches!(entry, Command(Action::ActivateTab(1)))));
    let missing =
        visible.iter().position(|entry| matches!(entry, Command(Action::ActivateTab(2)))).unwrap();
    assert_eq!(
        palette.disabled_reason_for_visible_index(missing),
        Some(DisabledReason::MissingTab)
    );
    palette.set_query("Activate Tab 3");
    assert_eq!(palette.highlighted(), Some(&Command(Action::ActivateTab(2))));
    assert!(palette.current().is_none());
}

#[test]
fn palette_query_height_scales_on_large_window() {
    use crate::overlays::PaletteLayout;
    // Huge window so the window-relative clamps never bind; only the
    // SIZE terms drive the layout, so a pure SIZE field (the query-row
    // height) must double at 2x. panel_padding is held at 0 so it does
    // not enter this assertion.
    let mut palette = CommandPalette::new();
    palette.open();
    let one = PaletteLayout::compute(&mut palette, 4000.0, 2400.0, 0.0, 1.0)
        .expect("open palette yields a layout");
    let two = PaletteLayout::compute(&mut palette, 4000.0, 2400.0, 0.0, 2.0)
        .expect("open palette yields a layout");
    assert_eq!(two.query_row.h, one.query_row.h * 2.0);
}

#[test]
fn palette_text_editing_supports_space_cjk_and_caret_movement() {
    let mut palette = CommandPalette::new();
    palette.open();
    for character in "rename".chars() {
        palette.input_char(character);
    }
    palette.input_char(' ');
    palette.input_char('标');
    palette.input_char('题');
    assert_eq!(palette.query(), "rename 标题");
    assert_eq!(palette.cursor(), "rename 标题".len());

    palette.move_cursor_left();
    palette.move_cursor_left();
    palette.input_char('-');
    assert_eq!(palette.query(), "rename -标题");
    palette.backspace();
    assert_eq!(palette.query(), "rename 标题");
}

#[test]
fn palette_core_text_edits_refilter_and_preserve_unicode_suffixes() {
    let mut palette = CommandPalette::new();
    palette.open();
    palette.set_query("rename 标题 tail");
    let filtered_len = palette.len();

    palette.apply_text_edit(crate::text_edit::TextEdit::DeletePreviousWord);

    assert_eq!(palette.query(), "rename 标题 ");
    assert_eq!(palette.cursor(), "rename 标题 ".len());
    assert!(palette.len() >= filtered_len, "editing the command query must refilter results");
}

/// Selection-only movement never refilters commands or resets the highlighted row.
#[test]
fn palette_selection_movement_keeps_filtered_rows_and_highlight() {
    let mut palette = CommandPalette::new();
    palette.open();
    palette.set_visible_rows(3);
    palette.set_query("tab");
    palette.move_selection_down();
    palette.move_selection_down();
    let (selected, scroll) = (palette.selected(), palette.scroll_offset());
    let visible: Vec<PaletteEntry> = palette.visible().into_iter().cloned().collect();
    assert_eq!(selected, 2, "test setup: a non-default row is highlighted");

    palette.select_all();
    assert_eq!(palette.selected_text(), Some("tab"));
    palette.extend_to(1);
    palette.apply_text_edit_extending(TextEdit::MoveForward);
    palette.set_cursor(0);
    palette.apply_text_edit(TextEdit::MoveEnd);
    palette.apply_text_edit_extending(TextEdit::MoveBackward);
    palette.apply_text_edit(TextEdit::MoveBackward);

    assert_eq!(palette.query(), "tab");
    assert_eq!((palette.selected(), palette.scroll_offset()), (selected, scroll));
    let after: Vec<PaletteEntry> = palette.visible().into_iter().cloned().collect();
    assert_eq!(after, visible);
}

/// Every query setter, reseed, open, close, and mode switch starts without a selection.
#[test]
fn palette_query_setters_and_mode_switches_clear_the_selection() {
    let mut palette = CommandPalette::new();
    let reseeds: [fn(&mut CommandPalette); 7] = [
        |palette| palette.open(),
        |palette| palette.open_tabs(),
        |palette| palette.close(),
        |palette| palette.set_query("other"),
        |palette| palette.start_rename_tab("title"),
        |palette| palette.start_rename_window("window"),
        |palette| palette.start_tab_color_picker("tab", Vec::new()),
    ];
    for reseed in reseeds {
        palette.set_query("seeded text");
        palette.select_all();
        assert!(palette.selected_range().is_some(), "test setup: text is selected");
        reseed(&mut palette);
        assert_eq!(palette.selected_range(), None);
        assert_eq!(palette.selected_text(), None, "copy has nothing to offer");
        assert_eq!(palette.cursor(), palette.query().len());
    }
}

/// Typed and whole-string input replace a selection once; control-only input preserves it.
#[test]
fn palette_input_replaces_the_selection_and_ignores_filtered_empty_text() {
    let mut palette = CommandPalette::new();
    palette.open();
    palette.set_query("zzzz tab");
    palette.set_cursor(0);
    palette.extend_to("zzzz ".len());
    assert!(palette.is_empty(), "test setup: the prefix hides every command");
    let before_hash = palette.presentation_hash();

    palette.input_str("\u{7}\r\n");
    assert_eq!(palette.query(), "zzzz tab");
    assert_eq!(palette.selected_text(), Some("zzzz "), "filtered-empty input keeps the selection");
    assert_eq!(palette.presentation_hash(), before_hash);

    palette.input_str("new\t ");
    assert_eq!(palette.query(), "new tab");
    assert_eq!(palette.cursor(), "new ".len());
    assert_eq!(palette.selected_range(), None);
    assert!(!palette.is_empty(), "the replacement refilters command rows");

    palette.select_all();
    palette.input_char('界');
    assert_eq!((palette.query(), palette.cursor()), ("界", "界".len()));
}

/// Deleting a selection removes it once, refilters, and ignores the caret-side word boundary.
#[test]
fn palette_deletion_over_a_selection_refilters_commands() {
    let mut palette = CommandPalette::new();
    palette.open();
    palette.set_query("zzzz rename");
    assert!(palette.is_empty(), "test setup: the prefix hides every command");
    palette.set_cursor("zzzz ".len());
    palette.extend_to(0);
    palette.apply_text_edit(TextEdit::DeletePreviousWord);
    assert_eq!((palette.query(), palette.cursor()), ("rename", 0));
    assert!(!palette.is_empty());
}

/// The retained-frame identity changes when only the anchor moves under an unchanged caret.
#[test]
fn palette_presentation_hash_tracks_the_selection_anchor() {
    let mut palette = CommandPalette::new();
    palette.open();
    palette.set_query("abcd");
    palette.set_cursor(2);
    let collapsed = palette.presentation_hash();
    palette.set_cursor(0);
    palette.extend_to(2);
    let from_start = palette.presentation_hash();
    palette.set_cursor(4);
    palette.extend_to(2);
    let from_end = palette.presentation_hash();
    assert_eq!(palette.cursor(), 2);
    assert_ne!(collapsed, from_start);
    assert_ne!(from_start, from_end);
    assert_ne!(collapsed, from_end);
}

/// A keymap binding the titlebar toggle lists it in the populated palette only on macOS, where the
/// titlebar can switch; elsewhere the binding still works but the palette keeps it hidden.
#[test]
fn a_bound_titlebar_toggle_is_listed_only_where_the_titlebar_switches() {
    let keymap = Keymap {
        meta: Meta { name: "titlebar".into(), version: "1.0".into() },
        bindings: vec![Binding {
            keys: "super+alt+shift+i".into(),
            action: ActionWrapper(Action::ToggleIntegratedTitlebar),
        }],
    };
    let mut palette = CommandPalette::new();
    palette.set_keymap(&keymap, &translator("en"));
    let listed = palette.all.contains(&Command(Action::ToggleIntegratedTitlebar));
    assert_eq!(listed, cfg!(target_os = "macos"));
    assert!(!palette_lists(&Action::ToggleIntegratedTitlebar) || cfg!(target_os = "macos"));
    assert!(palette_lists(&Action::ToggleStatusLine), "other actions are listed everywhere");
}

/// Each configured `run_in_new_tab` binding is listed once in the palette, by its label, with its
/// key as the hint; none is listed without a binding.
#[test]
fn configured_run_in_new_tab_bindings_are_listed() {
    let source = r#"
[meta]
name = "test"
version = "1"

[[binding]]
keys = "super+shift+b"
action = { run_in_new_tab = { argv = ["/usr/bin/top"], title = "Watch" } }

[[binding]]
keys = "super+shift+l"
action = { run_in_new_tab = { argv = ["/usr/bin/tail", "-f", "log.txt"] } }
"#;
    let keymap = Keymap::parse_resilient(source, "test").unwrap();
    let i18n = translator("en");
    let mut palette = CommandPalette::new();
    let runs = |palette: &CommandPalette| {
        palette
            .all
            .iter()
            .filter(|entry| matches!(entry, PaletteEntry::Command(Action::RunInNewTab(_))))
            .count()
    };
    assert_eq!(runs(&palette), 0, "nothing configured yet");
    palette.set_keymap(&keymap, &i18n);
    palette.set_keymap(&keymap, &i18n);
    assert_eq!(runs(&palette), 2, "one entry per binding, not duplicated");
    palette.set_context(CommandContext { window_available: true, ..Default::default() });
    palette.open();
    palette.set_query("Run: Watch");
    assert!(matches!(
        palette.highlighted(),
        Some(PaletteEntry::Command(Action::RunInNewTab(run))) if run.title.as_deref() == Some("Watch")
    ));
    palette.set_keymap(&Keymap::default(), &i18n);
    assert_eq!(runs(&palette), 0, "a reload without them drops them");
}

/// Two keys bound to the same `run_in_new_tab` action share one palette entry.
#[test]
fn two_keys_for_one_run_in_new_tab_share_an_entry() {
    let source = r#"
[meta]
name = "test"
version = "1"

[[binding]]
keys = "f8"
action = { run_in_new_tab = { argv = ["/usr/bin/top"], title = "Watch" } }

[[binding]]
keys = "f9"
action = { run_in_new_tab = { argv = ["/usr/bin/top"], title = "Watch" } }
"#;
    let keymap = Keymap::parse_resilient(source, "test").unwrap();
    assert_eq!(keymap.bindings.len(), 2, "both keys work");
    let mut palette = CommandPalette::new();
    palette.set_keymap(&keymap, &translator("en"));
    let entries = palette
        .all
        .iter()
        .filter(|entry| matches!(entry, PaletteEntry::Command(Action::RunInNewTab(_))))
        .count();
    assert_eq!(entries, 1);
}
