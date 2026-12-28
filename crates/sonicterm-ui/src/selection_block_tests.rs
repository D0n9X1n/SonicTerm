use super::*;
use crate::selection::revalidate_selection;
use sonicterm_grid::grid::Color;

/// A grid whose rows hold `lines`, one per row, `cols` wide.
fn grid_lines(cols: u16, lines: &[&str]) -> Grid {
    let mut grid = Grid::new(cols, lines.len() as u16);
    for (row, line) in lines.iter().enumerate() {
        grid.goto(row as u16, 0);
        for character in line.chars() {
            grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
        }
    }
    grid
}

/// Every drag direction between two opposite corners copies the same columns of each row, with a
/// line break between rows and no padding at a row's end.
#[test]
fn a_block_copies_each_rows_columns_from_any_corner() {
    let grid = grid_lines(12, &["one   alpha", "two", "three gamma"]);
    let corners = [((0, 6), (2, 9)), ((2, 9), (0, 6)), ((0, 9), (2, 6)), ((2, 6), (0, 9))];
    for (anchor, cursor) in corners {
        let selection = Selection::block(anchor, cursor);
        assert_eq!(selection.normalized(), ((0, 6), (2, 9)));
        assert_eq!(selection.as_text(&grid), "alph\n\ngamm", "{anchor:?} to {cursor:?}");
    }
}

/// Rows the terminal wrapped still copy as separate lines: the block shows them as columns.
#[test]
fn a_block_breaks_between_wrapped_rows() {
    let mut grid = Grid::new(4, 2);
    for character in "abcdefgh".chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
    assert!(grid.row_at_abs(1).unwrap().soft_wrapped_from_previous());
    assert_eq!(Selection::block((0, 1), (1, 2)).as_text(&grid), "bc\nfg");
}

/// An edge through a wide character takes the whole character, on either side of the block.
#[test]
fn a_block_edge_never_splits_a_wide_character() {
    let grid = grid_lines(8, &["a\u{4f60}\u{597d}b", "123456"]);
    // Column 2 is the right half of the first wide character, column 3 the left half of the second.
    let selection = Selection::block((0, 2), (1, 3));
    assert_eq!(selection.as_text(&grid), "\u{4f60}\u{597d}\n34");
    assert_eq!(block_columns(grid.row_at_abs(0).unwrap(), 2, 3), 1..5);
    assert_eq!(block_columns(grid.row_at_abs(1).unwrap(), 2, 3), 2..4);
}

/// Only the block's own columns are inside it, and a one-cell press is still empty.
#[test]
fn a_block_contains_only_its_columns() {
    let selection = Selection::block((4, 7), (2, 3));
    assert!(selection.contains(3, 3) && selection.contains(3, 7));
    assert!(!selection.contains(3, 2) && !selection.contains(3, 8) && !selection.contains(5, 4));
    assert!(Selection::block((1, 1), (1, 1)).is_empty());
}

/// Output beside the block keeps it; output inside its columns drops it.
#[test]
fn a_block_survives_changes_outside_its_columns() {
    for (column, dropped) in [(0, false), (9, false), (4, true)] {
        let mut grid = grid_lines(10, &["0123456789", "abcdefghij"]);
        let mut selection = Selection::block((0, 3), (1, 5))
            .with_content_state(7, grid.content_seq(), false, 0)
            .with_content_fingerprint(&grid);
        grid.goto(1, column);
        grid.put_char('#', Color::Default, Color::Default, CellFlags::empty());
        assert_eq!(revalidate_selection(&mut selection, 7, &grid), dropped, "column {column}");
    }
}

/// The status line's count is the copied text's size, and a block past the bounds is capped
/// before any row is read.
#[test]
fn a_block_extent_counts_what_it_copies() {
    let grid = grid_lines(12, &["one   alpha", "two", "three gamma"]);
    let selection = Selection::block((0, 6), (2, 9));
    let (extent, cells_read) = block_extent_counted(&grid, (6, 0), (9, 2));
    let copied = selection.as_text(&grid);
    assert_eq!(extent.lines, copied.split('\n').count() as u64);
    assert_eq!(extent.chars, copied.chars().count() as u64);
    assert_eq!((extent.rows, extent.capped, cells_read), (3, false, 12));
    let (capped, cells_read) = block_extent_counted(&grid, (0, 0), (0, SELECTION_EXTENT_MAX_ROWS));
    assert!(capped.capped && cells_read == 0);
}
