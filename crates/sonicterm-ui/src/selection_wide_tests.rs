//! Word selection over wide glyphs: both halves act as one unit.

use super::*;
use sonicterm_grid::grid::Color;

/// Either half of a wide symbol selects the whole glyph, combining marks included, so it is what a
/// copy yields; punctuation still ends a word, and an ordinary symbol stays one cell.
#[test]
fn word_at_selects_a_whole_wide_symbol_from_either_half() {
    let mut grid = Grid::new(20, 2);
    for character in "ab\u{1f980}\u{fe0f}\u{ff01}cd !".chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
    for row in [0, 1] {
        for (columns, span, text) in [
            ([2, 3], (2, 3), "\u{1f980}\u{fe0f}"),
            ([4, 5], (4, 5), "\u{ff01}"),
            ([0, 1], (0, 1), "ab"),
            ([6, 7], (6, 7), "cd"),
            ([9, 9], (9, 9), "!"),
        ] {
            for col in columns {
                let selection = Selection::word_at(&grid, row, col);
                assert_eq!((selection.start, selection.end), ((row, span.0), (row, span.1)));
                assert!(!selection.is_empty());
                assert_eq!(selection.as_text(&grid), text, "column {col}");
            }
        }
        // A word drag from either half keeps whole glyphs at both ends, in both directions.
        for (anchor, cursor) in [(3, 5), (5, 3), (2, 4), (4, 2)] {
            let dragged = Selection::word_drag(&grid, (row, anchor), (row, cursor));
            assert_eq!((dragged.start, dragged.end), ((row, 2), (row, 5)));
        }
        // The second pass reads the same line from history.
        grid.scroll_up(1);
        grid.goto(0, 0);
        for character in "ab\u{1f980}\u{fe0f}\u{ff01}cd !".chars() {
            grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
        }
    }
}

/// A wide word glyph keeps its trailing half inside the word, at the row's last column too, and an
/// orphan half, which has no lead to belong to, stays one blank cell.
#[test]
fn word_at_keeps_wide_words_whole_and_ignores_orphan_halves() {
    let mut grid = Grid::new(6, 1);
    for character in "a \u{4f60}\u{597d}".chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
    for col in 2..6 {
        let selection = Selection::word_at(&grid, 0, col);
        assert_eq!((selection.start, selection.end), ((0, 2), (0, 5)), "column {col}");
        assert_eq!(selection.as_text(&grid), "\u{4f60}\u{597d}");
    }
    grid.row_mut(0)[1].flags.insert(CellFlags::WIDE_CONT);
    let orphan = Selection::word_at(&grid, 0, 1);
    assert_eq!((orphan.start, orphan.end), ((0, 1), (0, 1)));
    let word = Selection::word_at(&grid, 0, 0);
    assert_eq!((word.start, word.end), ((0, 0), (0, 0)));
}
