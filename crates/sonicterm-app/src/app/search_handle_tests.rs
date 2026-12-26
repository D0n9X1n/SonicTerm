use super::*;
use crate::app::{
    pane_publication::ViewRequest, visible_frame::DisplayFrame,
    window_state::window_redraw_requests_for,
};
use sonicterm_mcp_server::test_support::SignalProbe;
use sonicterm_ui::copy_mode::CopyModeState;
use sonicterm_ui::pane::Rect;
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

// The source and frontmost windows deliberately disagree. Use a real pane counter handle
// in either role and resolve the strip separately, before a search has been opened.
fn demand_owner(child: bool, count: bool) -> (App, WindowId, WindowId, u64) {
    let mut config = Config::default();
    config.status_line.enabled = count;
    let mut app = App::new(Theme::default(), config, Keymap::default());
    app.force_frame_counters_on().unwrap();
    let _ = app.current_status_line();
    assert_eq!(app.counts_selection(), count);
    let main_pane = app.__test_seed_tab("main");
    let main = app.__test_main_window_id().unwrap();
    let peer = app.__test_seed_child_window(&["inactive", "child"]);
    let (owner, other, pane_id) = if child {
        (peer, main, app.__test_child_active_pane(peer).unwrap())
    } else {
        (main, peer, main_pane)
    };
    app.__test_set_frontmost_window(Some(other));
    app.__test_enable_pty_write_log();
    let counters = app.pane_frame_counters().unwrap();
    app.registry.windows.get_mut(&owner).unwrap().reconcile_display_views();
    let pane = app.registry.pane_mut(pane_id).unwrap();
    pane.frame_counters = Some(counters);
    *pane.parser.lock() = history_parser();
    pane.pin_viewport_top(Some(12));
    assert_eq!(pane.display_view().unwrap().payload.grid.view_top_abs(), 12);
    (app, owner, other, pane_id)
}

// A headless main window has no native id for frontmost_kind to recognize. Use its actual
// no-focus open path, then restore the conflicting foreground for subsequent events.
fn open_demand_search(app: &mut App, owner: WindowId) {
    if Some(owner) == app.registry.main_window_id {
        let previous = app.registry.frontmost_window.take();
        app.open_search();
        app.registry.frontmost_window = previous;
    } else {
        assert!(app.run_action_for_window(&Action::OpenSearch, owner));
    }
}

// Inspect the actual mailbox rather than requesting or serving a view on behalf of the UI.
fn search_demand(window: &WindowState, count: bool) -> Arc<ViewRequest> {
    let tab = &window.tab_states[window.tabs.active_index()];
    let pane = &window.panes[&tab.active_pane];
    let request = pane.publication.requested_view().unwrap().upgrade().unwrap();
    assert_eq!(request.key, pane.display_key());
    assert_eq!(request.top, pane.viewport_top_abs);
    let range = window.copy_mode.as_ref().and_then(CopyModeState::selected_range);
    if tab.search.is_some() || window.selection.is_some() || range.is_some() {
        assert!(request.overlay.as_ref().expect("active demand").matches(
            tab.active_pane,
            tab.search.as_ref(),
            window.redraw.selection_epoch,
            window.selection,
            range,
            count,
        ));
    } else {
        assert!(request.overlay.is_none());
    }
    request
}

