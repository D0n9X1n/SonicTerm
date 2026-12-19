//! Active overlay adoption at the actual projected render boundary.

use super::*;
use crate::app::{
    frame_damage::{DirtyClearance, ReceiptCoverage},
    pty_test_support::isolated,
    redraw::{
        redraw_dispatch_tests::{at_ms, fake_now, set_fake_now, test_base},
        FrameSettlement,
    },
};
use sonicterm_gpu::core::{FrameOutcome, PresentOutcome};
use sonicterm_render_model::{AckReceipt, AckRows, GridRead};

// The second visible leaf owns the field. An eviction moves the selection into history,
// outside the lent viewport; a fresh hit makes the prepared scan differ from the UI edit.
fn projected_fixture(child: bool) -> (App, WindowId, DisplayFrame) {
    let (mut app, owner, sibling) = fixture(child, true);
    assert!(app.__test_child_split_active_right(owner));
    let pane_id = app.__test_child_active_pane(owner).unwrap();
    assert_ne!(pane_id, sibling);
    let counters = app.pane_frame_counters().unwrap();
    let pane = app.registry.pane_mut(pane_id).unwrap();
    pane.frame_counters = Some(counters);
    pane.parser.lock().grid_mut().set_scrollback_limit(4);
    app.__test_publish_pane_output(owner, pane_id, b"old\r\nhit\r\nhit\r\n");
    assert!(app.run_action_for_window(&Action::OpenSearch, owner));
    assert!(app.search_handle_ime_commit(owner, "hit"));
    let count = app.counts_selection();
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let selected = {
        let parser = window.panes[&pane_id].parser.lock();
        let grid = parser.grid();
        Selection::word_at(grid, 1, 1).with_content_state(
            pane_id,
            grid.content_seq(),
            grid.is_alt(),
            grid.scrollback_evicted(),
        )
    };
    assert_eq!(selected.normalized(), ((1, 0), (1, 2)));
    window.set_selection(Some(selected));
    window.select_anchor = selected.start;
    window.request_active_overlay(window.redraw.selection_epoch, count);
    // With 24 visible and four history rows, advancing from row 3 to 28 evicts only "old".
    app.__test_publish_pane_output(owner, pane_id, &b"\r\n".repeat(25));
    app.__test_publish_pane_output(owner, pane_id, b"hit\x1b]1;projected label\x07");
    let before = app.frame_counters_snapshot().unwrap().app;
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let frame = capture(window);
    assert_eq!(frame.active_pos, 1);
    assert_eq!(frame.tab_index, usize::from(child));
    let entry = &frame.entries[frame.active_pos];
    let view = &entry.view.payload;
    assert!(view.grid.row_at_abs(0).is_none());
    let ready = view.overlay.as_ref().unwrap();
    assert_eq!(ready.selection_epoch, window.redraw.selection_epoch);
    assert_ne!(ready.selection_epoch, 0);
    assert_eq!(ready.validated_selection.unwrap().normalized(), ((0, 0), (0, 2)));
    assert_eq!(ready.evicted, 1);
    assert!(entry.view.output_generation > window.panes[&pane_id].observed_output_generation);
    assert_eq!(ready.extent().unwrap().chars, 3);
    assert_eq!(ready.matches.as_ref().unwrap().matches.len(), 3);
    assert!(ready.work.load().is_some());
    let search = window.tab_states[frame.tab_index].search.as_mut().unwrap();
    assert_eq!(search.matches.len(), 2);
    search.select_nearest(2, 0);
    search.set_cursor(1);
    search.extend_to(3);
    assert_eq!(window.selection, Some(selected));
    assert!(window.sel_status.counted_extent().is_none());
    window.hover_unresolved = true;
    let work = app.frame_counters_snapshot().unwrap().app.delta_since(&before);
    assert_eq!(work.count("search_redraw_prepare_refreshes"), Some(1));
    assert_eq!(work.count("status_line_sel_counts"), Some(1));
    assert_eq!(work.count("status_line_sel_cells"), Some(3));
    set_fake_now(test_base());
    app.__test_set_dispatch_clock(fake_now);
    (app, owner, frame)
}

