use super::*;

/// Compare each incremental pass with an independent scan; stamp visits, matcher work
/// and focus are distinct even when the result set stays identical.
#[track_caller]
fn check_ceiling_refresh(
    search: &mut SearchState,
    grid: &Grid,
    checks: u64,
    scanned: u64,
    rebased: u64,
    focus: u32,
) {
    let before = search.work();
    let stamps = search.stamp_checks();
    assert_eq!(search.maybe_refresh_for_revision(grid), checks != 0);
    let full = match search.mode {
        SearchMode::Substring => find_in_grid(grid, &search.query, false),
        SearchMode::Regex => find_regex_in_grid(grid, &search.query, false).unwrap(),
    };
    assert_eq!(search.matches, full);
    assert_eq!(search.current_match(), Some(MatchRange { row: focus, col_start: 0, col_end: 3 }));
    assert_eq!(search.work().full_scans, before.full_scans);
    assert_eq!(search.work().matcher_builds, before.matcher_builds);
    assert_eq!(search.work().rows_scanned - before.rows_scanned, scanned);
    assert_eq!(search.work().rebased_matches - before.rebased_matches, rebased);
    assert_eq!(search.stamp_checks() - stamps, checks);
}

/// Stable revisions skip all stamps. Cursor motion and live edits skip deep history,
/// but an edited row ejected before refresh needs checking even behind an older tail.
#[test]
fn search_ceiling_distinguishes_live_edits_from_changed_history() {
    for mode in [SearchMode::Substring, SearchMode::Regex] {
        let mut grid = Grid::new(8, 8);
        grid.set_scrollback_limit(8194);
        grid.scroll_up_counting(8191, Cell::default());
        write_text(&mut grid, "hit");
        grid.scroll_up(1);
        assert_eq!(grid.scrollback_len(), 8192);
        let mut search = SearchState { mode, ..SearchState::new() };
        search.set_query("hit", &grid);
        search.anchor_to_viewport(8191);
        check_ceiling_refresh(&mut search, &grid, 0, 0, 0, 8191);
        grid.goto(0, 0);
        check_ceiling_refresh(&mut search, &grid, 8, 0, 0, 8191);
        write_text(&mut grid, "hit");
        check_ceiling_refresh(&mut search, &grid, 8, 1, 0, 8191);
        grid.goto(0, 0);
        write_text(&mut grid, "out");
        grid.scroll_up(2);
        grid.goto(7, 0);
        write_text(&mut grid, "hit");
        assert_eq!((grid.scrollback_len(), grid.scrollback_evicted()), (8194, 0));
        // One stale hit in history and two appended rows, each scanned exactly once.
        check_ceiling_refresh(&mut search, &grid, 8202, 3, 0, 8191);
        assert_eq!(search.matches.last().unwrap().row, 8201);
    }
}

/// A high imported stamp before the tail forces a full stamp pass even on cursor motion.
/// Once evicted, the stale ceiling still requires checks but no matcher work.
#[test]
fn search_ceiling_preserves_donor_checks_and_rebases_surviving_focus() {
    let mut donor = grid_with_lines(8, 1, &["hit"]);
    for _ in 0..32 {
        donor.row_mut(0)[0].ch = 'h';
    }
    for mode in [SearchMode::Substring, SearchMode::Regex] {
        let mut grid = grid_with_lines(8, 3, &["old", "hit", "hit"]);
        *grid.row_mut(0) = donor.row(0).clone();
        grid.scroll_up(2);
        assert_eq!(grid.scrollback_len(), 2);
        assert!(grid.row_content_seq_at_abs(0).unwrap() > grid.content_seq());
        assert!(grid.row_content_seq_at_abs(1).unwrap() <= grid.content_seq());
        let mut search = SearchState { mode, ..SearchState::new() };
        search.set_query("hit", &grid);
        search.anchor_to_viewport(1);
        grid.goto(0, 0);
        check_ceiling_refresh(&mut search, &grid, 5, 1, 0, 1);
        grid.set_scrollback_limit(1);
        assert_eq!(grid.scrollback_evicted(), 1);
        check_ceiling_refresh(&mut search, &grid, 4, 0, 3, 0);
    }
}
