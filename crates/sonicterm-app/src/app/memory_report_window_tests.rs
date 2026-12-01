use sonicterm_cfg::keymap::{Action, BroadcastScope, Keymap, ScrollAction};
use sonicterm_cfg::{config::Config, theme::Theme};
use sonicterm_ui::selection::Selection;

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use super::*;

/// A headless app with one main tab named `zsh` and an open report window.
fn app_with_report() -> (App, u64, WindowId) {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.testing.test_clipboard_text = Some(String::new());
    let main_pane = app.__test_seed_tab("zsh");
    let report_id = app.__test_open_memory_report_window();
    (app, main_pane, report_id)
}

/// The report pane's id.
fn report_pane(app: &App, report_id: WindowId) -> u64 {
    let window = &app.registry.windows[&report_id];
    window.tab_states[window.tabs.active_index()].active_pane
}

/// Contract: running Memory Usage while a report is open focuses and refreshes that one window
/// instead of opening a second, and with no report open it only requests one.
#[test]
fn showing_memory_usage_twice_keeps_one_window() {
    let (mut app, _, report_id) = app_with_report();
    let first_generation = app.reports.memory_report.generation;
    assert!(app.run_action(&Action::ShowMemoryUsage));
    assert!(app.run_action(&Action::ShowMemoryUsage));
    let reports = app
        .registry
        .windows
        .values()
        .filter(|window| window.role == WindowRole::MemoryReport)
        .count();
    assert_eq!(reports, 1);
    assert_eq!(app.memory_report_window_id(), Some(report_id));
    assert!(app.reports.memory_report.generation > first_generation, "a repeat run refreshes");
    assert!(!app.reports.memory_report.open_requested);

    let mut fresh = App::new(Theme::default(), Config::default(), Keymap::default());
    fresh.__test_seed_tab("zsh");
    assert!(fresh.run_action(&Action::ShowMemoryUsage));
    assert!(fresh.reports.memory_report.open_requested, "no window yet: the event loop creates it");
}

/// Contract: the report pane shows exactly the rendered report, and copy-all puts exactly that
/// text on the clipboard.
#[test]
fn copy_all_copies_exactly_the_rendered_report() {
    let (mut app, _, report_id) = app_with_report();
    let rendered = app.reports.memory_report.current.as_ref().expect("report").render();
    assert_eq!(app.reports.memory_report.last_text.as_deref(), Some(rendered.as_str()));
    assert!(rendered.starts_with("SonicTerm "), "{rendered}");
    assert!(rendered.contains("PROCESS (from the OS)"));
    assert!(rendered.contains("\"zsh\""));
    app.registry.frontmost_window = Some(report_id);
    assert!(app.run_action(&Action::CopyMemoryReport));
    assert_eq!(app.testing.test_clipboard_text.as_deref(), Some(rendered.as_str()));
    let parser =
        app.registry.windows[&report_id].panes[&report_pane(&app, report_id)].parser.clone();
    let first_row = {
        let guard = parser.lock();
        let mut selection = Selection::new(0, 0);
        selection.extend(0, 9);
        selection.as_text(guard.grid())
    };
    assert!(first_row.starts_with("SonicTerm"), "{first_row}");
}

/// Contract: the report pane has no PTY, so a paste or typed key aimed at it writes nothing to
/// any shell, including the main window's.
#[test]
fn keys_and_pastes_in_the_report_never_reach_a_pty() {
    let (mut app, _, report_id) = app_with_report();
    assert!(app.registry.windows[&report_id].panes.values().all(|pane| pane.pty.is_none()));
    app.__test_enable_pty_write_log();
    app.testing.test_clipboard_text = Some("rm -rf /\n".to_string());
    assert!(app.run_action_for_window(&Action::PasteFromClipboard, report_id));
    app.handle_memory_report_key(report_id, &["x".to_string()], false);
    assert!(app.__test_pty_write_log().is_empty());
}

