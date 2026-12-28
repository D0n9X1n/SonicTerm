//! DEC special graphics: what `ESC ( 0`, `ESC ) 0`, SO and SI make printed letters look like.
use crate::vt::{vt_performer::SCALAR_GRAPHICS, vt_test_support::*, CaptureStagingPool, Parser};
use sonicterm_grid::grid::Grid;

fn parser(cols: u16) -> Parser {
    Parser::new_with_staging_pool(Grid::new(cols, 3), None, CaptureStagingPool::new())
}

/// The box `dialog` draws arrives as letters in G0, and `ESC ( B` ends it.
#[test]
fn letters_in_the_g0_graphics_set_draw_a_box() {
    let mut parser = parser(8);
    parser.advance(b"\x1b(0lqqk\x1b(Blqqk");
    assert_eq!(row_text(&parser, 0), "┌──┐lqqk");
}

/// Every byte from 0x60 to 0x7e has its glyph; the bytes before them print as they are.
#[test]
fn the_whole_graphics_range_is_mapped() {
    let mut parser = parser(40);
    parser.advance(b"\x1b(0_Z");
    parser.advance(&(0x60..=0x7e).collect::<Vec<u8>>());
    assert_eq!(row_text(&parser, 0).trim_end(), "_Z◆▒␉␌␍␊°±␤␋┘┐┌└┼⎺⎻─⎼⎽├┤┴┬│≤≥π≠£·");
}

/// SO selects G1 and SI selects G0 again; a set designated to the other slot shows only then.
#[test]
fn shift_out_and_shift_in_select_the_set() {
    let mut parser = parser(8);
    parser.advance(b"\x1b)0q\x0eq\x0fq");
    assert_eq!(row_text(&parser, 0), "q─q     ");
}

/// A designation of G2 or G3, or one with a second intermediate, changes neither slot.
#[test]
fn other_designations_change_nothing() {
    let mut parser = parser(8);
    parser.advance(b"\x1b*0q\x1b+0q\x1b(%0q\x1b(0q\x1b(Aq");
    assert_eq!(row_text(&parser, 0), "qqq─q   ");
}

/// UTF-8 text prints unchanged beside mapped letters, and REP repeats the glyph, not the letter.
#[test]
fn text_and_repeat_work_while_graphics_are_active() {
    let mut parser = parser(8);
    parser.advance("\x1b(0éq\x1b[2b界".as_bytes());
    assert_eq!(row_text(&parser, 0), "é───界   ");
}

/// DECSC saves both sets and the shift state, DECRC restores them, and RIS returns to ASCII.
#[test]
fn the_sets_are_saved_with_the_cursor_and_reset_by_ris() {
    let mut parser = parser(8);
    parser.advance(b"\x1b)0\x0e\x1b7\x0f\x1b)B\x1b8q");
    assert_eq!(row_text(&parser, 0), "─       ");
    parser.advance(b"\x1bcq\x0eq");
    assert_eq!(row_text(&parser, 0), "qq      ");
}

/// ASCII text stays on the bulk path when no graphics set is in use, also when one is only
/// designated to the slot that is not selected.
#[test]
fn ascii_text_is_written_in_bulk_without_an_active_graphics_set() {
    let mut parser = parser(80);
    for setup in ["", "\x1b)0", "\x1b(0\x1b(B", "\x0e\x1b)B"] {
        parser.advance(setup.as_bytes());
        SCALAR_GRAPHICS.set(0);
        parser.advance(b"plain words that are printed\r");
        assert_eq!(SCALAR_GRAPHICS.get(), 0, "{setup:?}");
    }
}
