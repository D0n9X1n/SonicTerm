//! Authoritative rows feed preparation. Consumption has only the immutable visible view.

use super::super::{frame_counters::SearchStage, status_line::SelStatus};
use super::{OverlayRequest, OverlayWorker};
use sonicterm_grid::grid::{CellFlags, Color, Grid};
use sonicterm_ui::search::{find_in_grid, SearchMode, SearchState};
use sonicterm_ui::selection::{Selection, SELECTION_EXTENT_MAX_ROWS};
use std::sync::Arc;

const PANE: u64 = 7;
const OWNER: u64 = 3;

fn write(grid: &mut Grid, text: &str) {
    for character in text.chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
}

fn line(grid: &mut Grid, text: &str) {
    write(grid, text);
    grid.carriage_return();
    grid.linefeed();
}

fn region(grid: &Grid, start: (u64, u16), end: (u64, u16)) -> Selection {
    Selection { start, end, anchored: true, ..Selection::new(0, 0) }
        .with_content_state(PANE, grid.content_seq(), grid.is_alt(), grid.scrollback_evicted())
        .with_content_fingerprint(grid)
}

fn field(grid: &Grid, query: &str, mode: SearchMode) -> SearchState {
    let mut search = SearchState::new();
    search.bind_pane(PANE);
    search.mode = mode;
    search.set_query(query, grid);
    search.anchor_to_viewport(grid.scrollback_len() as u64);
    search
}

/// A frozen live view has no old history row. Even a regex must keep its global match there.
#[test]
fn offscreen_regex_uses_authoritative_history_and_reuses_the_edit_scan() {
    let mut grid = Grid::new(20, 2);
    line(&mut grid, "Needle42");
    line(&mut grid, "other");
    let mut search = field(&grid, r"needle\d+", SearchMode::Regex);
    let request = OverlayRequest::capture(Some(&search), 0, None, None);
    let mut worker = OverlayWorker::default();
    let mut stage = SearchStage::default();
    let ready = worker.prepare(PANE, OWNER, &grid, &request, Some(&mut stage)).unwrap();
    assert_eq!(stage.refreshes, 0);
    assert_eq!(ready.matches.as_ref().unwrap().matches.as_ptr(), search.matches.as_ptr());
    line(&mut grid, "NEEDLE2");
    let next = worker.prepare(PANE, OWNER, &grid, &request, Some(&mut stage)).unwrap();
    let view = grid.freeze_view(None);
    assert!(view.row_at_abs(0).is_none());
    assert!(next.is_current(PANE, OWNER, &view, &request));
    assert!(next.apply_search(&mut search, view.view_top_abs()));
    assert_eq!(search.matches.iter().map(|hit| hit.row).collect::<Vec<_>>(), [0, 2]);
    assert_eq!(search.work().full_scans, 1);
    assert_eq!(stage.refreshes, 1);
    assert_eq!(ready.matches.as_ref().unwrap().matches.len(), 1);
}

/// A donor history stamp ahead of the grid clock forbids reuse, not an authoritative overlay.
#[test]
fn donor_history_prepares_fresh_search_and_selection_for_the_exact_view() {
    let mut donor = Grid::new(8, 3);
    for _ in 0..100 {
        donor.row_mut(0)[0].ch = 'x';
    }
    let mut grid = Grid::new(8, 3);
    grid.set_scrollback_limit(1);
    let mut search = field(&grid, "x", SearchMode::Substring);
    let mut worker = OverlayWorker::default();
    let initial = OverlayRequest::capture(Some(&search), 0, None, None);
    let empty = worker.prepare(PANE, OWNER, &grid, &initial, None).unwrap();
    assert!(empty.matches.as_ref().unwrap().matches.is_empty());

    *grid.row_mut(0) = donor.row(0).clone();
    grid.scroll_up(1);
    assert_eq!(grid.selection_content_key(), None);
    let selection = region(&grid, (0, 0), (0, 1));
    let request = OverlayRequest::capture(Some(&search), 1, Some(selection), None);
    let first = worker.prepare(PANE, OWNER, &grid, &request, None).expect("active overlay");
    let view = grid.freeze_view(None);
    assert!(first.is_current(PANE, OWNER, &view, &request));
    assert!(!empty.is_current(PANE, OWNER, &view, &initial));
    assert!(first.apply_search(&mut search, view.view_top_abs()));
    assert_eq!(search.matches.len(), 1);
    assert_eq!(search.matches[0].row, 0);
    assert_eq!(first.validated_selection, Some(selection));
    assert_eq!(first.extent().unwrap().chars, 1);
    let repeated = worker.prepare(PANE, OWNER, &grid, &request, None).unwrap();
    assert!(!Arc::ptr_eq(&first, &repeated));
    assert!(repeated.cells_read.is_some());

    // Keep the same query and owner while replacing the only matching history row.
    donor.row_mut(0)[0].ch = 'y';
    *grid.row_mut(0) = donor.row(0).clone();
    grid.scroll_up(1);
    grid.row_mut(1)[0].ch = 'x';
    assert_eq!(grid.selection_content_key(), None);
    let next = worker.prepare(PANE, OWNER, &grid, &request, None).unwrap();
    let current = grid.freeze_view(None);
    assert!(!first.is_current(PANE, OWNER, &current, &request));
    assert!(next.is_current(PANE, OWNER, &current, &request));
    assert!(next.apply_search(&mut search, current.view_top_abs()));
    assert_eq!(search.matches, find_in_grid(&grid, "x", false));
    assert_eq!(search.matches[0].row, 2);
    assert!(next.validated_selection.is_none());
    assert!(next.extent().is_none());
}

