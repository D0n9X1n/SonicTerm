use super::*;
use crate::app::{next_pane_id, PaneState};
use sonicterm_cfg::{
    config::Config,
    keymap::{Direction, Keymap},
    theme::Theme,
};
use sonicterm_ui::command_palette::{CommandPaletteMode, ConfirmRow};
use winit::{
    event::WindowEvent,
    keyboard::{Key, NamedKey},
};

/// An app with the English text the assertions read, a main window and, with `in_child`, a torn-out
/// one; returns the window under test and its first pane. No pane runs a program yet.
fn app_window(in_child: bool) -> (App, WindowId, u64) {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.i18n = sonicterm_ui::i18n::I18n::exactly("en");
    app.testing.test_running_programs = Some(Default::default());
    app.__test_seed_tab("main");
    let window = if in_child {
        app.__test_seed_child_window(&["child"])
    } else {
        // When: `in_child` is false, the main window is the one under test.
        app.registry.main_window_id.unwrap()
    };
    app.registry.set_frontmost(Some(window));
    let pane = app.registry.windows[&window].tab_states[0].active_pane;
    (app, window, pane)
}

fn run(app: &mut App, pane: u64, name: &str) {
    app.testing.test_running_programs.as_mut().unwrap().insert(pane, name.to_owned());
}

/// The open page's title and rows; `None` when no confirm page is open.
fn page(app: &App) -> Option<(String, Vec<String>)> {
    let palette = &app.interaction.command_palette;
    (palette.is_open() && palette.mode() == CommandPaletteMode::Confirm).then(|| {
        let text = |row: &ConfirmRow| match row {
            ConfirmRow::Apply(text)
            | ConfirmRow::Cancel(text)
            | ConfirmRow::Choice(text)
            | ConfirmRow::Item(text) => text.clone(),
        };
        (palette.confirm_title().to_owned(), palette.confirm_rows().iter().map(text).collect())
    })
}

fn press(app: &mut App, key: NamedKey) {
    assert!(app.command_palette_handle_logical_key(&Key::Named(key)));
}

/// Move to the Apply row, which is above the highlighted Cancel, and choose it.
fn apply(app: &mut App) {
    press(app, NamedKey::ArrowUp);
    press(app, NamedKey::Enter);
}

/// Split `focus`'s tab, putting a second pane beside it.
fn split(app: &mut App, window: WindowId, focus: u64) -> u64 {
    let pane_id = next_pane_id();
    let parser = std::sync::Arc::clone(&app.registry.windows[&window].panes[&focus].parser);
    let pane = PaneState::new_with_media_pool(parser, None, &app.inline_media_pool);
    let state = app.registry.windows.get_mut(&window).unwrap();
    state.panes.insert_for_test(pane_id, pane);
    assert!(state.tab_states[0].tree.split(focus, Direction::Right, pane_id));
    pane_id
}

/// An idle pane closes at once, whichever way it is closed and in either window role.
#[test]
fn an_idle_shell_closes_without_a_question() {
    for in_child in [false, true] {
        for action in [Action::ClosePane, Action::CloseTab, Action::CloseActivePaneOrTab] {
            let (mut app, window, pane) = app_window(in_child);
            assert!(app.run_action_for_window(&action, window));
            assert_eq!(page(&app), None, "{action:?}");
            assert!(app.registry.pane(pane).is_none(), "{action:?}, child {in_child}");
        }
        let (mut app, window, _) = app_window(in_child);
        app.do_window_event(None, window, WindowEvent::CloseRequested);
        assert_eq!(page(&app), None);
        assert_eq!(app.pending_exit, !in_child, "the last window's close quits");
    }
}

