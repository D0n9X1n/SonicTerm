use std::{sync::Arc, time::Instant};

use parking_lot::Mutex;
use sonicterm_grid::grid::Grid;
use sonicterm_io::proc_info::ForegroundProcess;
use sonicterm_ui::tab_icons::{set_tab_icon_policy, with_scoped_tab_icons, TabIconPolicy};
use sonicterm_ui::{tab_title::format_tab_title, tabs::TabBar};

use super::*;
use crate::lib_tests::CountAllocations;

/// A one-tab bar with no custom title, and a pane whose parser has consumed `output`.
fn single_tab(output: &[u8]) -> (TabBar, PaneState, Arc<Mutex<Parser>>) {
    let parser = Arc::new(Mutex::new(Parser::new(Grid::new(80, 24))));
    parser.lock().advance(output);
    let pane = PaneState::new(Arc::clone(&parser), None);
    let mut tabs = TabBar::new();
    tabs.push(Tab::new("shell"));
    (tabs, pane, parser)
}

/// Cache `name` as the pane's applied foreground process.
fn cache(pane: &mut PaneState, name: &str) {
    pane.fg_proc_cache =
        Some((Instant::now(), Some(ForegroundProcess { name: name.into(), privileged: false })));
}

/// The perf harness computes S1/atlas-retry's expected final title as
/// `format_tab_title(0, cwd, Some(name), raw_title)`. It must equal what the App shows for a single tab
/// with no custom title, for both platforms' final names (`sleep` on macOS, the harness binary's
/// basename on Windows), with and without a cwd and raw title.
#[test]
fn the_harnesss_expected_title_equals_the_apps_for_both_final_names() {
    let outputs: [&[u8]; 2] =
        [b"", b"\x1b]7;file://localhost/work/project\x07\x1b]2;fixture title\x07"];
    for output in outputs {
        for name in ["sleep", "perf_scenarios"] {
            let (mut tabs, mut pane, parser) = single_tab(output);
            cache(&mut pane, name);
            refresh_active_tab_title(&mut tabs, 0, &pane, &parser.lock(), 0);
            let parser = parser.lock();
            let expected = format_tab_title(0, parser.cwd(), Some(name), parser.title());
            assert_eq!(
                tabs.active().map(|tab| tab.title.as_str()),
                Some(expected.as_str()),
                "{name}"
            );
        }
    }
}

/// Cached foreground samples select the shell-specific glyph or the generic terminal fallback.
#[test]
fn a_shell_then_sleep_cached_sample_changes_the_tab_icon() {
    let (mut tabs, mut pane, parser) = single_tab(b"");
    for (name, title) in
        [("bash", "#1 \u{E760} shell"), ("sleep", "#1 \u{F120} shell"), ("sh", "#1 \u{EA85} shell")]
    {
        cache(&mut pane, name);
        refresh_active_tab_title(&mut tabs, 0, &pane, &parser.lock(), 0);
        assert_eq!(tabs.active().map(|tab| tab.title.as_str()), Some(title), "{name}");
    }
}

/// The output fixtures the tab title reads: none, a CWD, an OSC title, and both.
const TITLE_FIXTURES: [&[u8]; 4] = [
    b"",
    b"\x1b]7;file://localhost/work/project\x07",
    b"\x1b]2;remote session\x07",
    b"\x1b]7;file://localhost/work/project\x07\x1b]2;remote session\x07",
];

/// Count only the redraw call, not parser locking, fixture setup or the owned formatter oracle.
fn warm_refresh_allocations(
    tabs: &mut TabBar,
    pane_id: u64,
    pane: &PaneState,
    parser: &Parser,
) -> u64 {
    let index = tabs.active_index();
    let counter = CountAllocations::start();
    for _ in 0..4 {
        assert_eq!(refresh_active_tab_title(tabs, pane_id, pane, parser, index), None);
    }
    counter.count()
}

