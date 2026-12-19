//! Window ownership at the boundary between active overlay demand and display adoption.

use std::sync::Arc;

use crate::app::{
    visible_frame::{DisplayEntry, DisplayFrame},
    App, WindowState,
};
use sonicterm_cfg::{config::Config, keymap::Action, status_line::StatusSegmentId};
use sonicterm_ui::{
    copy_mode::CopyModeState, pane::Rect, search::find_in_grid, selection::Selection,
};
use winit::window::WindowId;

// Resolve the actual strip configuration independently of instrumentation. Headless panes
// have local producer custody; attach real counter handles only in the measured cases.
fn fixture(child: bool, counted: bool) -> (App, WindowId, u64) {
    let mut config = Config::default();
    config.status_line.enabled = true;
    config.status_line.center = Some(vec![StatusSegmentId::Sel]);
    let mut app = App::new(Default::default(), config, Default::default());
    if counted {
        app.force_frame_counters_on().unwrap();
    }
    let _ = app.current_status_line();
    assert!(app.counts_selection());
    let main = app.__test_seed_tab("main");
    let (owner, pane_id) = if child {
        let owner = app.__test_seed_child_window(&["inactive", "active"]);
        (owner, app.__test_child_active_pane(owner).unwrap())
    } else {
        (app.__test_main_window_id().unwrap(), main)
    };
    let counters = counted.then(|| app.pane_frame_counters().unwrap());
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.reconcile_display_views();
    window.panes.get_mut(&pane_id).unwrap().frame_counters = counters;
    (app, owner, pane_id)
}

// Exercise the local producer's real preparation and commit path, never construct a view
// or fill in its unrelated metadata. An identical request may reuse a committed view.
fn capture(window: &mut WindowState) -> DisplayFrame {
    let pane_id = window.tab_states[window.tabs.active_index()].active_pane;
    window.panes.get_mut(&pane_id).unwrap().adopt_display_view();
    let frame = DisplayFrame::capture(window, Rect::new(0.0, 0.0, 960.0, 480.0))
        .unwrap()
        .expect("all visible owners committed");
    assert!(frame.is_current(window));
    let entry = &frame.entries[frame.active_pos];
    assert_eq!(entry.id, pane_id);
    assert!(Arc::ptr_eq(&entry.view, window.panes[&pane_id].display_view().unwrap()));
    frame
}

fn select_hit(window: &mut WindowState, pane_id: u64) -> Selection {
    let parser = window.panes[&pane_id].parser.lock();
    let grid = parser.grid();
    let mut selected = Selection::new(0, 0);
    selected.extend(0, 2);
    let selected = selected
        .with_content_state(pane_id, grid.content_seq(), grid.is_alt(), grid.scrollback_evicted())
        .with_content_fingerprint(grid);
    window.selection = Some(selected);
    window.select_anchor = selected.start;
    selected
}

// Producer preparation is not an edit, a UI parser acquisition, a dispatch or a presentation.
// Check the exported record, including required zero fields, rather than the producer's storage.
fn assert_only_overlay_work(record: &crate::app::CounterRecord) {
    for field in [
        "ui_parser_locks",
        "ui_guard_custodies",
        "frame_dispatches",
        "frame_dispatches_failed",
        "search_query_edits",
        "search_edits_after_refresh",
        "search_edit_prepare_refreshes",
        "search_edit_prepare_full_scans",
        "search_edit_prepare_stamp_checks",
        "search_edit_prepare_rebased_matches",
        "search_edit_prepare_rows_scanned",
        "search_edit_apply_full_scans",
        "search_edit_apply_rows_scanned",
    ] {
        assert_eq!(record.count(field), Some(0), "{field}");
    }
    for field in [
        "ui_parser_wait",
        "search_edit_parser_wait",
        "search_edit_parser_hold",
        "search_edit_dispatch",
        "search_edit_prepare",
        "search_edit_apply",
        "search_edit_to_present",
    ] {
        assert_eq!(record.histogram_count(field), Some(0), "{field}");
    }
}

// Both roles must report the scan and extent before taking the replacement. A style-only
// republication shares that overlay; taking or applying either view cannot charge it again.
#[test]
fn active_overlay_counters_record_preparation_before_adoption_once() {
    check_preparation_before_adoption(false);
}

// Off-thread work must reach the same App record before the event loop accepts the view.
// Reuse the local path's assertions so worker handback and adoption cannot double count.
#[test]
fn active_overlay_counters_record_worker_preparation_before_adoption_once() {
    check_preparation_before_adoption(true);
}