/// A running program is named on the page and survives until Apply; Cancel, highlighted first, and
/// Escape keep it. Both dispatchers and both window roles ask alike.
#[test]
fn a_running_program_is_asked_about_before_its_tab_closes() {
    for in_child in [false, true] {
        for explicit in [false, true] {
            let (mut app, window, pane) = app_window(in_child);
            run(&mut app, pane, "vim");
            let close = |app: &mut App| {
                let action = Action::CloseActivePaneOrTab;
                if explicit {
                    app.run_action_for_window(&action, window)
                } else {
                    // When: `explicit` is false, a menu item routes by the frontmost window.
                    app.run_action(&action)
                }
            };
            for keep in [NamedKey::Enter, NamedKey::Escape] {
                assert!(close(&mut app));
                let (title, rows) = page(&app).expect("the page opened");
                assert_eq!(title, "Close this tab?");
                assert_eq!(rows, ["Close", "Cancel", "vim is still running."]);
                let attached = app.interaction.palette_attached_window;
                assert_eq!(attached, in_child.then_some(window), "in the closing window");
                press(&mut app, keep);
                assert_eq!(page(&app), None);
                assert!(app.registry.pane(pane).is_some(), "{keep:?} closes nothing");
            }
            close(&mut app);
            apply(&mut app);
            assert_eq!(page(&app), None);
            assert!(app.registry.pane(pane).is_none(), "child {in_child}, explicit {explicit}");
            assert_eq!(app.registry.windows.contains_key(&window), !in_child);
        }
    }
}

/// In a split only the pane that closes counts, and closing the tab counts them all.
#[test]
fn a_split_asks_only_about_what_ends() {
    let (mut app, window, left) = app_window(false);
    let right = split(&mut app, window, left);
    run(&mut app, right, "cargo");
    // The active pane is idle, so it closes although its neighbour is busy.
    assert!(app.run_action_for_window(&Action::ClosePane, window));
    assert_eq!(page(&app), None);
    assert!(app.registry.pane(left).is_none() && app.registry.pane(right).is_some());

    let (mut app, window, left) = app_window(false);
    let right = split(&mut app, window, left);
    run(&mut app, left, "ssh");
    run(&mut app, right, "");
    app.run_action_for_window(&Action::ClosePane, window);
    assert_eq!(page(&app).unwrap().0, "Close this pane?");
    press(&mut app, NamedKey::Escape);
    app.run_action_for_window(&Action::CloseTab, window);
    let (_, rows) = page(&app).unwrap();
    assert_eq!(rows[2..], ["ssh is still running.", "A program is still running."]);
    press(&mut app, NamedKey::Escape);
    app.run_action_for_window(&Action::ClosePane, window);
    apply(&mut app);
    assert!(app.registry.pane(left).is_none() && app.registry.pane(right).is_some());
}

/// The close icon on a tab asks about that tab, whichever is active, and an idle one just closes.
#[test]
fn a_tabs_close_icon_asks_for_that_tab() {
    let close = |app: &mut App, window: WindowId| {
        let tab = app.registry.windows[&window].tabs.tabs()[0].id;
        app.request_tab_close(window, tab);
    };
    for in_child in [false, true] {
        let (mut app, window, pane) = app_window(in_child);
        run(&mut app, pane, "vim");
        close(&mut app, window);
        assert_eq!(page(&app).unwrap().0, "Close this tab?");
        press(&mut app, NamedKey::Escape);
        assert!(app.registry.pane(pane).is_some(), "child {in_child}");
        close(&mut app, window);
        apply(&mut app);
        assert!(app.registry.pane(pane).is_none(), "child {in_child}");
    }
    let (mut app, window, idle) = app_window(false);
    let busy = app.__test_seed_tab("busy");
    run(&mut app, busy, "vim");
    close(&mut app, window);
    assert!(page(&app).is_none() && app.registry.pane(idle).is_none());
    assert!(app.registry.pane(busy).is_some());
}

/// The window's close button asks about every tab in that window and no other.
#[test]
fn the_close_button_asks_for_its_window() {
    let (mut app, child, child_pane) = app_window(true);
    let main = app.registry.main_window_id.unwrap();
    let main_pane = app.registry.windows[&main].tab_states[0].active_pane;
    run(&mut app, main_pane, "make");
    app.do_window_event(None, child, WindowEvent::CloseRequested);
    assert!(!app.registry.windows.contains_key(&child), "the idle child closes");

    let (mut app, child, child_pane_two) = app_window(true);
    assert_ne!(child_pane, child_pane_two);
    run(&mut app, child_pane_two, "vim");
    app.registry.set_frontmost(None);
    app.do_window_event(None, child, WindowEvent::CloseRequested);
    assert_eq!(page(&app).unwrap().0, "Close this window?");
    assert_eq!(app.testing.test_focus_requests.borrow().as_slice(), [child], "its window is shown");
    apply(&mut app);
    assert!(!app.registry.windows.contains_key(&child));
    assert!(!app.pending_exit, "the main window is still open");

    let (mut app, main, pane) = app_window(false);
    run(&mut app, pane, "vim");
    app.do_window_event(None, main, WindowEvent::CloseRequested);
    assert!(!app.pending_exit && !app.registry.windows[&main].hidden);
    apply(&mut app);
    assert!(app.pending_exit);
}

