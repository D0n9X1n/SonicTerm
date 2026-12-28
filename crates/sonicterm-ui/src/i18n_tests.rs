use super::*;
use crate::command_label::CommandContext;
use crate::command_palette::PaletteEntry::Command;

/// Build a fixture without consulting process-global locale overrides.
pub(crate) fn translator(locale: &str) -> I18n {
    I18n {
        active: locale.parse().unwrap(),
        active_bundle: build_bundle(locale),
        fallback: build_bundle("en"),
    }
}

/// Every shipped locale parses, negotiates to itself, and serves a known message.
#[test]
fn shipped_locales_are_parseable_and_translatable() {
    for locale in SHIPPED_LOCALES {
        assert_eq!(negotiate(locale), *locale);
        let value = translator(locale).translate("menu-file-new-tab");
        assert!(!value.is_empty());
        assert_ne!(value, "menu-file-new-tab");
    }
}

/// Shipped command messages must translate while preserving English aliases and concrete numeric arguments.
#[test]
fn command_catalogs_supply_localized_templates() {
    for (locale, new_tab, resize) in [
        ("en", "New Tab", "Resize Pane Left by 37"),
        ("zh-CN", "新建标签页", "向左调整窗格 37 步"),
        ("ja", "新しいタブ", "ペインを左に 37 ステップ調整"),
    ] {
        let i18n = translator(locale);
        assert_eq!(i18n.translate("command-new-tab"), new_tab);
        assert_eq!(
            i18n.t_args("command-resize-pane", Some(&[("direction", "left"), ("amount", "37")])),
            resize
        );
        let literal = "my-theme {literal} 中文";
        assert!(i18n.t_args("command-apply-theme", Some(&[("name", literal)])).contains(literal));
    }
}

/// Every command identity has translated text while English labels and aliases remain searchable.
#[test]
fn command_catalogs_cover_existing_action_labels() {
    use crate::command_label::{descriptor, label, localized_label, localized_search_haystack};
    for locale in SHIPPED_LOCALES {
        let i18n = translator(locale);
        for action in crate::command_palette::all_actions() {
            let entry = descriptor(&action);
            assert!(
                i18n.active_bundle.get_message(entry.label_key).is_some(),
                "{locale}: {}",
                entry.label_key
            );
            let localized = localized_label(&action, &i18n);
            assert!(!localized.is_empty());
            assert_ne!(localized, entry.label_key);
            let haystack = localized_search_haystack(&action, &i18n);
            assert!(haystack.contains(&label(&action)));
            assert!(haystack.contains(&localized));
            for alias in entry.aliases {
                assert!(haystack.contains(alias));
            }
            if *locale == "en" {
                assert_eq!(localized, label(&action));
            }
        }
    }
}

/// Contract: the palette lists Memory Usage in every shipped locale with its translated label,
/// and its English aliases (`memory`, `ram`, `footprint`) stay searchable in each.
#[test]
fn memory_usage_command_is_listed_and_translated_in_every_locale() {
    use crate::command_label::{localized_label, localized_search_haystack};
    use sonicterm_cfg::keymap::Action;
    assert!(crate::command_palette::palette_actions().contains(&Action::ShowMemoryUsage));
    for (locale, expected) in
        [("en", "Memory Usage"), ("zh-CN", "内存占用"), ("ja", "メモリ使用量")]
    {
        let i18n = translator(locale);
        assert_eq!(localized_label(&Action::ShowMemoryUsage, &i18n), expected, "{locale}");
        let haystack = localized_search_haystack(&Action::ShowMemoryUsage, &i18n);
        for alias in ["memory", "mem", "ram", "usage", "footprint"] {
            assert!(haystack.contains(alias), "{locale} haystack lost {alias}");
        }
        assert_ne!(i18n.translate("memory-report-window-title"), "memory-report-window-title");
    }
}

/// Contract: the palette lists Agents… in every shipped locale with its translated label, and
/// its English aliases (`agent`, `mcp`, `disconnect`) stay searchable in each.
#[test]
fn agents_command_is_listed_and_translated_in_every_locale() {
    use crate::command_label::{localized_label, localized_search_haystack};
    use sonicterm_cfg::keymap::Action;
    assert!(crate::command_palette::palette_actions().contains(&Action::ShowAgents));
    for (locale, expected) in [("en", "Agents…"), ("zh-CN", "Agent…"), ("ja", "エージェント…")]
    {
        let i18n = translator(locale);
        assert_eq!(localized_label(&Action::ShowAgents, &i18n), expected, "{locale}");
        let haystack = localized_search_haystack(&Action::ShowAgents, &i18n);
        for alias in ["agent", "mcp", "disconnect"] {
            assert!(haystack.contains(alias), "{locale} haystack lost {alias}");
        }
    }
}