/// Contract: Copy in the report window copies the report's own selection, not the main window's.
#[test]
fn copy_in_the_report_takes_the_report_selection() {
    let (mut app, main_pane, report_id) = app_with_report();
    let main_parser = app.main().unwrap().panes[&main_pane].parser.clone();
    main_parser.lock().advance(b"main text");
    let pane_id = report_pane(&app, report_id);
    let parser = app.registry.windows[&report_id].panes[&pane_id].parser.clone();
    let (selection, expected) = {
        let guard = parser.lock();
        let grid = guard.grid();
        let mut selection = Selection::new(0, 0);
        selection.extend(0, 8);
        let selection = selection
            .with_content_state(
                pane_id,
                grid.content_seq(),
                grid.is_alt(),
                grid.scrollback_evicted(),
            )
            .with_content_fingerprint(grid);
        let expected = selection.as_text(grid);
        (selection, expected)
    };
    assert!(!expected.is_empty());
    app.registry.windows.get_mut(&report_id).unwrap().selection = Some(selection);
    app.registry.frontmost_window = Some(report_id);
    assert!(app.run_action(&Action::CopyToClipboard));
    assert_eq!(app.testing.test_clipboard_text.as_deref(), Some(expected.as_str()));
    assert!(!expected.contains("main text"));
}

/// Contract: window-level actions from the report run in the main terminal window, and pane
/// structure actions from it change nothing anywhere.
#[test]
fn report_actions_redirect_or_are_consumed() {
    let (mut app, _, report_id) = app_with_report();
    assert!(app.run_action_for_window(&Action::NewTab, report_id));
    assert_eq!(app.__test_main_tab_count(), 2, "NewTab ran in the main window");
    assert_eq!(app.registry.windows[&report_id].tabs.len(), 1);
    app.registry.frontmost_window = Some(report_id);
    assert!(app.run_action(&Action::SplitRight));
    assert!(app.run_action(&Action::NextTab));
    assert_eq!(app.registry.windows[&report_id].panes.len(), 1, "the report pane is never split");
    assert_eq!(app.__test_main_tab_count(), 2);
    assert!(app.run_action(&Action::Scroll(ScrollAction::PageUp)));
}

/// Contract: closing the report window never quits, and leaves the terminal window untouched.
#[test]
fn closing_the_report_never_quits() {
    let (mut app, _, report_id) = app_with_report();
    assert!(app.run_action_for_window(&Action::CloseActivePaneOrTab, report_id));
    assert!(app.memory_report_window_id().is_none());
    assert!(!app.should_exit());
    assert!(!app.pending_exit);
    assert_eq!(app.__test_main_tab_count(), 1);
    assert!(app.reports.memory_report.last_text.is_none(), "no stale text survives the window");
}

/// Contract: the report window does not count as a terminal window, so closing the last
/// terminal tab while it is open still exits the app.
#[test]
fn closing_the_last_terminal_exits_with_the_report_open() {
    let (mut app, _, report_id) = app_with_report();
    assert_eq!(app.child_window_count(), 0);
    app.registry.frontmost_window = app.registry.main_window_id;
    assert!(app.run_action(&Action::CloseTab));
    assert!(app.registry.windows.contains_key(&report_id));
    assert!(app.should_exit());
    assert!(app.pending_exit, "the last terminal close requests exit despite the report");
}

/// Contract: a broadcast to all tabs never includes the report pane as a receiver.
#[test]
fn broadcast_never_targets_the_report_pane() {
    let (mut app, main_pane, report_id) = app_with_report();
    let second = app.__test_seed_tab("second");
    app.registry.frontmost_window = app.registry.main_window_id;
    app.__test_set_active_pane(0, main_pane);
    app.toggle_broadcast(BroadcastScope::AllTabs);
    let receivers = app.__test_broadcast_receivers();
    assert!(!receivers.is_empty(), "the other main pane receives");
    assert!(receivers.iter().all(|pane| *pane == main_pane || *pane == second), "{receivers:?}");
    assert!(!receivers.contains(&report_pane(&app, report_id)), "{receivers:?}");
}

/// Contract: the report's per-pane rows sum to the session total of the same sampling cycle, so
/// the report and the `memory snapshot` log line agree.
#[test]
fn per_pane_rows_sum_to_the_session_total() {
    let (mut app, _, _) = app_with_report();
    app.__test_seed_tab("second");
    let report = app.collect_memory_report();
    let summed: usize = report
        .panes
        .iter()
        .filter_map(|pane| pane.retention.map(|retention| retention.total().bytes))
        .sum();
    assert_eq!(summed, report.snapshot.session_bytes());
    assert_eq!(report.panes.len(), report.snapshot.panes_total);
    assert!(report.panes.iter().any(|pane| pane.is_report));
}