/// Quitting from the menu or the keyboard asks once about every window's programs. The page takes
/// the place of the second Cmd+Q; with nothing running that second press still quits.
#[test]
fn quitting_asks_once_about_every_window() {
    for from_keyboard in [false, true] {
        let (mut app, child, child_pane) = app_window(true);
        let main = app.registry.main_window_id.unwrap();
        let main_pane = app.registry.windows[&main].tab_states[0].active_pane;
        run(&mut app, child_pane, "vim");
        run(&mut app, main_pane, "htop");
        let quit = |app: &mut App| {
            if from_keyboard {
                app.on_quit_chord_pressed(child, false)
            } else {
                // When: `from_keyboard` is false, the menu item dispatches the action.
                app.run_action(&Action::QuitApp)
            }
        };
        assert!(quit(&mut app));
        let (title, mut rows) = page(&app).unwrap();
        assert_eq!((title.as_str(), rows.remove(0).as_str()), ("Quit SonicTerm?", "Quit"));
        rows.sort();
        assert_eq!(rows, ["Cancel", "htop is still running.", "vim is still running."]);
        assert_eq!(app.interaction.palette_attached_window, Some(child));
        press(&mut app, NamedKey::Escape);
        assert!(!app.pending_exit && !app.quit_hold.is_armed());
        quit(&mut app);
        apply(&mut app);
        assert!(app.pending_exit, "one answer quits");
    }
    let (mut app, main, _) = app_window(false);
    app.on_quit_chord_pressed(main, false);
    assert!(page(&app).is_none() && !app.pending_exit && app.quit_hold.is_armed());
    app.on_quit_chord_pressed(main, false);
    assert!(app.pending_exit);
}

/// `"never"` closes a busy pane at once and `"always"` asks about an idle one, except for a report
/// window, which has no program.
#[test]
fn the_policy_decides_when_to_ask() {
    let (mut app, window, pane) = app_window(false);
    run(&mut app, pane, "vim");
    app.config.terminal.confirm_close = ConfirmClose::Never;
    app.run_action_for_window(&Action::CloseTab, window);
    assert!(page(&app).is_none() && app.registry.pane(pane).is_none());

    let (mut app, window, pane) = app_window(false);
    app.config.terminal.confirm_close = ConfirmClose::Always;
    app.run_action_for_window(&Action::CloseTab, window);
    assert_eq!(page(&app).unwrap().1, ["Close", "Cancel"], "no program is named");
    apply(&mut app);
    assert!(app.registry.pane(pane).is_none());

    let (mut app, child, _) = app_window(true);
    app.config.terminal.confirm_close = ConfirmClose::Always;
    app.registry.windows.get_mut(&child).unwrap().role = crate::app::WindowRole::About;
    app.do_window_event(None, child, WindowEvent::CloseRequested);
    assert!(page(&app).is_none() && !app.registry.windows.contains_key(&child));
}

/// An answer never closes what took the place of the pane it was asked about.
#[test]
fn an_answer_for_something_already_gone_closes_nothing() {
    let (mut app, window, pane) = app_window(false);
    let other = app.__test_seed_tab("other");
    app.__test_invoke_activate_main_tab(0);
    run(&mut app, pane, "vim");
    app.run_action_for_window(&Action::CloseTab, window);
    app.close_tab_at(0);
    apply(&mut app);
    assert!(app.registry.pane(other).is_some() && !app.pending_exit);
}

/// A hidden window cannot show the page: a quit asks in one the user can see.
#[test]
fn the_page_opens_where_it_can_be_seen() {
    let (mut app, child, pane) = app_window(true);
    run(&mut app, pane, "vim");
    app.hide_main_window();
    app.registry.set_frontmost(None);
    app.run_action(&Action::QuitApp);
    assert_eq!(app.interaction.palette_attached_window, Some(child));
}