/// Missing action templates fall back wholly to English, even if the locale has translated enum words.
#[test]
fn command_labels_fall_back_to_existing_english_text() {
    use crate::command_label::{label, localized_label};
    let mut i18n = translator("ja");
    i18n.active_bundle = Bundle::new_concurrent(vec!["ja".parse().unwrap()]);
    i18n.active_bundle
        .add_resource(FluentResource::try_new("command-direction-left = 左\n".into()).unwrap())
        .unwrap();
    for action in crate::command_palette::all_actions() {
        assert_eq!(localized_label(&action, &i18n), label(&action));
    }
    i18n.fallback = Bundle::new_concurrent(vec!["en".parse().unwrap()]);
    for action in crate::command_palette::all_actions() {
        assert_eq!(localized_label(&action, &i18n), label(&action));
    }
    assert_eq!(i18n.translate("unknown-contract-key"), "unknown-contract-key");
}

/// Localized templates preserve concrete command arguments and their original units.
#[test]
fn localized_command_parameters_keep_their_values() {
    use crate::command_label::localized_label;
    use sonicterm_cfg::keymap::{Action, Direction};
    for locale in SHIPPED_LOCALES {
        let i18n = translator(locale);
        assert!(localized_label(&Action::ActivateTab(16), &i18n).contains("17"));
        assert!(localized_label(&Action::ResizePane { dir: Direction::Left, amount: 37 }, &i18n)
            .contains("37"));
        let theme = "my-theme {literal} 中文";
        assert!(localized_label(&Action::ApplyTheme(theme.into()), &i18n).contains(theme));
    }
}

/// Every category has a translated label and the fixed semantic order survives localization.
#[test]
fn command_categories_have_stable_order_and_localized_labels() {
    use crate::command_label::CommandCategory;
    assert!(CommandCategory::ALL.windows(2).all(|pair| pair[0] < pair[1]));
    for locale in SHIPPED_LOCALES {
        let i18n = translator(locale);
        for category in CommandCategory::ALL {
            let label = category.label(&i18n);
            assert!(!label.is_empty());
            assert!(!label.starts_with("command-category-"));
        }
    }
}

/// Palette rows and matching consume translated catalog text while English aliases remain usable.
#[test]
fn palette_localized_rows_and_queries_follow_the_active_catalog() {
    use crate::command_palette::CommandPalette;
    use crate::overlays::PaletteLayout;
    use sonicterm_cfg::keymap::{Action, Keymap};
    let mut palette = CommandPalette::new();
    palette.set_context(CommandContext {
        window_available: true,
        tab_count: 8,
        pane_available: true,
        ..CommandContext::default()
    });
    palette.open();
    palette.set_keymap(&Keymap::default(), &translator("en"));
    let canonical: Vec<_> = palette.visible().into_iter().cloned().collect();
    for (locale, query, expected) in [
        ("en", "New Tab", "New Tab"),
        ("zh-CN", "新建标签页", "新建标签页"),
        ("ja", "新しいタブ", "新しいタブ"),
    ] {
        palette.set_keymap(&Keymap::default(), &translator(locale));
        palette.set_query(query);
        assert_eq!(palette.current(), Some(&Command(Action::NewTab)), "{locale}");
        let layout = PaletteLayout::compute(&mut palette, 1200.0, 800.0, 0.0, 1.0).unwrap();
        assert_eq!(layout.row_labels.first().map(String::as_str), Some(expected));
        palette.set_query("create");
        assert!(palette.visible().contains(&&Command(Action::NewTab)));
        palette.set_query("cmd+q");
        assert!(palette.visible().contains(&&Command(Action::QuitApp)));
        palette.set_query("");
        let actions: Vec<_> = palette.visible().into_iter().cloned().collect();
        assert_eq!(actions, canonical);
    }
}

