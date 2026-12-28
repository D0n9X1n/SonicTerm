//! Startup must deliver a complete localized command catalog before the palette first opens.

use super::{App, CommandPalette, Config, Keymap, Theme};
use crate::lib_tests::CountAllocations;
use sonicterm_cfg::keymap::{Action, ActionWrapper, Binding, Meta};
use sonicterm_ui::{
    command_label::{pretty_keys, CommandContext, DisabledReason},
    command_palette::{
        PaletteEntry::{self, Command},
        ROW_HEIGHT,
    },
    i18n::I18n,
    tabs::{Tab, TabBar},
};

fn custom_keymap() -> Keymap {
    let bind = |keys: &str, action| Binding { keys: keys.into(), action: ActionWrapper(action) };
    Keymap {
        meta: Meta { name: "palette".into(), version: "1.0".into() },
        bindings: vec![
            bind("ctrl+alt+y", Action::ApplyTheme("midnight".into())),
            bind("super+shift+x", Action::ApplyTheme("midnight".into())),
            bind("ctrl+alt+t", Action::NewTab),
            bind("ctrl+alt+3", Action::ActivateTab(37)),
            bind("ctrl+alt+i", Action::ToggleIntegratedTitlebar),
        ],
    }
}

/// The public default construction and refresh sequence is the behavioral and allocation oracle.
fn two_step(keymap: &Keymap, i18n: &I18n) -> CommandPalette {
    let mut palette = CommandPalette::new();
    palette.set_keymap(keymap, i18n);
    palette
}

fn assert_palette(actual: &CommandPalette, expected: &CommandPalette) {
    assert_eq!(actual.is_open(), expected.is_open());
    assert_eq!(actual.mode(), expected.mode());
    assert_eq!(actual.tabs_only(), expected.tabs_only());
    assert_eq!(actual.session(), expected.session());
    assert_eq!(actual.query(), expected.query());
    assert_eq!(actual.cursor(), expected.cursor());
    assert_eq!(actual.selected_range(), expected.selected_range());
    assert_eq!(actual.selected(), expected.selected());
    assert_eq!(actual.highlighted(), expected.highlighted());
    assert_eq!(actual.current(), expected.current());
    assert_eq!(actual.scroll_offset(), expected.scroll_offset());
    assert_eq!(actual.list_height(), expected.list_height());
    assert_eq!(actual.presentation_hash(), expected.presentation_hash());
    assert_eq!(actual.visible(), expected.visible());
    assert_eq!(actual.len(), expected.len());
    for index in 0..expected.len() {
        assert_eq!(actual.label_for_visible_index(index), expected.label_for_visible_index(index));
        assert_eq!(actual.note_for_visible_index(index), expected.note_for_visible_index(index));
        assert_eq!(
            actual.shortcut_hint_for_visible_index(index),
            expected.shortcut_hint_for_visible_index(index)
        );
        assert_eq!(
            actual.disabled_reason_for_visible_index(index),
            expected.disabled_reason_for_visible_index(index)
        );
    }
}

/// Availability changes affect paint and execution, not matching. Count only the context
/// change, with a real query rebuild as the positive control and a scrolled tab target.
#[test]
fn palette_context_changes_reuse_the_ranked_results() {
    let i18n = I18n::exactly("en");
    let mut tabs = TabBar::new();
    for index in 0..8 {
        tabs.push(Tab::new(format!("session {index}")));
    }
    let mut costs = Vec::new();
    for (tabs_only, query) in [(false, ""), (false, "Copy to Clipboard"), (true, "session")] {
        let mut palette = CommandPalette::with_keymap(&custom_keymap(), &i18n);
        palette.set_tabs(&tabs, &i18n);
        if tabs_only {
            palette.open_tabs();
        } else {
            palette.open();
        }
        let counter = CountAllocations::start();
        // The grouped list can reuse its storage, so a ranked query is the counted rebuild.
        palette.set_query("tab");
        palette.set_query(query);
        let rebuilds = counter.count();
        drop(counter);
        assert!(rebuilds > 0);
        palette.set_list_height(2 * ROW_HEIGHT);
        let target = if tabs_only {
            palette.len() - 1
        } else {
            palette
                .visible()
                .iter()
                .position(|entry| **entry == Command(Action::CopyToClipboard))
                .unwrap()
        };
        assert!(palette.select_visible_index(target));
        palette.select_all();
        let before = palette.clone();
        let enabled = CommandContext {
            window_available: true,
            pane_available: true,
            selection_available: true,
            tab_count: tabs.len(),
            ..CommandContext::default()
        };
        for context in [enabled, CommandContext::default()] {
            let hash = palette.presentation_hash();
            let counter = CountAllocations::start();
            palette.set_context(context);
            let allocations = counter.count();
            drop(counter);
            costs.push(allocations);
            assert_ne!(palette.presentation_hash(), hash);
            assert_eq!(palette.visible(), before.visible());
            assert_eq!(palette.highlighted(), before.highlighted());
            assert_eq!(palette.selected(), target);
            assert_eq!(palette.scroll_offset(), before.scroll_offset());
            assert_eq!(palette.selected_range(), before.selected_range());
            assert_eq!(palette.cursor(), before.cursor());
            if context.window_available {
                assert_eq!(palette.current(), before.highlighted());
                assert_eq!(palette.disabled_reason_for_visible_index(target), None);
            } else {
                assert_eq!(palette.current(), None);
                assert_eq!(
                    palette.disabled_reason_for_visible_index(target),
                    Some(DisabledReason::NoWindow)
                );
            }
        }
        assert_palette(&palette, &before);
    }
    assert_eq!(costs, [0; 6], "enable/disable for grouped, fuzzy and tab-only results");
}

