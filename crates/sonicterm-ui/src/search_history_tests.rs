//! Stepped matching must agree with the independent complete-grid entry points.

use super::*;
use crate::search::search_tests::write_text;

fn corpus(dense: bool) -> Grid {
    let mut grid = Grid::new(24, 6);
    grid.set_scrollback_limit(4096);
    for index in 0..2060 {
        let hit = dense || index % 83 == 0 || index == 2058;
        write_text(&mut grid, if hit { "aaab É界 e\u{301}ß" } else { "plain" });
        grid.carriage_return();
        grid.linefeed();
    }
    grid
}

// Each step borrows at most one segment. The visible slice must be complete before any
// offscreen row is consumed, even when a pinned viewport splits the history in two.
fn complete(field: &mut SearchState, grid: &mut Grid, top: Option<u64>) {
    let view = grid.freeze_view(top);
    let start = view.view_top_abs();
    let end = start + u64::from(view.rows());
    let expected = match field.mode {
        SearchMode::Substring => Ok(find_in_grid(grid, &field.query, field.case_sensitive)),
        SearchMode::Regex => find_regex_in_grid(grid, &field.query, field.case_sensitive),
    };
    let mut scan = HistorySearch::new(field, &view);
    let visible = scan.visible(&view, || false).unwrap();
    let (expected, error) = match expected {
        Ok(hits) => (hits, None),
        Err(message) => (Vec::new(), Some(message)),
    };
    assert_eq!(visible.regex_error, error);
    assert!(visible
        .matches
        .iter()
        .copied()
        .eq(expected.iter().copied().filter(|hit| { (start..end).contains(&u64::from(hit.row)) })));
    // An unchanged prefix may still have ranges to merge without another parser loan.
    let pending = scan.has_work();
    assert!(pending || scan.next_range().is_none());
    assert_eq!(visible.history_pending(), pending);
    assert_eq!(crate::overlays::search_bar_label(&visible, "").contains('…'), pending);
    let mut remaining = grid.scrollback_len() + usize::from(grid.rows) + 1;
    while scan.has_work() {
        remaining = remaining.checked_sub(1).expect("each turn advances the document");
        if scan.merge_retained() {
            continue;
        }
        let (first, limit) = scan.next_range().unwrap();
        let segment = grid.freeze_search_rows(&view, first, limit).unwrap();
        assert!((1..=64).contains(&segment.len()));
        assert!(scan.consume(&segment, || false));
    }
    let result = scan.finish();
    assert!(!result.history_pending());
    assert!(field.adopt_prepared(&result, start));
    assert_eq!(field.matches, expected);
    assert_eq!(field.regex_error, error);
    assert_eq!(field.last_revision, grid.revision());
    assert!(!field.maybe_refresh_for_revision(grid));
}

/// Preserve all sparse and dense spans, Unicode lead columns, invalid regex errors, zero-width
/// exclusion, viewport focus and the edited field's selection across final adoption.
#[test]
fn history_search_visible_first_and_ordered_completion_match_full_scans() {
    for dense in [false, true] {
        for top in [None, Some(0), Some(83)] {
            for (mode, query) in [
                (SearchMode::Substring, "aa"),
                (SearchMode::Substring, "é界"),
                (SearchMode::Regex, "a+b|界|e\\p{M}"),
                (SearchMode::Regex, "^|$"),
                (SearchMode::Regex, "["),
            ] {
                let mut grid = corpus(dense);
                let mut field = SearchState::new();
                field.bind_pane(7);
                field.mode = mode;
                field.defer_history(true);
                field.set_query(query, &grid);
                assert_eq!(field.work().rows_scanned, 0);
                field.select_all();
                let mut reference = SearchState::new();
                reference.mode = mode;
                reference.set_query(query, &grid);
                reference.anchor_to_viewport(top.unwrap_or(grid.scrollback_len() as u64));
                complete(&mut field, &mut grid, top);
                assert_eq!(field.current_match(), reference.current_match());
                assert_eq!(field.selected_text(), Some(query));
                assert_eq!(field.work().rows_scanned, reference.work().rows_scanned);
            }
        }
    }
}

/// Compatible literal extensions visit only complete candidate rows, including overlapping
/// starts. After a live edit only its row is rematched; cursor motion visits no matcher rows.
#[test]
fn history_search_preserves_literal_and_streaming_work() {
    let mut grid = corpus(false);
    let mut field = SearchState::new();
    field.bind_pane(7);
    field.defer_history(true);
    field.set_query("aa", &grid);
    complete(&mut field, &mut grid, None);
    let candidates = field.candidate_rows.len() as u64;
    assert!(candidates > 1 && candidates < 100);
    let before = field.work();
    field.input_str("b", &grid);
    complete(&mut field, &mut grid, None);
    assert_eq!(field.work().rows_scanned - before.rows_scanned, candidates);
    assert_eq!(field.work().full_scans, before.full_scans);
    for changed in [false, true] {
        let before = field.work();
        let stamps = field.stamp_checks();
        grid.goto(0, 0);
        if changed {
            write_text(&mut grid, "aab");
        }
        complete(&mut field, &mut grid, None);
        assert_eq!(field.work().rows_scanned - before.rows_scanned, u64::from(changed));
        assert_eq!(field.work().full_scans, before.full_scans);
        assert_eq!(field.stamp_checks() - stamps, u64::from(grid.rows));
    }
}