/// Refresh keeps command identity across changed fuzzy ranks without moving the query caret.
#[test]
fn palette_locale_refresh_preserves_selected_action_and_valid_scroll() {
    use crate::command_palette::CommandPalette;
    use sonicterm_cfg::keymap::Action;
    let mut palette = CommandPalette::new();
    palette.set_context(CommandContext {
        window_available: true,
        tab_count: 8,
        pane_available: true,
        ..CommandContext::default()
    });
    palette.open();
    palette.set_list_height(4 * crate::command_palette::ROW_HEIGHT);
    for _ in 0..12 {
        palette.move_selection_down();
    }
    let action = palette.current().cloned();
    let scroll = palette.scroll_offset();
    palette.set_locale(&translator("ja"));
    assert_eq!(palette.current(), action.as_ref());
    assert_eq!(palette.scroll_offset(), scroll);
    let mut translated = translator("ja");
    translated.active_bundle = Bundle::new_concurrent(vec!["ja".parse().unwrap()]);
    translated
        .active_bundle
        .add_resource(
            FluentResource::try_new(
                "command-new-window = 自定义条目\ncommand-new-tab = 自定义条目\ncommand-reload-config = 自定义条目\n".into(),
            )
            .unwrap(),
        )
        .unwrap();
    palette.set_locale(&translated);
    palette.set_query("自定义条目");
    palette.move_cursor_left();
    let cursor = palette.cursor();
    let window_index = palette
        .visible()
        .iter()
        .position(|action| **action == Command(Action::NewWindow))
        .expect("translated query finds the window action");
    for _ in 0..window_index {
        palette.move_selection_down();
    }
    translated.active_bundle = Bundle::new_concurrent(vec!["ja".parse().unwrap()]);
    translated
        .active_bundle
        .add_resource(
            FluentResource::try_new(
                "command-new-window = 自定义条目\ncommand-new-tab = other\ncommand-reload-config = 自定义条目\n".into(),
            )
            .unwrap(),
        )
        .unwrap();
    let previous = palette.selected();
    palette.set_locale(&translated);
    assert_eq!(palette.current(), Some(&Command(Action::NewWindow)));
    assert_ne!(
        palette.selected(),
        previous,
        "removing the preceding localized match changes the index"
    );
    assert_eq!(palette.query(), "自定义条目");
    assert_eq!(palette.cursor(), cursor);
    palette.set_query("新しいタブ");
    assert!(palette.is_empty());
    palette.set_locale(&translator("ja"));
    assert_eq!(palette.current(), Some(&Command(Action::NewTab)));
}

/// Keymap refresh owns labels and hints together, removing stale bound actions and preserving live selection.
#[test]
fn palette_locale_keymap_refresh_and_clone_keep_concrete_records_aligned() {
    use crate::command_palette::CommandPalette;
    use sonicterm_cfg::keymap::{Action, ActionWrapper, Binding, Keymap, Meta};
    let theme = Action::ApplyTheme("literal-theme {name}".into());
    let mut keymap = Keymap {
        meta: Meta { name: "localized".into(), version: "1.0".into() },
        bindings: vec![Binding { keys: "ctrl+alt+y".into(), action: ActionWrapper(theme.clone()) }],
    };
    let i18n = translator("zh-CN");
    let mut palette = CommandPalette::new();
    palette.set_context(CommandContext {
        window_available: true,
        tab_count: 8,
        pane_available: true,
        ..CommandContext::default()
    });
    palette.open();
    palette.set_keymap(&keymap, &i18n);
    palette.set_query("literal-theme");
    assert_eq!(palette.current(), Some(&Command(theme.clone())));
    assert_eq!(
        palette.label_for_visible_index(0),
        Some(crate::command_label::localized_label(&theme, &i18n).as_str())
    );
    let cloned = palette.clone();
    assert_eq!(cloned.current(), Some(&Command(theme.clone())));
    assert_eq!(cloned.presentation_hash(), palette.presentation_hash());
    keymap.bindings.insert(
        0,
        Binding {
            keys: "alt+x".into(),
            action: ActionWrapper(Action::ApplyTheme("other-theme".into())),
        },
    );
    palette.set_keymap(&keymap, &i18n);
    assert_eq!(palette.current(), Some(&Command(theme.clone())));
    let expected = crate::command_label::pretty_keys("ctrl+alt+y");
    palette.set_query(&expected);
    assert_eq!(palette.current(), Some(&Command(theme.clone())));
    assert_eq!(palette.shortcut_hint_for_visible_index(0), Some(expected.as_str()));
    palette.set_keymap(&Keymap::default(), &i18n);
    assert!(palette.is_empty());
    palette.set_query("literal-theme");
    assert!(palette.is_empty());
    assert_eq!(
        cloned.current(),
        Some(&Command(theme.clone())),
        "clone owns its presentation records"
    );
}