// A blocked producer must not delay either presentation. Reusing the same lease must
// preserve navigation performed between draws and must not charge the producer twice.
fn check_projected_overlay(child: bool) {
    if isolated() {
        return;
    }
    let (mut app, owner, frame) = projected_fixture(child);
    let entry = &frame.entries[frame.active_pos];
    let pending = app.registry.windows[&owner].tab_states[frame.tab_index].pending_search_edit;
    let ready = entry.view.payload.overlay.as_ref().unwrap();
    let scan = ready.matches.as_ref().unwrap();
    let pane = &app.registry.windows[&owner].panes[&entry.id];
    let parser = Arc::clone(&pane.parser);
    let images = Arc::clone(&pane.inline_images);
    let signal = Arc::clone(&pane.change_signal);
    let mut busy = parser.lock();
    let expected = find_in_grid(busy.grid(), "hit", false);
    assert_eq!(expected, scan.matches);
    busy.advance(b"\x1b[3J\x1b[2J");
    assert!(find_in_grid(busy.grid(), "hit", false).is_empty());
    assert!(busy.grid().scrollback_evicted() > ready.evicted);
    let before = app.frame_counters_snapshot().unwrap().app;
    let base = fake_now();
    for pass in [0, 1] {
        set_fake_now(at_ms(base, pass * 100));
        assert!(app.admit_published_redraw(owner, entry.id, entry.view.key()));
        let scope = app.frame_dispatch_scope();
        let result = app
            .present_projected(
                owner,
                &frame,
                &Default::default(),
                &Default::default(),
                |app, source| {
                    let writing = images.try_lock().unwrap();
                    assert!(source.panes[frame.active_pos].belongs_to(entry));
                    assert_eq!(source.active, entry.id);
                    assert!(busy.grid().scrollback_len() == 0 && writing.is_empty());
                    let window = &app.registry.windows[&owner];
                    let search = window.tab_states[frame.tab_index].search.as_ref().unwrap();
                    assert_eq!(search.matches, expected, "child={child} pass={pass}");
                    assert_eq!(search.query_epoch(), scan.query_epoch());
                    assert_eq!(window.tab_states[frame.tab_index].pending_search_edit, pending);
                    assert_eq!(search.matches.as_ptr(), scan.matches.as_ptr());
                    assert_eq!(search.work(), scan.work());
                    assert_eq!(search.stamp_checks(), scan.stamp_checks());
                    assert_eq!(search.current_match(), Some(expected[1 + pass as usize]));
                    assert_eq!(search.requested_scroll_row, (pass == 1).then_some(expected[2].row));
                    assert_eq!((search.cursor(), search.selected_text()), (3, Some("it")));
                    assert_eq!(window.selection, ready.validated_selection);
                    assert_eq!(window.select_anchor, (0, 0));
                    assert_eq!(window.redraw.selection_epoch, ready.selection_epoch);
                    assert_eq!(window.sel_status.counted_extent(), ready.extent());
                    assert!(ready.work.load().is_none());
                    assert!(!window.hover_unresolved);
                    assert_eq!(window.tabs.active().unwrap().label_source_pane, Some(entry.id));
                    FrameOutcome { outcome: PresentOutcome::Presented, receipts: Vec::new() }
                },
                |_, _| panic!("no receipt to clear"),
            )
            .unwrap();
        drop(scope);
        assert!(matches!(result, Some(PresentOutcome::Presented)));
        if pass == 0 {
            let window = app.registry.windows.get_mut(&owner).unwrap();
            window.tab_states[frame.tab_index].search.as_mut().unwrap().next();
        }
    }
    drop(busy);
    signal.reader_released(|_| panic!("overlay adoption armed a live capture retry"));
    let delta = app.frame_counters_snapshot().unwrap().app.delta_since(&before);
    for name in [
        "ui_parser_locks",
        "ui_guard_custodies",
        "search_redraw_prepare_refreshes",
        "search_redraw_prepare_rows_scanned",
        "search_redraw_prepare_stamp_checks",
        "search_redraw_prepare_full_scans",
        "search_redraw_prepare_rebased_matches",
        "status_line_sel_counts",
        "status_line_sel_cells",
    ] {
        assert_eq!(delta.count(name), Some(0), "{name}");
    }
    assert_eq!(delta.histogram_count("search_redraw_prepare"), Some(0));
    assert_eq!(delta.histogram_count("ui_parser_wait"), Some(0));
}

/// The main frame adopts the active split's prepared scan and rebased mouse range before drawing.
#[test]
fn projected_overlay_main_adopts_the_active_lease() {
    check_projected_overlay(false);
}

/// The child uses its own non-first tab rather than the main window's field or selection.
#[test]
fn projected_overlay_child_adopts_the_active_lease() {
    check_projected_overlay(true);
}