/// Contract: the report pane keeps its own history, so a small `[terminal] scrollback` does not
/// trim a long report.
#[test]
fn report_history_is_independent_of_the_scrollback_setting() {
    let mut config = Config::default();
    config.terminal.scrollback = 5;
    let mut app = App::new(Theme::default(), config, Keymap::default());
    app.__test_seed_tab("zsh");
    let report_id = app.__test_open_memory_report_window();
    let long_report: String = (0..300).map(|line| format!("line {line}\n")).collect();
    assert!(app.feed_memory_report(&long_report));
    let parser =
        app.registry.windows[&report_id].panes[&report_pane(&app, report_id)].parser.clone();
    let history = parser.lock().grid().scrollback_len();
    assert!(history > 5, "history {history} was trimmed to the user setting");
}

/// Contract: an OS sample for an older refresh is dropped, so a slow walk cannot overwrite a
/// newer report.
#[test]
fn a_stale_os_sample_is_dropped() {
    let (mut app, _, _) = app_with_report();
    let before = app.reports.memory_report.last_text.clone();
    let stale = app.reports.memory_report.generation.wrapping_sub(1);
    let sample = OsSample {
        footprint: sonicterm_logging::process_report::sample_footprint(),
        uptime_secs: Some(1),
        threads: sonicterm_logging::process_report::ThreadSummary {
            total: Some(999),
            names: Vec::new(),
        },
        trees: Vec::new(),
    };
    app.handle_memory_report_sampled(stale, sample);
    assert_eq!(app.reports.memory_report.last_text, before);
}

/// Contract: IME composition, search and copy mode own keys before the report window does, so
/// R and Esc reach them first; the report branch sits only inside the terminal owner's arm.
#[test]
fn report_keys_run_only_after_composition_search_and_copy_mode() {
    let source =
        concat!(include_str!("window_keyboard.rs"), "\n", include_str!("window_keyboard_ime.rs"));
    let terminal_arm = source.find("Some(WindowKeyOwner::Terminal) =>").expect("terminal arm");
    let report_branch = source.find("self.handle_memory_report_key(").expect("report branch");
    for earlier in [
        "Some(WindowKeyOwner::Composition) =>",
        "Some(WindowKeyOwner::Search) =>",
        "Some(WindowKeyOwner::Copy) =>",
    ] {
        assert!(source.find(earlier).expect(earlier) < terminal_arm, "{earlier}");
    }
    assert!(terminal_arm < report_branch);
}

/// A headless app whose report sampler is held by the test, so each walk answers on request.
fn app_with_manual_report() -> (App, WindowId) {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.testing.test_clipboard_text = Some(String::new());
    app.__test_seed_tab("zsh");
    app.reports.memory_report.manual_sampler = true;
    let report_id = app.__test_open_memory_report_window();
    (app, report_id)
}

/// A non-empty selection on the report pane's first row.
fn report_selection(app: &App, report_id: WindowId) -> Selection {
    let pane_id = report_pane(app, report_id);
    let parser = app.registry.windows[&report_id].panes[&pane_id].parser.clone();
    let guard = parser.lock();
    let grid = guard.grid();
    let mut selection = Selection::new(0, 0);
    selection.extend(0, 8);
    selection
        .with_content_state(pane_id, grid.content_seq(), grid.is_alt(), grid.scrollback_evicted())
        .with_content_fingerprint(grid)
}

/// A 200-line report whose row 5 reads `marker`; every report from this has the same length.
fn report_with_row_five(marker: &str) -> String {
    (0..200)
        .map(|line| {
            if line == 5 {
                format!("row 005 {marker}\n")
            } else {
                format!("row {line:03} same\n")
            }
        })
        .collect()
}