fn check_preparation_before_adoption(worker: bool) {
    for child in [false, true] {
        let (mut app, owner, pane_id) = fixture(child, true);
        app.__test_publish_pane_output(owner, pane_id, b"hit\r\n");
        assert!(app.run_action_for_window(&Action::OpenSearch, owner));
        assert!(app.search_handle_ime_commit(owner, "hit"));
        let count = app.counts_selection();
        let window = app.registry.windows.get_mut(&owner).unwrap();
        select_hit(window, pane_id);
        window.request_active_overlay(1, count);
        app.__test_publish_pane_output(owner, pane_id, b"hit");
        let before = app.frame_counters_snapshot().unwrap().app;
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let tab = window.tabs.active_index();
        if worker {
            window.panes[&pane_id].service_overlay_on_worker(pane_id);
        } else {
            assert!(window.panes.get_mut(&pane_id).unwrap().service_local_view());
        }
        assert_eq!(window.tab_states[tab].search.as_ref().unwrap().matches.len(), 1);
        assert!(window.sel_status.counted_extent().is_none());
        let prepared = app.frame_counters_snapshot().unwrap().app.delta_since(&before);
        assert_only_overlay_work(&prepared);
        // The VT batch preceded the baseline. Freezing the view is not another parse section.
        assert_eq!(prepared.count("parser_sections"), Some(0));
        assert_eq!(prepared.histogram_count("parser_lock_wait"), Some(0));
        assert_eq!(prepared.histogram_count("parser_lock_hold"), Some(0));
        assert_eq!(prepared.count("search_redraw_prepare_refreshes"), Some(1));
        assert_eq!(prepared.count("search_redraw_prepare_full_scans"), Some(0));
        assert_eq!(prepared.count("search_redraw_prepare_stamp_checks"), Some(24));
        assert_eq!(prepared.count("search_redraw_prepare_rows_scanned"), Some(1));
        assert_eq!(prepared.count("search_redraw_prepare_rebased_matches"), Some(0));
        assert_eq!(prepared.histogram_count("search_redraw_prepare"), Some(1));
        assert_eq!(prepared.count("status_line_sel_counts"), Some(1));
        assert_eq!(prepared.count("status_line_sel_cells"), Some(3));

        let window = app.registry.windows.get_mut(&owner).unwrap();
        let frame = capture(window);
        let entry = &frame.entries[frame.active_pos];
        let work = window.apply_active_overlay(entry, 1, count).unwrap().unwrap();
        assert_eq!(work.search.as_ref().unwrap().refreshes, 1);
        assert_eq!(work.cells_read, Some(3));
        assert_eq!(window.tab_states[tab].search.as_ref().unwrap().matches.len(), 2);
        assert_eq!(window.sel_status.counted_extent().unwrap().chars, 3);
        assert!(window.apply_active_overlay(entry, 1, count).unwrap().is_none());
        window.panes[&pane_id].display_changed();
        let replacement = capture(window);
        let next = &replacement.entries[replacement.active_pos];
        assert!(!Arc::ptr_eq(&entry.view, &next.view));
        assert!(Arc::ptr_eq(
            entry.view.payload.overlay.as_ref().unwrap(),
            next.view.payload.overlay.as_ref().unwrap(),
        ));
        assert!(window.apply_active_overlay(next, 1, count).unwrap().is_none());
        let after = app.frame_counters_snapshot().unwrap().app.delta_since(&before);
        assert_only_overlay_work(&after);
        for field in [
            "search_redraw_prepare_refreshes",
            "search_redraw_prepare_full_scans",
            "search_redraw_prepare_stamp_checks",
            "search_redraw_prepare_rows_scanned",
            "search_redraw_prepare_rebased_matches",
            "status_line_sel_counts",
            "status_line_sel_cells",
        ] {
            assert_eq!(after.count(field), prepared.count(field), "{field}");
        }
        assert_eq!(
            after.histogram_buckets("search_redraw_prepare"),
            prepared.histogram_buckets("search_redraw_prepare")
        );
    }
}

