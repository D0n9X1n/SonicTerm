//! Pins moves and edits at a row filled to its last column, moves inside scroll margins, and LNM.

use super::*;
use crate::vt::{MediaEvent, VtEvent};

/// Feed `bytes` to a new `cols` x `rows` parser and return its rows as text and the cursor.
fn screen_after(cols: u16, rows: u16, bytes: &[u8]) -> (Vec<String>, (u16, u16)) {
    let mut parser = Parser::new(Grid::new(cols, rows));
    parser.advance(bytes);
    let grid = parser.grid();
    let text = |row| grid.row(row).iter().map(|cell| cell.ch).collect::<String>();
    ((0..rows).map(text).collect(), (grid.cursor.row, grid.cursor.col))
}

/// After a row is filled exactly, relative moves and cell edits count from its last cell, and the
/// next character is written where they leave the cursor. EL 0 and ED 0 have no cell to erase on the
/// row, and every erase leaves the cursor where it was, so the next character still wraps.
#[test]
fn edits_after_a_full_row_start_at_its_last_cell() {
    let cases: [(&str, &str, [&str; 2]); 13] = [
        ("\x1b[1D", "abcd", ["abZd", "    "]),
        ("\x1b[9D", "abcd", ["Zbcd", "    "]),
        ("\x08", "abcd", ["abZd", "    "]),
        ("\x1b[1X", "abc ", ["abcZ", "    "]),
        ("\x1b[9X", "abc ", ["abcZ", "    "]),
        ("\x1b[1P", "abc ", ["abcZ", "    "]),
        ("\x1b[1@", "abc ", ["abcZ", "    "]),
        ("\x1b[K", "abcd", ["abcd", "Z   "]),
        ("\x1b[J", "abcd", ["abcd", "Z   "]),
        ("\x1b[1K", "    ", ["    ", "Z   "]),
        ("\x1b[2K", "    ", ["    ", "Z   "]),
        ("\x1b[1J", "    ", ["    ", "Z   "]),
        ("\x1b[2J", "    ", ["    ", "Z   "]),
    ];
    for (edit, first_row, after_next) in cases {
        let (edited, _) = screen_after(4, 2, format!("abcd{edit}").as_bytes());
        assert_eq!(edited[0], first_row, "{edit:?}");
        let (rows, _) = screen_after(4, 2, format!("abcd{edit}Z").as_bytes());
        assert_eq!(rows, after_next, "{edit:?} then Z");
    }
}

/// An erase that keeps the pending wrap keeps the cursor and the flag in step: no erase leaves a
/// cursor past the row without a wrap to bring it back.
#[test]
fn no_erase_leaves_the_cursor_past_the_row_without_a_wrap() {
    for erase in ["\x1b[K", "\x1b[1K", "\x1b[2K", "\x1b[J", "\x1b[1J", "\x1b[2J", "\x1b[3J"] {
        let mut parser = Parser::new(Grid::new(4, 2));
        parser.advance(format!("abcd{erase}").as_bytes());
        let grid = parser.grid();
        assert_eq!((grid.cursor.col, grid.pending_wrap()), (4, true), "{erase:?}");
        parser.advance(b"Z");
        assert!(parser.grid().row(1).soft_wrapped_from_previous(), "{erase:?}");
    }
}

/// ED 0 at a full row still erases the rows below it, and EL 0 does not.
#[test]
fn erasing_below_a_full_row_clears_only_the_rows_below() {
    for (erase, below) in [("\x1b[K", "efgh"), ("\x1b[J", "    ")] {
        let bytes = format!("\x1b[2;1Hefgh\x1b[1;1Habcd{erase}");
        let (rows, _) = screen_after(4, 2, bytes.as_bytes());
        assert_eq!(rows, ["abcd", below], "{erase:?}");
    }
}

/// A wide character in the last two cells is edited whole and no half of it is left, and the next
/// character is written where the edit left the cursor. The blank beside a lost half stays.
#[test]
fn edits_after_a_wide_character_fills_the_row_leave_no_half() {
    let cases: [(&str, [&str; 2]); 8] = [
        ("\x1b[1D", ["abZ ", "    "]),
        ("\x08", ["abZ ", "    "]),
        ("\x1b[1X", ["ab Z", "    "]),
        ("\x1b[1P", ["ab Z", "    "]),
        ("\x1b[1@", ["ab Z", "    "]),
        ("\x1b[1K", ["    ", "Z   "]),
        ("\x1b[2K", ["    ", "Z   "]),
        ("\x1b[2J", ["    ", "Z   "]),
    ];
    for (edit, expected) in cases {
        let mut parser = Parser::new(Grid::new(4, 2));
        parser.advance(format!("ab\u{4e2d}{edit}Z").as_bytes());
        let row = |row| parser.grid().row(row).iter().map(|cell| cell.ch).collect::<String>();
        assert_eq!([row(0), row(1)], expected, "{edit:?}");
        let halves = CellFlags::WIDE | CellFlags::WIDE_CONT;
        assert!(parser.grid().row(0).iter().all(|cell| !cell.flags.intersects(halves)), "{edit:?}");
    }
    for keep in ["\x1b[K", "\x1b[J"] {
        let mut parser = Parser::new(Grid::new(4, 2));
        parser.advance(format!("ab\u{4e2d}{keep}Z").as_bytes());
        assert_eq!(parser.grid().row(0)[2].ch, '\u{4e2d}', "{keep:?}");
        assert!(parser.grid().row(0)[3].flags.contains(CellFlags::WIDE_CONT), "{keep:?}");
        assert_eq!(parser.grid().row(1)[0].ch, 'Z', "{keep:?}");
    }
}