/// Noncommand rows keep their mode-specific indices while later Commands opens use refreshed locale and bindings.
#[test]
fn palette_locale_refresh_in_other_modes_preserves_rows_but_refreshes_commands() {
    use crate::command_palette::{CommandPalette, CommandPaletteMode, TabColorChoice};
    use sonicterm_cfg::keymap::{Action, ActionWrapper, Binding, Keymap, Meta};
    let action = Action::ApplyTheme("new-binding".into());
    let keymap = Keymap {
        meta: Meta { name: "mode-refresh".into(), version: "1.0".into() },
        bindings: vec![Binding {
            keys: "ctrl+alt+y".into(),
            action: ActionWrapper(action.clone()),
        }],
    };
    for mode in [
        CommandPaletteMode::RenameTab,
        CommandPaletteMode::RenameWindow,
        CommandPaletteMode::TabColor,
        CommandPaletteMode::Confirm,
    ] {
        let mut palette = CommandPalette::new();
        palette.set_context(CommandContext {
            window_available: true,
            tab_count: 8,
            pane_available: true,
            ..CommandContext::default()
        });
        match mode {
            CommandPaletteMode::RenameTab => {
                palette.start_rename_tab("title 中文");
                palette.move_cursor_left();
            }
            CommandPaletteMode::TabColor => {
                palette.start_tab_color_picker(
                    "title 中文",
                    vec![
                        TabColorChoice { name: "reset".into(), hex: None },
                        TabColorChoice { name: "red".into(), hex: Some("#ff0000".into()) },
                        TabColorChoice { name: "blue".into(), hex: Some("#0000ff".into()) },
                    ],
                );
                palette.set_list_height(crate::command_palette::ROW_HEIGHT);
                palette.move_selection_up();
            }
            CommandPaletteMode::RenameWindow => {
                palette.start_rename_window("title 中文");
                palette.move_cursor_left();
            }
            CommandPaletteMode::Confirm => {
                palette.start_confirm("title 中文", "Apply", "Cancel", vec!["item".into()]);
                palette.move_selection_up();
            }
            CommandPaletteMode::Commands
            | CommandPaletteMode::StatusSegments
            | CommandPaletteMode::Picker
            | CommandPaletteMode::Agents => unreachable!(),
        }
        let before = (
            palette.query().to_string(),
            palette.cursor(),
            palette.selected(),
            palette.scroll_offset(),
            palette.len(),
            palette.selected_tab_color().cloned(),
        );
        palette.set_locale(&translator("ja"));
        palette.set_keymap(&keymap, &translator("ja"));
        assert_eq!(palette.mode(), mode);
        assert_eq!(
            (
                palette.query().to_string(),
                palette.cursor(),
                palette.selected(),
                palette.scroll_offset(),
                palette.len(),
                palette.selected_tab_color().cloned()
            ),
            before
        );
        assert!(palette.current().is_none());
        assert!(palette.visible().is_empty());
        if mode == CommandPaletteMode::TabColor {
            palette.move_selection_down();
            assert_eq!(palette.selected(), 0, "color navigation still wraps at the color count");
        }
        palette.open();
        palette.set_query("新しいタブ");
        assert_eq!(palette.current(), Some(&Command(Action::NewTab)));
        palette.set_query("new-binding");
        assert_eq!(palette.current(), Some(&Command(action.clone())));
        assert_eq!(palette.label_for_visible_index(0), Some("テーマを適用：new-binding"));
        palette.close();
        assert_eq!(palette.mode(), CommandPaletteMode::Commands);
        assert!(palette.visible().contains(&&Command(action.clone())));
    }
}

