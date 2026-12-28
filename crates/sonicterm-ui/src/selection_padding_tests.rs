//! The column a wide character leaves blank when it wraps is no part of the copied line, and every
//! other blank is.

use super::*;
use sonicterm_grid::grid::Color;

/// A grid of `cols` columns that printed `text`, wrapping as program output does.
fn printed(cols: u16, text: &str) -> Grid {
    let mut grid = Grid::new(cols, 6);
    for character in text.chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
    grid
}

/// Copied text is the text that was printed, whatever width it wrapped at, and the size shown for it
/// agrees.
#[test]
fn copying_leaves_out_only_the_padding_column() {
    for text in ["abc/文件.txt", "ab 文件", "a文b件c"] {
        for cols in 2..12 {
            let grid = printed(cols, text);
            let last = grid.cursor_absolute_row();
            let (start, end) = ((0, 0), (usize::from(cols) - 1, last));
            assert_eq!(plain_text_from_grid_range(&grid, start, end), text, "{cols} columns");
            let extent = selection_extent(&grid, start, end);
            assert_eq!(extent.chars, text.chars().count() as u64, "{cols} columns");
        }
    }
    // A selection that starts in the padding column copies none of it.
    let grid = printed(5, "abc/文件.txt");
    assert!(grid.row(1).wrap_padded());
    assert_eq!(plain_text_from_grid_range(&grid, (4, 0), (1, 1)), "文");
}