// An idle pane must already have committed this demand. Adoption must reuse the immediate
// scan, not replace navigation or sample an unpresented edit as a completed frame.
fn check_local_search(window: &mut WindowState, count: bool, query: &str) -> DisplayFrame {
    let request = search_demand(window, count);
    let frame = DisplayFrame::capture(window, Rect::new(0.0, 0.0, 640.0, 200.0))
        .unwrap()
        .expect("no later PTY output or redraw is needed to publish");
    let entry = &frame.entries[frame.active_pos];
    assert!(Arc::ptr_eq(entry.view.request(), &request));
    assert!(entry.view.payload.overlay.is_some());
    let tab = &window.tab_states[frame.tab_index];
    let field = tab.search.as_ref().unwrap();
    assert_eq!(field.query, query);
    let before = field.clone();
    let pending = tab.pending_search_edit;
    let asks = window_redraw_requests_for(window);
    let epoch = window.redraw.selection_epoch;
    let work = window.apply_active_overlay(entry, epoch, count).unwrap().unwrap();
    assert_eq!(work.search.as_ref().unwrap().refreshes, 0);
    assert!(window.apply_active_overlay(entry, epoch, count).unwrap().is_none());
    let tab = &window.tab_states[frame.tab_index];
    let field = tab.search.as_ref().unwrap();
    assert_eq!(field.matches, before.matches);
    assert_eq!(field.matches.as_ptr(), before.matches.as_ptr());
    assert_eq!(field.current_match(), before.current_match());
    assert_eq!(field.cursor(), before.cursor());
    assert_eq!(field.work(), before.work());
    assert_eq!(tab.pending_search_edit, pending);
    assert_eq!(window_redraw_requests_for(window), asks);
    frame
}

// Drive both concrete open paths, key editing, IME commit and close. No PTY output occurs
// after seeding. Only the source asks for redraw and no input can spend an output credit.
#[test]
fn search_demand_tracks_only_the_source_window_and_reuses_immediate_edits() {
    for child in [false, true] {
        let (mut app, owner, other, pane_id) = demand_owner(child, false);
        let peer = search_demand(&app.registry.windows[&other], false);
        let other_asks = window_redraw_requests_for(&app.registry.windows[&other]);
        let asks = window_redraw_requests_for(&app.registry.windows[&owner]);
        let pane = app.registry.pane(pane_id).unwrap();
        let initial = pane.display_view().unwrap().clone();
        let generation = pane.output_generation.load(Ordering::Acquire);
        let signal = pane.change_signal.sequence();
        open_demand_search(&mut app, owner);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        assert_eq!(window_redraw_requests_for(window), asks + u64::from(child));
        let opened = check_local_search(window, false, "");
        assert!(opened.entries[opened.active_pos].view.serial > initial.serial);
        let before = app.frame_counters_snapshot().unwrap().app;
        let key = Key::Character("nee".into());
        assert!(app.search_handle_key_parts(
            owner,
            &key,
            ModifiersState::empty(),
            None,
            Some("nee")
        ));
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let edited = check_local_search(window, false, "nee");
        let field = window.tab_states[edited.tab_index].search.as_ref().unwrap();
        assert_eq!(field.matches.len(), 7);
        assert_eq!(field.current_match().unwrap().row, 12);
        assert_eq!(field.work().full_scans, 1);
        let edited_asks = window_redraw_requests_for(window);
        assert_eq!(edited_asks, asks + u64::from(child) + 1);
        app.handle_window_ime(owner, Ime::Commit("dle".into()));
        let window = app.registry.windows.get_mut(&owner).unwrap();
        // IME asks once for composition and once for the search edit, never for publication.
        assert_eq!(window_redraw_requests_for(window), edited_asks + 2);
        let old = &edited.entries[edited.active_pos];
        let epoch = window.redraw.selection_epoch;
        assert!(window.apply_active_overlay(old, epoch, false).is_err());
        let final_edit = check_local_search(window, false, "needle");
        let entry = &final_edit.entries[final_edit.active_pos];
        assert_eq!(entry.view.output_generation, generation);
        assert_eq!(entry.view.payload.grid.view_top_abs(), 12);
        let field = window.tab_states[final_edit.tab_index].search.as_ref().unwrap();
        assert_eq!(field.cursor(), 6);
        assert_eq!(field.matches.len(), 7);
        assert_eq!(field.current_match().unwrap().row, 12);
        let record = app.frame_counters_snapshot().unwrap().app.delta_since(&before);
        assert_eq!(record.count("search_query_edits"), Some(2));
        assert_eq!(record.count("search_edit_prepare_refreshes"), Some(0));
        assert_eq!(record.count("search_redraw_prepare_rows_scanned"), Some(0));
        assert_eq!(record.histogram_count("search_edit_parser_hold"), Some(2));
        assert_eq!(record.histogram_count("search_edit_to_present"), Some(0));
        assert!(app.search_handle_key_parts(
            owner,
            &Key::Named(NamedKey::Escape),
            ModifiersState::empty(),
            None,
            None
        ));
        let window = app.registry.windows.get_mut(&owner).unwrap();
        assert_eq!(window_redraw_requests_for(window), edited_asks + 3);
        assert!(window.tab_states[final_edit.tab_index].search.is_none());
        assert!(window.tab_states[final_edit.tab_index].pending_search_edit.is_none());
        let closed = search_demand(window, false);
        let pane = &window.panes[&pane_id];
        assert!(Arc::ptr_eq(pane.display_view().unwrap().request(), &closed));
        assert!(pane.display_view().unwrap().payload.overlay.is_none());
        assert_eq!(pane.output_generation.load(Ordering::Acquire), generation);
        assert_eq!(pane.change_signal.sequence(), signal);
        assert!(!pane.output_outstanding.load(Ordering::Acquire));
        assert_eq!(pane.observed_output_generation, 0);
        assert!(window.apply_active_overlay(entry, epoch, false).is_err());
        assert!(Arc::ptr_eq(&peer, &search_demand(&app.registry.windows[&other], false)));
        assert_eq!(window_redraw_requests_for(&app.registry.windows[&other]), other_asks);
        assert_eq!(app.registry.frontmost_window, Some(other));
        assert!(app.__test_pty_write_log().is_empty());
    }
}

