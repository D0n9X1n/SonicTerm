//! Overline (SGR 53), concealed text (SGR 8) and reverse video (DECSCNM).
use super::*;
use sonicterm_types::ColorOverrides;

fn flags_after(parser: &mut Parser, output: &[u8]) -> CellFlags {
    parser.advance(b"\r");
    parser.advance(output);
    parser.advance(b"x");
    parser.grid().row(parser.grid().cursor.row)[0].flags
}

/// SGR 53 sets the overline and 55 or a reset ends it, beside every other attribute; the state is
/// reported by DECRQSS and a character of concealed text is kept for selection and copy.
#[test]
fn sgr_53_and_55_set_and_reset_the_overline() {
    let mut parser = Parser::new(Grid::new(8, 2));
    assert_eq!(flags_after(&mut parser, b"\x1b[53m"), CellFlags::OVERLINE);
    let both = CellFlags::OVERLINE | CellFlags::UNDERLINE;
    assert_eq!(flags_after(&mut parser, b"\x1b[4m"), both);
    assert_eq!(flags_after(&mut parser, b"\x1b[55m"), CellFlags::UNDERLINE);
    assert_eq!(flags_after(&mut parser, b"\x1b[53;24m"), CellFlags::OVERLINE);
    assert_eq!(parser.advance_with_replies(b"\x1bP$qm\x1b\\").2, b"\x1bP1$r0;53m\x1b\\");
    assert_eq!(flags_after(&mut parser, b"\x1b[0m"), CellFlags::empty());
    assert_eq!(flags_after(&mut parser, b"\x1b[8m"), CellFlags::HIDDEN);
    assert_eq!(parser.grid().row(0)[0].ch, 'x');
}

/// Cells an erase or a scroll exposes keep the colors but no line, as for an underline.
#[test]
fn erased_cells_have_no_overline() {
    let mut parser = Parser::new(Grid::new(8, 2));
    for (output, row) in [("\x1b[53;41mx\x1b[K", 0), ("\n\n", 1)] {
        parser.advance(output.as_bytes());
        let cell = &parser.grid().row(row)[5];
        assert_eq!((cell.bg, cell.flags), (Color::Indexed(1), CellFlags::empty()), "row {row}");
    }
}

fn reversed(parser: &Parser) -> bool {
    parser.color_overrides().is_some_and(ColorOverrides::reversed)
}

/// `CSI ? 5 h` hands the renderer swapped default colors with a new generation, so every cached row
/// repaints; a repeated request changes nothing, and `CSI ? 5 l` ends it with another generation.
#[test]
fn reverse_video_reaches_the_renderer_once_per_change() {
    let mut parser = Parser::new(Grid::new(8, 2));
    parser.set_theme_bg(1, 2, 3);
    assert!(parser.color_overrides().is_none());
    parser.advance(b"\x1b[?5h");
    assert!(reversed(&parser));
    let flashed = parser.color_overrides().unwrap().generation();
    assert_ne!(flashed, 0);
    parser.advance(b"\x1b[?5h");
    assert_eq!(parser.color_overrides().unwrap().generation(), flashed);
    assert_eq!(
        parser.advance_with_replies(b"\x1b]11;?\x07").2,
        b"\x1b]11;rgb:0101/0202/0303\x07",
        "the background color itself is unchanged"
    );
    parser.advance(b"\x1b[?5l");
    assert!(parser.color_overrides().is_none(), "the pane draws with its theme alone again");
    assert_ne!(parser.grid_and_color_overrides().1.unwrap().generation(), flashed);
}

/// DECRQM reports reverse video, and both resets end it, so no program can leave a pane inverted.
#[test]
fn reverse_video_is_reported_and_reset() {
    let mut parser = Parser::new(Grid::new(8, 2));
    let state = |parser: &mut Parser| parser.advance_with_replies(b"\x1b[?5$p").2;
    assert_eq!(state(&mut parser), b"\x1b[?5;2$y");
    for reset in ["\x1bc", "\x1b[!p"] {
        parser.advance(b"\x1b[?5h");
        assert_eq!(state(&mut parser), b"\x1b[?5;1$y");
        parser.advance(reset.as_bytes());
        assert_eq!(state(&mut parser), b"\x1b[?5;2$y", "{reset:?}");
        assert!(!reversed(&parser));
    }
}