/// Contract: replacing the report with one of equal height that differs only in a row the
/// scrolled-back view shows from history is never planned as `Noop`. The replacement marks only
/// live rows dirty, all off screen, so the real planner draws nothing against a retained frame;
/// the replacement must drop that frame. Runs the planner on the exact state the feed leaves.
#[test]
fn a_history_row_replacement_is_not_planned_as_noop() {
    let (mut app, _, report_id) = app_with_report();
    assert!(app.feed_memory_report(&report_with_row_five("AAAA")));
    let drops_before = app.registry.windows[&report_id].redraw.retained_frame_drops;
    assert!(app.feed_memory_report(&report_with_row_five("BBBB")));
    let retained = app.registry.windows[&report_id].redraw.retained_frame_drops == drops_before;

    let pane_id = report_pane(&app, report_id);
    let pane = &app.registry.windows[&report_id].panes[&pane_id];
    let parser = pane.parser.clone();
    let guard = parser.lock();
    let grid = guard.grid();
    let scrollback_len = grid.scrollback_len() as u64;
    let view_top = pane.resolved_view_top(grid);
    let changed_row: u64 = 5;
    assert!(changed_row < scrollback_len, "the changed row is in history");
    assert!(
        (view_top..view_top + u64::from(grid.rows)).contains(&changed_row),
        "the changed row is inside the visible viewport"
    );
    let mut selection = Selection::new(5, 0);
    selection.extend(5, 11);
    assert!(selection.as_text(grid).contains("BBBB"), "the grid holds the new row");
    let shape = sonicterm_gpu::ReplacementShape {
        cols: grid.cols,
        rows: grid.rows,
        scrollback_len,
        viewport_top_abs: (view_top < scrollback_len).then_some(view_top),
        dirty_rows: grid.dirty_rows().collect(),
    };
    drop(guard);
    assert!(
        sonicterm_gpu::__replacement_plans_noop(&shape, true),
        "this shape is the reported failure: a retained frame plans it as Noop"
    );
    assert!(!retained, "the replacement must drop the retained frame");
    assert!(!sonicterm_gpu::__replacement_plans_noop(&shape, retained));
}

/// Contract: a READONLY report window applies its READONLY policy before the gate, so a redirect
/// or close it would not allow is consumed, through both dispatch entry points.
#[test]
fn readonly_report_source_blocks_redirects_and_closes() {
    let (mut app, _, report_id) = app_with_report();
    assert!(app.run_action_for_window(&Action::EnterCopyMode, report_id));
    assert_eq!(app.__test_child_read_only(report_id), Some(true));
    assert!(app.run_action_for_window(&Action::NewTab, report_id));
    assert!(app.run_action_for_window(&Action::CloseTab, report_id));
    app.registry.frontmost_window = Some(report_id);
    assert!(app.run_action(&Action::NewTab));
    assert!(app.run_action(&Action::CloseActivePaneOrTab));
    assert_eq!(app.__test_main_tab_count(), 1, "no redirect reached the writable main window");
    assert!(app.memory_report_window_id().is_some(), "READONLY kept the report open");
}

/// Contract: a writable report's redirect runs under the destination's READONLY policy, so a
/// READONLY main window refuses it through both entry points, while closing the report still works.
#[test]
fn writable_report_redirect_respects_a_readonly_destination() {
    let (mut app, _, report_id) = app_with_report();
    app.registry.frontmost_window = app.registry.main_window_id;
    assert!(app.run_action(&Action::EnterCopyMode));
    assert!(app.__test_main_read_only());
    assert!(app.run_action_for_window(&Action::NewTab, report_id));
    app.registry.frontmost_window = Some(report_id);
    assert!(app.run_action(&Action::NewTab));
    assert_eq!(app.__test_main_tab_count(), 1, "the READONLY main window refused both redirects");
    assert!(app.run_action_for_window(&Action::CloseTab, report_id));
    assert!(app.memory_report_window_id().is_none(), "the writable report closed itself");
}

/// Contract: the native close path (`close_child_window`, which `CloseRequested` runs) stops the
/// sampler, drops the report's state, repairs focus, and a late answer changes nothing.
#[test]
fn native_close_stops_sampling_and_repairs_focus() {
    let (mut app, report_id) = app_with_manual_report();
    let cancel = Arc::clone(&app.reports.memory_report.cancel);
    assert!(app.reports.memory_report.manual_pending.is_some(), "a walk is outstanding");
    assert!(app.close_child_window(report_id));
    assert!(cancel.load(Ordering::Relaxed), "the outstanding walk was cancelled");
    assert!(
        app.reports.memory_report.current.is_none()
            && app.reports.memory_report.last_text.is_none()
    );
    assert_eq!(
        app.registry.frontmost_window, app.registry.main_window_id,
        "focus moved back to a terminal"
    );
    assert_eq!(app.__test_answer_memory_sample(), Some(1));
    assert!(
        app.reports.memory_report.current.is_none()
            && app.reports.memory_report.last_text.is_none()
    );
    assert_eq!(app.reports.memory_report.in_flight, None, "the late answer freed the worker slot");
}

