//! What a resize does to rows and stamps besides wrapping: which rows a new height keeps, and what
//! stays shared with a frozen view.

use super::*;
use crate::hyperlink::HyperlinkId;

/// Print `text`, a line feed at each newline.
fn print(grid: &mut Grid, text: &str) {
    for character in text.chars() {
        if character == '\n' {
            grid.carriage_return();
            grid.linefeed();
        } else {
            grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
        }
    }
}

/// The text of history, then of the screen, without trailing blanks.
fn texts(grid: &Grid) -> (Vec<String>, Vec<String>) {
    let text = |row: &Line| {
        row.iter().map(|cell| cell.ch).collect::<String>().trim_end_matches([' ', '\0']).to_owned()
    };
    (grid.scrollback_iter().map(text).collect(), grid.rows_iter().map(text).collect())
}

/// A lower screen gives its top rows to history, with no prompt mark needed, so the newest output and
/// the cursor's row stay on it.
#[test]
fn a_lower_screen_keeps_the_newest_output() {
    let mut grid = Grid::new(8, 6);
    print(&mut grid, "0\n1\n2\n3\n4\n5\n6\n7");
    let scrolled = grid.lines_scrolled();
    grid.resize(8, 3);
    let (history, screen) = texts(&grid);
    assert_eq!(history, ["0", "1", "2", "3", "4"]);
    assert_eq!(screen, ["5", "6", "7"]);
    assert_eq!(grid.cursor, Pos { row: 2, col: 1 });
    assert_eq!(grid.lines_scrolled() - scrolled, 3, "images and row tokens move with the rows");
}

/// Blank rows below the cursor go first: a screen that is lower but still holds the text moves nothing.
#[test]
fn blank_rows_below_the_cursor_are_cut_before_anything_scrolls() {
    let mut grid = Grid::new(8, 6);
    print(&mut grid, "0\n1\n2");
    grid.resize(8, 3);
    assert_eq!(texts(&grid), (vec![], vec!["0".to_owned(), "1".into(), "2".into()]));
    grid.resize(8, 2);
    assert_eq!(texts(&grid), (vec!["0".to_owned()], vec!["1".into(), "2".into()]));
    assert_eq!(grid.cursor, Pos { row: 1, col: 1 });
}

/// Text below the cursor stays too, until keeping more of it would push the cursor's row off the top.
#[test]
fn text_below_the_cursor_is_kept_while_the_cursor_fits() {
    let mut grid = Grid::new(8, 6);
    print(&mut grid, "0\n1\n2\n3\n4\n5");
    grid.goto(2, 0);
    grid.resize(8, 4);
    assert_eq!(texts(&grid).1, ["2", "3", "4", "5"]);
    assert_eq!(grid.cursor, Pos { row: 0, col: 0 });
    grid.resize(8, 2);
    assert_eq!(texts(&grid), (vec!["0".to_owned(), "1".into()], vec!["2".into(), "3".into()]));
    assert_eq!(grid.cursor, Pos { row: 0, col: 0 });
}

/// The primary screen below a full-screen program keeps its newest rows as well, while the alternate
/// screen, which the program draws again, is cut at the bottom.
#[test]
fn the_saved_primary_keeps_its_newest_output() {
    let mut grid = Grid::new(8, 5);
    print(&mut grid, "0\n1\n2\n3\n4");
    grid.enter_alt_screen();
    print(&mut grid, "a\nb\nc\nd\ne");
    grid.resize(8, 2);
    assert_eq!(texts(&grid), (vec![], vec!["a".to_owned(), "b".into()]));
    grid.leave_alt_screen();
    let (history, screen) = texts(&grid);
    assert_eq!((history.concat(), screen), ("012".to_owned(), vec!["3".to_owned(), "4".into()]));
    assert_eq!(grid.cursor, Pos { row: 1, col: 1 });
}

/// Without history the rows above are given up, never the newest ones.
#[test]
fn a_lower_screen_without_history_drops_its_oldest_rows() {
    let mut grid = Grid::new(8, 4);
    grid.set_scrollback_limit(0);
    print(&mut grid, "0\n1\n2\n3");
    grid.resize(8, 2);
    assert_eq!(texts(&grid), (vec![], vec!["2".to_owned(), "3".into()]));
}