/// Locale, keymap, and context refreshes preserve a reversed text selection in the same field.
#[test]
fn palette_refreshes_preserve_reversed_text_selection() {
    use crate::command_palette::{CommandPalette, CommandPaletteMode};
    use sonicterm_cfg::keymap::{Action, ActionWrapper, Binding, Keymap, Meta};

    let keymap = Keymap {
        meta: Meta { name: "selection-refresh".into(), version: "1.0".into() },
        bindings: vec![Binding {
            keys: "ctrl+alt+y".into(),
            action: ActionWrapper(Action::ToggleTabBar),
        }],
    };
    for mode in [
        CommandPaletteMode::Commands,
        CommandPaletteMode::RenameTab,
        CommandPaletteMode::RenameWindow,
    ] {
        let mut palette = CommandPalette::new();
        match mode {
            CommandPaletteMode::Commands => {
                palette.open();
                palette.set_query("a你🙂z");
            }
            CommandPaletteMode::RenameTab => palette.start_rename_tab("a你🙂z"),
            CommandPaletteMode::RenameWindow => palette.start_rename_window("a你🙂z"),
            CommandPaletteMode::TabColor
            | CommandPaletteMode::Confirm
            | CommandPaletteMode::StatusSegments
            | CommandPaletteMode::Picker
            | CommandPaletteMode::Agents => unreachable!(),
        }
        palette.set_cursor("a你🙂".len());
        palette.extend_to("a".len());
        let snapshot = |palette: &CommandPalette| {
            (
                palette.query().to_owned(),
                palette.cursor(),
                palette.selected_range(),
                palette.selected_text().map(str::to_owned),
            )
        };
        let expected = snapshot(&palette);
        assert_eq!(expected.3.as_deref(), Some("你🙂"));
        palette.set_locale(&translator("ja"));
        assert_eq!(snapshot(&palette), expected, "locale: {mode:?}");
        palette.set_keymap(&keymap, &translator("en"));
        assert_eq!(snapshot(&palette), expected, "keymap: {mode:?}");
        palette.set_context(CommandContext {
            window_available: true,
            tab_count: 2,
            pane_available: true,
            read_only: true,
            ..CommandContext::default()
        });
        assert_eq!(snapshot(&palette), expected, "context: {mode:?}");
    }
}

/// Cached display identity changes on locale or binding edits but stays stable for equivalent refreshes.
#[test]
fn palette_presentation_identity_tracks_cached_text_not_refresh_count() {
    use crate::command_palette::CommandPalette;
    use sonicterm_cfg::keymap::{Action, ActionWrapper, Binding, Keymap, Meta};
    let mut palette = CommandPalette::new();
    palette.set_context(CommandContext {
        window_available: true,
        tab_count: 8,
        pane_available: true,
        ..CommandContext::default()
    });
    palette.set_locale(&translator("en"));
    let english = palette.presentation_hash();
    palette.set_locale(&translator("en"));
    assert_eq!(palette.presentation_hash(), english);
    palette.set_locale(&translator("ja"));
    let japanese = palette.presentation_hash();
    assert_ne!(japanese, english);
    palette.set_locale(&translator("ja"));
    assert_eq!(palette.presentation_hash(), japanese);
    let keymap = Keymap {
        meta: Meta { name: "identity".into(), version: "1.0".into() },
        bindings: vec![Binding {
            keys: "ctrl+alt+y".into(),
            action: ActionWrapper(Action::ToggleTabBar),
        }],
    };
    palette.set_keymap(&keymap, &translator("ja"));
    let bound = palette.presentation_hash();
    assert_ne!(bound, japanese);
    palette.set_keymap(&keymap, &translator("ja"));
    assert_eq!(palette.presentation_hash(), bound);
}

