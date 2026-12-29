//! Native resize warning capture and failure contracts. regression contracts.

use super::*;

/// A pane with no PTY is not a resize failure and must not warn.
#[test]
fn a_pane_without_a_pty_is_not_a_resize_failure() {
    let pane = PaneState::new(Arc::new(Mutex::new(Parser::new(Grid::new(80, 24)))), None);

    let log = capture_resize_warnings(|| pane.resize_pty(7, 100, 30, (0, 0)));

    assert_eq!(warning_count(&log), 0, "a pane with no PTY has no native geometry to fail at");
    assert!(!pane.resize_warned.load(Ordering::Relaxed), "an absent PTY must not latch");
}

/// The first failure warns once with pane id, requested geometry, and error.
#[test]
fn the_first_failure_warns_once_with_metadata_and_no_payload() {
    let (pane, calls, _fail) = pane_with_failing_resize();
    // A sentinel the warning must never carry: resize reporting is metadata-only.
    pane.pty
        .as_ref()
        .expect("probe pty")
        .send_input_nonblocking(b"SONICTERM_PAYLOAD_SENTINEL\n".to_vec())
        .expect("queue probe input");

    let log = capture_resize_warnings(|| pane.resize_pty(7, 100, 30, (0, 0)));

    assert_eq!(warning_count(&log), 1, "the first failure reports exactly once");
    assert!(log.contains("pane_id=7"), "the warning names the pane:\n{log}");
    assert!(log.contains("cols=100"), "the warning names the requested columns:\n{log}");
    assert!(log.contains("rows=30"), "the warning names the requested rows:\n{log}");
    assert!(log.contains("native resize refused"), "the warning carries the error:\n{log}");
    assert!(
        !log.contains("SONICTERM_PAYLOAD_SENTINEL"),
        "the warning must carry no terminal payload:\n{log}"
    );
    assert_eq!(calls.load(Ordering::Relaxed), 1, "the native call was attempted");
}

/// Repeated failures warn once while every request still reaches the native call.
#[test]
fn repeated_failures_warn_once_but_never_stop_retrying() {
    let (pane, calls, _fail) = pane_with_failing_resize();

    let log = capture_resize_warnings(|| {
        pane.resize_pty(7, 100, 30, (0, 0));
        pane.resize_pty(7, 110, 32, (0, 0));
        pane.resize_pty(7, 120, 34, (0, 0));
    });

    assert_eq!(warning_count(&log), 1, "a failing run reports once, not once per request:\n{log}");
    assert_eq!(
        calls.load(Ordering::Relaxed),
        3,
        "suppression is warning-side only; every request must still reach native"
    );
}

/// A success clears the latch, so the next failure warns a second time.
#[test]
fn a_success_clears_the_latch_so_a_later_failure_warns_again() {
    let (pane, calls, fail) = pane_with_failing_resize();

    let log = capture_resize_warnings(|| {
        pane.resize_pty(7, 100, 30, (0, 0));
        fail.store(false, Ordering::Relaxed);
        pane.resize_pty(7, 110, 32, (0, 0));
        fail.store(true, Ordering::Relaxed);
        pane.resize_pty(7, 120, 34, (0, 0));
    });

    assert_eq!(
        warning_count(&log),
        2,
        "the failure after a success is a new run and reports again:\n{log}"
    );
    assert!(log.contains("cols=100"), "the first run's geometry is reported:\n{log}");
    assert!(log.contains("cols=120"), "the second run's geometry is reported:\n{log}");
    assert_eq!(calls.load(Ordering::Relaxed), 3, "each distinct size reached native");
}