// Rebase all 28 hits but inspect only 24 live stamps: no history stamp exceeds the scan.
// Fill 24 screen rows and four history rows. Evict one hit, then withdraw the ready view
// before even reading the counters. A screen switch needs a full scan, not another rebase.
#[test]
fn active_overlay_counters_keep_superseded_work_and_add_the_next_scan() {
    for child in [false, true] {
        let (mut app, owner, pane_id) = fixture(child, true);
        let parser = Arc::clone(&app.registry.windows[&owner].panes[&pane_id].parser);
        parser.lock().grid_mut().set_scrollback_limit(4);
        app.__test_publish_pane_output(owner, pane_id, &b"hit\r\n".repeat(27));
        app.__test_publish_pane_output(owner, pane_id, b"hit");
        assert!(app.run_action_for_window(&Action::OpenSearch, owner));
        assert!(app.search_handle_ime_commit(owner, "hit"));
        let count = app.counts_selection();
        app.__test_publish_pane_output(owner, pane_id, b"\r\nhit");
        assert_eq!(parser.lock().grid().scrollback_evicted(), 1);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let tab = window.tabs.active_index();
        assert_eq!(window.tab_states[tab].search.as_ref().unwrap().matches.len(), 28);
        select_hit(window, pane_id);
        window.request_active_overlay(1, count);
        let before = app.frame_counters_snapshot().unwrap().app;
        let window = app.registry.windows.get_mut(&owner).unwrap();
        assert!(window.panes.get_mut(&pane_id).unwrap().service_local_view());
        window.selection = None;
        window.request_active_overlay(2, count);
        assert!(!window.panes[&pane_id].publication.has_ready());
        assert!(window.sel_status.counted_extent().is_none());
        let lost = app.frame_counters_snapshot().unwrap().app.delta_since(&before);
        assert_only_overlay_work(&lost);
        assert_eq!(lost.count("status_line_sel_counts"), Some(1));
        assert_eq!(lost.count("status_line_sel_cells"), Some(3));
        assert_eq!(lost.count("search_redraw_prepare_rebased_matches"), Some(28));
        assert_eq!(lost.count("search_redraw_prepare_stamp_checks"), Some(24));
        assert_eq!(lost.count("search_redraw_prepare_rows_scanned"), Some(1));
        assert_eq!(lost.count("search_redraw_prepare_full_scans"), Some(0));
        assert_eq!(lost.count("search_redraw_prepare_refreshes"), Some(1));
        assert_eq!(lost.histogram_count("search_redraw_prepare"), Some(1));

        app.__test_publish_pane_output(owner, pane_id, b"\x1b[?1049hhit");
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let frame = capture(window);
        let entry = &frame.entries[frame.active_pos];
        assert!(entry.view.payload.grid.is_alt());
        let work = window.apply_active_overlay(entry, 2, count).unwrap().unwrap();
        assert!(work.cells_read.is_none());
        assert_eq!(window.tab_states[tab].search.as_ref().unwrap().matches.len(), 1);
        let total = app.frame_counters_snapshot().unwrap().app.delta_since(&before);
        assert_only_overlay_work(&total);
        assert_eq!(total.count("search_redraw_prepare_refreshes"), Some(2));
        assert_eq!(total.count("search_redraw_prepare_full_scans"), Some(1));
        assert_eq!(total.count("search_redraw_prepare_stamp_checks"), Some(24));
        assert_eq!(total.count("search_redraw_prepare_rebased_matches"), Some(28));
        assert_eq!(total.count("search_redraw_prepare_rows_scanned"), Some(25));
        assert_eq!(total.histogram_count("search_redraw_prepare"), Some(2));
        assert_eq!(total.count("status_line_sel_counts"), Some(1));
        assert_eq!(total.count("status_line_sel_cells"), Some(3));
    }
}

// An extent is real work without a search field. Withdrawing it before adoption must not
// lose those cells, charge a search sample or count a second time when the plain view wins.
#[test]
fn active_overlay_counters_keep_unadopted_selection_without_search() {
    for child in [false, true] {
        let (mut app, owner, pane_id) = fixture(child, true);
        app.__test_publish_pane_output(owner, pane_id, b"hit");
        let count = app.counts_selection();
        let window = app.registry.windows.get_mut(&owner).unwrap();
        select_hit(window, pane_id);
        window.request_active_overlay(1, count);
        let before = app.frame_counters_snapshot().unwrap().app;
        let window = app.registry.windows.get_mut(&owner).unwrap();
        assert!(window.panes.get_mut(&pane_id).unwrap().service_local_view());
        window.selection = None;
        window.request_active_overlay(2, count);
        let frame = capture(window);
        let entry = &frame.entries[frame.active_pos];
        assert!(entry.view.payload.overlay.is_none());
        assert!(window.apply_active_overlay(entry, 2, count).unwrap().is_none());
        let record = app.frame_counters_snapshot().unwrap().app.delta_since(&before);
        assert_only_overlay_work(&record);
        assert_eq!(record.count("status_line_sel_counts"), Some(1));
        assert_eq!(record.count("status_line_sel_cells"), Some(3));
        assert_eq!(record.histogram_count("search_redraw_prepare"), Some(0));
        assert_eq!(record.count("search_redraw_prepare_refreshes"), Some(0));
        assert_eq!(record.count("search_redraw_prepare_rows_scanned"), Some(0));
    }
}