/// Actual layout chrome uses the shipped locale while retaining literal query and tab-title text.
#[test]
fn palette_chrome_localizes_every_mode_without_changing_geometry() {
    use crate::command_palette::{CommandPalette, TabColorChoice};
    use crate::overlays::PaletteLayout;
    let mut baseline = None;
    for (locale, placeholder, none, hint, recent, rename, rename_hint, color, color_hint) in [
        (
            "en",
            "Type a command…",
            "No commands found",
            "Try settings, split, font, shortcut",
            "Recent",
            "New tab title…",
            "↵ rename · esc cancel",
            "Color for literal {name} 中文",
            "↑↓ choose color · ↵ apply · esc cancel",
        ),
        (
            "zh-CN",
            "输入命令…",
            "未找到命令",
            "试试设置、分屏、字体、快捷键",
            "最近使用",
            "新标签页标题…",
            "↵ 重命名 · esc 取消",
            "literal {name} 中文 的颜色",
            "↑↓ 选择颜色 · ↵ 应用 · esc 取消",
        ),
        (
            "ja",
            "コマンドを入力…",
            "コマンドが見つかりません",
            "設定、分割、フォント、ショートカットを試してください",
            "最近使用した項目",
            "新しいタブ名…",
            "↵ 名前を変更 · esc キャンセル",
            "literal {name} 中文 の色",
            "↑↓ 色を選択 · ↵ 適用 · esc キャンセル",
        ),
    ] {
        let mut palette = CommandPalette::new();
        palette.set_context(CommandContext {
            window_available: true,
            tab_count: 8,
            pane_available: true,
            ..CommandContext::default()
        });
        palette.set_locale(&translator(locale));
        palette.open();
        let layout = PaletteLayout::compute(&mut palette, 1200.0, 800.0, 3.0, 1.5).unwrap();
        assert_eq!(layout.query_placeholder.as_deref(), Some(placeholder), "{locale}");
        assert_eq!(layout.footer, None, "the plain list has no footer");
        assert_eq!(
            layout.headings[0].label,
            crate::command_label::CommandCategory::Tabs.label(&translator(locale)),
            "nothing has run yet"
        );
        let geometry = (layout.border, layout.query_row, layout.list);
        if let Some(expected) = baseline {
            assert_eq!(geometry, expected);
        } else {
            baseline = Some(geometry);
        }
        palette.set_query("zzzzzzzz");
        let layout = PaletteLayout::compute(&mut palette, 1200.0, 800.0, 3.0, 1.5).unwrap();
        assert_eq!(layout.empty_label.as_deref(), Some(none));
        assert_eq!(layout.empty_hint.as_deref(), Some(hint));
        assert_eq!(layout.footer, None);
        palette.note_run(&Command(sonicterm_cfg::keymap::Action::NewTab));
        palette.open();
        let layout = PaletteLayout::compute(&mut palette, 1200.0, 800.0, 3.0, 1.5).unwrap();
        assert_eq!(layout.headings[0].label, recent);
        palette.start_rename_tab("");
        let layout = PaletteLayout::compute(&mut palette, 1200.0, 800.0, 3.0, 1.5).unwrap();
        assert_eq!(layout.query_placeholder.as_deref(), Some(rename));
        assert_eq!(layout.footer.unwrap().label, rename_hint);
        palette.set_query("literal {name} 中文");
        palette.move_cursor_left();
        let query = palette.query().to_string();
        let caret = palette.cursor();
        palette.set_locale(&translator(locale));
        assert_eq!(palette.query(), query);
        assert_eq!(palette.cursor(), caret);
        palette.start_tab_color_picker(
            "literal {name} 中文",
            vec![TabColorChoice { name: "user color".into(), hex: Some("#123456".into()) }],
        );
        let layout = PaletteLayout::compute(&mut palette, 1200.0, 800.0, 3.0, 1.5).unwrap();
        assert_eq!(layout.query_label, color);
        assert_eq!(layout.footer.unwrap().label, color_hint);
        assert_eq!(layout.row_labels, ["user color"], "the field already names the tab");
    }
}

/// Missing chrome translations remain English instead of showing message keys.
#[test]
fn palette_chrome_falls_back_to_english_without_raw_keys() {
    use crate::command_palette::CommandPalette;
    use crate::overlays::PaletteLayout;
    let mut i18n = translator("ja");
    i18n.active_bundle = Bundle::new_concurrent(vec!["ja".parse().unwrap()]);
    i18n.fallback = Bundle::new_concurrent(vec!["en".parse().unwrap()]);
    let mut palette = CommandPalette::new();
    palette.set_context(CommandContext {
        window_available: true,
        tab_count: 8,
        pane_available: true,
        ..CommandContext::default()
    });
    palette.open();
    palette.set_locale(&i18n);
    let layout = PaletteLayout::compute(&mut palette, 1200.0, 800.0, 0.0, 1.0).unwrap();
    assert_eq!(layout.query_placeholder.as_deref(), Some("Type a command…"));
    palette.note_run(&Command(sonicterm_cfg::keymap::Action::QuitApp));
    palette.open();
    let layout = PaletteLayout::compute(&mut palette, 1200.0, 800.0, 0.0, 1.0).unwrap();
    assert_eq!(layout.headings[0].label, "Recent");
}