// Closing only the field must retain both ranges and the current edit epoch, with the
// copy-mode range taking precedence for a shown sel segment. Counters alone never enable it.
#[test]
fn search_demand_close_keeps_selection_copy_range_and_status_policy() {
    for child in [false, true] {
        for count in [false, true] {
            let (mut app, owner, _, pane_id) = demand_owner(child, count);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let selected = {
                let parser = window.panes[&pane_id].parser.lock();
                let grid = parser.grid();
                let mut selected = Selection::new(0, 0);
                selected.extend(0, 2);
                selected
                    .with_content_state(
                        pane_id,
                        grid.content_seq(),
                        grid.is_alt(),
                        grid.scrollback_evicted(),
                    )
                    .with_content_fingerprint(grid)
            };
            window.set_selection(Some(selected));
            let epoch = window.redraw.selection_epoch;
            assert_ne!(epoch, 0);
            open_demand_search(&mut app, owner);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let opened = check_local_search(window, count, "");
            assert_eq!(
                opened.entries[opened.active_pos].view.payload.overlay.as_ref().unwrap().cells_read,
                count.then_some(3)
            );
            let mut copy = CopyModeState::new_at((0, 0));
            copy.start_select();
            copy.cursor = (5, 0);
            window.set_copy_mode(Some(copy));
            let epoch = window.redraw.selection_epoch;
            app.handle_window_ime(owner, Ime::Commit("needle".into()));
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let edited = check_local_search(window, count, "needle");
            assert_eq!(window.redraw.selection_epoch, epoch);
            assert!(app.search_handle_key_parts(
                owner,
                &Key::Named(NamedKey::Escape),
                ModifiersState::empty(),
                None,
                None
            ));
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let request = search_demand(window, count);
            assert!(request.overlay.is_some());
            let old = &edited.entries[edited.active_pos];
            assert!(window.apply_active_overlay(old, epoch, count).is_err());
            let frame =
                DisplayFrame::capture(window, Rect::new(0.0, 0.0, 640.0, 200.0)).unwrap().unwrap();
            let entry = &frame.entries[frame.active_pos];
            assert!(Arc::ptr_eq(entry.view.request(), &request));
            let work = window.apply_active_overlay(entry, epoch, count).unwrap().unwrap();
            assert!(work.search.is_none());
            assert_eq!(work.cells_read, count.then_some(6));
            assert_eq!(window.selection, Some(selected));
            assert_eq!(
                window.sel_status.counted_extent().map(|extent| extent.chars),
                count.then_some(6)
            );
            assert!(window.apply_active_overlay(entry, epoch, count).unwrap().is_none());
        }
    }
}

