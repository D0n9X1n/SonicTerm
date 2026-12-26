//! The pane started before the event loop: which launch it serves, and that nothing starts twice.

use super::*;

/// Requests that open no tab of their own leave the default launch to the first tab; a program or
/// folder starts early; a script draft waits, because it is typed into a pane that has a tab.
#[test]
fn the_early_pane_serves_the_first_request_that_opens_a_tab() {
    let notice = || LaunchRequest::Notice("a warning".into());
    assert_eq!(first_launch(&[]), Some(PaneLaunch::default()));
    assert_eq!(first_launch(&[notice()]), Some(PaneLaunch::default()));
    let folder = sonicterm_types::TerminalLaunch {
        cwd: Some(std::path::PathBuf::from("/tmp")),
        ..Default::default()
    };
    let queued = [notice(), LaunchRequest::Terminal(folder.clone())];
    assert_eq!(first_launch(&queued), Some(PaneLaunch::for_terminal(folder)));
    let directory = tempfile::tempdir().unwrap();
    let script =
        sonicterm_types::OpenScriptRequest::resolve("draft.sh".into(), directory.path()).unwrap();
    assert_eq!(first_launch(&[LaunchRequest::Script(script)]), None);
}

/// An app whose shell appends one line to `starts` each time it starts.
#[cfg(unix)]
fn app_counting_starts(directory: &std::path::Path) -> (App, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;

    let starts = directory.join("starts");
    let shell = directory.join("sh");
    let body = format!("#!/bin/sh\necho started >> '{}'\nexec cat\n", starts.display());
    std::fs::write(&shell, body).unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut config = Config::default();
    config.terminal.shell = Some(shell.to_string_lossy().into_owned());
    config.window.cols = 97;
    config.window.rows = 23;
    (App::new(Theme::default(), config, Keymap::default()), starts)
}

/// Wait until the shell started `count` times, bounded only against a hang.
#[cfg(unix)]
fn wait_for_starts(starts: &std::path::Path, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(20);
    let started = || std::fs::read_to_string(starts).unwrap_or_default().lines().count();
    while started() < count {
        assert!(Instant::now() < deadline, "the shell started {} of {count} times", started());
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The first tab must take the running pane, already at the configured grid and now waking the
/// main window, rather than start a second shell. The next tab starts its own.
#[cfg(unix)]
#[test]
fn the_first_tab_adopts_the_early_pane_and_the_next_starts_its_own() {
    let _guard =
        crate::launch_queue::TEST_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = crate::launch_queue::drain();
    let directory = tempfile::tempdir().unwrap();
    let (mut app, starts) = app_counting_starts(directory.path());
    app.prestart_first_pane();
    let early = app.services.prestarted.as_ref().expect("a pane waits for the first tab");
    let early_id = early.id;
    let grid_size = {
        let parser = early.state.parser.lock();
        (parser.grid().cols, parser.grid().rows)
    };
    assert_eq!(grid_size, (97, 23));
    assert_eq!(*early.state.redraw_target.lock(), None, "no window can be woken yet");
    wait_for_starts(&starts, 1);

    app.__test_synthetic_main();
    app.seed_initial_tabs();
    assert!(app.services.prestarted.is_none());
    assert_eq!(app.main_active_pane_id(), Some(early_id));
    let main_id = app.registry.main_window_id;
    let pane = app.registry.pane_mut(early_id).unwrap();
    assert_eq!(*pane.redraw_target.lock(), main_id);
    assert_eq!(std::fs::read_to_string(&starts).unwrap().lines().count(), 1);

    app.new_tab("next");
    assert_ne!(app.main_active_pane_id(), Some(early_id));
    wait_for_starts(&starts, 2);
    drop(app);
    directory.close().unwrap();
}

/// A first tab that asks for something else must get exactly that, and the unused pane must end
/// instead of running on with no window.
#[cfg(unix)]
#[test]
fn an_early_pane_no_tab_asks_for_is_retired() {
    let _guard =
        crate::launch_queue::TEST_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = crate::launch_queue::drain();
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _starts) = app_counting_starts(directory.path());
    app.prestart_first_pane();
    let early_id = app.services.prestarted.as_ref().expect("a pane waits").id;
    // This request arrives after the pane started, before the window exists.
    let folder = sonicterm_types::TerminalLaunch {
        cwd: Some(directory.path().to_path_buf()),
        ..Default::default()
    };
    crate::launch_queue::push_requests(vec![LaunchRequest::Terminal(folder)]);
    app.__test_synthetic_main();
    app.seed_initial_tabs();
    assert!(app.services.prestarted.is_none());
    assert_eq!(app.__test_tab_count(), 1);
    assert_ne!(app.main_active_pane_id(), Some(early_id));
    assert!(app.registry.pane_mut(early_id).is_none());
    drop(app);
    directory.close().unwrap();
}