/// A changed label returns an owned string, proving the counter sees this path. Subsequent
/// refreshes must match the formatter without allocating, including the empty shell fallback.
#[test]
fn warm_tab_title_refresh_borrows_process_directory_and_session_text() {
    with_scoped_tab_icons(|| {
        set_tab_icon_policy(TabIconPolicy::default());
        let cases: [(&[u8], Option<&str>, &str); 7] = [
            (b"", None, "#1 \u{f120} shell"),
            (b"", Some("zsh"), "#1 \u{e84f} shell"),
            (b"\x1b]7;file://localhost////\x07", None, "#1 \u{f07b} /"),
            (
                b"\x1b]7;file://localhost//srv///repo//src///\x07\x1b]2;ignored\x07",
                Some("nvim"),
                "#1 \u{e6ae} repo/src",
            ),
            (b"\x1b]7;file://localhost/tmp/\x07", Some("unknown"), "#1 \u{f07b} tmp"),
            (
                b"\x1b]7;file://localhost/work/project\x07\x1b]2;  session; logs  \x07",
                Some("tmux"),
                "#1 \u{ebc8} session; logs",
            ),
            (TITLE_FIXTURES[2], None, "#1 \u{f120} remote session"),
        ];
        let counts = cases.map(|(output, process, expected)| {
            let (mut tabs, mut pane, parser) = single_tab(output);
            if let Some(name) = process {
                cache(&mut pane, name);
            }
            let parser = parser.lock();
            assert_eq!(format_tab_title(0, parser.cwd(), process, parser.title()), expected);
            let counter = CountAllocations::start();
            let changed = refresh_active_tab_title(&mut tabs, 7, &pane, &parser, 0);
            assert!(counter.count() > 0);
            drop(counter);
            assert_eq!(changed.as_deref(), Some(expected));
            let count = warm_refresh_allocations(&mut tabs, 7, &pane, &parser);
            let tab = tabs.active().unwrap();
            assert_eq!(tab.auto_title, expected);
            assert_eq!(tab.title, expected);
            assert_eq!(tab.label_source_pane, Some(7));
            count
        });
        assert_eq!(counts, [0; 7], "warm allocations in fixture order");
    });
}

/// Equal label text does not grant another pane access to the first pane's label. A privilege
/// change on the new owner must also take effect without rebuilding the automatic title.
#[test]
fn warm_tab_title_refresh_tracks_source_and_privilege_independently() {
    with_scoped_tab_icons(|| {
        set_tab_icon_policy(TabIconPolicy::default());
        let (mut tabs, mut first, first_parser) = single_tab(TITLE_FIXTURES[1]);
        let (_, mut second, second_parser) = single_tab(TITLE_FIXTURES[1]);
        cache(&mut first, "zsh");
        cache(&mut second, "zsh");
        let shown =
            refresh_active_tab_title(&mut tabs, 7, &first, &first_parser.lock(), 0).unwrap();
        let parser = second_parser.lock();
        assert_eq!(refresh_active_tab_title(&mut tabs, 8, &second, &parser, 0), None);
        assert_eq!(tabs.active().unwrap().label_source_pane, Some(8));
        let counts = [true, false].map(|privileged| {
            let (_, process) = second.fg_proc_cache.as_mut().unwrap();
            process.as_mut().unwrap().privileged = privileged;
            let count = warm_refresh_allocations(&mut tabs, 8, &second, &parser);
            let tab = tabs.active().unwrap();
            assert_eq!(tab.foreground_privileged, privileged);
            assert_eq!(tab.title, shown);
            assert_eq!(tab.label_source_pane, Some(8));
            count
        });
        assert_eq!(counts, [0, 0]);
    });
}

/// A rename hides OSC 1 and directory changes, not the generated metadata or a new policy's
/// glyph. An already-normalized process keeps its remaining login dash and executable suffix.
#[test]
fn warm_tab_title_refresh_rechecks_policy_and_hidden_bodies() {
    with_scoped_tab_icons(|| {
        let (mut tabs, mut pane, parser) = single_tab(TITLE_FIXTURES[1]);
        cache(&mut pane, "-tool.exe");
        tabs.set_active_custom_title("mine");
        let mut parser = parser.lock();
        let counts = ['\u{e001}', '\u{e002}'].map(|glyph| {
            set_tab_icon_policy(TabIconPolicy::new([("-tool.exe".into(), glyph)].into()));
            let shown = format!("#1 {glyph} mine");
            assert_eq!(refresh_tab_title(&mut tabs, 0, 7, &pane, &parser), Some(shown.clone()));
            let count = warm_refresh_allocations(&mut tabs, 7, &pane, &parser);
            let tab = tabs.active().unwrap();
            assert_eq!(tab.title, shown);
            assert_eq!(tab.auto_title, format!("#1 {glyph} work/project"));
            count
        });
        parser.advance(b"\x1b]1;  session  \x07\x1b]7;file://localhost/work/project2\x07");
        assert_eq!(refresh_tab_title(&mut tabs, 0, 7, &pane, &parser), None);
        let hidden = warm_refresh_allocations(&mut tabs, 7, &pane, &parser);
        let tab = tabs.active().unwrap();
        assert_eq!(tab.title, "#1 \u{e002} mine");
        assert_eq!(tab.auto_title, "#1 \u{e002} work/project2");
        assert_eq!(tab.icon_title.as_deref(), Some("session"));
        tabs.set_active_custom_title("");
        assert_eq!(tabs.active().unwrap().title, "#1 \u{e002} session");
        parser.advance(b"\x1b]1;   \x07");
        assert_eq!(
            refresh_tab_title(&mut tabs, 0, 7, &pane, &parser).as_deref(),
            Some("#1 \u{e002} work/project2")
        );
        assert_eq!((counts, hidden), ([0, 0], 0));
    });
}