// The search guard must end before staging or serving a demand: local capture only probes
// the parser. A viewport move also has to resolve before the edit is handed to the producer.
#[test]
fn search_demand_dispatch_releases_the_guard_before_staging_the_final_projection() {
    let (_, code) = crate::app::source_scan_support::code_views(include_str!("search_handle.rs"));
    let (_, method) = code.split_once("fn dispatch_search_edit(").unwrap();
    let (body, _) = method.split_once("\n    }\n").unwrap();
    let compact: String = body.split_whitespace().collect();
    let release = compact.find("drop(guard);").expect("search guard release");
    let viewport = compact.find(".set_viewport_top_at(").expect("resolved search viewport");
    let stage = compact
        .find(".stage_search_overlay(")
        .or_else(|| compact.find(".request_active_overlay("))
        .expect("stage window demand");
    assert!(release < viewport && viewport < stage);
    assert_eq!(compact.matches("search_lock_parser(").count(), 1);
    assert_eq!(compact.matches(".request_window_redraw(").count(), 1);
}

// In-view navigation and caret movement do not rebuild the immutable edit. Crossing the
// viewport boundary must publish the final pin with the same prepared search, without rescanning.
#[test]
fn search_demand_navigation_publishes_only_the_final_viewport() {
    for child in [false, true] {
        let (mut app, owner, _, pane_id) = demand_owner(child, false);
        open_demand_search(&mut app, owner);
        app.handle_window_ime(owner, Ime::Commit("needle".into()));
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let before = check_local_search(window, false, "needle");
        let old = &before.entries[before.active_pos].view;
        let work = window.tab_states[before.tab_index].search.as_ref().unwrap().work();
        let counters = app.frame_counters_snapshot().unwrap().app;
        let left = Key::Named(NamedKey::ArrowLeft);
        assert!(app.search_handle_key_parts(
            owner,
            &left,
            ModifiersState::empty(),
            Some(sonicterm_ui::text_edit::TextEdit::MoveBackward),
            None
        ));
        let window = &app.registry.windows[&owner];
        assert_eq!(window.tab_states[before.tab_index].search.as_ref().unwrap().cursor(), 5);
        assert!(Arc::ptr_eq(old, window.panes[&pane_id].display_view().unwrap()));
        assert!(app.search_handle_key_parts(
            owner,
            &Key::Named(NamedKey::ArrowUp),
            ModifiersState::empty(),
            None,
            None
        ));
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let request = search_demand(window, false);
        let pane = &window.panes[&pane_id];
        let current = pane.display_view().unwrap();
        assert!(Arc::ptr_eq(current.request(), &request));
        assert_eq!(current.payload.grid.view_top_abs(), 8);
        assert_eq!(current.serial, old.serial + 1);
        assert!(Arc::ptr_eq(
            current.payload.overlay.as_ref().unwrap(),
            old.payload.overlay.as_ref().unwrap()
        ));
        let frame =
            DisplayFrame::capture(window, Rect::new(0.0, 0.0, 640.0, 200.0)).unwrap().unwrap();
        let entry = &frame.entries[frame.active_pos];
        let epoch = window.redraw.selection_epoch;
        assert!(window.apply_active_overlay(entry, epoch, false).unwrap().is_none());
        let field = window.tab_states[frame.tab_index].search.as_ref().unwrap();
        assert_eq!(field.current_match().unwrap().row, 9);
        assert_eq!(field.requested_scroll_row, None);
        assert_eq!(field.cursor(), 5);
        assert_eq!(field.work(), work);
        let record = app.frame_counters_snapshot().unwrap().app.delta_since(&counters);
        assert_eq!(record.count("search_query_edits"), Some(0));
        assert_eq!(record.count("search_edit_apply_rows_scanned"), Some(0));
        assert_eq!(record.histogram_count("search_edit_to_present"), Some(0));
    }
}

