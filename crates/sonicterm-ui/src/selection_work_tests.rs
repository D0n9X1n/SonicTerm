use super::*;

thread_local! {
    pub(super) static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Bind both endpoints to a retained range; reversing the drag must not change the stamp query.
fn bound(grid: &Grid, first: u64, last: u64) -> Selection {
    let mut selection = Selection::new(first, 0);
    selection.extend(last, 2);
    selection
        .with_content_state(7, grid.content_seq(), grid.is_alt(), grid.scrollback_evicted())
        .with_content_fingerprint(grid)
}

#[test]
fn selected_stamp_work_is_independent_of_unrelated_history() {
    // Build a deep history, then let a live selection move into it. Only the two selected
    // rows can affect validity, even for a baseline that predates every history stamp.
    let mut grid = Grid::new(12, 3);
    grid.set_scrollback_limit(4096);
    for _ in 0..2048 {
        grid.row_mut(0)[0].ch = 'x';
        grid.scroll_up(1);
    }
    let mut selected = bound(&grid, 2049, 2048);
    VISITS.set(0);
    assert!(!revalidate_selection(&mut selected, 7, &grid));
    assert_eq!(VISITS.get(), 0);
    grid.row_mut(2)[0].ch = 'y';
    for _ in 0..3 {
        grid.scroll_up(1);
    }
    VISITS.set(0);
    assert!(!revalidate_selection(&mut selected, 7, &grid));
    let recent_visits = VISITS.get();
    // A headless selection without a fingerprint uses only the changed-row predicate.
    let mut first = Selection::new(2048, 0).with_content_state(7, 0, false, 0);
    first.extend(2049, 1);
    let expected = changed(&grid, &first);
    VISITS.set(0);
    assert_eq!(revalidate_selection(&mut first, 7, &grid), expected);
    assert_eq!((recent_visits, VISITS.get()), (2, 1));
}

#[test]
fn an_imported_history_stamp_may_exceed_the_receiving_grid_clock() {
    // A row assigned through row_mut can carry the donor's stamp into history. A selection
    // without a fingerprint must still honor the original newer-stamp predicate.
    let mut donor = Grid::new(8, 3);
    for _ in 0..10 {
        donor.row_mut(0)[0].ch = 'x';
    }
    let mut grid = Grid::new(8, 3);
    *grid.row_mut(0) = donor.row(0).clone();
    grid.scroll_up(1);
    let mut selection = Selection::new(0, 0).with_content_state(7, grid.content_seq(), false, 0);
    selection.extend(0, 1);
    assert!(changed(&grid, &selection));
    assert!(
        revalidate_selection(&mut selection, 7, &grid),
        "row {:?}, grid {}",
        grid.row_content_seq_at_abs(0),
        grid.content_seq()
    );
}

/// Full history and live scans give the reference predicate for range-local validation.
fn changed(grid: &Grid, selection: &Selection) -> bool {
    let ((first, _), (last, _)) = selection.normalized();
    grid.scrollback_rows_changed_since(selection.content_seq)
        .chain(
            grid.visible_rows_changed_since(selection.content_seq)
                .map(|row| grid.scrollback_len() as u64 + row as u64),
        )
        .any(|row| (first..=last).contains(&row))
}

#[test]
fn clipped_range_query_matches_full_scan_for_reversed_and_missing_rows() {
    // Public headless callers may supply endpoints past the retained bottom, including u64::MAX.
    let mut grid = Grid::new(8, 4);
    for _ in 0..8 {
        grid.row_mut(0)[0].ch = 'x';
        grid.scroll_up(1);
    }
    grid.row_mut(2)[2].ch = 'z';
    for first in [0, 1, 7, 8, 10, 11, 12, u64::MAX] {
        for last in [0, 8, 9, 11, 23, u64::MAX] {
            for baseline in [0, 7, grid.content_seq() - 1, grid.content_seq()] {
                let mut selection =
                    Selection::new(first, 0).with_content_state(7, baseline, false, 0);
                selection.extend(last, 2);
                let expected = changed(&grid, &selection);
                assert_eq!(revalidate_selection(&mut selection, 7, &grid), expected);
            }
        }
    }
}