// A fresh grid revision rebuilds the overlay, but an unchanged selection retains its extent.
// A hidden strip or one without Sel must validate the range without measuring any cells.
#[test]
fn active_overlay_counters_skip_unrequested_and_retained_selection_extents() {
    for child in [false, true] {
        for (shown, listed) in [(false, true), (true, false), (true, true)] {
            let (mut app, owner, pane_id) = fixture(child, true);
            app.config.status_line.enabled = shown;
            app.config.status_line.center =
                Some(if listed { vec![StatusSegmentId::Sel] } else { vec![] });
            let _ = app.current_status_line();
            let count = app.counts_selection();
            assert_eq!(count, shown && listed);
            app.__test_publish_pane_output(owner, pane_id, b"hit\r\n");
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let selected = select_hit(window, pane_id);
            window.request_active_overlay(1, count);
            let before = app.frame_counters_snapshot().unwrap().app;
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let frame = capture(window);
            let entry = &frame.entries[frame.active_pos];
            let first = entry.view.payload.overlay.as_ref().unwrap();
            assert_eq!(first.validated_selection, Some(selected));
            assert_eq!(first.cells_read, count.then_some(3));
            let _ = window.apply_active_overlay(entry, 1, count).unwrap();
            assert_eq!(
                window.sel_status.counted_extent().map(|value| value.chars),
                count.then_some(3)
            );
            let measured = app.frame_counters_snapshot().unwrap().app;
            let initial = measured.delta_since(&before);
            assert_only_overlay_work(&initial);
            assert_eq!(initial.count("status_line_sel_counts"), Some(u64::from(count)));
            assert_eq!(initial.count("status_line_sel_cells"), Some(3 * u64::from(count)));

            // Change only the unselected second row. This is not a style-only cache hit.
            app.__test_publish_pane_output(owner, pane_id, b"other");
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let next = capture(window);
            let current = &next.entries[next.active_pos];
            let fresh = current.view.payload.overlay.as_ref().unwrap();
            assert!(!Arc::ptr_eq(first, fresh));
            assert_ne!(entry.view.payload.grid.revision(), current.view.payload.grid.revision());
            assert_eq!(fresh.validated_selection.unwrap().normalized(), selected.normalized());
            assert_eq!(fresh.extent(), first.extent());
            assert!(fresh.cells_read.is_none());
            let work = window.apply_active_overlay(current, 1, count).unwrap();
            assert!(work.is_none_or(|work| work.cells_read.is_none()));
            assert!(window.apply_active_overlay(current, 1, count).unwrap().is_none());
            assert_eq!(window.sel_status.counted_extent(), first.extent());
            let delta = app.frame_counters_snapshot().unwrap().app.delta_since(&measured);
            assert_only_overlay_work(&delta);
            assert_eq!(delta.count("status_line_sel_counts"), Some(0));
            assert_eq!(delta.count("status_line_sel_cells"), Some(0));
            assert_eq!(delta.histogram_count("search_redraw_prepare"), Some(0));
        }
    }
}

// Turning off diagnostics must suppress measurement, not search refresh or the visible extent.
#[test]
fn active_overlay_counters_off_keep_results_without_work_credit() {
    use tracing_subscriber::{layer::SubscriberExt, EnvFilter, Registry};
    for child in [false, true] {
        let subscriber = Registry::default().with(EnvFilter::new("warn"));
        let (mut app, owner, pane_id) =
            sonicterm_logging::test_capture::with_default(subscriber, || fixture(child, false));
        assert!(app.frame_counters_snapshot().is_none());
        app.__test_publish_pane_output(owner, pane_id, b"hit\r\n");
        assert!(app.run_action_for_window(&Action::OpenSearch, owner));
        assert!(app.search_handle_ime_commit(owner, "hit"));
        let count = app.counts_selection();
        let window = app.registry.windows.get_mut(&owner).unwrap();
        select_hit(window, pane_id);
        window.request_active_overlay(1, count);
        app.__test_publish_pane_output(owner, pane_id, b"hit");
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let frame = capture(window);
        let entry = &frame.entries[frame.active_pos];
        assert!(window.apply_active_overlay(entry, 1, count).unwrap().is_none());
        assert_eq!(window.tab_states[frame.tab_index].search.as_ref().unwrap().matches.len(), 2);
        assert_eq!(window.sel_status.counted_extent().unwrap().chars, 3);
        assert!(app.frame_counters_snapshot().is_none());
    }
}

