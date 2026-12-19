use super::*;
use sonicterm_ui::search::{SearchMode, SearchState};

// Equal-width ASCII misses grow the matcher scratch only on the first scan. More changed
// rows must not need extra allocations or a larger temporary buffer to track their order.
#[test]
fn search_changed_rows_refresh_allocations_are_independent_of_row_count() {
    use crate::lib_tests::CountAllocations;

    let control = CountAllocations::start();
    let rows = std::hint::black_box(vec![0_usize; 128]);
    assert!(control.count() > 0 && control.peak_bytes() >= std::mem::size_of_val(rows.as_slice()));
    drop(control);
    drop(rows);

    // Vary height independently of edits so reserving the whole grid cannot hide the cost.
    let cases = [(2, 1), (129, 1), (129, 128), (129, 0)];
    let [short, single, many, cursor] = cases.map(|(height, changed)| {
        let mut parser = Parser::new(Grid::new(16, height));
        let mut search = SearchState::new();
        search.bind_pane(7);
        search.set_query("needle", parser.grid());
        assert!(search.matches.is_empty());
        if changed == 0 {
            // Cursor motion forces a stamp pass without changing any searchable row.
            parser.grid_mut().goto(height - 1, 1);
        }
        for row in 0..changed {
            parser.grid_mut().goto(row, 0);
            parser.advance(b"plain");
        }
        let grid = parser.grid();
        assert_ne!(grid.revision(), search.last_revision);
        let before = search.work();
        let stamps = search.stamp_checks();
        let counter = CountAllocations::start();
        let refreshed = prepare_search(&mut search, 7, grid, 0);
        let cost = (counter.count(), counter.peak_bytes());
        drop(counter);

        assert!(refreshed && search.matches.is_empty());
        assert_eq!(search.work().rows_scanned - before.rows_scanned, u64::from(changed));
        assert_eq!(search.work().scratch_growths - before.scratch_growths, u64::from(changed != 0));
        assert_eq!(search.work().matcher_builds, before.matcher_builds);
        assert_eq!(search.work().full_scans, before.full_scans);
        assert_eq!(search.stamp_checks() - stamps, u64::from(grid.rows));
        assert!(!prepare_search(&mut search, 7, grid, 0));
        cost
    });
    assert_eq!(cursor, (0, 0), "cursor-only refresh needs no row storage");
    assert_eq!(single, short, "one edit must not allocate by grid height");
    assert_eq!(many, single, "refresh (allocations, peak bytes) for 128 rows versus one");
}

#[cfg(target_os = "macos")]
#[test]
fn native_mac_search_deletion_uses_the_source_window_and_preserves_viewport() {
    // Production search editing owns modified Backspace independently of focus and never forwards it to a terminal.
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child"]);
    app.__test_enable_pty_write_log();
    let key = Key::Named(NamedKey::Backspace);
    for (owner, other) in [(main, child), (child, main)] {
        for (mods, before, after) in [
            (ModifiersState::SUPER, "alpha beta", ""),
            (ModifiersState::ALT, "alpha beta", "alpha "),
            (ModifiersState::CONTROL, "alpha é", "alpha e"),
        ] {
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let pane_id = window.tab_states[0].active_pane;
            let pane = window.panes.get_mut(&pane_id).unwrap();
            *pane.parser.lock() = history_parser();
            pane.viewport_top_abs = Some(3);
            let mut search = SearchState::new();
            search.set_query(before, pane.parser.lock().grid());
            window.tab_states[0].search = Some(search);
            app.registry.frontmost_window = Some(other);
            let edit = super::super::text_edit::search_text_edit_for_key(&key, mods);
            assert!(app.search_handle_key_parts(owner, &key, mods, edit, None));
            assert_eq!(
                app.registry.windows[&owner].tab_states[0].search.as_ref().unwrap().query,
                after
            );
            assert_eq!(app.registry.windows[&owner].panes[&pane_id].viewport_top_abs, Some(3));
            assert_eq!(app.registry.frontmost_window, Some(other));
            assert!(app.__test_drain_pty_writes().is_empty());
        }
    }
}