/// The launch filename is normalized only for its icon. A known foreground supersedes that
/// icon without changing the verbatim body or allocating a launch key on subsequent frames.
#[test]
fn warm_tab_title_refresh_matches_the_launched_formatter_at_two_digits() {
    with_scoped_tab_icons(|| {
        set_tab_icon_policy(TabIconPolicy::default());
        let (mut tabs, mut pane, parser) = single_tab(b"");
        for _ in 1..10 {
            tabs.push(Tab::new("shell"));
        }
        pane.launched_program = Some("-NVIM.EXE".into());
        let parser = parser.lock();
        for (process, expected) in
            [(None, "#10 \u{e6ae} -NVIM.EXE"), (Some("zsh"), "#10 \u{e84f} -NVIM.EXE")]
        {
            if let Some(name) = process {
                cache(&mut pane, name);
            }
            let formatted = sonicterm_ui::tab_title::format_tab_title_launched(
                9,
                None,
                process,
                None,
                pane.launched_program.as_deref(),
            );
            assert_eq!(formatted, expected);
            assert_eq!(refresh_active_tab_title(&mut tabs, 7, &pane, &parser, 9), Some(formatted));
        }
        assert_eq!(warm_refresh_allocations(&mut tabs, 7, &pane, &parser), 0);
    });
}

/// A published frame owns its OSC metadata even while the parser holds a newer directory,
/// window title and tab name. Only the foreground sample and icon policy are live UI inputs.
#[test]
fn frozen_tab_title_refresh_uses_published_facts_while_the_parser_is_busy() {
    with_scoped_tab_icons(|| {
        set_tab_icon_policy(TabIconPolicy::default());
        let (mut tabs, mut pane, parser) = single_tab(
            b"\x1b]7;file://localhost/work//project/\x07\x1b]2;  build;logs  \x07\x1b]1;  pinned  \x07",
        );
        pane.activate_display();
        let view = Arc::clone(pane.display_view().expect("local producer committed a view"));
        let facts = &view.payload.facts;
        let mut busy = parser.lock();
        busy.advance(
            b"\x1b]7;file://localhost/new/path\x07\x1b]2;new session\x07\x1b]1;new label\x07",
        );
        assert_eq!(busy.cwd(), Some("/new/path"));
        assert_eq!(busy.title(), Some("new session"));
        assert_eq!(busy.icon_title(), Some("new label"));
        assert!(pane.parser.try_lock().is_none());

        cache(&mut pane, "zsh");
        let refresh = |tabs: &mut TabBar, pane: &PaneState| {
            refresh_tab_title_from_facts(tabs, 0, 7, pane, facts)
        };
        let counter = CountAllocations::start();
        let changed = refresh(&mut tabs, &pane);
        assert!(counter.count() > 0, "a changed label returns owned text");
        drop(counter);
        assert_eq!(changed.as_deref(), Some("#1 \u{e84f} pinned"));
        let tab = tabs.active().unwrap();
        assert_eq!(tab.auto_title, "#1 \u{e84f} work/project");
        assert_eq!(tab.icon_title.as_deref(), Some("pinned"));
        assert_eq!(super::super::native_title::tab_display_body(tab), "work/project");
        assert_eq!(tab.label_source_pane, Some(7));

        // The same facts now supply the multiplexer title, without changing the OSC 1 body.
        cache(&mut pane, "tmux");
        assert_eq!(refresh(&mut tabs, &pane).as_deref(), Some("#1 \u{ebc8} pinned"));
        assert_eq!(tabs.active().unwrap().auto_title, "#1 \u{ebc8} build;logs");
        set_tab_icon_policy(TabIconPolicy::new([("tmux".into(), '\u{e001}')].into()));
        assert_eq!(refresh(&mut tabs, &pane).as_deref(), Some("#1 \u{e001} pinned"));
        for privileged in [true, false] {
            let (_, process) = pane.fg_proc_cache.as_mut().unwrap();
            process.as_mut().unwrap().privileged = privileged;
            let counter = CountAllocations::start();
            for _ in 0..4 {
                assert_eq!(refresh(&mut tabs, &pane), None);
            }
            assert_eq!(counter.count(), 0);
            drop(counter);
            let tab = tabs.active().unwrap();
            assert_eq!(tab.foreground_privileged, privileged);
            assert_eq!(tab.title, "#1 \u{e001} pinned");
            assert_eq!(tab.auto_title, "#1 \u{e001} build;logs");
            assert_eq!(super::super::native_title::tab_display_body(tab), "build;logs");
        }
        drop(busy);
    });
}