// The live field is edited before output adds history. A producer scan must supersede that
// immediate scan without overwriting navigation or caret edits made while the result waited.
#[test]
fn active_overlay_adopts_shared_history_and_one_shot_work_without_live_stores() {
    for child in [false, true] {
        let (mut app, owner, pane_id) = fixture(child, true);
        app.__test_publish_pane_output(owner, pane_id, b"hit\r\nhit\r\n");
        assert!(app.run_action_for_window(&Action::OpenSearch, owner));
        assert!(app.search_handle_ime_commit(owner, "hit"));
        let count = app.counts_selection();
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let selected = select_hit(window, pane_id);
        let parser = Arc::clone(&window.panes[&pane_id].parser);
        let images = Arc::clone(&window.panes[&pane_id].inline_images);
        // Demand must reach the mailbox while both stores are busy, before producer service.
        {
            let _guard = parser.lock();
            let _media = images.lock();
            window.request_active_overlay(1, count);
            let pane = &window.panes[&pane_id];
            assert!(pane.publication.overlay_for(pane.display_key()).is_some());
        }
        let tab = window.tabs.active_index();
        let field = window.tab_states[tab].search.as_ref().unwrap();
        assert_eq!(field.matches.len(), 2);
        let builds = field.work().matcher_builds;
        app.__test_publish_pane_output(owner, pane_id, &b"hit\r\n".repeat(32));
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let frame = capture(window);
        let entry = &frame.entries[frame.active_pos];
        assert!(entry.view.payload.grid.row_at_abs(0).is_none());
        let prepared = entry.view.payload.overlay.as_ref().unwrap();
        let scan = prepared.matches.as_ref().unwrap();
        let search = window.tab_states[tab].search.as_mut().unwrap();
        search.select_nearest(1, 0);
        search.set_cursor(1);
        search.extend_to(3);
        let mut guard = parser.lock();
        let expected = find_in_grid(guard.grid(), "hit", false);
        assert_eq!(expected.len(), 34);
        // Move the live parser past the commit. Both a busy fallback and a successful
        // read after releasing the guards would now give the wrong result.
        guard.advance(b"hit");
        assert_eq!(find_in_grid(guard.grid(), "hit", false).len(), 35);
        let media = images.lock();
        let work = window.apply_active_overlay(entry, 1, count).unwrap().unwrap();
        assert_eq!(work.search.as_ref().unwrap().refreshes, 1);
        assert_eq!(work.cells_read, Some(3));
        assert_eq!(window.sel_status.counted_extent().unwrap().chars, 3);
        assert_eq!(window.selection.unwrap().start, selected.start);
        assert_eq!(window.select_anchor, selected.start);
        let field = window.tab_states[tab].search.as_mut().unwrap();
        assert_eq!(field.matches, expected);
        assert_eq!(field.matches.as_ptr(), scan.matches.as_ptr());
        assert_eq!(field.work().matcher_builds, builds);
        assert_eq!(field.current_match(), Some(expected[1]));
        assert_eq!(field.cursor(), 3);
        assert_eq!(field.selected_text(), Some("it"));
        field.next();
        let scroll = field.requested_scroll_row;
        assert_eq!(scroll, Some(expected[2].row));
        drop(media);
        drop(guard);
        assert!(window.apply_active_overlay(entry, 1, count).unwrap().is_none());
        let field = window.tab_states[tab].search.as_ref().unwrap();
        assert_eq!(field.current_match(), Some(expected[2]));
        assert_eq!(field.requested_scroll_row, scroll);
        assert_eq!(field.matches, expected);
        assert_eq!(field.selected_text(), Some("it"));
        assert_eq!(field.matches.as_ptr(), scan.matches.as_ptr());
    }
}

// A discarded try-lock result is invisible to contention tests. Check the two window
// methods directly, ignoring comments, literals and longer identifiers such as pane_id.
#[test]
fn active_overlay_window_methods_never_probe_or_repeat_producer_work() {
    use crate::app::source_scan_support::{code_views, is_ident_byte};
    let (_, code) = code_views(include_str!("pane_overlay.rs"));
    for method in ["request_active_overlay", "apply_active_overlay"] {
        let signature = format!("fn {method}(");
        let (_, rest) = code.split_once(&signature).expect("window overlay method");
        let (body, _) = rest.split_once("\n    }\n").expect("impl method boundary");
        for token in body.as_bytes().split(|byte| !is_ident_byte(*byte)) {
            let word = std::str::from_utf8(token).unwrap();
            assert!(
                !matches!(
                    word,
                    "parser"
                        | "inline_images"
                        | "lock"
                        | "try_lock"
                        | "try_lock_for"
                        | "try_lock_until"
                        | "lock_parser"
                        | "try_lock_parser_for"
                        | "try_snapshot"
                        | "service_local_view"
                        | "adopt_display_view"
                        | "revalidate_selection"
                        | "find_in_grid"
                        | "count_range"
                        | "refresh_sel_status"
                        | "prepare_measured"
                ),
                "{method} bypasses the producer via {word}"
            );
        }
    }
}