/// Contract: closing the report's tab (the tab close button, then the empty-window reap) runs the
/// same report teardown as the native close.
#[test]
fn tab_close_stops_sampling_and_repairs_focus() {
    let (mut app, report_id) = app_with_manual_report();
    let cancel = Arc::clone(&app.reports.memory_report.cancel);
    assert!(app.close_tab_at_in_child(report_id, 0));
    assert!(app.memory_report_window_id().is_none());
    assert!(cancel.load(Ordering::Relaxed));
    assert!(
        app.reports.memory_report.current.is_none()
            && app.reports.memory_report.last_text.is_none()
    );
    assert_eq!(app.registry.frontmost_window, app.registry.main_window_id);
    let _ = app.__test_answer_memory_sample();
    assert!(
        app.reports.memory_report.last_text.is_none(),
        "a late answer never refills a closed report"
    );
}

/// Contract: rapid refreshes start at most one walk at a time; each refresh cancels the running
/// walk, only the newest refresh's walk is queued, and its answer is the one shown.
#[test]
fn rapid_refreshes_run_one_walk_at_a_time_and_the_last_wins() {
    let (mut app, _) = app_with_manual_report();
    assert_eq!(app.reports.memory_report.started, vec![1]);
    for _ in 0..3 {
        app.refresh_memory_report();
    }
    assert_eq!(app.reports.memory_report.started, vec![1], "no second walk while one is running");
    let running = app.reports.memory_report.manual_pending.as_ref().expect("walk 1 held");
    assert!(running.cancel.load(Ordering::Relaxed), "the running walk was cancelled");
    assert_eq!(
        app.reports.memory_report.queued.as_ref().map(|request| request.generation),
        Some(4)
    );
    assert_eq!(app.__test_answer_memory_sample(), Some(1));
    assert_eq!(
        app.reports.memory_report.started,
        vec![1, 4],
        "only the newest refresh's walk ran next"
    );
    assert_eq!(app.reports.memory_report.in_flight, Some(4));
    assert_eq!(app.__test_answer_memory_sample(), Some(4));
    assert_eq!(app.reports.memory_report.in_flight, None);
    assert!(app.reports.memory_report.queued.is_none());
    assert!(app
        .reports
        .memory_report
        .last_text
        .as_deref()
        .is_some_and(|text| text.contains("uptime 4s")));
}

/// Contract: OS figures that arrive while a selection or copy mode holds the report pane wait;
/// the selection and text stay, and the new text appears once the pane is released.
#[test]
fn a_late_sample_waits_for_the_selection_then_applies() {
    let (mut app, report_id) = app_with_manual_report();
    let before = app.reports.memory_report.last_text.clone();
    let selection = report_selection(&app, report_id);
    app.registry.windows.get_mut(&report_id).unwrap().selection = Some(selection);
    assert_eq!(app.__test_answer_memory_sample(), Some(1));
    assert!(app.reports.memory_report.render_deferred);
    assert_eq!(app.reports.memory_report.last_text, before, "the shown text is unchanged");
    assert_eq!(
        app.registry.windows[&report_id].selection,
        Some(selection),
        "the selection survives"
    );
    app.registry.windows.get_mut(&report_id).unwrap().selection = None;
    app.apply_deferred_memory_report();
    assert!(!app.reports.memory_report.render_deferred);
    assert!(app
        .reports
        .memory_report
        .last_text
        .as_deref()
        .is_some_and(|text| text.contains("uptime 1s")));

    app.refresh_memory_report();
    assert!(app.run_action_for_window(&Action::EnterCopyMode, report_id));
    let held = app.reports.memory_report.last_text.clone();
    assert_eq!(app.__test_answer_memory_sample(), Some(2));
    assert_eq!(app.reports.memory_report.last_text, held, "copy mode also holds the pane");
    app.registry.windows.get_mut(&report_id).unwrap().copy_mode = None;
    app.apply_deferred_memory_report();
    assert!(app
        .reports
        .memory_report
        .last_text
        .as_deref()
        .is_some_and(|text| text.contains("uptime 2s")));
}

