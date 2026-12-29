use super::*;

fn valid(bytes: &[u8]) -> &str {
    let end = bytes.iter().position(|byte| *byte < b' ').unwrap_or(bytes.len());
    std::str::from_utf8(&bytes[..end]).unwrap_or("")
}

/// Only tabs and line ends may lie between text, wherever in a block of bytes another control is.
#[test]
fn flowing_text_ends_at_the_first_other_control() {
    for length in [0, 1, 63, 64, 65, 200] {
        let mut text = "a\t\u{4e2d}\r\n".repeat(40).into_bytes();
        text.truncate(length);
        assert_eq!(flowing_text_len(&text), length);
        for control in [0, 7, 8, 11, 12, 14, 27, 31, 127] {
            text.push(control);
            text.extend(b"more");
            assert_eq!(flowing_text_len(&text), length, "control {control}");
            text.truncate(length);
        }
    }
}

/// The byte that opens an application string ends the text, unless it is part of a character: of `\u{4e1f}`,
/// `\u{67df}`, `\u{1f600}` and `\u{df}`.
#[test]
fn flowing_text_ends_where_a_string_starts() {
    let whole = "\u{4e1f}\u{67df}\u{1f600}\u{df}\u{4e2d}".repeat(20);
    assert!(whole.bytes().filter(|byte| *byte == STRING_START).count() >= 80);
    assert_eq!(length_before_string(whole.as_bytes()), whole.len());
    for before in ["", "a", "\u{4e2d}", "\u{4e1f}", "\u{1f600}\n", &whole] {
        for byte in [&b"\x9f"[..], b"\x9f\n", b"\x9f\x9f"] {
            let text = [before.as_bytes(), byte, b"more"].concat();
            assert_eq!(length_before_string(&text), before.len(), "{before:?}");
        }
    }
    // A lead byte that the string cuts belongs to the text; the string starts behind it.
    assert_eq!(length_before_string(b"ab\xe4\x9f\n"), 3);
}

/// The last lines start behind the feed that as many others follow.
#[test]
fn the_last_lines_are_counted_from_the_end() {
    let text = b"one\ntwo\nthree\nfour";
    assert_eq!(start_of_last_lines(text, 0), Some(14));
    assert_eq!(start_of_last_lines(text, 1), Some(8));
    assert_eq!(start_of_last_lines(text, 2), Some(4));
    assert_eq!(start_of_last_lines(text, 3), None);
}

/// Text is read in blocks. Where in one the byte that opens a string, a character that holds it, or the line
/// feed looked for lies never changes the answer that reading one byte at a time gives.
#[test]
fn blocks_of_text_answer_like_single_bytes() {
    for around in ["x", "x\u{4e1f}", "\u{df}\u{1f600}x", "\u{4e2d}\u{6587}\n", "line\r\n"] {
        let text = around.repeat(3 * BLOCK_BYTES / around.len());
        for length in (0..text.len()).filter(|length| text.is_char_boundary(*length)) {
            let (before, behind) = text.split_at(length);
            assert_eq!(length_before_string(before.as_bytes()), length, "{before:?}");
            let opened = [before.as_bytes(), b"\x9f\n", behind.as_bytes()].concat();
            assert_eq!(length_before_string(&opened), length, "{before:?}");
            let feeds = before.bytes().enumerate().rev().filter(|(_, byte)| *byte == b'\n');
            let starts: Vec<usize> = feeds.map(|(index, _)| index + 1).collect();
            for following in [0, 1, 2, 7, 31, 32, 64] {
                let found = start_of_last_lines(before.as_bytes(), following);
                assert_eq!(found, starts.get(following).copied(), "{following} of {before:?}");
            }
        }
    }
    let feeds = [b'\n'; 5 * BLOCK_BYTES];
    assert_eq!(start_of_last_lines(&feeds, 4 * BLOCK_BYTES), Some(BLOCK_BYTES));
}

/// A full history of plain rows takes more of them without an allocation, and its totals stay those of its rows.
#[test]
fn stored_lines_reuse_the_rows_they_push_out() {
    let mut grid = Grid::new(40, 4);
    grid.set_scrollback_limit(50);
    grid.goto(3, 0);
    let text = b"some text\r\nmore\r\n\r\n0123456789012345678901234567890123456789\r\n".repeat(30);
    assert_eq!(grid.store_unseen_lines(&text, valid), text.len());
    assert_eq!((grid.scrollback_len(), grid.scrollback_evicted()), (50, 73));
    assert_eq!(grid.lines_scrolled(), 123);
    assert!(grid.scrollback.totals_match_rows());
    grid.goto(3, 0);
    let allocated = grid.row_storage_allocs();
    let short = b"some text\r\n".repeat(200);
    assert_eq!(grid.store_unseen_lines(&short, valid), short.len());
    assert!(grid.row_storage_allocs() - allocated < 55, "only the rows that were not plain text");
    let allocated = grid.row_storage_allocs();
    grid.goto(3, 0);
    grid.store_unseen_lines(&short, valid);
    assert_eq!(grid.row_storage_allocs(), allocated);
    assert!(grid.scrollback.totals_match_rows());
}

/// A row that a view reads keeps its text when a flood pushes it out of history.
#[test]
fn a_view_keeps_the_rows_a_flood_pushes_out() {
    let mut grid = Grid::new(20, 4);
    grid.set_scrollback_limit(8);
    grid.goto(3, 0);
    grid.store_unseen_lines(&b"kept by the view\r\n".repeat(20), valid);
    let view = grid.freeze_view(Some(0));
    grid.goto(3, 0);
    grid.store_unseen_lines(&b"new text\r\n".repeat(20), valid);
    let read = |row: &Line| row.iter().map(|cell| cell.ch).collect::<String>();
    assert_eq!(read(view.row_at_abs(0).unwrap()).trim_end(), "kept by the view");
    assert_eq!(read(grid.row_at_abs(0).unwrap()).trim_end(), "new text");
    assert!(grid.scrollback.totals_match_rows());
}

/// Nothing is taken when the row at the bottom has text, the cursor is not at its start, or a line needs cells.
#[test]
fn lines_the_writer_must_print_change_nothing() {
    let mut grid = Grid::new(20, 4);
    let lines = b"text\r\n".repeat(20);
    grid.goto(3, 2);
    assert_eq!(grid.store_unseen_lines(&lines, valid), 0);
    grid.goto(3, 0);
    assert_eq!(grid.store_unseen_lines(b"no return\n", valid), 0);
    assert_eq!(grid.store_unseen_lines(b"tab at the edge.....\t\r\n", valid), 0);
    assert!(grid.try_put_ascii_run(b"old", Color::Default, Color::Default, CellFlags::empty()));
    grid.goto(3, 0);
    assert_eq!(grid.store_unseen_lines(&lines, valid), 0);
    assert_eq!((grid.scrollback_len(), grid.lines_scrolled()), (0, 0));
}