/// Sixel, iTerm2 and kitty images sent right after a full row are anchored to its last cell, not to
/// a column past the pane, where they would be clipped away.
#[test]
fn an_image_after_a_full_row_is_anchored_to_its_last_cell() {
    let images = [
        ("sixel", "\x1bPq#0;2;0;0;0#0~\x1b\\"),
        ("iterm2", "\x1b]1337;File=inline=1:AAAA\x07"),
        ("kitty", "\x1b_Ga=T,f=24,s=1,v=1;AAAA\x1b\\"),
    ];
    for (protocol, image) in images {
        for (text, col) in [("abc", 3), ("abcd", 3)] {
            let pool = CaptureStagingPool::new();
            let mut parser = Parser::new_with_staging_pool(Grid::new(4, 2), None, pool);
            let events = parser.advance(format!("{text}{image}").as_bytes());
            let anchors: Vec<(u16, u16)> = events
                .iter()
                .filter_map(|event| match event {
                    VtEvent::Media(MediaEvent { row, col, .. }) => Some((*row, *col)),
                    _ => None,
                })
                .collect();
            assert_eq!(anchors, [(0, col)], "{protocol} after {text:?}");
        }
    }
}

/// CUU, CUD, CNL and CPL with a missing, zero, small and huge count, from above, inside and below
/// the scroll region: each stops at the margin it moves toward when it starts on that margin's
/// inner side, and at the screen edge otherwise.
#[test]
fn relative_vertical_moves_stop_at_the_scroll_region() {
    // Region rows 2 to 5 of 6, 1-based.
    let (top, bottom, rows) = (2, 5, 6);
    for (count, distance) in [("", 1), ("0", 1), ("1", 1), ("2", 2), ("99", 99), ("65535", 65535)] {
        for start in 1..=rows {
            for motion in ['A', 'B', 'E', 'F'] {
                let end = if matches!(motion, 'A' | 'F') {
                    (start - distance).max(if start >= top { top } else { 1 })
                } else {
                    (start + distance).min(if start <= bottom { bottom } else { rows })
                };
                let bytes = format!("\x1b[{top};{bottom}r\x1b[{start};3H\x1b[{count}{motion}");
                let (_, cursor) = screen_after(8, 6, bytes.as_bytes());
                // CNL and CPL also return to the first column; the other two keep it.
                let col = if matches!(motion, 'E' | 'F') { 0 } else { 2 };
                assert_eq!(cursor, (end as u16 - 1, col), "from row {start}: CSI {count}{motion}");
            }
        }
    }
    let (_, whole_screen) = screen_after(8, 6, b"\x1b[3;1H\x1b[99B");
    assert_eq!(whole_screen, (5, 0), "without margins the screen is the region");
    let (_, absolute) = screen_after(8, 6, b"\x1b[2;5r\x1b[6;1H\x1b[1d");
    assert_eq!(absolute, (0, 0), "VPA ignores the region");
}

/// LNM makes received LF, VT and FF return to the first column, also when they scroll a region and
/// when its sequence arrives in two parts. IND keeps the column and NEL returns in either mode.
#[test]
fn line_feed_new_line_mode_applies_to_received_line_feeds() {
    for control in [b'\n', 0x0b, 0x0c] {
        for (mode, col) in [(b'h', 0), (b'l', 2)] {
            let mut parser = Parser::new(Grid::new(8, 3));
            parser.advance(b"\x1b[1;2r\x1b[2;1H\x1b[20");
            parser.advance(&[mode, b'a', b'b', control, b'X']);
            assert_eq!(parser.grid().row(1)[col].ch, 'X', "{control:#x} {}", mode as char);
            assert_eq!(parser.grid().row(0)[0].ch, 'a', "the region scrolled");
        }
    }
    for (escape, col) in [("\x1bD", 2), ("\x1bE", 0)] {
        let (_, cursor) = screen_after(8, 3, format!("\x1b[20hab{escape}").as_bytes());
        assert_eq!(cursor, (1, col), "{escape:?}");
    }
}
