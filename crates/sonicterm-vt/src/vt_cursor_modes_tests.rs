//! Cursor save and restore by CSI, tab stops, insert mode, origin mode and the soft reset.
use crate::vt::{
    vt_performer::SCALAR_GRAPHICS, vt_test_support::*, CaptureStagingPool, Parser, VtEvent,
};
use sonicterm_grid::grid::{CellFlags, Color, Grid};

fn parser(cols: u16, rows: u16) -> Parser {
    Parser::new_with_staging_pool(Grid::new(cols, rows), None, CaptureStagingPool::new())
}

/// The cursor's zero-based row and the column of the cell it is on.
fn cursor(parser: &Parser) -> (u16, u16) {
    (parser.grid().cursor.row, parser.grid().physical_cursor_col())
}

fn reply_to(parser: &mut Parser, query: &[u8]) -> Vec<u8> {
    parser.advance_with_replies(query).2
}

/// `CSI s` and `CSI u` save and restore what `ESC 7` and `ESC 8` do: position and attributes.
#[test]
fn csi_s_and_csi_u_save_and_restore_the_cursor() {
    let mut parser = parser(20, 5);
    parser.advance(b"\x1b[3;5H\x1b[31m\x1b[s\x1b[H\x1b[m\x1b[uX");
    let cell = &parser.grid().row(2)[4];
    assert_eq!((cell.ch, cell.fg), ('X', Color::Indexed(1)));
    parser.advance(b"\x1b[H\x1b8");
    assert_eq!(cursor(&parser), (2, 4), "both forms share one save");
}

/// A `CSI u` with a prefix is the kitty keyboard protocol: it moves no cursor.
#[test]
fn prefixed_csi_u_stays_the_keyboard_protocol() {
    let mut parser = parser(20, 5);
    parser.advance(b"\x1b[3;5H\x1b[s\x1b[H\x1b[>1u");
    assert_eq!((cursor(&parser), parser.kitty_keyboard_flags()), ((0, 0), 1));
    parser.advance(b"\x1b[=2;1u");
    assert_eq!((cursor(&parser), parser.kitty_keyboard_flags()), ((0, 0), 2));
    assert_eq!(reply_to(&mut parser, b"\x1b[?u"), b"\x1b[?2u");
    parser.advance(b"\x1b[<u");
    assert_eq!((cursor(&parser), parser.kitty_keyboard_flags()), ((0, 0), 0));
}

/// CHT and CBT move by tab stops and stop at the edges, whatever count a program sends.
#[test]
fn tabs_move_forward_and_back_by_stops() {
    let mut parser = parser(40, 2);
    for (sequence, col) in [
        ("\x1b[I", 8),
        ("\x1b[2I", 24),
        ("\x1b[Z", 16),
        ("\x1b[C\x1b[Z", 16),
        ("\x1b[0Z", 8),
        ("\x1b[65535I", 39),
        ("\x1b[Z", 32),
        ("\x1b[65535Z", 0),
    ] {
        parser.advance(sequence.as_bytes());
        assert_eq!(cursor(&parser), (0, col), "{sequence:?}");
    }
}

/// `tabs -4` clears every stop and sets its own; HT, CHT and CBT then follow those.
#[test]
fn programs_set_and_clear_tab_stops() {
    let mut parser = parser(20, 2);
    parser.advance(b"\x1b[3g\r    \x1bH    \x1bH\r\t");
    assert_eq!(cursor(&parser), (0, 4));
    parser.advance(b"\t");
    assert_eq!(cursor(&parser), (0, 8));
    parser.advance(b"\t");
    assert_eq!(cursor(&parser), (0, 19), "no stop is left, so the last column ends the tab");
    parser.advance(b"\x1b[2Z\x1b[g\r\t");
    assert_eq!(cursor(&parser), (0, 8), "CSI g cleared only the stop under the cursor");
    parser.advance(b"\x1b[5g\x1b[?3g\r\t");
    assert_eq!(cursor(&parser), (0, 8), "another selector clears nothing");
}

/// Stops survive a resize and a screen switch, columns a wider screen adds have the default stops,
/// and RIS restores them all.
#[test]
fn tab_stops_survive_a_resize_and_ris_restores_them() {
    let mut parser = parser(20, 2);
    parser.advance(b"\x1b[4G\x1bH");
    parser.resize(40, 2);
    parser.advance(b"\x1b[?1049h\r\t");
    assert_eq!(cursor(&parser), (0, 3));
    parser.advance(b"\x1b[?1049l\r\x1b[5I");
    assert_eq!(cursor(&parser), (0, 32));
    parser.advance(b"\x1bc\t");
    assert_eq!(cursor(&parser), (0, 8));
}

/// While insert mode is set, a printed character moves the rest of its row right.
#[test]
fn insert_mode_shifts_the_row() {
    let mut parser = parser(8, 3);
    parser.advance("abcdef\x1b[1;3H\x1b[4hXY界".as_bytes());
    assert_eq!(row_text(&parser, 0), "abXY界 cd");
    parser.advance(b"\x1b[4l\x1b[1;1HZ");
    assert_eq!(row_text(&parser, 0), "ZbXY界 cd");
}

/// A pending wrap is taken before the insertion, so the character opens room on the row it is
/// written to; a combining mark opens none.
#[test]
fn insert_mode_wraps_before_it_inserts() {
    let mut parser = parser(4, 3);
    parser.advance("\r\nxy\x1b[H1234\x1b[4hQe\u{301}".as_bytes());
    assert_eq!(row_text(&parser, 0), "1234");
    assert_eq!(row_text(&parser, 1), "Qexy");
    assert_eq!(parser.grid().row(1)[1].extras(), Some("\u{301}"));
}