/// Contract: a press in the report starts an empty selection whose gesture owns the pointer. OS
/// figures that arrive then (or a deferred report drained then) wait, so the first drag motion
/// still extends against the text it pressed on; a plain click applies them at release, and a
/// drag keeps them waiting until its selection clears.
#[test]
fn a_sample_during_a_press_waits_for_the_gesture_to_end() {
    let (mut app, report_id) = app_with_manual_report();
    let pane_id = report_pane(&app, report_id);
    let before = app.reports.memory_report.last_text.clone();
    let press = |app: &mut App| {
        let window = app.registry.windows.get_mut(&report_id).unwrap();
        assert!(window.begin_local_selection(pane_id, (2, 0), 1));
        window.mouse_down = true;
        assert!(
            window.selection.as_ref().is_some_and(Selection::is_empty),
            "a press selects nothing"
        );
    };
    let release = |app: &mut App| {
        let window = app.registry.windows.get_mut(&report_id).unwrap();
        let modifiers = window.modifiers;
        let _ =
            crate::app::window_event::take_pointer_release(&mut window.pointer_gesture, modifiers);
        window.mouse_down = false;
    };

    press(&mut app);
    assert_eq!(app.__test_answer_memory_sample(), Some(1));
    app.apply_deferred_memory_report();
    assert!(app.reports.memory_report.render_deferred, "the pressed pane holds the new figures");
    assert_eq!(app.reports.memory_report.last_text, before);
    assert!(app
        .registry
        .windows
        .get_mut(&report_id)
        .unwrap()
        .extend_local_selection_to_cell((2, 10)));
    let dragged =
        app.registry.windows[&report_id].selection.expect("the drag extended the selection");
    assert!(!dragged.is_empty());
    assert_eq!(app.reports.memory_report.last_text, before, "the old text stays until release");
    release(&mut app);
    app.apply_deferred_memory_report();
    assert_eq!(
        app.registry.windows[&report_id].selection,
        Some(dragged),
        "a dragged selection is kept"
    );
    assert_eq!(app.reports.memory_report.last_text, before, "and the figures wait for it to clear");

    app.registry.windows.get_mut(&report_id).unwrap().selection = None;
    app.refresh_memory_report();
    let refreshed = app.reports.memory_report.last_text.clone();
    press(&mut app);
    assert_eq!(app.__test_answer_memory_sample(), Some(2));
    app.apply_deferred_memory_report();
    assert_eq!(app.reports.memory_report.last_text, refreshed, "held while the button is down");
    release(&mut app);
    app.apply_deferred_memory_report();
    assert!(
        !app.reports.memory_report.render_deferred,
        "a plain click applies the figures at release"
    );
    assert!(app
        .reports
        .memory_report
        .last_text
        .as_deref()
        .is_some_and(|text| text.contains("uptime 2s")));
}

/// Contract: a tab-creating action pressed in a report window opens its tab in the terminal
/// window it was redirected to and asks the platform to focus that window, so the next keystroke
/// reaches the new tab; a redirected action that creates no tab moves no focus.
#[test]
fn a_redirected_new_tab_focuses_the_window_it_opened_in() {
    let (mut app, _, report_id) = app_with_report();
    let main = app.registry.main_window_id.expect("main window");
    let before = app.__test_main_tab_count();
    assert!(app.run_action_for_window(&Action::NewTab, report_id));
    assert_eq!(app.__test_main_tab_count(), before + 1, "the tab opened in the main window");
    assert_eq!(*app.testing.test_focus_requests.borrow(), [main], "that window is focused");
    let run = Action::RunInNewTab(sonicterm_types::RunInNewTab {
        argv: vec!["/bin/true".to_owned()],
        cwd: sonicterm_types::RunCwd::Home,
        title: Some("run".to_owned()),
    });
    assert!(app.run_action_for_window(&run, report_id));
    assert_eq!(app.__test_main_tab_count(), before + 2);
    assert_eq!(*app.testing.test_focus_requests.borrow(), [main, main]);
    app.testing.test_focus_requests.borrow_mut().clear();
    assert!(app.run_action_for_window(&Action::ToggleTabBar, report_id));
    assert!(app.testing.test_focus_requests.borrow().is_empty(), "no tab, no focus change");
}