// Change only the live overlay authority, keeping the display lease current. No rejected
// frame may consume the prepared work, issue new tickets or refresh unrelated chrome.
fn check_rejected_overlay(fault: &str) {
    if isolated() {
        return;
    }
    for child in [false, true] {
        let (mut app, owner, frame) = projected_fixture(child);
        let entry = &frame.entries[frame.active_pos];
        let ready = entry.view.payload.overlay.as_ref().unwrap();
        let work = ready.work.load_full().unwrap();
        assert!(app.admit_published_redraw(owner, entry.id, entry.view.key()));
        if fault == "policy" {
            app.config.status_line.enabled = false;
            let _ = app.current_status_line();
            assert!(!app.counts_selection());
        }
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let parser = Arc::clone(&window.panes[&entry.id].parser);
        if fault == "selection" {
            window.set_selection(window.selection);
            assert_ne!(window.redraw.selection_epoch, ready.selection_epoch);
        }
        let search = window.tab_states[frame.tab_index].search.as_mut().unwrap();
        if fault == "query" {
            // An equal re-edit is still a different query epoch. Do not republish it.
            search.set_query("hit", parser.lock().grid());
            assert_ne!(Some(search.query_epoch()), ready.query_epoch);
        }
        let previous = search.clone();
        let selected = window.selection;
        let epoch = window.redraw.selection_epoch;
        let title = window.tabs.active().unwrap().clone();
        let clocks = (window.last_render, window.stream_clock, window.redraw.last_present);
        let causes = window.redraw.snapshot();
        assert!(frame.is_current(window));
        // A later begin revokes a prior ticket. Settle it against private clearance only
        // after checking rejection, so this proof cannot retire any pane's output.
        let tickets = frame.project(window).unwrap();
        let before = app.frame_counters_snapshot().unwrap().app;
        let busy = parser.lock();
        let scope = app.frame_dispatch_scope();
        let result = app
            .present_projected(
                owner,
                &frame,
                &Default::default(),
                &Default::default(),
                |_, _| panic!("stale {fault} reached renderer, child={child}"),
                |_, _| panic!("stale {fault} posted clearance"),
            )
            .unwrap();
        drop(scope);
        drop(busy);
        assert!(result.is_none());
        let delta = app.frame_counters_snapshot().unwrap().app.delta_since(&before);
        assert_eq!(delta.count("ui_parser_locks"), Some(0));
        assert_eq!(delta.histogram_count("search_redraw_prepare"), Some(0));
        assert_eq!(delta.count("status_line_sel_counts"), Some(0));
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let search = window.tab_states[frame.tab_index].search.as_ref().unwrap();
        assert_eq!(search.query_epoch(), previous.query_epoch());
        assert_eq!(search.matches.as_ptr(), previous.matches.as_ptr());
        assert_eq!(search.current_match(), previous.current_match());
        assert_eq!(search.selected_text(), previous.selected_text());
        assert_eq!(search.requested_scroll_row, previous.requested_scroll_row);
        assert_eq!(window.selection, selected);
        assert_eq!(window.select_anchor, selected.unwrap().start);
        assert_eq!(window.redraw.selection_epoch, epoch);
        assert!(window.sel_status.counted_extent().is_none());
        assert!(Arc::ptr_eq(&ready.work.load_full().unwrap(), &work));
        assert!(window.hover_unresolved);
        let tab = window.tabs.active().unwrap();
        assert_eq!(tab.title, title.title);
        assert_eq!(tab.auto_title, title.auto_title);
        assert_eq!(tab.icon_title, title.icon_title);
        assert_eq!(tab.label_source_pane, title.label_source_pane);
        assert_eq!(window.redraw.snapshot(), causes);
        assert_eq!((window.last_render, window.stream_clock, window.redraw.last_present), clocks);
        assert!(window.redraw.attempt_started.is_none());
        assert!(window.visible_output_advanced());
        assert!(window.redraw.attempt_sync_resets.is_empty());
        for (index, projected) in tickets.into_iter().enumerate() {
            let view = &frame.entries[index].view;
            let pane = window.panes.get_mut(&projected.id).unwrap();
            assert_eq!(pane.observed_output_generation, 0);
            assert!(!pane.publication.has_pending_clearance());
            let receipt = AckReceipt::from_read(
                index,
                projected.id,
                GridRead::Frozen(&view.payload.grid),
                AckRows::All,
            );
            let coverage = pane.display.damage.settle(
                projected.ticket,
                view,
                FrameSettlement::Presented,
                receipt,
                &DirtyClearance::default(),
            );
            assert_eq!(
                coverage,
                ReceiptCoverage::Complete { output_generation: view.output_generation }
            );
        }
    }
}