/// Count warmed construction and first use separately. Keep keymap parsing, translator setup,
/// assertions and App services outside both scopes so only palette work contributes.
#[test]
fn configured_startup_allocates_less_than_two_step_construction() {
    let configured = CommandPalette::with_keymap;
    let mut counts = Vec::new();
    for locale in ["en", "zh-CN"] {
        let i18n = I18n::exactly(locale);
        for keymap in [Keymap::default(), custom_keymap()] {
            let measure = |build: fn(&Keymap, &I18n) -> CommandPalette| {
                let counter = CountAllocations::start();
                let palette = std::hint::black_box(build(&keymap, &i18n));
                let allocations = counter.count();
                drop(counter);
                (palette, allocations)
            };
            drop(two_step(&keymap, &i18n));
            drop(configured(&keymap, &i18n));
            let (mut expected, baseline) = measure(two_step);
            let (mut actual, startup) = measure(configured);
            assert!(baseline > 0 && startup > 0, "both catalogs must be materialized");
            // Open alone need not touch the presentation. Count the first reads and search
            // before any comparison can populate a lazy cache, keeping the open-only gate too.
            let first_use = |palette: &mut CommandPalette| {
                let counter = CountAllocations::start();
                palette.open();
                let open = counter.count();
                let _ = std::hint::black_box(palette.presentation_hash());
                for index in 0..palette.len() {
                    let _ = std::hint::black_box(palette.label_for_visible_index(index));
                    let _ = std::hint::black_box(palette.shortcut_hint_for_visible_index(index));
                }
                let through_reads = counter.count();
                palette.set_query("tab");
                let _ = std::hint::black_box(palette.highlighted());
                (open, through_reads - open, counter.count() - through_reads)
            };
            // Prime shared matcher state without touching either measured palette's first use.
            let _ = first_use(&mut two_step(&keymap, &i18n));
            let (ordinary_open, ordinary_reads, ordinary_search) = first_use(&mut expected);
            let (open, reads, search) = first_use(&mut actual);
            assert!(open <= ordinary_open, "no deferred catalog build");
            assert!(reads <= ordinary_reads, "no deferred first presentation");
            assert!(search <= ordinary_search, "no deferred search catalog");
            assert!(!actual.is_empty());
            assert_palette(&actual, &expected);
            actual.set_query("");
            expected.set_query("");
            assert_palette(&actual, &expected);
            counts.push((locale, keymap.meta.name, baseline, startup));
        }
    }
    assert!(counts.iter().all(|(_, _, baseline, startup)| startup < baseline), "{counts:?}");
}

/// Allocation counts isolate the UI component. Pin the session's use of that same constructor
/// because an extra default build or refresh is invisible in the resulting palette state.
#[test]
fn session_builds_the_configured_palette_once() {
    let (_, bare) = crate::app::source_scan_support::code_views(include_str!("session.rs"));
    let body = bare.split_once("fn new_with_proxy_and_normalizer(").unwrap().1;
    let code: String = body.split_once("\n    }\n").unwrap().0.split_whitespace().collect();
    assert_eq!(code.matches("CommandPalette::with_keymap(&keymap,&i18n)").count(), 1);
    assert_eq!(code.matches("CommandPalette::").count(), 1);
    assert!(!code.contains(".set_keymap("));
}

