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

/// A program path no system can resolve: a middle component holds a NUL, which every native
/// path lookup refuses, so a launch reports "no such program" and never runs anything. The
/// last component is `name`, which the file-name assertions read.
fn absent_program(name: &str) -> String {
    let root = if cfg!(windows) { r"C:\" } else { "/" };
    format!("{root}sonicterm-absent\0{}{name}", std::path::MAIN_SEPARATOR)
}

fn action(argv: &[&str], cwd: RunCwd, title: Option<&str>) -> Action {
    Action::RunInNewTab(RunInNewTab {
        argv: argv.iter().map(|arg| (*arg).to_owned()).collect(),
        cwd,
        title: title.map(str::to_owned),
    })
}

/// A real folder named `name` under a fresh temp folder, and its OSC 7 URL path.
fn real_folder(name: &str) -> (tempfile::TempDir, PathBuf, String) {
    let root = tempfile::tempdir().expect("tempdir");
    let folder = root.path().join(name);
    std::fs::create_dir(&folder).expect("mkdir");
    let folder = folder.canonicalize().expect("canonical");
    let text = folder.to_string_lossy().into_owned();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned();
    let folder = PathBuf::from(&text);
    let url = if cfg!(windows) { format!("/{}", text.replace('\\', "/")) } else { text };
    (root, folder, url)
}

#[test]
fn runs_exactly_the_argv_in_one_new_focused_tab_with_its_title() {
    let top = absent_program("top");
    let mut app = app();
    app.__test_seed_tab("first");
    let folder = if cfg!(windows) { r"C:\work" } else { "/work" };
    let run =
        action(&[top.as_str(), "-o", "a b"], RunCwd::Path(PathBuf::from(folder)), Some("Top"));
    assert!(app.run_action(&run));
    let launches = app.testing.test_pane_launches.borrow();
    assert_eq!(launches.len(), 1, "one pane");
    let launch = &launches[0].1;
    assert_eq!(
        launch.command,
        Some(CommandLaunch { program: top.clone().into(), args: vec!["-o".into(), "a b".into()] })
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
    let top = absent_program("top");
    let mut app = app();
    app.__test_seed_tab("first");
    app.run_action(&action(&[top.as_str()], RunCwd::Home, None));
    assert_eq!(app.main().unwrap().tabs.tabs()[1].title, "top");
}

#[test]
fn home_starts_in_the_home_folder() {
    let top = absent_program("top");
    let mut app = app();
    app.__test_seed_tab("first");
    app.run_action(&action(&[top.as_str()], RunCwd::Home, None));
    let launches = app.testing.test_pane_launches.borrow();
    assert_eq!(launches[0].1.cwd, crate::launch_cli::home_dir());
}

#[test]
fn current_inherits_the_focused_panes_folder() {
    let top = absent_program("top");
    let mut app = app();
    let pane = app.__test_seed_tab("source");
    let (_root, expected, url) = real_folder("source");
    app.__test_advance_pane_parser(pane, format!("\x1b]7;file://localhost{url}\x07").as_bytes());
    app.run_action(&action(&[top.as_str()], RunCwd::Current, None));
    let launches = app.testing.test_pane_launches.borrow();
    assert_eq!(launches[0].1.cwd, Some(expected));
}

#[test]
fn a_frontmost_child_window_is_asked_first_and_main_takes_it_only_if_the_child_cannot() {
    let top = absent_program("top");
    // A test child has no renderer, so it cannot size a pane and declines, as a real child does
    // only when it closed between focus and dispatch; the main window then takes the tab. The
    // child's own folder is still the one inherited.
    let mut app = app();
    app.__test_seed_tab("main");
    let child = app.__test_seed_child_window(&["first"]);
    let pane = app.registry.windows[&child].tab_states[0].active_pane;
    let (_root, expected, url) = real_folder("child");
    app.registry.windows[&child].panes[&pane]
        .parser
        .lock()
        .advance(format!("\x1b]7;file://localhost{url}\x07").as_bytes());
    app.registry.frontmost_window = Some(child);
    app.run_action(&action(&[top.as_str()], RunCwd::Current, Some("Top")));
    let launches = app.testing.test_pane_launches.borrow();
    assert_eq!(launches.len(), 1, "one pane, not one per window");
    assert_eq!(launches[0].1.cwd, Some(expected), "the child's folder");
    drop(launches);
    assert_eq!(app.registry.windows[&child].tabs.len(), 1);
    assert_eq!(app.main().unwrap().tabs.len(), 2);
    assert_eq!(app.registry.frontmost_window, None, "the declined child is forgotten as target");
}

#[test]
fn readonly_refuses_it() {
    let top = absent_program("top");
    let mut app = app();
    app.__test_seed_tab("first");
    app.main_mut().unwrap().copy_mode =
        Some(sonicterm_ui::copy_mode::CopyModeState::read_only_at((0, 0)));
    app.registry.frontmost_window = app.registry.main_window_id;
    app.run_action(&action(&[top.as_str()], RunCwd::Home, None));
    assert!(app.testing.test_pane_launches.borrow().is_empty());
    assert_eq!(app.main().unwrap().tabs.len(), 1);
}

#[test]
fn a_missing_program_reports_why_in_its_tab_and_opens_no_shell() {
    let mut app = app();
    app.__test_seed_tab("first");
    let program = absent_program("no-such-tool");
    // A folder that exists, so the failure is the program's and not the folder's.
    let folder = tempfile::tempdir().expect("tempdir");
    let cwd = RunCwd::Path(folder.path().canonicalize().expect("canonical"));
    app.run_action(&action(&[program.as_str()], cwd, Some("Tool")));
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
    assert!(text.contains("cannot run no-such-tool: no such program"), "the reason: {text}");
}

#[test]
fn the_configured_title_survives_the_programs_own_title_and_a_refresh() {
    let top = absent_program("top");
    let mut app = app();
    app.__test_seed_tab("first");
    app.run_action(&action(&[top.as_str()], RunCwd::Home, Some("Top")));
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

/// A frontmost child window that can host the tab gets it, focused, and main is unchanged.
#[test]
fn a_frontmost_child_window_takes_the_tab() {
    let top = absent_program("top");
    let mut app = app();
    app.__test_seed_tab("main");
    let child = app.__test_seed_child_window(&["first"]);
    app.testing.test_headless_child_tabs = true;
    app.registry.frontmost_window = Some(child);
    app.run_action(&action(&[top.as_str()], RunCwd::Home, Some("Top")));
    let window = &app.registry.windows[&child];
    assert_eq!(window.tabs.len(), 2, "one new tab in the child");
    assert_eq!(window.tabs.active_index(), 1, "focused there");
    assert_eq!(window.tabs.tabs()[1].title, "Top");
    let launches = app.testing.test_pane_launches.borrow();
    assert_eq!(launches.len(), 1);
    assert_eq!(
        launches[0].1.command.as_ref().map(|command| command.program.clone()),
        Some(top.clone().into())
    );
    drop(launches);
    assert_eq!(app.main().unwrap().tabs.len(), 1, "main is unchanged");
}

/// The main-window fallback is refused when main is in READONLY, even with no recorded
/// frontmost window.
#[test]
fn readonly_main_refuses_the_fallback() {
    let top = absent_program("top");
    let mut app = app();
    app.__test_seed_tab("first");
    app.main_mut().unwrap().copy_mode =
        Some(sonicterm_ui::copy_mode::CopyModeState::read_only_at((0, 0)));
    app.registry.frontmost_window = None;
    app.run_action(&action(&[top.as_str()], RunCwd::Home, None));
    assert!(app.testing.test_pane_launches.borrow().is_empty(), "nothing starts");
    assert_eq!(app.main().unwrap().tabs.len(), 1);
}

/// With no main window to hold the tab, the program never starts.
#[test]
fn nothing_starts_without_a_window_to_hold_it() {
    let top = absent_program("top");
    let mut app = app();
    assert!(app.registry.main_window_id.is_none());
    app.run_action(&action(&[top.as_str()], RunCwd::Home, None));
    assert!(app.testing.test_pane_launches.borrow().is_empty());
}

/// A hidden main window that takes the tab is shown, so the program is never left unseen.
#[test]
fn a_hidden_main_window_is_shown_when_it_takes_the_tab() {
    let top = absent_program("top");
    let mut app = app();
    app.__test_seed_tab("first");
    app.hide_main_window();
    assert!(app.main_is_hidden());
    app.run_action(&action(&[top.as_str()], RunCwd::Home, None));
    assert_eq!(app.main().unwrap().tabs.len(), 2);
    assert!(!app.main_is_hidden(), "main is shown with its new tab");
}

/// Without a title, the tab is named like any other: the program's own title replaces the
/// first label on the next refresh.
#[test]
fn without_a_title_the_programs_own_title_names_the_tab() {
    let top = absent_program("top");
    let mut app = app();
    app.__test_seed_tab("first");
    app.run_action(&action(&[top.as_str()], RunCwd::Home, None));
    let main = app.main_mut().unwrap();
    let pane_id = main.tab_states[1].active_pane;
    main.panes[&pane_id].parser.lock().advance(b"\x1b]2;watching 12 files\x07");
    let pane = &main.panes[&pane_id];
    let parser = pane.parser.lock();
    let _ =
        crate::app::tab_state::refresh_active_tab_title(&mut main.tabs, pane_id, pane, &parser, 1);
    drop(parser);
    let title = &main.tabs.tabs()[1].title;
    assert!(title.contains("watching 12 files"), "the program's title shows: {title}");
}

/// A program that cannot start is also posted as a notification.
#[test]
fn a_missing_program_is_posted_as_a_notification() {
    let mut app = app();
    app.__test_seed_tab("first");
    let program = absent_program("no-such-tool");
    // A folder that exists, so the failure is the program's and not the folder's.
    let folder = tempfile::tempdir().expect("tempdir");
    let cwd = RunCwd::Path(folder.path().canonicalize().expect("canonical"));
    app.run_action(&action(&[program.as_str()], cwd, Some("Tool")));
    let posted = app.testing.test_posted_events.borrow();
    let failures: Vec<&String> = posted
        .iter()
        .filter_map(|event| match event {
            crate::app::UserEvent::LaunchFailed { message } => Some(message),
            _ => None,
        })
        .collect();
    assert_eq!(failures.len(), 1, "one notification: {posted:?}");
    assert_eq!(failures[0], "cannot run no-such-tool: no such program");
}

/// A reported folder that no longer exists falls back to home, as New Tab's shell does.
#[test]
fn a_vanished_current_folder_falls_back_to_home() {
    let top = absent_program("top");
    let mut app = app();
    let pane = app.__test_seed_tab("source");
    let root = tempfile::tempdir().expect("tempdir");
    let gone = root.path().join("deleted");
    assert!(!gone.exists());
    let url = if cfg!(windows) {
        format!("/{}", gone.to_string_lossy().replace('\\', "/"))
    } else {
        gone.to_string_lossy().into_owned()
    };
    app.__test_advance_pane_parser(pane, format!("\x1b]7;file://localhost{url}\x07").as_bytes());
    app.run_action(&action(&[top.as_str()], RunCwd::Current, None));
    let launches = app.testing.test_pane_launches.borrow();
    assert_eq!(launches[0].1.cwd, crate::launch_cli::home_dir());
}

/// A title with control characters names the tab with the same printable text as the palette.
#[test]
fn the_tab_shows_the_printable_title() {
    let top = absent_program("top");
    let mut app = app();
    app.__test_seed_tab("first");
    let run = RunInNewTab {
        argv: vec![top.clone()],
        cwd: RunCwd::Home,
        title: Some("Build\nlog".into()),
    };
    app.run_action(&Action::RunInNewTab(run.clone()));
    let title = &app.main().unwrap().tabs.tabs()[1].title;
    assert!(title.contains(&run.label()), "{title:?} shows {:?}", run.label());
    assert!(!title.contains('\n'), "{title:?}");
}

/// A configured title that starts with `#` names the tab once, not after an index it mistook.
#[test]
fn a_title_starting_with_a_hash_is_shown_once() {
    let top = absent_program("top");
    let mut app = app();
    app.__test_seed_tab("first");
    app.run_action(&action(&[top.as_str()], RunCwd::Home, Some("#ops watch")));
    let title = &app.main().unwrap().tabs.tabs()[1].title;
    assert_eq!(title.matches("#ops").count(), 1, "{title:?}");
    assert!(title.ends_with("#ops watch"), "{title:?}");
    // A title that reads as an index is still only the name: the automatic title stays the
    // program's file name, and nothing is renumbered into it.
    app.run_action(&action(&[top.as_str()], RunCwd::Home, Some("#7 watch")));
    let tab = &app.main().unwrap().tabs.tabs()[2];
    assert_eq!(tab.title, "#7 watch");
    assert_eq!(tab.auto_title, "top");
}

/// A program whose file name starts with `#` never changes the configured title.
#[test]
fn a_program_named_with_a_hash_keeps_the_configured_title() {
    let hash_ops = absent_program("#ops watch");
    let hash_seven = absent_program("#7ops watch");
    let mut app = app();
    app.__test_seed_tab("first");
    app.run_action(&action(&[hash_ops.as_str()], RunCwd::Home, Some("Monitor")));
    assert_eq!(app.main().unwrap().tabs.tabs()[1].title, "Monitor");
    app.run_action(&action(&[hash_seven.as_str()], RunCwd::Home, Some("Monitor")));
    assert_eq!(app.main().unwrap().tabs.tabs()[2].title, "Monitor");
    app.run_action(&action(&[hash_seven.as_str()], RunCwd::Home, None));
    assert_eq!(app.main().unwrap().tabs.tabs()[3].title, "#7ops watch", "the file name, unchanged");
    assert_eq!(
        app.main().unwrap().tabs.active_title_body().as_deref(),
        Some("#7ops watch"),
        "Rename starts from the whole name"
    );
}