// A changed range, edit epoch or owner must not partially apply a combined result or
// consume its one-shot work. Restore the exact input to demonstrate that the credit survived.
#[test]
fn active_overlay_rejects_stale_edit_selection_and_owner_before_mutation() {
    let (mut app, owner, pane_id) = fixture(true, true);
    app.__test_publish_pane_output(owner, pane_id, b"hit\r\n");
    assert!(app.run_action_for_window(&Action::OpenSearch, owner));
    assert!(app.search_handle_ime_commit(owner, "hit"));
    let count = app.counts_selection();
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let tab = window.tabs.active_index();
    let selected = select_hit(window, pane_id);
    window.request_active_overlay(7, count);
    app.__test_publish_pane_output(owner, pane_id, b"hit");
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let frame = capture(window);
    let entry = &frame.entries[frame.active_pos];
    let original = window.tab_states[tab].search.clone().unwrap();
    assert_eq!(original.matches.len(), 1);
    let mut search = original.clone();
    search.set_query("hit", window.panes[&pane_id].parser.lock().grid());
    assert_ne!(original.query_epoch(), search.query_epoch());
    search.set_cursor(1);
    window.tab_states[tab].search = Some(search);
    assert!(window.apply_active_overlay(entry, 7, count).is_err());
    assert_eq!(window.tab_states[tab].search.as_ref().unwrap().cursor(), 1);
    window.tab_states[tab].search = Some(original);
    assert!(window.apply_active_overlay(entry, 8, count).is_err());
    window.selection = None;
    assert!(window.apply_active_overlay(entry, 7, count).is_err());
    assert!(window.selection.is_none());
    window.selection = Some(selected);
    assert!(window.apply_active_overlay(entry, 7, !count).is_err());
    // Visibility can change before the lifecycle pass releases the committed entry.
    window.hidden = true;
    assert!(window.apply_active_overlay(entry, 7, count).is_err());
    window.hidden = false;
    assert_eq!(window.tab_states[tab].search.as_ref().unwrap().matches.len(), 1);
    assert!(window.sel_status.counted_extent().is_none());
    assert!(app.main_mut().unwrap().apply_active_overlay(entry, 7, count).is_err());
    let window = app.registry.windows.get_mut(&owner).unwrap();
    assert!(window.apply_active_overlay(entry, 7, count).unwrap().is_some());
    assert_eq!(window.tab_states[tab].search.as_ref().unwrap().matches.len(), 2);
    // Even an identical UI key cannot authorize an older Arc after a replacement commits.
    app.__test_publish_pane_output(owner, pane_id, b"\r\nhit");
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let next = capture(window);
    let current = &next.entries[next.active_pos];
    assert_eq!(current.view.key(), entry.view.key());
    assert!(!Arc::ptr_eq(&current.view, &entry.view));
    assert!(window.apply_active_overlay(entry, 7, count).is_err());
    assert!(window.apply_active_overlay(current, 7, count).unwrap().is_some());
    assert_eq!(window.tab_states[tab].search.as_ref().unwrap().matches.len(), 3);
    window.panes[&pane_id].display_changed();
    assert!(window.apply_active_overlay(current, 7, count).is_err());
    let replacement = capture(window);
    let bound = &replacement.entries[replacement.active_pos];
    assert!(window.apply_active_overlay(bound, 7, count).is_ok());
    window.panes.get_mut(&pane_id).unwrap().detach_display();
    assert_ne!(window.panes[&pane_id].display_key().owner_epoch, bound.view.key().owner_epoch);
    assert!(window.apply_active_overlay(bound, 7, count).is_err());
}

// Count only when the visible strip lists sel, regardless of instrumentation. Change that
// one input at a fixed selection epoch and publication generation to disallow stale reuse.
#[test]
fn active_overlay_selection_visibility_is_independent_of_frame_counters() {
    for counted in [false, true] {
        let (mut app, owner, pane_id) = fixture(false, counted);
        app.__test_publish_pane_output(owner, pane_id, b"hit");
        let selected = select_hit(app.main_mut().unwrap(), pane_id);
        for (shown, listed) in [(true, true), (false, true), (true, false), (true, true)] {
            app.config.status_line.enabled = shown;
            app.config.status_line.center =
                Some(if listed { vec![StatusSegmentId::Sel] } else { vec![] });
            let _ = app.current_status_line();
            let count = app.counts_selection();
            assert_eq!(count, shown && listed);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            window.request_active_overlay(3, count);
            let frame = capture(window);
            let entry = &frame.entries[frame.active_pos];
            let ready = entry.view.payload.overlay.as_ref().unwrap();
            assert_eq!(ready.validated_selection, Some(selected));
            assert_eq!(ready.cells_read, count.then_some(3));
            assert_eq!(ready.extent().map(|extent| extent.chars), count.then_some(3));
            let work = window.apply_active_overlay(entry, 3, count).unwrap();
            if let Some(work) = work {
                assert!(counted);
                assert_eq!(work.cells_read, count.then_some(3));
            } else {
                assert!(!counted || !count);
            }
            assert_eq!(
                window.sel_status.counted_extent().map(|extent| extent.chars),
                count.then_some(3)
            );
            assert!(window.apply_active_overlay(entry, 3, count).unwrap().is_none());
        }
        // Hiding sel suppresses counting, never the validation that protects Copy.
        app.config.status_line.enabled = false;
        let _ = app.current_status_line();
        let count = app.counts_selection();
        assert!(!count);
        app.__test_publish_pane_output(owner, pane_id, b"\rnew");
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.request_active_overlay(3, count);
        let frame = capture(window);
        let entry = &frame.entries[frame.active_pos];
        let ready = entry.view.payload.overlay.as_ref().unwrap();
        assert!(ready.validated_selection.is_none() && ready.cells_read.is_none());
        let _ = window.apply_active_overlay(entry, 3, count).unwrap();
        assert!(window.selection.is_none());
        assert!(window.sel_status.counted_extent().is_none());
    }
}