// With the sole producer in worker custody the UI may stage demand, never build a view.
// Hand back the endpoint to stage an untaken result, then supersede it before the next turn.
#[test]
fn search_demand_worker_handoff_revokes_untaken_edits_and_coalesces_wakes() {
    let (mut app, owner, _, pane_id) = demand_owner(true, true);
    let pane = app.registry.pane(pane_id).unwrap();
    let seed = pane.display_view().unwrap().clone();
    let producer = pane.view_producer.try_recv().unwrap();
    let _ = producer.wakeups().try_recv();
    open_demand_search(&mut app, owner);
    let opened = search_demand(&app.registry.windows[&owner], true);
    assert_eq!(producer.wakeups().len(), 1);
    app.handle_window_ime(owner, Ime::Commit("nee".into()));
    let edit = search_demand(&app.registry.windows[&owner], true);
    assert!(!Arc::ptr_eq(&opened, &edit));
    assert_eq!(producer.wakeups().len(), 1);
    let pane = app.registry.pane_mut(pane_id).unwrap();
    assert!(!pane.service_local_view());
    assert!(pane.display_view().is_none());
    assert!(!pane.publication.has_ready());
    pane.return_producer.try_send(producer).unwrap();
    assert!(pane.service_local_view());
    assert!(pane.publication.has_ready());
    let producer = pane.view_producer.try_recv().unwrap();
    assert!(producer.wakeups().is_empty());
    // A caret-only key does not own the worker's ready credit. Leave the result pending
    // for the output event, and put the caret back before extending the query.
    use sonicterm_ui::text_edit::TextEdit;
    for (key, motion) in [
        (NamedKey::ArrowLeft, TextEdit::MoveBackward),
        (NamedKey::ArrowRight, TextEdit::MoveForward),
    ] {
        assert!(app.search_handle_key_parts(
            owner,
            &Key::Named(key),
            ModifiersState::empty(),
            Some(motion),
            None
        ));
        assert!(Arc::ptr_eq(&search_demand(&app.registry.windows[&owner], true), &edit));
        assert!(app.registry.pane(pane_id).unwrap().publication.has_ready());
        assert!(producer.wakeups().is_empty());
    }
    app.handle_window_ime(owner, Ime::Commit("dle".into()));
    let latest = search_demand(&app.registry.windows[&owner], true);
    assert!(!Arc::ptr_eq(&edit, &latest));
    let pane = app.registry.pane(pane_id).unwrap();
    assert!(!pane.publication.has_ready());
    assert_eq!(producer.wakeups().len(), 1);
    pane.return_producer.try_send(producer).unwrap();
    assert!(app.registry.pane_mut(pane_id).unwrap().adopt_display_view());
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let frame = check_local_search(window, true, "needle");
    let view = &frame.entries[frame.active_pos].view;
    assert_eq!(view.serial, seed.serial + 2);
    assert_eq!(view.output_generation, seed.output_generation);
    let pane = window.panes.get_mut(&pane_id).unwrap();
    let producer = pane.view_producer.try_recv().unwrap();
    producer.wakeups().try_recv().unwrap();
    assert!(!pane.adopt_display_view());
    assert!(producer.wakeups().is_empty());
    pane.return_producer.try_send(producer).unwrap();
    assert!(!pane.service_local_view());
    assert!(Arc::ptr_eq(pane.display_view().unwrap(), view));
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