/// The grid keeps the requested geometry when the native resize fails.
///
/// Exercised through `resize_all_panes` rather than `resize_pty` directly,
/// because the ordering under test — grid first, native second, no rollback —
/// belongs to the caller.
#[test]
fn a_failed_native_resize_leaves_the_grid_committed() {
    let (pane, calls, _fail) = pane_with_failing_resize();
    let parser = pane.parser.clone();
    let mut panes = HashMap::new();
    panes.insert(7u64, pane);

    let log = capture_resize_warnings(|| resize_all_panes(&panes, 100, 30));

    let (cols, rows) = {
        let guard = parser.lock();
        let grid = guard.grid();
        (grid.cols, grid.rows)
    };
    assert_eq!((cols, rows), (100, 30), "the grid keeps the geometry the user asked for");
    assert_eq!(calls.load(Ordering::Relaxed), 1, "the native call was attempted and failed");
    assert_eq!(warning_count(&log), 1, "the failure was reported once:\n{log}");
}

/// A failed native resize under a live prompt leaves the grid resized, as for any resize: off
/// Windows the prompt's cursor row was first kept on the new bottom row, and nothing rolls back.
/// Windows keeps today's clip until a ConPTY app smoke enables it there.
#[test]
fn pty_resize_failure_leaves_grid_resized_as_today() {
    let (pane, calls, _fail) = pane_with_failing_resize();
    let parser = pane.parser.clone();
    let output: String = (0..20).map(|line| format!("o{line}\r\n")).collect();
    parser.lock().advance(format!("{output}\x1b]133;A\x07$ \x1b]133;B\x07ls").as_bytes());
    let mut panes = HashMap::new();
    panes.insert(7u64, pane);

    let log = capture_resize_warnings(|| resize_all_panes(&panes, 80, 10));

    let guard = parser.lock();
    let grid = guard.grid();
    assert_eq!((grid.cols, grid.rows), (80, 10), "the grid stays resized; nothing rolls back");
    let bottom: String = grid.row(9).iter().map(|cell| cell.ch).collect();
    assert_eq!(bottom.trim_end(), "$ ls", "the bottom row after the shrink");
    assert_eq!(calls.load(Ordering::Relaxed), 1, "the native call was attempted and failed");
    assert_eq!(warning_count(&log), 1, "the failure was reported once:\n{log}");
}

/// A failed native resize still commits the shrunken grid, so `run_command` readiness reads that
/// grid. With history off, a shell-prefilled draft on B's row still refuses after the shrink,
/// because B moved up with its row.
#[test]
fn pty_resize_failure_keeps_a_no_history_draft_refused() {
    use sonicterm_mcp_server::{run::check_prompt, Refusal};
    let (pane, calls, _fail) = pane_with_failing_resize();
    let parser = pane.parser.clone();
    let output: String = (0..20).map(|line| format!("o{line}\r\n")).collect();
    {
        let mut guard = parser.lock();
        guard.grid_mut().set_scrollback_limit(0);
        guard.advance(format!("{output}\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n").as_bytes());
        assert_eq!(check_prompt(guard.grid(), None), Err(Refusal::DraftPresent));
    }
    let mut panes = HashMap::new();
    panes.insert(7u64, pane);

    capture_resize_warnings(|| resize_all_panes(&panes, 80, 3));

    let guard = parser.lock();
    assert_eq!((guard.grid().cols, guard.grid().rows), (80, 3), "the grid stays resized");
    assert_eq!(check_prompt(guard.grid(), None), Err(Refusal::DraftPresent));
    assert_eq!(calls.load(Ordering::Relaxed), 1, "the native call was attempted and failed");
}

/// The shell retains a multiline draft when the native resize fails. A parser clip that loses
/// its tail must refuse readiness before the failed PTY operation, on both host resize paths.
#[test]
fn failed_native_resize_cannot_authorize_a_clipped_draft() {
    use sonicterm_mcp_server::{run::check_prompt, Refusal};
    let (pane, calls, _fail) = pane_with_failing_resize();
    let parser = pane.parser.clone();
    {
        let mut guard = parser.lock();
        guard.advance(b"\x1b]133;A\x07$ \x1b]133;B\x07\x1b[5;1Hdraft\x1b[1;3H");
        assert_eq!(check_prompt(guard.grid(), None), Err(Refusal::DraftPresent));
    }
    let panes = HashMap::from([(7, pane)]);
    capture_resize_warnings(|| resize_all_panes(&panes, 80, 3));
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(check_prompt(parser.lock().grid(), None), Err(Refusal::NoShellIntegration));
}