/// Past five programs the rest are counted, and a name cannot bring control characters or an endless
/// line onto the page.
#[test]
fn a_long_list_is_counted_and_a_hostile_name_is_shown_safely() {
    let (mut app, window, first) = app_window(false);
    run(&mut app, first, &format!("a\u{1b}[2J{}", "x".repeat(300)));
    let mut names = vec![first];
    for index in 0..6 {
        let pane = split(&mut app, window, first);
        run(&mut app, pane, &format!("tool{index}"));
        names.push(pane);
    }
    app.run_action_for_window(&Action::CloseTab, window);
    let (_, rows) = page(&app).unwrap();
    assert_eq!(rows.len(), 2 + MAX_NAMED_PROGRAMS + 1);
    assert_eq!(rows.last().unwrap(), "And 2 more.");
    for row in rows {
        assert!(!row.contains('\u{1b}') && row.chars().count() < 70, "{row:?}");
    }
}

/// What counts as an idle shell: the pane's own process, started as an interactive shell, still a
/// shell, with the terminal, and in no command. Each missing piece alone asks.
#[test]
fn a_shell_at_its_prompt_is_not_a_program() {
    let holder = |name: &str, is_root| Some(TerminalHolder { name: name.to_owned(), is_root });
    let cases: [(bool, Option<TerminalHolder>, bool, Option<&str>); 11] = [
        (true, holder("zsh", true), false, None),
        (true, holder("nu", true), false, None),
        (true, holder("wsl", true), false, None),
        // `bash -c` is its own terminal's holder while it runs what it was given.
        (false, holder("bash", true), false, Some("bash")),
        (false, holder("ssh", true), false, Some("ssh")),
        (true, holder("vim", false), false, Some("vim")),
        // A script or a nested shell is not the pane's own shell.
        (true, holder("bash", false), false, Some("bash")),
        // `exec ssh host` replaced the shell.
        (true, holder("ssh", true), false, Some("ssh")),
        (true, holder("wsl", true), true, Some("wsl")),
        (true, holder("", true), false, Some("")),
        (true, None, false, Some("")),
    ];
    for (interactive, holder, in_command, expected) in cases {
        let found = running_program(interactive, holder.clone(), in_command);
        assert_eq!(found.as_deref(), expected, "{interactive} {holder:?} {in_command}");
    }
}

/// A real pane is idle only while the shell it was started as waits for the user. A shell started to
/// run one command, by a launcher or by `shell_args`, is itself what would end, and so is any other
/// program named as the shell.
#[cfg(unix)]
#[test]
fn a_pane_started_for_one_command_is_asked_about() {
    use crate::app::pane_launch::PaneLaunch;
    use sonicterm_types::CommandLaunch;
    let script = "sleep 600; echo finished";
    let command = |args: &[&str]| CommandLaunch {
        program: "/bin/bash".into(),
        args: args.iter().map(Into::into).collect(),
    };
    let quiet = ["--noprofile", "--norc"];
    let cases: [(&str, Option<CommandLaunch>, &str, &[&str], bool); 5] = [
        ("-e bash -c", Some(command(&["-c", script])), "/bin/sh", &[], true),
        ("shell_args -c", None, "/bin/bash", &["-c", script], true),
        ("a program as the shell", None, "/bin/sleep", &["600"], true),
        ("-e bash", Some(command(&quiet)), "/bin/sh", &[], false),
        ("shell_args without a command", None, "/bin/bash", &quiet, false),
    ];
    for (name, command, shell, shell_args, asks) in cases {
        let mut config = Config::default();
        config.terminal.shell = Some(shell.to_owned());
        config.terminal.shell_args = shell_args.iter().map(|&arg| arg.to_owned()).collect();
        let mut app = App::new(Theme::default(), config, Keymap::default());
        app.__test_synthetic_main();
        let window = app.registry.main_window_id.unwrap();
        app.new_tab_with_launch("pane", PaneLaunch { command, ..PaneLaunch::default() });
        let pane = app.main().unwrap().tab_states[0].active_pane;
        // Until the child runs its own program, and while an idle shell reads its files, it is busy.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !asks && !app.running_programs(&[pane]).is_empty() {
            assert!(std::time::Instant::now() < deadline, "{name}: never idle");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if asks {
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        app.run_action_for_window(&Action::CloseTab, window);
        assert_eq!(page(&app).is_some(), asks, "{name}");
    }
}