// Copy mode takes precedence over a simultaneous mouse range. The ordered range, not only
// its edit epoch, must match at adoption. Clearing both inputs must withdraw overlay demand.
#[test]
fn active_overlay_copy_range_wins_and_clears_with_its_demand() {
    for child in [false, true] {
        let (mut app, owner, pane_id) = fixture(child, true);
        app.__test_publish_pane_output(owner, pane_id, b"hit text");
        let count = app.counts_selection();
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let selected = select_hit(window, pane_id);
        let mut copy = CopyModeState::new_at((7, 0));
        copy.start_select();
        copy.cursor = (4, 0);
        window.set_copy_mode(Some(copy));
        window.request_active_overlay(8, count);
        let frame = capture(window);
        let entry = &frame.entries[frame.active_pos];
        let ready = entry.view.payload.overlay.as_ref().unwrap();
        assert_eq!(ready.copy_range, Some(((4, 0), (7, 0))));
        window.copy_mode.as_mut().unwrap().cursor = (5, 0);
        assert!(window.apply_active_overlay(entry, 8, count).is_err());
        assert!(window.sel_status.counted_extent().is_none());
        window.copy_mode.as_mut().unwrap().cursor = (4, 0);
        let work = window.apply_active_overlay(entry, 8, count).unwrap().unwrap();
        assert_eq!(work.cells_read, Some(4));
        assert_eq!(window.sel_status.counted_extent().unwrap().chars, 4);
        assert_eq!(window.selection, Some(selected));
        assert!(window.apply_active_overlay(entry, 8, count).unwrap().is_none());
        window.set_copy_mode(None);
        window.selection = None;
        window.request_active_overlay(9, count);
        assert!(window.apply_active_overlay(entry, 8, count).is_err());
        let cleared = capture(window);
        let current = &cleared.entries[cleared.active_pos];
        assert!(current.view.payload.overlay.is_none());
        assert!(window.apply_active_overlay(current, 9, count).unwrap().is_none());
        assert!(window.sel_status.counted_extent().is_none());
    }
}

// A missing overlay may only clear the count for an exact, idle owner. Check rejection
// before any mutation, including the count left by the preceding accepted selection.
fn reject_absent_overlay(window: &mut WindowState, entry: &DisplayEntry) {
    assert!(entry.view.payload.overlay.is_none());
    let previous = window.sel_status.counted_extent().unwrap();
    let selected = window.selection;
    let anchor = window.select_anchor;
    let copy = window.copy_mode.clone();
    let field = |state: &WindowState| {
        state.tab_states[state.tabs.active_index()].search.as_ref().map(|search| {
            (search.query_epoch(), search.cursor(), search.current_match(), search.matches.as_ptr())
        })
    };
    let search = field(window);
    assert!(window.apply_active_overlay(entry, 2, true).is_err());
    assert_eq!(window.sel_status.counted_extent(), Some(previous));
    assert_eq!(window.selection, selected);
    assert_eq!(window.select_anchor, anchor);
    assert_eq!(window.copy_mode, copy);
    assert_eq!(field(window), search);
}