/// Leaving insert mode returns text to the bulk path.
#[test]
fn text_is_written_in_bulk_after_insert_mode() {
    let mut parser = parser(80, 2);
    parser.advance(b"\x1b[4hroom\x1b[4l");
    SCALAR_GRAPHICS.set(0);
    parser.advance(b"plain words that are printed");
    assert_eq!(SCALAR_GRAPHICS.get(), 0);
}

/// In origin mode CUP, HVP and VPA count from the top margin and stop at the bottom one, setting
/// or resetting the mode homes the cursor, and the position report counts the same way.
#[test]
fn origin_mode_addresses_the_scroll_region() {
    let mut parser = parser(10, 8);
    parser.advance(b"\x1b[3;6r\x1b[8;4H\x1b[?6h");
    assert_eq!(cursor(&parser), (2, 0));
    for (sequence, position) in [
        ("\x1b[2;3H", (3, 2)),
        ("\x1b[99;1H", (5, 0)),
        ("\x1b[1;2f", (2, 1)),
        ("\x1b[3d", (4, 1)),
        ("\x1b[99d", (5, 1)),
        ("\x1b[H", (2, 0)),
    ] {
        parser.advance(sequence.as_bytes());
        assert_eq!(cursor(&parser), position, "{sequence:?}");
    }
    assert_eq!(reply_to(&mut parser, b"\x1b[2;4H\x1b[6n"), b"\x1b[2;4R");
    parser.advance(b"\x1b[4;7r");
    assert_eq!(cursor(&parser), (3, 0), "new margins home the cursor to the new top");
    parser.advance(b"\x1b[?6l");
    assert_eq!(cursor(&parser), (0, 0));
    parser.advance(b"\x1b[8;4H");
    assert_eq!(cursor(&parser), (7, 3));
}

/// DECSC saves origin mode, and DECRC restores it with a position kept inside the region.
#[test]
fn the_saved_cursor_carries_origin_mode() {
    let mut parser = parser(10, 8);
    parser.advance(b"\x1b[3;6r\x1b[?6h\x1b[3;3H\x1b7\x1b[?6l\x1b8");
    assert_eq!(cursor(&parser), (4, 2));
    assert_eq!(reply_to(&mut parser, b"\x1b[?6$p"), b"\x1b[?6;1$y");
    parser.advance(b"\x1b[1;2r\x1b8");
    assert_eq!(cursor(&parser), (1, 2), "a saved row below the region ends on its last row");
}

/// DECRQM reports origin mode and, without the `?`, the two ANSI modes the parser stores.
#[test]
fn mode_queries_report_origin_insert_and_newline() {
    let mut parser = parser(10, 3);
    for (mode, set, reset) in [("?6", "?6h", "?6l"), ("4", "4h", "4l"), ("20", "20h", "20l")] {
        let query = format!("\x1b[{mode}$p");
        for (change, state) in [("m", 2), (set, 1), (reset, 2)] {
            parser.advance(format!("\x1b[{change}").as_bytes());
            assert_eq!(
                reply_to(&mut parser, query.as_bytes()),
                format!("\x1b[{mode};{state}$y").as_bytes(),
                "{mode} after {change}"
            );
        }
    }
    assert_eq!(reply_to(&mut parser, b"\x1b[2$p"), b"\x1b[2;0$y", "an unknown mode");
    assert_eq!(reply_to(&mut parser, b"\x1b[4;20$p"), b"", "two modes at once");
}

/// DECSTR resets modes, margins, attributes and character sets, but keeps the text, the cursor's
/// place, tab stops, the screen and the modes a soft reset does not own.
#[test]
fn soft_reset_restores_modes_and_keeps_the_screen() {
    let mut parser = parser(10, 6);
    parser.advance(b"\x1b[?2004h\x1b[?1049h\x1b[5G\x1bH\x1b[2;4r\x1b[?6h\x1b[4h\x1b[?7l\x1b[?1h");
    parser.advance(b"\x1b=\x1b[1;31m\x1b(0\x1b[?25l\x1b[2;2Hq\x1b7");
    let events = parser.advance(b"\x1b[!p");
    assert!(events.iter().any(|event| matches!(event, VtEvent::CursorVisibility(true))));
    assert_eq!(cursor(&parser), (2, 2), "the cursor stays");
    assert!(parser.grid().is_alt() && parser.bracketed_paste_enabled());
    assert!(parser.grid().autowrap());
    assert!(!parser.application_cursor_keys() && !parser.keyboard_modes().application_keypad());
    parser.advance(b"q\x1b[3Gx");
    let cell = &parser.grid().row(2)[2];
    assert_eq!((cell.ch, cell.fg, cell.flags), ('x', Color::Default, CellFlags::empty()));
    assert_eq!(row_text(&parser, 2), " ─x       ", "insert mode and graphics are off");
    parser.advance(b"\r\t");
    assert_eq!(cursor(&parser), (2, 4), "tab stops stay");
    parser.advance(b"\x1b[6;1H\n");
    assert_eq!(row_text(&parser, 1), " ─x       ", "the whole screen scrolls again");
    parser.advance(b"\x1b8");
    assert_eq!(cursor(&parser), (0, 0), "the saved cursor is home");
}

/// RIS also ends insert and origin mode.
#[test]
fn ris_ends_insert_and_origin_mode() {
    let mut parser = parser(10, 6);
    parser.advance(b"\x1b[2;4r\x1b[?6h\x1b[4h\x1bc");
    assert_eq!(reply_to(&mut parser, b"\x1b[?6$p"), b"\x1b[?6;2$y");
    assert_eq!(reply_to(&mut parser, b"\x1b[4$p"), b"\x1b[4;2$y");
}
