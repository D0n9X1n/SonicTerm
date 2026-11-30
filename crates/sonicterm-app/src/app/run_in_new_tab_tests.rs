//! `run_in_new_tab`: one new tab in the focused window running exactly the configured argv, no
//! shell, in the chosen folder, with its title; refused in READONLY.

use std::path::PathBuf;

use sonicterm_cfg::config::Config;
use sonicterm_cfg::keymap::{Action, Keymap};
use sonicterm_cfg::theme::Theme;
use sonicterm_types::{CommandLaunch, RunCwd, RunInNewTab};

use super::*;

/// An app whose shell cannot launch, so no real shell ever starts in these tests.
fn app() -> App {
    let shell = std::env::current_exe().expect("test executable").join("unavailable-shell");
    let config = Config {
        terminal: sonicterm_cfg::config::TerminalConfig {
            shell: Some(shell.to_string_lossy().into_owned()),
            ..Default::default()
        },
        ..Config::default()
    };
    App::new(Theme::default(), config, Keymap::default())
}

fn action(argv: &[&str], cwd: RunCwd, title: Option<&str>) -> Action {
    Action::RunInNewTab(RunInNewTab {
        argv: argv.iter().map(|arg| (*arg).to_owned()).collect(),
        cwd,
        title: title.map(str::to_owned),
    })
}

#[test]
fn runs_exactly_the_argv_in_one_new_focused_tab_with_its_title() {
    let mut app = app();
    app.__test_seed_tab("first");
    let folder = if cfg!(windows) { r"C:\work" } else { "/work" };
    let run =
        action(&["/usr/bin/top", "-o", "a b"], RunCwd::Path(PathBuf::from(folder)), Some("Top"));
    assert!(app.run_action(&run));
    let launches = app.testing.test_pane_launches.borrow();
    assert_eq!(launches.len(), 1, "one pane");
    let launch = &launches[0].1;
    assert_eq!(
        launch.command,
        Some(CommandLaunch {
            program: "/usr/bin/top".into(),
            args: vec!["-o".into(), "a b".into()]
        })
    );
    assert_eq!(launch.cwd, Some(PathBuf::from(folder)));
    assert!(launch.script.is_none(), "never a shell draft");
    drop(launches);
    let main = app.main().unwrap();
    assert_eq!(main.tabs.len(), 2, "one new tab");
    assert_eq!(main.tabs.active_index(), 1, "the new tab is focused");
    assert_eq!(main.tabs.tabs()[1].title, "Top");
}

#[test]
fn without_a_title_the_tab_is_named_after_the_program() {
    let mut app = app();
    app.__test_seed_tab("first");
    app.run_action(&action(&["/usr/bin/top"], RunCwd::Home, None));
    assert_eq!(app.main().unwrap().tabs.tabs()[1].title, "top");
}

#[test]
fn home_starts_in_the_home_folder() {
    let mut app = app();
    app.__test_seed_tab("first");
    app.run_action(&action(&["/usr/bin/top"], RunCwd::Home, None));
    let launches = app.testing.test_pane_launches.borrow();
    assert_eq!(launches[0].1.cwd, crate::launch_cli::home_dir());
}

#[test]
fn current_inherits_the_focused_panes_folder() {
    let mut app = app();
    let pane = app.__test_seed_tab("source");
    let native = if cfg!(windows) { "/C:/work/source" } else { "/work/source" };
    app.__test_advance_pane_parser(pane, format!("\x1b]7;file://localhost{native}\x07").as_bytes());
    app.run_action(&action(&["/usr/bin/top"], RunCwd::Current, None));
    let expected = if cfg!(windows) { r"C:\work\source" } else { "/work/source" };
    let launches = app.testing.test_pane_launches.borrow();
    assert_eq!(launches[0].1.cwd, Some(PathBuf::from(expected)));
}

#[test]
fn a_frontmost_child_window_is_asked_first_and_main_takes_it_only_if_the_child_cannot() {
    // A test child has no renderer, so it cannot size a pane and declines, as a real child does
    // only when it closed between focus and dispatch; the main window then takes the tab. The
    // child's own folder is still the one inherited.
    let mut app = app();
    app.__test_seed_tab("main");
    let child = app.__test_seed_child_window(&["first"]);
    let pane = app.registry.windows[&child].tab_states[0].active_pane;
    let native = if cfg!(windows) { "/C:/work/child" } else { "/work/child" };
    app.registry.windows[&child].panes[&pane]
        .parser
        .lock()
        .advance(format!("\x1b]7;file://localhost{native}\x07").as_bytes());
    app.registry.frontmost_window = Some(child);
    app.run_action(&action(&["/usr/bin/top"], RunCwd::Current, Some("Top")));
    let expected = if cfg!(windows) { r"C:\work\child" } else { "/work/child" };
    let launches = app.testing.test_pane_launches.borrow();
    assert_eq!(launches.len(), 1, "one pane, not one per window");
    assert_eq!(launches[0].1.cwd, Some(PathBuf::from(expected)), "the child's folder");
    drop(launches);
    assert_eq!(app.registry.windows[&child].tabs.len(), 1);
    assert_eq!(app.main().unwrap().tabs.len(), 2);
    assert_eq!(app.registry.frontmost_window, None, "the declined child is forgotten as target");
}

#[test]
fn readonly_refuses_it() {
    let mut app = app();
    app.__test_seed_tab("first");
    app.main_mut().unwrap().copy_mode =
        Some(sonicterm_ui::copy_mode::CopyModeState::read_only_at((0, 0)));
    app.registry.frontmost_window = app.registry.main_window_id;
    app.run_action(&action(&["/usr/bin/top"], RunCwd::Home, None));
    assert!(app.testing.test_pane_launches.borrow().is_empty());
    assert_eq!(app.main().unwrap().tabs.len(), 1);
}

#[test]
fn a_missing_program_reports_why_in_its_tab_and_opens_no_shell() {
    let mut app = app();
    app.__test_seed_tab("first");
    let missing =
        std::env::temp_dir().join("sonicterm-run-in-new-tab-missing").join("no-such-tool");
    let program = missing.to_string_lossy().into_owned();
    app.run_action(&action(&[program.as_str()], RunCwd::Home, Some("Tool")));
    let main = app.main().unwrap();
    assert_eq!(main.tabs.len(), 2, "the tab opens to show why");
    let pane_id = main.tab_states[1].active_pane;
    let pane = &main.panes[&pane_id];
    assert!(pane.pty.is_none(), "nothing runs: not the program, never a shell");
    let text = {
        let parser = pane.parser.lock();
        let grid = parser.grid();
        (0..grid.rows)
            .map(|row| grid.row(row).iter().map(|cell| cell.ch).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert!(text.contains("no-such-tool"), "the reason names the program: {text}");
}

#[test]
fn the_configured_title_survives_the_programs_own_title_and_a_refresh() {
    let mut app = app();
    app.__test_seed_tab("first");
    app.run_action(&action(&["/usr/bin/top"], RunCwd::Home, Some("Top")));
    let main = app.main_mut().unwrap();
    let pane_id = main.tab_states[1].active_pane;
    main.panes[&pane_id].parser.lock().advance(b"\x1b]2;top - 12:00\x07");
    let pane = &main.panes[&pane_id];
    let parser = pane.parser.lock();
    let _ =
        crate::app::tab_state::refresh_active_tab_title(&mut main.tabs, pane_id, pane, &parser, 1);
    drop(parser);
    let title = &main.tabs.tabs()[1].title;
    assert!(title.contains("Top"), "the configured name stays: {title}");
    assert!(!title.contains("shell"), "{title}");
}