/// Two publications with identical text still have distinct source panes. A custom label
/// must not hide that transfer or stop the newly accepted view from replacing its metadata.
#[test]
fn frozen_tab_title_refresh_transfers_equal_labels_and_adopts_new_facts() {
    with_scoped_tab_icons(|| {
        set_tab_icon_policy(TabIconPolicy::default());
        let (mut tabs, mut first, _) = single_tab(TITLE_FIXTURES[1]);
        let (_, mut second, parser) = single_tab(TITLE_FIXTURES[1]);
        tabs.set_active_custom_title("mine");
        for (pane_id, pane) in [(7, &mut first), (8, &mut second)] {
            pane.activate_display();
            let facts = &pane.display_view().unwrap().payload.facts;
            let changed = refresh_tab_title_from_facts(&mut tabs, 0, pane_id, pane, facts);
            assert_eq!(changed.as_deref(), (pane_id == 7).then_some("#1 \u{f07b} mine"));
            let tab = tabs.active().unwrap();
            assert_eq!(tab.label_source_pane, Some(pane_id));
            assert_eq!(tab.auto_title, "#1 \u{f07b} work/project");
            assert_eq!(tab.title, "#1 \u{f07b} mine");
        }
        parser.lock().advance(b"\x1b]7;file://localhost/other/repo\x07\x1b]1;replacement\x07");
        second.display_changed();
        assert!(second.adopt_display_view());
        let facts = &second.display_view().unwrap().payload.facts;
        assert_eq!(refresh_tab_title_from_facts(&mut tabs, 0, 8, &second, facts), None);
        let tab = tabs.active().unwrap();
        assert_eq!(tab.label_source_pane, Some(8));
        assert_eq!(tab.auto_title, "#1 \u{f07b} other/repo");
        assert_eq!(tab.title, "#1 \u{f07b} mine");
        tabs.set_active_custom_title("");
        assert_eq!(tabs.active().unwrap().title, "#1 \u{f07b} replacement");
    });
}

/// With no OSC 1 seen, the tab label and the native caption body are exactly what the title
/// formatter makes, for each fixture and a multiplexer as well as a plain shell.
#[test]
fn without_osc1_the_label_and_caption_are_unchanged() {
    for output in TITLE_FIXTURES {
        for name in ["zsh", "tmux"] {
            let (mut tabs, mut pane, parser) = single_tab(output);
            cache(&mut pane, name);
            refresh_active_tab_title(&mut tabs, 0, &pane, &parser.lock(), 0);
            let parser = parser.lock();
            let expected = format_tab_title(0, parser.cwd(), Some(name), parser.title());
            let tab = tabs.active().expect("one tab");
            assert_eq!(tab.title, expected, "{name} {output:?}: label");
            let mut plain = Tab::new(expected.clone());
            plain.auto_title = expected;
            plain.label_source_pane = Some(0);
            assert_eq!(
                super::super::native_title::tab_display_body(tab),
                super::super::native_title::tab_display_body(&plain),
                "{name} {output:?}: caption"
            );
        }
    }
}