#[test]
fn unsupported_modified_backspace_keeps_search_text_and_owner() {
    // An unsupported chord is not plain Backspace, and its live search remains installed after rejection.
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let owner = app.registry.main_window_id.unwrap();
    let pane = app.registry.windows[&owner].tab_states[0].active_pane;
    let mut search = SearchState::new();
    search.set_query("keep", app.registry.windows[&owner].panes[&pane].parser.lock().grid());
    app.registry.windows.get_mut(&owner).unwrap().tab_states[0].search = Some(search);
    let key = Key::Named(NamedKey::Backspace);
    let mods = ModifiersState::CONTROL | ModifiersState::ALT;
    let edit = super::super::text_edit::search_text_edit_for_key(&key, mods);
    assert_eq!(edit, None);
    assert!(!app.search_handle_key_parts(owner, &key, mods, edit, None));
    assert_eq!(app.registry.windows[&owner].tab_states[0].search.as_ref().unwrap().query, "keep");
    // Shift alone is still plain Backspace, not an unsupported command chord.
    assert!(app.search_handle_key_parts(owner, &key, ModifiersState::SHIFT, None, None));
    assert_eq!(app.registry.windows[&owner].tab_states[0].search.as_ref().unwrap().query, "kee");
}

fn history_parser() -> Parser {
    let mut parser = Parser::new(Grid::new(40, 3));
    for row in 0..21 {
        if row > 0 {
            parser.advance(b"\r\n");
        }
        parser.advance(if row % 3 == 0 { b"needle" } else { b"other" });
    }
    parser
}

/// Navigation uses global order, reveals offscreen selections first, and consumes scrolling exactly once.
#[test]
fn viewport_search_reveals_then_advances_and_wraps() {
    let parser = history_parser();
    let grid = parser.grid();
    let mut search = SearchState::new();
    search.set_query("needle", grid);
    search.anchor_to_viewport(12);
    assert_eq!(search.current, Some(4));
    navigate_search(&mut search, 12, grid.rows, true);
    assert_eq!(search.current, Some(3));
    assert_eq!(take_search_scroll(&mut search, grid, 12), Some(Some(8)));
    assert_eq!(take_search_scroll(&mut search, grid, 12), None);
    search.anchor_to_viewport(10);
    assert_eq!(search.current, Some(4));
    navigate_search(&mut search, 10, 2, false);
    assert_eq!(search.current, Some(4));
    assert_eq!(search.requested_scroll_row.take(), Some(12));
    navigate_search(&mut search, 12, grid.rows, false);
    assert_eq!(search.current, Some(5));
    search.anchor_to_viewport(18);
    navigate_search(&mut search, 18, grid.rows, false);
    assert_eq!(search.current, Some(0));
    assert_eq!(take_search_scroll(&mut search, grid, 18), Some(Some(0)));
    navigate_search(&mut search, 0, grid.rows, true);
    assert_eq!(search.current, Some(6));
    assert_eq!(take_search_scroll(&mut search, grid, 0), Some(Some(17)));
}

/// Refinement anchors to the new viewed position; regex errors and empty queries retain no phantom selection.
#[test]
fn viewport_search_query_changes_and_refresh_are_stable() {
    let parser = history_parser();
    let grid = parser.grid();
    let mut search = SearchState::new();
    prepare_search(&mut search, 7, grid, 12);
    search.input_str("need", grid);
    anchor_unfocused_search(&mut search, 12);
    assert_eq!(search.current, Some(4));
    search.next();
    search.requested_scroll_row.take();
    search.input_str("le", grid);
    anchor_unfocused_search(&mut search, 14);
    assert_eq!(search.current, Some(5));
    assert_eq!(search.requested_scroll_row, None);
    prepare_search(&mut search, 7, grid, 0);
    assert_eq!(search.current, Some(5));
    search.mode = SearchMode::Regex;
    search.set_query("[", grid);
    anchor_unfocused_search(&mut search, 12);
    assert!(search.regex_error.is_some());
    assert_eq!(search.current, None);
    search.set_query("", grid);
    anchor_unfocused_search(&mut search, 12);
    assert_eq!(search.current, None);
}

