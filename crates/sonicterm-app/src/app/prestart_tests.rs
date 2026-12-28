//! The pane started before the first window: which launch it serves, that nothing starts twice, and
//! that nothing reads its output too early.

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

/// The early program reads the configured size, so it starts early only on a screen that holds that
/// window. Where the window may open at another size, for its minimum or a window manager, the program
/// waits, and no font is loaded to find that out.
#[test]
fn nothing_starts_early_on_a_screen_the_window_may_not_fit() {
    let screen = |width: f64, height: f64| Some(winit::dpi::LogicalSize::new(width, height));
    let mut config = Config::default();
    (config.window.cols, config.window.rows) = (120, 32);
    (config.font.size, config.font.line_height) = (13.0, 1.0);
    let unread = || panic!("the font was measured");
    assert!(!configured_grid_fits(&config, None, unread), "a window manager may tile the window");
    (config.window.cols, config.window.rows) = (20, 6);
    assert!(!configured_grid_fits(&config, screen(1920.0, 1080.0), unread), "below the minimum");
    (config.window.cols, config.window.rows) = (300, 100);
    assert!(!configured_grid_fits(&config, screen(1920.0, 1080.0), || Some((8.0, 16.0))));
    let mut app = App::new(Theme::default(), config, Keymap::default());
    app.prestart_first_pane(screen(1920.0, 1080.0), 1.0);
    assert!(app.services.prestarted.is_none());
}

/// The font decides whether the window fits: an ordinary one lets the program start early; a wide or
/// tall one, or none at all, makes it wait, also on a large screen when its cells are far taller than
/// its size.
#[test]
fn the_fonts_own_cell_decides_whether_the_window_fits() {
    let screen = |width: f64, height: f64| Some(winit::dpi::LogicalSize::new(width, height));
    let mut config = Config::default();
    (config.window.cols, config.window.rows) = (120, 32);
    (config.font.size, config.font.line_height) = (14.0, 1.0);
    // Room for the grid at 16 pixels a row, whatever the platform draws above it, but not at 22.
    let chrome = f64::from(
        window_setup::top_chrome_height(&config)
            + sonicterm_ui::tabbar_view::TAB_BAR_HEIGHT
            + config.window.padding_top
            + config.window.padding_bottom,
    );
    let small = screen(1024.0, 32.0 * 18.0 + chrome);
    assert!(configured_grid_fits(&config, small, || Some((8.0, 16.0))));
    assert!(!configured_grid_fits(&config, small, || Some((14.0, 16.0))), "too wide");
    assert!(!configured_grid_fits(&config, small, || Some((8.0, 22.0))), "too tall");
    assert!(!configured_grid_fits(&config, small, || None), "no font");
    config.font.line_height = 1.4;
    assert!(!configured_grid_fits(&config, small, || Some((8.0, 16.0))), "a tall line");
    config.font.line_height = 1.0;
    (config.window.cols, config.window.rows) = (100, 52);
    config.font.size = 13.0;
    let large = screen(1920.0, 1000.0);
    assert!(!configured_grid_fits(&config, large, || Some((8.0, 19.5))), "a tall font");
    let fonts = [sonicterm_cfg::assets::asset_dir().join("fonts")];
    let measured = |scale| measured_cell(&config, &fonts, scale).expect("the default font loads");
    let ((width, height), (double_width, _)) = (measured(1.0), measured(2.0));
    assert!((6.0..14.0).contains(&width) && (12.0..24.0).contains(&height), "{width} x {height}");
    assert!((width - double_width).abs() <= 1.0, "logical pixels do not depend on the scale");
}

/// A screen any window these tests configure fits.
#[cfg(unix)]
const SCREEN: Option<winit::dpi::LogicalSize<f64>> =
    Some(winit::dpi::LogicalSize::new(3840.0, 2160.0));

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
    app.prestart_first_pane(SCREEN, 1.0);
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