/// Exercise the real session constructor, not just a UI entry point. A new App must start clean
/// even after a different keymap, language, filter, selection and live tab were in use.
#[test]
fn session_palette_matches_the_closed_catalog_and_first_open_in_both_locales() {
    sonicterm_ui::tabbar_view::with_scoped_tab_width_limits(|| {
        sonicterm_ui::tab_icons::with_scoped_tab_icons(|| {
            for locale in ["en", "zh-CN"] {
                let i18n = I18n::exactly(locale);
                for keymap in [custom_keymap(), Keymap::default()] {
                    let config = Config { locale: locale.into(), ..Config::default() };
                    let mut expected = two_step(&keymap, &i18n);
                    let mut app = App::new(Theme::default(), config, keymap);
                    let actual = &mut app.interaction.command_palette;
                    assert_palette(actual, &expected);
                    assert!(!actual.is_open());
                    assert_eq!(actual.session(), 0);
                    assert_eq!(actual.highlighted(), Some(&Command(Action::NewTab)));
                    assert!(actual.current().is_none());
                    assert_eq!(
                        actual.disabled_reason_for_visible_index(actual.selected()),
                        Some(DisabledReason::NoWindow)
                    );
                    let label = if locale == "en" { "New Tab" } else { "新建标签页" };
                    assert_eq!(actual.label_for_visible_index(actual.selected()), Some(label));
                    actual.open();
                    expected.open();
                    assert_palette(actual, &expected);
                    for query in [
                        "create",
                        "tab",
                        "新建标签页",
                        "关于",
                        "midnight",
                        "no-such-command-987654",
                    ] {
                        actual.set_query(query);
                        expected.set_query(query);
                        assert_palette(actual, &expected);
                    }
                    let mut tabs = TabBar::new();
                    let target = tabs.push(Tab::new("project-76543"));
                    actual.set_tabs(&tabs, &i18n);
                    actual.set_query("project-76543");
                    actual.select_all();
                    assert!(
                        matches!(actual.highlighted(), Some(PaletteEntry::Tab { id, .. }) if *id == target)
                    );
                    assert_eq!(actual.selected_text(), Some("project-76543"));
                    assert!(app.finish_session());
                }
            }
        });
    });
}

/// Use a bundled theme and an injected keymap loader so reload never needs user files.
fn reload_fixture() -> (App, Keymap) {
    let config = Config {
        locale: "en".into(),
        theme: concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/themes/wezterm.toml").into(),
        keymap: "palette.toml".into(),
        ..Config::default()
    };
    let empty = Keymap { bindings: Vec::new(), ..custom_keymap() };
    let mut app = App::new(Theme::default(), config, empty.clone());
    app.configs.keymap_loader = Some(Box::new(|_| Ok((custom_keymap(), None))));
    (app, empty)
}

/// Reload both inputs before the first open. The closed catalog must already reflect the new
/// language and bindings without starting an editor session; opening it must not change them.
#[test]
fn session_palette_closed_reload_is_eager_and_does_not_open_an_editor() {
    sonicterm_ui::tabbar_view::with_scoped_tab_width_limits(|| {
        sonicterm_ui::tab_icons::with_scoped_tab_icons(|| {
            let (mut app, _) = reload_fixture();
            let initial = &app.interaction.command_palette;
            assert!(!initial.is_open());
            assert_eq!(initial.session(), 0);
            assert_eq!(initial.highlighted(), Some(&Command(Action::NewTab)));
            assert_eq!(initial.label_for_visible_index(initial.selected()), Some("New Tab"));
            assert_eq!(initial.shortcut_hint_for_visible_index(initial.selected()), None);
            let old_hash = initial.presentation_hash();
            let mut reloaded = app.config.clone();
            reloaded.locale = "zh-CN".into();
            app.apply_new_config(reloaded);

            let actual = &mut app.interaction.command_palette;
            let mut expected = two_step(&custom_keymap(), &I18n::exactly("zh-CN"));
            let hint = pretty_keys("ctrl+alt+t");
            let hash = expected.presentation_hash();
            assert_ne!(hash, old_hash);
            for open in [false, true] {
                if open {
                    actual.open();
                    expected.open();
                }
                assert_eq!(actual.is_open(), open);
                assert_eq!(actual.session(), u64::from(open));
                assert_eq!(actual.highlighted(), Some(&Command(Action::NewTab)));
                assert_eq!(actual.label_for_visible_index(actual.selected()), Some("新建标签页"));
                assert_eq!(
                    actual.shortcut_hint_for_visible_index(actual.selected()),
                    Some(hint.as_str())
                );
                assert_eq!(actual.presentation_hash(), hash);
                assert_palette(actual, &expected);
            }
            assert!(app.finish_session());
        });
    });
}