/// Cancel between rows, never adopt an obsolete query even after retyping identical text,
/// and reject offscreen continuation on a different revision without touching its rows.
#[test]
fn history_search_cancels_in_segment_and_rejects_query_aba() {
    let mut grid = corpus(true);
    let mut field = SearchState::new();
    field.bind_pane(7);
    field.defer_history(true);
    field.set_query("aa", &grid);
    let view = grid.freeze_view(None);
    let mut scan = HistorySearch::new(&field, &view);
    let visible = scan.visible(&view, || false).unwrap();
    assert!(visible.history_pending());
    let (first, limit) = scan.next_range().unwrap();
    let rows = grid.freeze_search_rows(&view, first, limit).unwrap();
    let mut probes = 0;
    assert!(!scan.consume(&rows, || {
        probes += 1;
        probes == 3
    }));
    assert_eq!(probes, 3);
    field.set_query("b", &grid);
    field.set_query("aa", &grid);
    assert!(!field.adopt_prepared(&visible, view.view_top_abs()));
    grid.row_mut(0)[0].ch = 'z';
    assert!(grid.freeze_search_rows(&view, first, limit).is_none());
}

/// A matching row interval from a second document is not proof, even with the same shape.
/// Finish a real refresh after eviction and preserve the surviving offscreen focus through
/// provisional adoption, without allowing the provisional badge to replace the final one.
#[test]
fn history_search_rejects_foreign_loans_and_preserves_evicted_focus() {
    let mut grid = corpus(true);
    let mut other = corpus(true);
    let mut field = SearchState::new();
    field.bind_pane(7);
    field.defer_history(true);
    field.set_query("aa", &grid);
    let view = grid.freeze_view(None);
    let mut scan = HistorySearch::new(&field, &view);
    let partial = scan.visible(&view, || false).unwrap();
    let foreign = other.freeze_view(None);
    let (first, end) = scan.next_range().unwrap();
    let rows = other.freeze_search_rows(&foreign, first, end).unwrap();
    assert!(!scan.consume(&rows, || false));
    complete(&mut field, &mut grid, None);
    assert!(!field.adopt_prepared(&partial, view.view_top_abs()));
    field.current = Some(98);
    let before = field.current_match().unwrap();
    let work = field.work();
    let count = field.matches.len();
    grid.set_scrollback_limit(grid.scrollback_len() - 3);
    let view = grid.freeze_view(None);
    let mut scan = HistorySearch::new(&field, &view);
    let visible = scan.visible(&view, || false).unwrap();
    assert!(visible.history_pending());
    assert!(field.adopt_prepared(&visible, view.view_top_abs()));
    let mut turns = 0;
    while scan.has_work() {
        turns += 1;
        assert!(turns <= 2061);
        if !scan.merge_retained() {
            let (first, limit) = scan.next_range().unwrap();
            let segment = grid.freeze_search_rows(&view, first, limit).unwrap();
            assert!(scan.consume(&segment, || false));
        }
    }
    assert!(turns > 1);
    assert!(field.adopt_prepared(&scan.finish(), view.view_top_abs()));
    assert_eq!(field.matches, find_in_grid(&grid, "aa", false));
    assert_eq!(field.current_match().unwrap().row, before.row - 3);
    assert_eq!(field.work().rows_scanned, work.rows_scanned);
    assert_eq!(field.work().rebased_matches - work.rebased_matches, count as u64);
}

/// A normalized literal prefix is not a candidate proof after a mode or case change.
/// Lowercase matches omitted from the sensitive seed and regex alternatives both need
/// a full pass, even if several deferred edits coalesce before the worker starts.
#[test]
fn history_search_deferred_setting_change_rejects_literal_prefix() {
    for regex in [false, true] {
        let mut grid = corpus(false);
        let mut field = SearchState::new();
        field.bind_pane(7);
        field.case_sensitive = true;
        field.defer_history(true);
        field.set_query("AA", &grid);
        complete(&mut field, &mut grid, None);
        assert!(field.matches.is_empty());
        let before = field.work();
        if regex {
            field.toggle_regex(&grid);
            field.input_str("|plain", &grid);
        } else {
            field.toggle_case_sensitive(&grid);
            field.input_str("B", &grid);
        }
        assert!(field.history_pending());
        assert_eq!(field.work(), before);
        complete(&mut field, &mut grid, Some(83));
        assert!(!field.matches.is_empty());
        assert_eq!(field.work().full_scans - before.full_scans, 1);
        assert_eq!(
            field.work().rows_scanned - before.rows_scanned,
            grid.scrollback_len() as u64 + u64::from(grid.rows)
        );
    }
}