/// The report window's notification text, if one shows.
fn report_hint(app: &App, report_id: WindowId) -> Option<String> {
    app.registry.windows[&report_id].notification.as_ref().map(|bubble| bubble.message.clone())
}

/// A tab opened from a report window whose terminal window shows no focus edge within 2 s gets a
/// visible hint in the report, once; a focus edge in time shows none.
#[test]
fn a_redirected_tab_whose_window_never_takes_focus_shows_a_hint() {
    let hint =
        "The new tab opened in the terminal window, which could not come forward: switch to \
                it to type there";
    let (mut app, _, report_id) = app_with_report();
    let main = app.registry.main_window_id.expect("main window");
    let start = Instant::now();
    assert!(app.run_action_for_window(&Action::NewTab, report_id));
    // The wait fold's own step: it arms a wake for the deadline, shows the hint once it passes,
    // and then waits for nothing.
    let wake = app.focus_hint_wake(start).expect("waits for focus");
    let deadline = wake.deadline;
    assert!(deadline > start + Duration::from_millis(1900), "about 2 s: {:?}", deadline - start);
    assert!(app
        .focus_hint_wake(deadline - Duration::from_millis(1))
        .is_some_and(|due| due.deadline == deadline));
    assert_eq!(report_hint(&app, report_id), None, "no hint before the wait ends");
    assert!(app.focus_hint_wake(start + Duration::from_secs(3)).is_none());
    assert_eq!(report_hint(&app, report_id).as_deref(), Some(hint));
    app.registry.windows.get_mut(&report_id).unwrap().notification = None;
    assert!(app.focus_hint_wake(start + Duration::from_secs(9)).is_none());
    assert_eq!(report_hint(&app, report_id), None, "said once");
    // A focus edge in time: no hint.
    assert!(app.run_action_for_window(&Action::NewTab, report_id));
    app.handle_window_focus_changed(report_id, false);
    app.handle_window_focus_changed(main, true);
    assert!(app.focus_hint_wake(start + Duration::from_secs(60)).is_none());
    assert_eq!(report_hint(&app, report_id), None, "focus came");
}

/// The wait fold runs the hint step: with a tab redirected from the report and no focus edge,
/// the fold the event loop runs on every pass arms a wake about 2 s out, and the pass at that
/// time shows the hint, so a hint can never be left armed with no wake.
#[test]
fn the_wait_fold_runs_the_report_hint_step() {
    use crate::app::redraw::redraw_dispatch_tests::{fake_now, set_fake_now};
    use crate::app::redraw::DueCause;
    let (mut app, _, report_id) = app_with_report();
    let start = Instant::now();
    set_fake_now(start);
    app.__test_set_dispatch_clock(fake_now);
    assert!(app.run_action_for_window(&Action::NewTab, report_id));
    let wake = app.fold_due_work().expect("the fold arms a wake");
    let hint_wake = app
        .redraw_due
        .iter()
        .filter(|due| due.cause == DueCause::StatusLine)
        .map(|due| due.deadline)
        .find(|deadline| *deadline > start + Duration::from_millis(1900))
        .expect("the hint's wake, about 2 s out, is armed");
    assert!(wake <= hint_wake, "the loop wakes by then");
    assert_eq!(report_hint(&app, report_id), None, "no hint before the wait ends");
    set_fake_now(hint_wake);
    app.fold_due_work();
    let hint = report_hint(&app, report_id).expect("the fold's pass at that time showed it");
    assert!(!hint.is_empty());
}

/// Memory Usage and About each keep their own wait: with a tab redirected from both and no focus
/// edge, each report shows its hint.
#[test]
fn each_report_window_gets_its_own_hint() {
    let (mut app, _, memory) = app_with_report();
    let about = app.__test_open_about_window();
    let start = Instant::now();
    assert!(app.run_action_for_window(&Action::NewTab, memory));
    assert!(app.run_action_for_window(&Action::NewTab, about));
    assert!(app.focus_hint_wake(start + Duration::from_secs(3)).is_none());
    assert!(report_hint(&app, memory).is_some(), "Memory Usage shows its hint");
    assert!(report_hint(&app, about).is_some(), "About shows its hint");
}