/// Adding a concrete tab action moves later categories. A disabled highlighted command must
/// follow its identity across locale and keymap reloads, not accidentally execute its new neighbor.
#[test]
fn session_palette_reload_preserves_identity_and_replaces_hints_and_bindings() {
    sonicterm_ui::tabbar_view::with_scoped_tab_width_limits(|| {
        sonicterm_ui::tab_icons::with_scoped_tab_icons(|| {
            let (mut app, empty) = reload_fixture();
            let mut expected = two_step(&empty, &I18n::exactly("en"));
            let context = CommandContext {
                window_available: true,
                tab_count: 1,
                pane_available: true,
                ..CommandContext::default()
            };
            let mut tabs = TabBar::new();
            tabs.push(Tab::new("session tab"));
            let copy = Command(Action::CopyToClipboard);
            for palette in [&mut expected, &mut app.interaction.command_palette] {
                palette.open();
                palette.set_context(context);
                palette.set_tabs(&tabs, &app.i18n);
                palette.set_list_height(4 * ROW_HEIGHT);
                let index = palette.visible().iter().position(|row| **row == copy).unwrap();
                assert!(palette.select_visible_index(index));
            }
            let before = expected.selected();
            app.set_locale("zh-CN");
            let chinese = I18n::exactly("zh-CN");
            expected.set_locale(&chinese);
            assert_palette(&app.interaction.command_palette, &expected);
            app.apply_new_config(app.config.clone());
            expected.set_keymap(&custom_keymap(), &chinese);
            let actual = &mut app.interaction.command_palette;
            assert_palette(actual, &expected);
            assert_eq!(actual.selected(), before + 1, "ActivateTab joins the earlier Tabs group");
            assert_eq!(actual.highlighted(), Some(&copy));
            assert!(actual.current().is_none());
            assert_eq!(
                actual.disabled_reason_for_visible_index(actual.selected()),
                Some(DisabledReason::NoSelection)
            );
            let rows = actual.visible();
            let theme = Command(Action::ApplyTheme("midnight".into()));
            assert_eq!(rows.iter().filter(|entry| ***entry == theme).count(), 1);
            let index = rows.iter().position(|entry| **entry == theme).unwrap();
            let hint = pretty_keys("ctrl+alt+y");
            assert_eq!(actual.shortcut_hint_for_visible_index(index), Some(hint.as_str()));
            assert_eq!(
                rows.contains(&&Command(Action::ToggleIntegratedTitlebar)),
                cfg!(target_os = "macos")
            );
            let missing =
                rows.iter().position(|entry| **entry == Command(Action::ActivateTab(37))).unwrap();
            assert_eq!(
                actual.disabled_reason_for_visible_index(missing),
                Some(DisabledReason::MissingTab)
            );
            for palette in [&mut expected, &mut *actual] {
                palette.set_context(CommandContext { selection_available: true, ..context });
                assert_eq!(palette.current(), Some(&copy));
                palette.set_context(CommandContext { read_only: true, ..context });
                assert_eq!(
                    palette.disabled_reason_for_visible_index(palette.selected()),
                    Some(DisabledReason::ReadOnly)
                );
                palette.set_query(hint.as_str());
                assert_eq!(palette.highlighted(), Some(&theme));
                palette.select_all();
            }
            assert_palette(actual, &expected);
            expected.set_keymap(&empty, &chinese);
            app.configs.keymap_loader = Some(Box::new(move |_| Ok((empty.clone(), None))));
            app.apply_new_config(app.config.clone());
            assert_palette(&app.interaction.command_palette, &expected);
            app.interaction.command_palette.set_query("");
            expected.set_query("");
            assert_palette(&app.interaction.command_palette, &expected);
            assert!(!app.interaction.command_palette.visible().contains(&&theme));
            assert!(app.finish_session());
        });
    });
}