/// Chrome-only catalog changes invalidate retained display identity even with unchanged action labels.
#[test]
fn palette_chrome_identity_includes_whole_phrase_ordering() {
    use crate::command_palette::{CommandPalette, TabColorChoice};
    use crate::overlays::PaletteLayout;
    let mut palette = CommandPalette::new();
    palette.set_context(CommandContext {
        window_available: true,
        tab_count: 8,
        pane_available: true,
        ..CommandContext::default()
    });
    palette.open();
    let original = palette.presentation_hash();
    let mut i18n = translator("en");
    i18n.active_bundle = Bundle::new_concurrent(vec!["en".parse().unwrap()]);
    i18n.active_bundle
        .add_resource(
            FluentResource::try_new(
                "palette-placeholder = Run what?\npalette-color-title = [{ $title }] chosen\n"
                    .into(),
            )
            .unwrap(),
        )
        .unwrap();
    palette.set_locale(&i18n);
    assert_ne!(palette.presentation_hash(), original);
    let layout = PaletteLayout::compute(&mut palette, 1200.0, 800.0, 0.0, 1.0).unwrap();
    assert_eq!(layout.query_placeholder.as_deref(), Some("Run what?"));
    palette.start_tab_color_picker(
        "literal {title}",
        vec![TabColorChoice { name: "one".into(), hex: None }],
    );
    let layout = PaletteLayout::compute(&mut palette, 1200.0, 800.0, 0.0, 1.0).unwrap();
    assert_eq!(layout.query_label, "[literal {title}] chosen");
}

/// A disabled row says why at its right in the shipped language while the command stays discoverable.
#[test]
fn palette_notes_localize_disabled_reasons_and_keep_row_alignment() {
    use crate::command_palette::CommandPalette;
    use crate::overlays::PaletteLayout;
    for (locale, expected) in [
        ("en", "No text selected"),
        ("zh-CN", "未选择文本"),
        ("ja", "テキストが選択されていません"),
    ] {
        let mut palette = CommandPalette::new();
        palette.set_context(CommandContext {
            window_available: true,
            tab_count: 1,
            pane_available: true,
            ..CommandContext::default()
        });
        palette.set_locale(&translator(locale));
        palette.open();
        palette.set_query("Copy to Clipboard");
        let layout = PaletteLayout::compute(&mut palette, 1400.0, 1000.0, 0.0, 1.5).unwrap();
        assert_eq!(layout.row_notes.first().and_then(|text| text.as_deref()), Some(expected));
        assert_eq!(layout.row_disabled.first(), Some(&true));
        assert_eq!(layout.row_notes.len(), layout.rows.len());
        assert_eq!(layout.row_disabled.len(), layout.rows.len());
        assert!(palette.current().is_none());
    }
}

/// Live tab labels localize around literal titles and keep English target queries usable.
#[test]
fn go_to_tab_labels_preserve_titles_and_english_queries() {
    use crate::command_palette::{CommandPalette, PaletteEntry};
    use crate::tabs::{Tab, TabBar};
    let mut tabs = TabBar::new();
    let title = "literal {title} 中文";
    let id = tabs.push(Tab::new(title));
    for (locale, expected) in [
        ("en", "Go to Tab 1: literal {title} 中文"),
        ("zh-CN", "切换到标签页 1：literal {title} 中文"),
        ("ja", "タブ 1 に移動：literal {title} 中文"),
    ] {
        let mut palette = CommandPalette::new();
        palette.set_context(CommandContext {
            window_available: true,
            tab_count: 1,
            ..CommandContext::default()
        });
        let i18n = translator(locale);
        palette.set_locale(&i18n);
        palette.set_tabs(&tabs, &i18n);
        palette.open();
        palette.set_query(expected);
        assert!(
            matches!(palette.current(), Some(PaletteEntry::Tab { id: selected, .. }) if *selected == id)
        );
        assert_eq!(palette.label_for_visible_index(0), Some(expected));
        palette.set_query("Go to Tab");
        assert!(
            matches!(palette.current(), Some(PaletteEntry::Tab { id: selected, .. }) if *selected == id)
        );
        assert_eq!(palette.shortcut_hint_for_visible_index(0), None);
    }
}