#[test]
fn height_only_resize_keeps_pinned_rows_that_need_no_line_edit() {
    // Only live slot stamps change for an unwrapped survivor; width changes still detach it.
    let mut grid = Grid::new(80, 2);
    grid.row_mut(0)[0].set_hyperlink(Some(HyperlinkId(7)));
    grid.set_soft_wrapped_from_previous(1, true);
    let first = grid.freeze_row(0).unwrap();
    let wrapped = grid.freeze_row(1).unwrap();
    let sequence = grid.content_seq();
    grid.resize(80, 3);
    assert!(grid.row_content_seq_at_abs(0).unwrap() > sequence);
    assert!(wrapped.soft_wrapped_from_previous());
    assert!(grid.row(1).soft_wrapped_from_previous());
    assert!(Arc::ptr_eq(&first, &grid.freeze_row(0).unwrap()));
    grid.resize(40, 3);
    assert_eq!((grid.row(0).len(), first.len()), (40, 80));
    assert_eq!(grid.row(0)[0].hyperlink(), Some(HyperlinkId(7)));
}

#[test]
fn height_only_alternate_round_trip_preserves_the_pinned_primary() {
    // A resize also visits the saved primary. Its epoch and slot stamps must advance on return
    // without detaching an unchanged linked line.
    let mut grid = Grid::new(80, 2);
    grid.row_mut(0)[0].set_hyperlink(Some(HyperlinkId(7)));
    let first = grid.freeze_row(0).unwrap();
    let epoch = grid.screen_epoch();
    let generation = grid.size_generation();
    let sequence = grid.content_seq();
    grid.enter_alt_screen();
    grid.resize(80, 3);
    grid.leave_alt_screen();
    assert_eq!((grid.cols, grid.rows), (80, 3));
    assert_eq!(grid.screen_epoch(), epoch + 2);
    assert_eq!(grid.size_generation(), generation + 1);
    assert!(grid.row_content_seq_at_abs(0).unwrap() > sequence);
    assert!(Arc::ptr_eq(&first, &grid.freeze_row(0).unwrap()));
}

/// A new height keeps every wrap mark and copies no row, and rows that stay in history keep their
/// stamps. The blank rows it adds continue nothing.
#[test]
fn a_height_only_resize_keeps_wraps_and_copies_nothing() {
    let mut grid = Grid::new(4, 3);
    grid.set_scrollback_limit(16);
    print(&mut grid, "abcdefghijklmnopqr");
    let marks = |grid: &Grid| -> Vec<bool> {
        let rows = grid.scrollback.iter().chain(grid.rows_iter());
        rows.map(Line::soft_wrapped_from_previous).collect()
    };
    let wrapped = [false, true, true, true, true];
    assert_eq!((grid.scrollback_len(), marks(&grid)), (2, wrapped.to_vec()));
    let first = grid.scrollback_row(0).unwrap().content_seq();
    let copied = grid_rewrap::COPIED_ROWS.get();
    grid.resize(4, 2);
    assert_eq!((grid.scrollback_len(), marks(&grid)), (3, wrapped.to_vec()));
    grid.resize(4, 4);
    assert_eq!((grid.scrollback_len(), marks(&grid)), (1, wrapped.to_vec()));
    assert_eq!(grid.scrollback_row(0).unwrap().content_seq(), first);
    grid.resize(4, 7);
    assert_eq!((grid.scrollback_len(), marks(&grid)), (0, [&wrapped[..], &[false; 2]].concat()));
    assert_eq!(grid_rewrap::COPIED_ROWS.get(), copied);
}

/// A column change with no wrapped row anywhere still resizes and restamps every history row.
#[test]
fn a_column_change_without_wraps_still_resizes_and_restamps_history() {
    let mut grid = Grid::new(4, 2);
    grid.set_scrollback_limit(16);
    for _ in 0..4 {
        grid.put_char('x', Color::Default, Color::Default, CellFlags::empty());
        grid.carriage_return();
        grid.linefeed();
    }
    assert!(grid.scrollback.iter().all(|line| !line.soft_wrapped_from_previous()));
    let stamp = grid.scrollback.iter().map(Line::content_seq).max().unwrap();
    grid.resize(9, 2);
    for line in &grid.scrollback {
        assert_eq!(line.len(), 9, "a history row kept its old width");
        assert!(line.content_seq() > stamp, "a history row kept its old stamp");
    }
}