/// The status count joins a soft wrap. A hard break invalidates the same selected cells.
#[test]
fn wrapped_selection_uses_the_same_fingerprint_and_extent_as_copy() {
    let mut grid = Grid::new(4, 3);
    write(&mut grid, "abcdef");
    let selected = region(&grid, (0, 0), (1, 1));
    let request = OverlayRequest::capture(None, 1, Some(selected), None);
    let mut worker = OverlayWorker::default();
    let ready = worker.prepare(PANE, OWNER, &grid, &request, None).unwrap();
    assert_eq!(ready.validated_selection, Some(selected));
    let extent = ready.extent().unwrap();
    assert_eq!((extent.lines, extent.chars), (1, 6));
    grid.goto_hard_line(1, 0);
    let changed = worker.prepare(PANE, OWNER, &grid, &request, None).unwrap();
    assert!(changed.validated_selection.is_none());
    assert!(changed.extent().is_none());
}

/// Only the retained selection and its own drag anchor move, once, across an eviction.
#[test]
fn eviction_rebases_endpoints_and_the_active_anchor_once() {
    let mut grid = Grid::new(12, 2);
    grid.set_scrollback_limit(1);
    line(&mut grid, "first");
    line(&mut grid, "second");
    let mut selection = Some(region(&grid, (1, 0), (1, 5)));
    let mut anchor = (1, 1);
    let request = OverlayRequest::capture(None, 2, selection, None);
    let mut worker = OverlayWorker::default();
    line(&mut grid, "third");
    let ready = worker.prepare(PANE, OWNER, &grid, &request, None).unwrap();
    let mut status = SelStatus::default();
    ready.apply_selection(&mut selection, &mut anchor, &mut status);
    assert_eq!(anchor, (0, 1));
    assert_eq!(selection.unwrap().as_text(&grid), "second");
    ready.apply_selection(&mut selection, &mut anchor, &mut status);
    assert_eq!(anchor, (0, 1));
    assert!(super::super::status_line::refresh_sel_status(
        &mut status,
        selection.as_ref(),
        None,
        PANE,
        &grid
    )
    .is_none());
    line(&mut grid, "fourth");
    let gone = worker.prepare(PANE, OWNER, &grid, &request, None).unwrap();
    assert!(gone.validated_selection.is_none());
    gone.apply_selection(&mut selection, &mut anchor, &mut status);
    assert!(selection.is_none());
    assert!(status.counted_extent().is_none());
}

/// Mouse selection counts survive unrelated writes. Skipped publications must not lose the rebase lineage.
#[test]
fn mouse_selection_skips_intermediate_publications_without_overwriting_an_edit() {
    let mut grid = Grid::new(12, 3);
    grid.set_scrollback_limit(4);
    for text in ["first", "second", "third", "fourth", "stable", "last"] {
        line(&mut grid, text);
    }
    let mut selection = Some(region(&grid, (4, 0), (4, 5)));
    let request = OverlayRequest::capture(None, 7, selection, None);
    let mut worker = OverlayWorker::default();
    let mut status = SelStatus::default();
    let mut anchor = (4, 1);
    let first = worker.prepare(PANE, OWNER, &grid, &request, None).unwrap();
    assert!(first.cells_read.is_some());
    write(&mut grid, "other");
    let unchanged = worker.prepare(PANE, OWNER, &grid, &request, None).unwrap();
    assert_eq!(unchanged.extent(), first.extent());
    assert!(unchanged.cells_read.is_none());
    line(&mut grid, "");
    let initial = worker.prepare(PANE, OWNER, &grid, &request, None).unwrap();
    initial.apply_selection(&mut selection, &mut anchor, &mut status);
    assert_eq!(anchor.0, 3);
    for _ in 0..2 {
        line(&mut grid, "next");
        worker.prepare(PANE, OWNER, &grid, &request, None).unwrap();
    }
    let latest = worker.prepare(PANE, OWNER, &grid, &request, None).unwrap();
    latest.apply_selection(&mut selection, &mut anchor, &mut status);
    assert_eq!(selection.unwrap().start.0, 1);
    assert_eq!(anchor.0, 1);
    latest.apply_selection(&mut selection, &mut anchor, &mut status);
    assert_eq!(anchor.0, 1);
    let changed = Some(region(&grid, (1, 0), (1, 2)));
    selection = changed;
    latest.apply_selection(&mut selection, &mut anchor, &mut status);
    assert_eq!(selection, changed);
    let newer = OverlayRequest::capture(None, 8, changed, None);
    assert!(!latest.is_current(PANE, OWNER, &grid.freeze_view(None), &newer));
}