/// Retyping an equal query revokes the worker's earlier edit identity.
#[test]
fn projected_overlay_rejects_a_new_query_epoch() {
    check_rejected_overlay("query");
}

/// Replacing a selection with identical endpoints still revokes its prepared projection.
#[test]
fn projected_overlay_rejects_a_new_selection_epoch() {
    check_rejected_overlay("selection");
}

/// Hiding the selection segment makes a counted result ineligible even with unchanged input.
#[test]
fn projected_overlay_rejects_a_new_count_policy() {
    check_rejected_overlay("policy");
}

// A current lease can still fail at the second ledger. Reject the whole projection before
// replacing the first ticket or installing the active pane's otherwise valid overlay.
#[test]
fn projected_overlay_rejects_an_incompatible_second_ledger_before_effects() {
    for child in [false, true] {
        let (mut app, owner, frame) = projected_fixture(child);
        let first = &frame.entries[0];
        let active = &frame.entries[1];
        let ready = active.view.payload.overlay.as_ref().unwrap();
        let work = ready.work.load_full().unwrap();
        assert!(app.admit_published_redraw(owner, active.id, active.view.key()));
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let selected = (window.selection, window.select_anchor, window.redraw.selection_epoch);
        let previous = window.tab_states[frame.tab_index].search.clone().unwrap();
        let ledger = &mut window.panes.get_mut(&first.id).unwrap().display.damage;
        let ticket = ledger.begin(0, first.id, &first.view).unwrap();
        // Seed only the second ledger with its sibling's identity, leaving both commits intact.
        let other = &mut window.panes.get_mut(&active.id).unwrap().display.damage;
        assert!(other.begin(1, first.id, &first.view).is_some());
        assert!(frame.is_current(window));
        let result = app
            .present_projected(
                owner,
                &frame,
                &Default::default(),
                &Default::default(),
                |_, _| panic!("incompatible ledger reached renderer, child={child}"),
                |_, _| panic!("rejected projection posted clearance"),
            )
            .unwrap();
        assert!(result.is_none());
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let ledger = &mut window.panes.get_mut(&first.id).unwrap().display.damage;
        let receipt = AckReceipt::from_read(
            0,
            first.id,
            GridRead::Frozen(&first.view.payload.grid),
            AckRows::All,
        );
        assert_eq!(
            ledger.settle(
                ticket,
                &first.view,
                FrameSettlement::Presented,
                receipt,
                &DirtyClearance::default(),
            ),
            ReceiptCoverage::Complete { output_generation: first.view.output_generation }
        );
        assert!(Arc::ptr_eq(&ready.work.load_full().unwrap(), &work));
        assert_eq!(
            (window.selection, window.select_anchor, window.redraw.selection_epoch),
            selected
        );
        assert!(window.sel_status.counted_extent().is_none());
        let search = window.tab_states[frame.tab_index].search.as_ref().unwrap();
        assert_eq!(search.matches.as_ptr(), previous.matches.as_ptr());
        assert_eq!(search.current_match(), previous.current_match());
        assert_eq!(search.query_epoch(), previous.query_epoch());
        assert!(window.redraw.attempt_started.is_none());
        assert!(window.redraw.attempt_sync_resets.is_empty());
    }
}

// The event that edited the selection must publish the matching local demand. A draw
// cannot repair a missing request even when all parsers happen to be available.
#[test]
fn projected_overlay_dispatch_stages_selection_and_withdrawal_in_both_roles() {
    for child in [false, true] {
        let (mut app, owner, pane_id) = fixture(child, false);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let selection = select_hit(window, pane_id);
        window.set_selection(Some(selection));
        app.after_dispatch();
        let window = &app.registry.windows[&owner];
        let selected = window.panes[&pane_id].display_view().unwrap().clone();
        assert!(selected.payload.overlay.is_some());
        app.after_dispatch();
        assert!(Arc::ptr_eq(
            &selected,
            app.registry.pane(pane_id).unwrap().display_view().unwrap()
        ));
        app.registry.windows.get_mut(&owner).unwrap().set_selection(None);
        app.after_dispatch();
        let plain = app.registry.pane(pane_id).unwrap().display_view().unwrap();
        assert!(plain.serial > selected.serial && plain.payload.overlay.is_none());
    }
}