/// An image can be the first thing a new pane prints, before the layout sizes the pane. The parser
/// needs the cell's pixel size to move the cursor below it, so a pane has it from the start.
#[cfg(unix)]
#[test]
fn a_new_pane_knows_the_cell_size_before_its_layout() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _starts) = app_counting_starts(directory.path());
    let launch = PaneLaunch::default();
    let cell_size = |app: &App| {
        let pane = app.start_pane_program(next_pane_id(), &launch, Some((80, 24)));
        let cell_size = pane.parser.lock().cell_pixel_size();
        cell_size
    };
    assert_eq!(cell_size(&app), None, "no window has measured a cell");
    let viewport = sonicterm_ui::pane::Rect { x: 0.0, y: 0.0, w: 800.0, h: 480.0 };
    app.testing.test_viewport_override = Some((viewport, 10.0, 20.0));
    assert_eq!(cell_size(&app), Some((10, 20)));
    drop(app);
    directory.close().unwrap();
}

/// Output that arrives before the window exists must wait unread: reading an image moves the cursor
/// by cells whose pixel size is not known yet. Once the first tab took the pane it is all parsed.
#[cfg(unix)]
#[test]
fn early_output_waits_for_the_tab_and_is_then_read_whole() {
    let _guard =
        crate::launch_queue::TEST_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = crate::launch_queue::drain();
    let directory = tempfile::tempdir().unwrap();
    let (mut app, starts) = app_counting_starts(directory.path());
    let shell = app.config.terminal.shell.clone().unwrap();
    let body = std::fs::read_to_string(&shell).unwrap();
    std::fs::write(&shell, body.replace("exec cat", "printf 'early text'\nexec cat")).unwrap();
    app.prestart_first_pane(SCREEN, 1.0);
    wait_for_starts(&starts, 1);
    let early = app.services.prestarted.as_ref().unwrap();
    let parser = Arc::clone(&early.state.parser);
    let first_row = || {
        let parser = parser.lock();
        parser.grid().row(0).iter().map(|cell| cell.ch).collect::<String>()
    };
    let queue = early.state.pty.as_ref().unwrap().out_rx.clone();
    let deadline = Instant::now() + Duration::from_secs(20);
    while queue.is_empty() {
        assert!(Instant::now() < deadline, "the program printed nothing");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(first_row().trim(), "", "output was read before the window existed");

    app.__test_synthetic_main();
    app.seed_initial_tabs();
    while !first_row().starts_with("early text") {
        assert!(Instant::now() < deadline, "the queued output was never read");
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(app);
    directory.close().unwrap();
}

/// The platform delivers a document before the first window is built, so opening one starts one
/// shell, in its own tab, and no default shell beside it.
#[cfg(unix)]
#[test]
fn a_document_opened_at_launch_starts_one_shell() {
    let _guard =
        crate::launch_queue::TEST_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = crate::launch_queue::drain();
    let directory = tempfile::tempdir().unwrap();
    let (mut app, starts) = app_counting_starts(directory.path());
    let script =
        sonicterm_types::OpenScriptRequest::resolve("draft.sh".into(), directory.path()).unwrap();
    crate::launch_queue::push_scripts(vec![script]);
    app.prestart_first_pane(SCREEN, 1.0);
    assert!(app.services.prestarted.is_none());
    app.__test_synthetic_main();
    app.seed_initial_tabs();
    assert_eq!(app.__test_tab_count(), 1);
    wait_for_starts(&starts, 1);
    assert!(app.finish_session(), "the shell did not settle");
    assert_eq!(std::fs::read_to_string(&starts).unwrap().lines().count(), 1);
    // The early start comes after the platform's launch events, and before the window.
    let event_loop = include_str!("event_loop.rs");
    let resumed = event_loop.split_once("fn do_resumed(").unwrap().1;
    let early = resumed.find("self.prestart_first_pane(area, scale);").unwrap();
    assert!(resumed.find("self.reconcile_mcp();").unwrap() < early);
    assert!(early < resumed.find("event_loop.create_window(").unwrap());
    drop(app);
    directory.close().unwrap();
}

/// The startup counters must time the program's launch where it happens. Timed at the tab instead, a
/// slow launch would not show in any step, and one pane would count twice.
#[cfg(unix)]
#[test]
fn the_startup_counters_time_the_early_launch_once() {
    let _guard =
        crate::launch_queue::TEST_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = crate::launch_queue::drain();
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _starts) = app_counting_starts(directory.path());
    app.force_frame_counters_on().unwrap();
    app.prestart_first_pane(SCREEN, 1.0);
    let counted = |app: &App| {
        let counters = app.frame_counters.as_ref().unwrap();
        (counters.startup.pane_spawn_ns, counters.pane_create.count())
    };
    let (launch_ns, created) = counted(&app);
    assert!(launch_ns > 0, "the launch is timed before any window exists");
    assert_eq!(created, 1);
    app.__test_synthetic_main();
    app.seed_initial_tabs();
    assert_eq!(counted(&app).1, 1, "the tab that takes the pane creates none");
    app.new_tab("next");
    assert_eq!(counted(&app).1, 2);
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
    app.prestart_first_pane(SCREEN, 1.0);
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

/// The program `a_new_panes_program_reads_its_pixel_size` starts: writes the pixel size of its
/// terminal to `size` in its directory. Without a terminal it does nothing.
#[cfg(unix)]
#[test]
#[ignore = "runs inside a pane that another test starts"]
fn write_terminal_pixel_size() {
    let mut window = libc::winsize { ws_row: 0, ws_col: 0, ws_xpixel: 0, ws_ypixel: 0 };
    let status =
        // SAFETY: `TIOCGWINSZ` writes one `winsize` into a live local.
        unsafe { libc::ioctl(0, libc::TIOCGWINSZ as _, &raw mut window) };
    if status == 0 {
        // When: `status` is zero, `window` holds the terminal's size.
        let size = format!("{}x{}", window.ws_xpixel, window.ws_ypixel);
        std::fs::write("size.partial", size).unwrap();
        std::fs::rename("size.partial", "size").unwrap();
    }
}

/// An image viewer reads the terminal's pixel size when it starts, before any resize, so a pane
/// opened in a window that knows its cell size starts with it.
#[cfg(unix)]
#[test]
fn a_new_panes_program_reads_its_pixel_size() {
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _starts) = app_counting_starts(directory.path());
    let viewport = sonicterm_ui::pane::Rect { x: 0.0, y: 0.0, w: 800.0, h: 480.0 };
    app.testing.test_viewport_override = Some((viewport, 10.0, 20.0));
    let filter = module_path!().split_once("::").unwrap().1.to_owned();
    let launch = PaneLaunch {
        cwd: Some(directory.path().to_owned()),
        command: Some(sonicterm_types::CommandLaunch {
            program: std::env::current_exe().unwrap().into(),
            args: vec![
                format!("{filter}::write_terminal_pixel_size").into(),
                "--exact".into(),
                "--ignored".into(),
            ],
        }),
        ..PaneLaunch::default()
    };
    let pane = app.start_pane_program(next_pane_id(), &launch, Some((80, 24)));
    let deadline = Instant::now() + Duration::from_secs(20);
    let size = loop {
        if let Ok(size) = std::fs::read_to_string(directory.path().join("size")) {
            // When: the file exists, the program finished its atomic rename.
            break size;
        }
        assert!(Instant::now() < deadline, "the program reported no size in time");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(size, "800x480");
    // Under coverage the program writes its profile as it exits, and closing the pane would stop it
    // halfway, which leaves a profile no tool can merge. So it ends on its own first.
    let probe = pane.pty.as_ref().unwrap().child_exit_probe();
    while !probe.has_exited().unwrap() {
        assert!(Instant::now() < deadline, "the program did not exit in time");
        std::thread::sleep(Duration::from_millis(5));
    }
    drop((pane, app));
    directory.close().unwrap();
}