/// Invalid locale tags fall back to English rather than leaking an unsupported tag.
#[test]
fn invalid_locale_negotiates_to_english() {
    assert_eq!(negotiate("not a locale"), "en");
}

/// Missing message ids remain visible as their key after active and English lookup fail.
#[test]
fn missing_message_returns_its_key() {
    assert_eq!(translator("ja").translate("missing-contract-key"), "missing-contract-key");
}

/// Reload replaces future translations without retaining the previous bundle.
#[test]
fn reload_switches_the_active_locale() {
    let expected = pick_locale(Some("ja"));
    let expected_label = translator(&expected).translate("menu-file-new-tab");
    let mut i18n = translator("en");

    i18n.reload_locale(Some("ja"));

    assert_eq!(i18n.locale(), expected);
    assert_eq!(i18n.translate("menu-file-new-tab"), expected_label);
}

/// Contract: the default-handler command is a palette action with no shortcut hint, its label
/// on each OS names what it changes, and every locale translates all three labels and finds the
/// command by English and localized "default" keywords.
#[test]
fn default_handlers_command_is_registered_and_translated() {
    use crate::command_label::{
        default_handlers_label, default_handlers_label_key, localized_search_haystack,
        DefaultHandlersPlatform,
    };
    use sonicterm_cfg::keymap::Action;
    assert!(crate::command_palette::palette_actions().contains(&Action::SetDefaultHandlers));
    assert_eq!(
        default_handlers_label(DefaultHandlersPlatform::Mac),
        "Set SonicTerm as Default for Scripts, Executables and Terminal Links…"
    );
    assert_eq!(
        default_handlers_label(DefaultHandlersPlatform::Linux),
        "Set SonicTerm as Default for Shell Scripts…"
    );
    assert_eq!(
        default_handlers_label(DefaultHandlersPlatform::Windows),
        "Choose SonicTerm in Default Apps…"
    );
    for (locale, keyword) in [("en", "default"), ("zh-CN", "默认"), ("ja", "既定")] {
        let i18n = translator(locale);
        for platform in [
            DefaultHandlersPlatform::Mac,
            DefaultHandlersPlatform::Linux,
            DefaultHandlersPlatform::Windows,
        ] {
            let key = default_handlers_label_key(platform);
            assert!(i18n.active_bundle.get_message(key).is_some(), "{locale}: {key}");
        }
        for key in [
            "palette-confirm-footer",
            "default-handlers-title-change",
            "default-handlers-title-windows",
            "default-handlers-apply",
            "default-handlers-open-settings",
            "default-handlers-cancel",
            "close-confirm-title-pane",
            "close-confirm-title-tab",
            "close-confirm-title-window",
            "close-confirm-title-quit",
            "close-confirm-apply",
            "close-confirm-quit",
            "close-confirm-cancel",
            "close-confirm-running",
            "close-confirm-running-unnamed",
            "close-confirm-more",
        ] {
            assert!(i18n.active_bundle.get_message(key).is_some(), "{locale}: {key}");
        }
        let haystack = localized_search_haystack(&Action::SetDefaultHandlers, &i18n);
        for alias in ["default", "handler", "terminal", "open with", keyword] {
            assert!(haystack.contains(alias), "{locale} haystack lost {alias}");
        }
    }
    let mut palette = crate::command_palette::CommandPalette::new();
    palette.set_keymap(&sonicterm_cfg::keymap::Keymap::default(), &translator("en"));
    palette.open();
    palette.set_query("default handler");
    let index = palette
        .visible()
        .iter()
        .position(|entry| matches!(entry, Command(Action::SetDefaultHandlers)))
        .expect("keywords find the command");
    assert_eq!(palette.shortcut_hint_for_visible_index(index), None);
}

/// `exactly` serves the requested shipped locale even while `SONIC_LOCALE` names another one, so a
/// test that pins its translator reads the same text on every developer machine.
#[test]
fn exactly_ignores_the_process_locale_override() {
    for (requested, expected) in [("en", "en"), ("ja", "ja"), ("zh-CN", "zh-CN"), ("xx", "en")] {
        let i18n = I18n::exactly(requested);
        assert_eq!(i18n.locale(), expected, "{requested}");
        assert_eq!(
            i18n.translate("menu-file-new-tab"),
            translator(expected).translate("menu-file-new-tab"),
            "{requested}"
        );
    }
}