/// Historical eviction rebases a surviving match, and screen switches discard it without a stale scroll request.
#[test]
fn search_refresh_rebases_eviction_and_clears_screen_identity() {
    let mut parser = history_parser();
    let mut search = SearchState::new();
    search.bind_pane(7);
    search.set_query("needle", parser.grid());
    search.anchor_to_viewport(12);
    assert_eq!(search.current_match().unwrap().row, 12);
    parser.grid_mut().set_scrollback_limit(12);
    assert!(search.maybe_refresh_for_revision(parser.grid()));
    assert_eq!(search.current_match().unwrap().row, 6);
    assert_eq!(search.requested_scroll_row, None);
    parser.advance(b"\x1b[?1049h");
    assert!(search.maybe_refresh_for_revision(parser.grid()));
    assert_eq!(search.current, None);
    assert!(search.matches.is_empty());
}

#[test]
fn source_window_search_commit_retains_viewport_and_ignores_frontmost() {
    // Shared commit routing anchors each window's own retained history without typing into its peer.
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child"]);
    for (owner, other, view_top, selected) in [(main, child, 12, 4), (child, main, 3, 1)] {
        let pane_id = app.registry.windows[&owner].tab_states[0].active_pane;
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.tab_states[0].search = Some(SearchState::new());
        let pane = window.panes.get_mut(&pane_id).unwrap();
        *pane.parser.lock() = history_parser();
        pane.viewport_top_abs = Some(view_top);
        app.registry.frontmost_window = Some(other);
        app.__test_enable_pty_write_log();
        assert!(app.search_handle_ime_commit(owner, "needle"));
        let search = app.registry.windows[&owner].tab_states[0].search.as_ref().unwrap();
        assert_eq!(search.query, "needle");
        assert_eq!(search.current, Some(selected));
        assert_eq!(search.matches.len(), 7);
        assert_eq!(search.requested_scroll_row, None);
        assert_eq!(app.registry.windows[&owner].panes[&pane_id].viewport_top_abs, Some(view_top));
        assert!(app.__test_drain_pty_writes().is_empty());
        assert_eq!(app.registry.frontmost_window, Some(other));
    }
}

#[test]
fn source_window_search_commit_retains_missing_pane_state() {
    // A temporarily absent pane keeps its search query, while a stale window never borrows main's search.
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child"]);
    for owner in [main, child] {
        let pane_id = app.registry.windows[&owner].tab_states[0].active_pane;
        app.registry.windows.get_mut(&owner).unwrap().tab_states[0].search =
            Some(SearchState::new());
        assert!(app.search_handle_ime_commit(owner, "keep"));
        let pane =
            app.registry.windows.get_mut(&owner).unwrap().panes.remove_for_test(&pane_id).unwrap();
        assert!(!app.search_handle_ime_commit(owner, "discard"));
        assert_eq!(
            app.registry.windows[&owner].tab_states[0].search.as_ref().unwrap().query,
            "keep"
        );
        app.registry.windows.get_mut(&owner).unwrap().panes.insert_for_test(pane_id, pane);
    }
    assert!(!app.search_handle_ime_commit(WindowId::from(0), "wrong"));
    assert_eq!(app.registry.windows[&main].tab_states[0].search.as_ref().unwrap().query, "keep");
    assert_eq!(app.registry.windows[&child].tab_states[0].search.as_ref().unwrap().query, "keep");
}