// Isolate the absent-payload branch by adopting a plain view before the window installs it.
// Vary one live input at a time, then prove that only the current idle entry can clear sel.
#[test]
fn active_overlay_absence_cannot_erase_counts_for_active_or_stale_owners() {
    let (mut app, owner, sibling_id) = fixture(true, false);
    let foreign = capture(app.main_mut().unwrap());
    assert!(app.__test_child_split_active_right(owner));
    let pane_id = app.__test_child_active_pane(owner).unwrap();
    app.__test_publish_pane_output(owner, pane_id, b"hit text");
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.reconcile_display_views();
    let selected = select_hit(window, pane_id);
    window.request_active_overlay(1, true);
    let frame = capture(window);
    let _ = window.apply_active_overlay(&frame.entries[frame.active_pos], 1, true).unwrap();
    assert_eq!(window.sel_status.counted_extent().unwrap().chars, 3);
    window.selection = None;
    let pane = window.panes.get_mut(&pane_id).unwrap();
    pane.request_overlay_view(pane.display_key(), pane_id, None, 2, None, None);
    let plain = capture(window);
    let entry = &plain.entries[plain.active_pos];
    let tab = window.tabs.active_index();
    let mut search = sonicterm_ui::search::SearchState::new();
    search.bind_pane(pane_id);
    search.set_query("hit", window.panes[&pane_id].parser.lock().grid());
    search.next();
    search.set_cursor(1);
    window.tab_states[tab].search = Some(search);
    reject_absent_overlay(window, entry);
    window.tab_states[tab].search = None;
    window.selection = Some(selected);
    reject_absent_overlay(window, entry);
    window.selection = None;
    let mut copy = CopyModeState::new_at((0, 0));
    copy.start_select();
    copy.cursor = (2, 0);
    window.set_copy_mode(Some(copy));
    reject_absent_overlay(window, entry);
    window.set_copy_mode(None);
    // This sibling is current and visible in the same window but does not own its overlays.
    let sibling = plain.entries.iter().find(|pane| pane.id == sibling_id).unwrap();
    reject_absent_overlay(window, sibling);
    reject_absent_overlay(window, &foreign.entries[foreign.active_pos]);
    window.hidden = true;
    reject_absent_overlay(window, entry);
    window.hidden = false;
    // Output can replace a plain view without moving its key; staging style does the inverse.
    app.__test_publish_pane_output(owner, pane_id, b"!");
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let next = capture(window);
    let newer = &next.entries[next.active_pos];
    assert_eq!(entry.view.key(), newer.view.key());
    assert!(!Arc::ptr_eq(&entry.view, &newer.view));
    reject_absent_overlay(window, entry);
    window.panes[&pane_id].display_changed();
    reject_absent_overlay(window, newer);
    let current = capture(window);
    let valid = &current.entries[current.active_pos];
    assert!(valid.view.payload.overlay.is_none());
    assert!(window.apply_active_overlay(valid, 2, true).unwrap().is_none());
    assert!(window.sel_status.counted_extent().is_none());
}

#[cfg(all(test, any(windows, unix)))]
#[path = "pane_overlay_window_tests_projected_tests.rs"]
mod projected_tests;

// Both leaves stay visible on a focus switch. Only the new focus may scan. Never seed the
// hidden tab, a zoomed-away sibling, or the whole window after display withdrawal.
#[test]
fn active_overlay_follows_focus_without_reviving_hidden_panes() {
    let (mut app, owner, left) = fixture(true, false);
    assert!(app.__test_child_split_active_right(owner));
    let right = app.__test_child_active_pane(owner).unwrap();
    assert_ne!(left, right);
    assert!(app.run_action_for_window(&Action::OpenSearch, owner));
    assert!(app.search_handle_ime_commit(owner, "hit"));
    let count = app.counts_selection();
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.reconcile_display_views();
    let tab = window.tabs.active_index();
    let inactive = window.tab_states[0].active_pane;
    assert_ne!(tab, 0);
    window.request_active_overlay(1, count);
    let frame = capture(window);
    let old = &frame.entries[frame.active_pos];
    assert_eq!(old.id, right);
    assert!(old.view.payload.overlay.is_some());
    let change = window.begin_pointer_pane_focus_change(left).unwrap();
    window.finish_pointer_pane_focus_change(change);
    assert!(window.apply_active_overlay(old, 1, count).is_err());
    window.request_active_overlay(2, count);
    let sibling = window.panes.get_mut(&right).unwrap();
    assert!(sibling.publication.overlay_for(sibling.display_key()).is_none());
    sibling.adopt_display_view();
    let frame = capture(window);
    let entry = &frame.entries[frame.active_pos];
    assert_eq!(entry.id, left);
    assert!(entry.view.payload.overlay.is_some());
    assert!(window.apply_active_overlay(entry, 2, count).is_ok());
    assert!(window.tab_states[tab].tree.toggle_zoom(left));
    window.reconcile_display_views();
    window.request_active_overlay(2, count);
    for hidden in [right, inactive] {
        assert!(window.panes[&hidden].publication.requested_view().is_none());
        assert!(window.panes[&hidden].display_view().is_none());
    }
    let field = window.tab_states[tab].search.take().unwrap();
    window.request_active_overlay(3, count);
    let cleared = capture(window);
    assert!(cleared.entries[cleared.active_pos].view.payload.overlay.is_none());
    // Restore a real field before hiding, so a late request would have work to publish.
    window.tab_states[tab].search = Some(field);
    window.hidden = true;
    window.reconcile_display_views();
    window.request_active_overlay(3, count);
    assert!(window.panes[&left].publication.requested_view().is_none());
    assert!(window.apply_active_overlay(entry, 2, count).is_err());
}
