use super::super::search_tests::write_text;
use super::*;

/// One line longer than a unit is searched in bounded parts, and appending to it does not read
/// the earlier parts again.
#[test]
fn a_very_long_line_is_searched_in_bounded_parts() {
    let mut grid = Grid::new(8, 4);
    grid.set_scrollback_limit(1000);
    (0..600).for_each(|_| write_text(&mut grid, "abcdefghijk "));
    let mut search = SearchState::new();
    search.set_query("hijk a", &grid);
    let rows = grid.scrollback_len() + usize::from(grid.rows);
    let (hits, cuts) = (search.matches.len(), rows / 64);
    assert!((599 - cuts..=599).contains(&hits), "{hits} hits with {cuts} cuts");
    let before = search.work().rows_scanned;
    write_text(&mut grid, "abcdefghijk ");
    search.maybe_refresh_for_revision(&grid);
    assert_eq!(search.matches, find_in_grid(&grid, "hijk a", false));
    assert!(search.work().rows_scanned - before <= 256);
}

/// A changed row in the middle of a wrapped line replaces the matches of that line alone, even
/// when the edit leaves the neighbouring rows' own text untouched.
#[test]
fn a_changed_row_replaces_only_its_lines_matches() {
    let mut grid = Grid::new(4, 6);
    for text in ["ababababab", "abab", "ab"] {
        write_text(&mut grid, text);
        grid.carriage_return();
        grid.linefeed();
    }
    let mut search = SearchState::new();
    search.set_query("bab", &grid);
    let before = search.work().rows_scanned;
    grid.goto(1, 0);
    write_text(&mut grid, "x");
    search.maybe_refresh_for_revision(&grid);
    assert_eq!(search.matches, find_in_grid(&grid, "bab", false));
    assert_eq!(search.work().rows_scanned - before, 3);
    grid.goto(4, 0);
    write_text(&mut grid, "x");
    search.maybe_refresh_for_revision(&grid);
    assert_eq!(search.work().rows_scanned - before, 4, "a line without a wrap is one row");
}