/// Search paste is window-local single-line input, never PTY or broadcast traffic.
#[test]
fn search_paste_updates_main_and_child_counter_without_pty_delivery() {
    for child in [false, true] {
        let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
        app.__test_seed_tab("main");
        let window = if child {
            app.__test_seed_child_window(&["child"])
        } else {
            app.registry.main_window_id.unwrap()
        };
        let pane = app.registry.windows[&window].tab_states[0].active_pane;
        *app.pane_by_id(pane).unwrap().parser.lock() = history_parser();
        app.registry
            .windows
            .get_mut(&window)
            .unwrap()
            .panes
            .get_mut(&pane)
            .unwrap()
            .viewport_top_abs = Some(12);
        if child {
            app.open_search_in_child(window);
        } else {
            app.open_search();
        }
        app.testing.test_clipboard_text = Some("nee\r\ndle\x1b\x7f".into());
        app.__test_enable_pty_write_log();
        let kind = if child {
            super::super::FrontmostKind::Child(window)
        } else {
            super::super::FrontmostKind::Main
        };
        app.paste_clipboard_for_kind(kind);
        let search = app.registry.windows[&window].tab_states[0].search.as_ref().unwrap();
        assert_eq!(search.query, "needle");
        assert_eq!(search.current, Some(4));
        assert_eq!(search.matches.len(), 7);
        assert!(app.__test_pty_write_log().is_empty());
        assert_eq!(app.registry.windows[&window].panes[&pane].viewport_top_abs, Some(12));
    }
}

/// A multi-character key event reaches search as one edit, so history is rescanned once.
#[test]
fn multi_character_key_event_rescans_search_history_once() {
    let parser = history_parser();
    let grid = parser.grid();
    let mut search = SearchState::new();
    let key = Key::Character("ne".into());
    let (handled, keep_search, _) =
        apply_search_key(&mut search, grid, &key, ModifiersState::empty(), None, Some("ne"), 0);
    assert!(handled && keep_search);
    assert_eq!(search.query, "ne");
    assert_eq!(search.matches.len(), 7);
    assert_eq!(search.work().full_scans, 1);
}

/// The paste action enters the production edit site; dispatch alone cannot produce a visible result.
#[test]
fn search_edit_dispatch_is_recorded_without_claiming_a_presentation() {
    let mut app = App::new(Default::default(), Default::default(), Default::default());
    app.force_frame_counters_on().unwrap();
    app.__test_seed_tab("main");
    let owner = app.__test_main_window_id().unwrap();
    assert!(app.run_action_for_window(&Action::OpenSearch, owner));
    app.__test_set_memory_clipboard("needle");
    assert!(app.run_action_for_window(&Action::PasteFromClipboard, owner));
    assert_eq!(app.__test_search_query_cursor(Some(owner)), Some(("needle", 6)));
    let record = app.frame_counters_snapshot().unwrap().app;
    assert_eq!(record.count("search_query_edits"), Some(1));
    assert_eq!(record.count("search_edit_prepare_full_scans"), Some(0));
    assert_eq!(record.count("search_edit_apply_full_scans"), Some(1));
    for name in [
        "search_edit_parser_wait",
        "search_edit_parser_hold",
        "search_edit_dispatch",
        "search_edit_prepare",
        "search_edit_apply",
    ] {
        assert_eq!(record.histogram_count(name), Some(1), "{name}");
    }
    assert_eq!(record.histogram_count("search_edit_to_present"), Some(0));
}