/// A fresh pane or alternate grid can have smaller clocks. Clearing the original selection and its
/// count must still work, whether or not the UI consumed a surviving rebase on the previous grid.
#[test]
fn replacement_clears_the_original_or_rebased_selection_without_comparing_grid_clocks() {
    let mut old = Grid::new(12, 3);
    old.set_scrollback_limit(1);
    for text in ["first", "second", "third", "selected"] {
        line(&mut old, text);
    }
    let original = Some(region(&old, (2, 0), (2, 1)));
    let request = OverlayRequest::capture(None, 1, original, None);
    let mut worker = OverlayWorker::default();
    let first = worker.prepare(PANE, OWNER, &old, &request, None).unwrap();
    line(&mut old, "next");
    let rebased = worker.prepare(PANE, OWNER, &old, &request, None).unwrap();
    for pane in [PANE + 1, PANE] {
        let mut fresh = Grid::new(12, 3);
        if pane == PANE {
            fresh.enter_alt_screen();
        }
        let gone = worker.prepare(pane, OWNER, &fresh, &request, None).unwrap();
        let view = fresh.freeze_view(None);
        assert!(gone.is_current(pane, OWNER, &view, &request));
        assert!(gone.validated_selection.is_none());
        for previous in [&first, &rebased] {
            let mut selection = original;
            let mut anchor = (2, 0);
            let mut status = SelStatus::default();
            previous.apply_selection(&mut selection, &mut anchor, &mut status);
            assert!(status.counted_extent().is_some());
            assert!(selection.unwrap().scrollback_evicted > fresh.scrollback_evicted());
            let mut edited = selection;
            edited.as_mut().unwrap().extend(1, 4);
            let different = edited;
            gone.apply_selection(&mut edited, &mut anchor, &mut status);
            assert_eq!(edited, different);
            assert!(status.counted_extent().is_some());
            gone.apply_selection(&mut selection, &mut anchor, &mut status);
            assert!(selection.is_none());
            assert!(status.counted_extent().is_none());
        }
    }
}

/// A newly opened field must be immediately reusable on its active pane, including before the first edit.
#[test]
fn opened_field_seeds_worker_without_rebinding_or_rescanning() {
    use super::super::App;
    let mut app = App::new(Default::default(), Default::default(), Default::default());
    app.__test_seed_tab("main");
    let main = app.__test_main_window_id().unwrap();
    let child = app.__test_seed_child_window(&["child"]);
    let mut stage = SearchStage::default();
    for window_id in [main, child] {
        assert!(app.run_action_for_window(&sonicterm_cfg::keymap::Action::OpenSearch, window_id));
        let window = &app.registry.windows[&window_id];
        let pane_id = window.tab_states[0].active_pane;
        let field = window.tab_states[0].search.as_ref().unwrap();
        let request = OverlayRequest::capture(Some(field), 0, None, None);
        let mut worker = OverlayWorker::default();
        let parser = window.panes[&pane_id].parser.lock();
        let ready =
            worker.prepare(pane_id, OWNER, parser.grid(), &request, Some(&mut stage)).unwrap();
        assert!(ready.apply_search(&mut field.clone(), 0));
    }
    assert_eq!(stage.refreshes, 0);
}