/// Every resize path tells the PTY the size of a cell in whole pixels, and a font or scale change
/// that keeps the grid still delivers the new one.
#[test]
fn a_pane_resize_carries_the_cell_size_to_the_pty() {
    let (mut pane, _calls, fail) = pane_with_failing_resize();
    fail.store(false, Ordering::Relaxed);
    let sizes = Arc::new(Mutex::new(Vec::new()));
    let recorded = sizes.clone();
    let pty = pane.pty.as_mut().expect("probe pty");
    let original = std::mem::replace(&mut pty.resize, Box::new(|_, _, _| Ok(())));
    pty.resize = Box::new(move |cols, rows, cell_px| {
        recorded.lock().push((cols, rows, cell_px));
        original(cols, rows, cell_px)
    });
    let mut app = App::new(
        sonicterm_cfg::theme::Theme::default(),
        sonicterm_cfg::config::Config::default(),
        sonicterm_cfg::keymap::Keymap::default(),
    );
    app.__test_seed_tab("main");
    let window = app.main_mut().expect("the seeded window");
    window.panes.attach_new(7, pane);
    let rect = |scale: f32| sonicterm_ui::pane::Rect::new(0.0, 0.0, 600.0 * scale, 400.0 * scale);

    resize_all_panes(&window.panes, 60, 20);
    for scale in [1.0, 2.0] {
        let cell = (9.6 * scale, 20.4 * scale);
        let rects = [(7, rect(scale))];
        crate::app::resize_panes_to_rects(window, &rects, cell.0, cell.1, [0.0; 4]);
    }
    resize_all_panes(&window.panes, 50, 10);
    assert_eq!(
        *sizes.lock(),
        [(60, 20, (0, 0)), (62, 19, (10, 20)), (62, 19, (19, 41)), (50, 10, (19, 41))]
    );
}

/// Most steps of a drag leave a pane as many cells as before. Its published view still fits then, so the
/// layout number must stay, or the pane shows nothing new until its worker has published the same view again.
#[test]
fn a_resize_that_keeps_the_cells_keeps_the_layout() {
    let mut app = App::new(
        sonicterm_cfg::theme::Theme::default(),
        sonicterm_cfg::config::Config::default(),
        sonicterm_cfg::keymap::Keymap::default(),
    );
    let pane_id = app.__test_seed_tab("drag");
    let window = app.main_mut().unwrap();
    let mut layout_after = |width_px: f32| {
        let rect = sonicterm_ui::pane::Rect::new(0.0, 0.0, width_px, 400.0);
        crate::app::resize_panes_to_rects(window, &[(pane_id, rect)], 10.0, 20.0, [0.0; 4]);
        window.panes[&pane_id].display_key().layout_epoch
    };
    let sixty_columns = layout_after(600.0);
    assert_eq!(layout_after(609.0), sixty_columns, "nine more pixels hold no other column");
    assert_eq!(layout_after(610.0), sixty_columns + 1, "one more column is a new layout");

    let panes = &app.main().unwrap().panes;
    resize_all_panes(panes, 61, 20);
    assert_eq!(panes[&pane_id].display_key().layout_epoch, sixty_columns + 1);
    resize_all_panes(panes, 61, 21);
    assert_eq!(panes[&pane_id].display_key().layout_epoch, sixty_columns + 2);
}

/// A size the system refused is still owed to the program, although the grid already has it: the same
/// size again must reach the native call.
#[test]
fn a_refused_size_is_sent_again_when_the_cells_stay_the_same() {
    let (pane, calls, fail) = pane_with_failing_resize();
    let panes = HashMap::from([(7, pane)]);
    capture_resize_warnings(|| {
        resize_all_panes(&panes, 100, 30);
        fail.store(false, Ordering::Relaxed);
        resize_all_panes(&panes, 100, 30);
    });
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    assert!(!panes[&7].resize_warned.load(Ordering::Relaxed), "the second attempt succeeded");
}