/// The same retained history visits one changed row before a refinement, not two full histories.
/// A later revision at redraw is a separate site; neither redraw nor caret motion acquires an edit sample for a new query.
#[test]
fn search_counters_separate_old_new_and_redraw_scan_work() {
    use sonicterm_ui::text_edit::TextEdit;
    let mut app = App::new(Default::default(), Default::default(), Default::default());
    app.force_frame_counters_on().unwrap();
    let pane = app.__test_seed_tab("main");
    let owner = app.__test_main_window_id().unwrap();
    assert!(app.__test_advance_pane_parser(pane, &b"needle\r\n".repeat(256)));
    assert!(app.run_action_for_window(&Action::OpenSearch, owner));
    assert!(app.search_handle_ime_commit(owner, "need"));
    let before = app.frame_counters_snapshot().unwrap().app;
    let history_rows = before.count("search_edit_apply_rows_scanned").unwrap();
    assert_eq!(history_rows, 257);

    // The IME refinement skips the trailing blank. After output fills that row the key
    // refinement must include it, so every row is a candidate and the scan is full.
    assert!(app.search_handle_ime_commit(owner, "l"));
    let first = app.frame_counters_snapshot().unwrap().app.delta_since(&before);
    assert_eq!(first.count("search_edit_apply_full_scans"), Some(0));
    assert_eq!(first.count("search_edit_apply_rows_scanned"), Some(history_rows - 1));
    assert!(app.__test_advance_pane_parser(pane, b"needle"));
    let key = Key::Character("e".into());
    assert!(app.search_handle_key_parts(owner, &key, ModifiersState::empty(), None, Some("e")));
    let record = app.frame_counters_snapshot().unwrap().app.delta_since(&before);
    assert_eq!(record.count("search_query_edits"), Some(2));
    assert_eq!(record.count("search_edits_after_refresh"), Some(1));
    assert_eq!(record.count("search_edit_prepare_refreshes"), Some(1));
    assert_eq!(record.count("search_edit_prepare_full_scans"), Some(0));
    assert_eq!(record.count("search_edit_prepare_rows_scanned"), Some(1));
    // Both edits touch the live bottom row; only the 24 live stamps need checking.
    assert_eq!(record.count("search_edit_prepare_stamp_checks"), Some(24));
    assert_eq!(record.count("search_edit_apply_full_scans"), Some(1));
    assert_eq!(record.count("search_edit_apply_rows_scanned"), Some(2 * history_rows - 1));

    let before = app.frame_counters_snapshot().unwrap().app;
    assert!(app.__test_advance_pane_parser(pane, b"\rabsent"));
    let parser = app.pane_by_id(pane).unwrap().parser.clone();
    let guard = parser.lock();
    let tab = &mut app.registry.windows.get_mut(&owner).unwrap().tab_states[0];
    let search = tab.search.as_mut().unwrap();
    let focused = search.current_match();
    let stage = &mut app.frame_counters.as_mut().unwrap().search.redraw_prepare;
    assert!(prepare_measured(search, pane, guard.grid(), 0, Some(stage)));
    assert_eq!(search.matches.len(), 256);
    assert_eq!(search.current_match(), focused);
    drop(guard);
    let key = Key::Named(NamedKey::ArrowLeft);
    assert!(app.search_handle_key_parts(
        owner,
        &key,
        ModifiersState::empty(),
        Some(TextEdit::MoveBackward),
        None
    ));
    let record = app.frame_counters_snapshot().unwrap().app.delta_since(&before);
    assert_eq!(record.count("search_redraw_prepare_refreshes"), Some(1));
    assert_eq!(record.count("search_redraw_prepare_full_scans"), Some(0));
    assert_eq!(record.count("search_redraw_prepare_stamp_checks"), Some(24));
    assert_eq!(record.count("search_redraw_prepare_rebased_matches"), Some(0));
    assert_eq!(record.count("search_redraw_prepare_rows_scanned"), Some(1));
    assert_eq!(record.count("search_edit_prepare_rows_scanned"), Some(0));
    assert_eq!(record.count("search_edit_apply_rows_scanned"), Some(0));
    assert_eq!(record.count("search_query_edits"), Some(0));
    assert_eq!(
        record.histogram_count("search_edit_parser_wait"),
        Some(1),
        "only the key took an edit lock"
    );
}