/// A held result cannot cross owners, grids, screen/size generations, selection epochs or an edit ABA.
#[test]
fn stale_owner_or_superseded_request_is_rejected() {
    let mut grid = Grid::new(12, 2);
    write(&mut grid, "aba");
    let mut search = field(&grid, "a", SearchMode::Substring);
    let request = OverlayRequest::capture(Some(&search), 1, None, None);
    let mut worker = OverlayWorker::default();
    let ready = worker.prepare(PANE, OWNER, &grid, &request, None).unwrap();
    let view = grid.freeze_view(None);
    assert!(!ready.is_current(PANE + 1, OWNER, &view, &request));
    assert!(!ready.is_current(PANE, OWNER + 1, &view, &request));
    let newer = OverlayRequest::capture(Some(&search), 2, None, None);
    assert!(!ready.is_current(PANE, OWNER, &view, &newer));
    search.set_query("b", &grid);
    assert!(!ready.apply_search(&mut search, 0));
    assert_eq!(search.matches[0].col_start, 1);
    search.set_query("a", &grid);
    assert!(!ready.is_current(
        PANE,
        OWNER,
        &view,
        &OverlayRequest::capture(Some(&search), 1, None, None)
    ));
    assert!(!ready.apply_search(&mut search, 0));
    let mut other = Grid::new(12, 2);
    write(&mut other, "bbb");
    assert!(!ready.is_current(PANE, OWNER, &other.freeze_view(None), &request));
    let replaced = worker.prepare(PANE, OWNER, &other, &request, None).unwrap();
    assert!(replaced.matches.as_ref().unwrap().matches.is_empty());
    grid.enter_alt_screen();
    assert!(!ready.is_current(PANE, OWNER, &grid.freeze_view(None), &request));
    grid.leave_alt_screen();
    grid.resize(13, 2);
    assert!(!ready.is_current(PANE, OWNER, &grid.freeze_view(None), &request));
}

/// Two output pulses can coalesce. Refresh from the worker's last scan, but retain the field's later navigation.
#[test]
fn dense_two_pulse_search_rebases_focus_and_keeps_edit_work() {
    let mut grid = Grid::new(20, 20);
    grid.set_scrollback_limit(1024);
    for _ in 0..1100 {
        line(&mut grid, "~s12!seed");
    }
    let mut search = field(&grid, "~s1", SearchMode::Substring);
    let before = search.work();
    let request = OverlayRequest::capture(Some(&search), 0, None, None);
    let mut worker = OverlayWorker::default();
    let mut stage = SearchStage::default();
    for pulse in ["~s12!one", "~s12!two"] {
        line(&mut grid, pulse);
        worker.prepare(PANE, OWNER, &grid, &request, Some(&mut stage)).unwrap();
    }
    search.next();
    search.set_cursor(1);
    let ready = worker.prepare(PANE, OWNER, &grid, &request, Some(&mut stage)).unwrap();
    assert!(ready.apply_search(&mut search, 1024));
    assert_eq!(search.matches, find_in_grid(&grid, "~s1", false));
    assert_eq!(search.current_match().unwrap().row, 1023);
    assert_eq!(search.requested_scroll_row, None, "the pre-eviction row is stale");
    assert_eq!(search.work().matcher_builds, before.matcher_builds);
    assert_eq!(search.cursor(), 1);
    assert_eq!(search.work().full_scans, before.full_scans);
    assert_eq!(search.work().rebased_matches - before.rebased_matches, 2 * 1043);
    assert_eq!(stage.refreshes, 2);
    assert!(!search.maybe_refresh_for_revision(&grid));
}

/// Copy-mode counts take precedence and only the rows in the range can make their extent stale.
#[test]
fn copy_range_reuses_its_count_across_unrelated_revisions() {
    let mut grid = Grid::new(12, 3);
    write(&mut grid, "abc");
    let selected = region(&grid, (0, 0), (0, 1));
    let request = OverlayRequest::capture(None, 1, Some(selected), Some(((0, 0), (4, 0))));
    let mut worker = OverlayWorker::default();
    let first = worker.prepare(PANE, OWNER, &grid, &request, None).unwrap();
    assert_eq!(first.extent().unwrap().chars, 3);
    assert!(first.cells_read.is_some());
    grid.goto(2, 0);
    write(&mut grid, "unrelated");
    let next = worker.prepare(PANE, OWNER, &grid, &request, None).unwrap();
    assert!(next.cells_read.is_none());
    grid.goto(0, 3);
    write(&mut grid, "de");
    let changed = worker.prepare(PANE, OWNER, &grid, &request, None).unwrap();
    assert_eq!(changed.extent().unwrap().chars, 5);
    assert!(changed.cells_read.is_some());
}

/// Idle panes have no publication; unchanged requests share the complete result, even for a capped copy range.
#[test]
fn inactive_and_unchanged_overlays_do_no_extra_work() {
    let grid = Grid::new(12, 2);
    let mut worker = OverlayWorker::default();
    let idle = OverlayRequest::capture(None, 0, None, None);
    assert!(worker.prepare(PANE, OWNER, &grid, &idle, None).is_none());
    let range = ((0, 0), (0, SELECTION_EXTENT_MAX_ROWS as usize));
    let request = OverlayRequest::capture(None, 1, None, Some(range));
    let first = worker.prepare(PANE, OWNER, &grid, &request, None).unwrap();
    let next = worker.prepare(PANE, OWNER, &grid, &request, None).unwrap();
    assert!(Arc::ptr_eq(&first, &next));
    assert!(first.extent().unwrap().capped);
    assert!(worker.prepare(PANE, OWNER, &grid, &idle, None).is_none());
    assert!(worker.prepared.is_none());
}