/// An OSC 1 name replaces the tab label's body even where a CWD would name it, keeping the tab's
/// `#N` and icon, while the native caption body keeps the CWD-based text.
#[test]
fn osc1_names_the_tab_label_but_not_the_caption() {
    let (mut tabs, mut pane, parser) =
        single_tab(b"\x1b]7;file://localhost/work/project\x07\x1b]1;~/project\x07");
    cache(&mut pane, "zsh");
    refresh_active_tab_title(&mut tabs, 0, &pane, &parser.lock(), 0);
    let automatic = {
        let parser = parser.lock();
        format_tab_title(0, parser.cwd(), Some("zsh"), parser.title())
    };
    let tab = tabs.active().expect("one tab");
    assert_eq!(tab.title, sonicterm_ui::tabs::title_with_replaced_body(&automatic, "~/project"));
    assert_eq!(super::super::native_title::tab_display_body(tab), "work/project", "the caption");
}

/// A user rename wins over OSC 1, and clearing it brings the OSC 1 name back.
#[test]
fn a_rename_wins_over_osc1_until_it_is_cleared() {
    let (mut tabs, mut pane, parser) = single_tab(b"\x1b]1;tab name\x07");
    cache(&mut pane, "zsh");
    tabs.set_active_custom_title("mine");
    refresh_active_tab_title(&mut tabs, 0, &pane, &parser.lock(), 0);
    assert!(tabs.active().unwrap().title.ends_with(" mine"), "{}", tabs.active().unwrap().title);
    tabs.set_active_custom_title("");
    refresh_active_tab_title(&mut tabs, 0, &pane, &parser.lock(), 0);
    assert!(
        tabs.active().unwrap().title.ends_with(" tab name"),
        "{}",
        tabs.active().unwrap().title
    );
}

/// In a split the label follows the active pane: each refresh reads the pane that is active, so
/// switching panes switches between one pane's OSC 1 name and the other's automatic body.
#[test]
fn the_label_follows_the_active_panes_osc1() {
    let (mut tabs, mut named, named_parser) = single_tab(b"\x1b]1;alpha\x07");
    let other_parser = Arc::new(Mutex::new(Parser::new(Grid::new(80, 24))));
    other_parser.lock().advance(b"\x1b]7;file://localhost/work/beta\x07");
    let mut other = PaneState::new(Arc::clone(&other_parser), None);
    cache(&mut named, "zsh");
    cache(&mut other, "zsh");
    for (pane, parser, body) in [
        (&named, &named_parser, " alpha"),
        (&other, &other_parser, " work/beta"),
        (&named, &named_parser, " alpha"),
    ] {
        refresh_active_tab_title(&mut tabs, 0, pane, &parser.lock(), 0);
        let title = &tabs.active().unwrap().title;
        assert!(title.ends_with(body), "{title:?} ends with {body:?}");
    }
}

/// A pane started by a direct launch keeps its program's name on the first refresh instead of
/// becoming `shell`, and a folder or an OSC title the program reports still wins over it.
#[test]
fn a_direct_launch_keeps_its_program_name_until_it_reports_better() {
    let (mut tabs, mut pane, parser) = single_tab(b"");
    pane.launched_program = Some("sleep".into());
    refresh_active_tab_title(&mut tabs, 0, &pane, &parser.lock(), 0);
    assert_eq!(tabs.active().map(|tab| tab.title.as_str()), Some("#1 \u{F120} sleep"));
    cache(&mut pane, "sleep");
    refresh_active_tab_title(&mut tabs, 0, &pane, &parser.lock(), 0);
    assert_eq!(tabs.active().map(|tab| tab.title.as_str()), Some("#1 \u{F120} sleep"));
    parser.lock().advance(b"\x1b]7;file://localhost/work/project\x07");
    refresh_active_tab_title(&mut tabs, 0, &pane, &parser.lock(), 0);
    assert!(tabs.active().is_some_and(|tab| tab.title.ends_with(" work/project")));
}

/// A program file named like a tab index (`#7 watch`) keeps its whole name when the tabs are
/// renumbered: the automatic title carries it as the body, after the `#N` prefix and icon.
#[test]
fn a_launched_name_like_an_index_survives_renumbering() {
    let (mut tabs, mut pane, parser) = single_tab(b"");
    tabs.push(Tab::new("second"));
    tabs.activate(0);
    pane.launched_program = Some("#7 watch".into());
    refresh_active_tab_title(&mut tabs, 0, &pane, &parser.lock(), 0);
    tabs.recompute_all_titles();
    assert!(tabs.tabs()[0].title.ends_with(" #7 watch"), "{}", tabs.tabs()[0].title);
    assert!(tabs.tabs()[0].title.starts_with("#1 "), "{}", tabs.tabs()[0].title);
}