/// A pending revision and the following edit share one parser acquisition. The old query
/// shifts every surviving match while the new query anchors at the still-live viewport.
#[test]
fn dense_search_dispatch_tracks_evictions_and_keeps_the_viewport() {
    let mut app = App::new(Default::default(), Default::default(), Default::default());
    app.force_frame_counters_on().unwrap();
    let pane = app.__test_seed_tab("main");
    let owner = app.__test_main_window_id().unwrap();
    let parser = app.pane_by_id(pane).unwrap().parser.clone();
    parser.lock().grid_mut().set_scrollback_limit(64);
    assert!(app.__test_advance_pane_parser(pane, &b"needle\r\n".repeat(128)));
    assert!(app.run_action_for_window(&Action::OpenSearch, owner));
    assert!(app.search_handle_ime_commit(owner, "n"));
    for suffix in ["e", "e", "d", "l", "e"] {
        let before = app.frame_counters_snapshot().unwrap().app;
        let evicted = parser.lock().grid().scrollback_evicted();
        assert!(app.__test_advance_pane_parser(pane, b"needle\r\n"));
        assert!(app.search_handle_ime_commit(owner, suffix));
        let record = app.frame_counters_snapshot().unwrap().app.delta_since(&before);
        let window = &app.registry.windows[&owner];
        let search = window.tab_states[0].search.as_ref().unwrap();
        let guard = parser.lock();
        let grid = guard.grid();
        assert_eq!(grid.scrollback_evicted(), evicted + 1);
        let full = sonicterm_ui::search::find_in_grid(grid, &search.query, false);
        assert_eq!(search.matches, full);
        assert_eq!(search.current_match(), Some(full[64]));
        assert_eq!(window.panes[&pane].resolved_view_top(grid), 64);
        assert_eq!(window.panes[&pane].viewport_top_abs, None);
        assert_eq!(record.histogram_count("search_edit_parser_hold"), Some(1));
        // The ejected row is unchanged. Only live stamps are read, but all hits rebase.
        assert_eq!(record.count("search_edit_prepare_stamp_checks"), Some(24));
        assert_eq!(record.count("search_edit_prepare_rebased_matches"), Some(87));
        assert_eq!(record.count("search_redraw_prepare_stamp_checks"), Some(0));
    }
}

/// Only the latest edit on the rendered pane may complete, once, on a fresh frame with a matching field.
#[test]
fn pending_search_edit_only_completes_on_its_first_visible_result() {
    let mut app = App::new(Default::default(), Default::default(), Default::default());
    app.force_frame_counters_on().unwrap();
    let pane = app.__test_seed_tab("main");
    let owner = app.__test_main_window_id().unwrap();
    assert!(app.run_action_for_window(&Action::OpenSearch, owner));
    assert!(app.search_handle_ime_commit(owner, "need"));
    assert!(app.search_handle_ime_commit(owner, "le"));
    let tab = &mut app.registry.windows.get_mut(&owner).unwrap().tab_states[0];
    let (edited_pane, started) = tab.pending_search_edit.unwrap();
    assert_eq!(edited_pane, pane);
    let ended = started + Duration::from_millis(17);
    for (fresh, visible) in [(false, true), (true, false), (true, true), (true, true)] {
        crate::app::frame_counters::note_search_present(
            app.frame_counters.as_mut(),
            Some(tab),
            pane,
            fresh,
            Some(ended),
            |search| {
                assert_eq!(search.query, "needle");
                visible
            },
        );
    }
    let record = app.frame_counters_snapshot().unwrap().app;
    assert_eq!(record.count("search_query_edits"), Some(2));
    assert_eq!(record.histogram_count("search_edit_to_present"), Some(1));
    assert_eq!(record.histogram_sum_us("search_edit_to_present"), Some(17_000));

    // Escape and reopening discard the old sample; a frame from another pane cannot consume it.
    assert!(app.search_handle_ime_commit(owner, "x"));
    assert!(app.run_action_for_window(&Action::OpenSearch, owner));
    assert!(app.registry.windows[&owner].tab_states[0].pending_search_edit.is_none());
    assert!(app.search_handle_ime_commit(owner, "x"));
    let tab = &mut app.registry.windows.get_mut(&owner).unwrap().tab_states[0];
    crate::app::frame_counters::note_search_present(
        app.frame_counters.as_mut(),
        Some(tab),
        pane + 1,
        true,
        Some(ended),
        |_| panic!("wrong pane"),
    );
    assert!(tab.pending_search_edit.is_none());
    assert!(app.search_handle_ime_commit(owner, "y"));
    assert!(app.search_handle_key_parts(
        owner,
        &Key::Named(NamedKey::Escape),
        ModifiersState::empty(),
        None,
        None
    ));
    assert!(app.registry.windows[&owner].tab_states[0].pending_search_edit.is_none());
    assert_eq!(
        app.frame_counters_snapshot().unwrap().app.histogram_count("search_edit_to_present"),
        Some(1)
    );
}
