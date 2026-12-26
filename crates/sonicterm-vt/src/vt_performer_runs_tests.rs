//! Printable ASCII runs longer than the row they start on.
use super::*;
use crate::vt::Parser;

fn parser(cols: u16, rows: u16, history: usize) -> Parser {
    let mut grid = Grid::new(cols, rows);
    grid.set_scrollback_limit(history);
    Parser::new_with_staging_pool(grid, None, CaptureStagingPool::new())
}

/// Every effect of a run a caller can observe, at the grid and in the parser.
fn assert_same(actual: &Parser, expected: &Parser, context: &str) {
    assert_eq!(
        actual.performer.last_printed_char, expected.performer.last_printed_char,
        "{context}: the character REP repeats"
    );
    assert_eq!(actual.output_tap_since(0), expected.output_tap_since(0), "{context}: tap");
    let linked = |cell: &Cell| cell.hyperlink().is_some();
    let (actual, expected) = (actual.grid(), expected.grid());
    assert_eq!(actual.cursor, expected.cursor, "{context}: cursor");
    assert_eq!(actual.pending_wrap(), expected.pending_wrap(), "{context}: pending wrap");
    assert_eq!(actual.revision(), expected.revision(), "{context}: revision");
    assert_eq!(actual.content_seq(), expected.content_seq(), "{context}: content sequence");
    assert_eq!(actual.dirty_generation(), expected.dirty_generation(), "{context}: dirty stamps");
    assert!(actual.dirty_rows().eq(expected.dirty_rows()), "{context}: dirty rows");
    assert_eq!(actual.lines_scrolled(), expected.lines_scrolled(), "{context}: scrolls");
    assert_eq!(actual.scrollback_len(), expected.scrollback_len(), "{context}: history rows");
    for row in 0..actual.scrollback_len() as u64 + u64::from(actual.rows) {
        let mut line = actual.row_at_abs(row).unwrap().clone();
        let reference = expected.row_at_abs(row).unwrap();
        for (cell, other) in line.iter_mut().zip(reference.iter()) {
            // Each parser numbers its links itself, so take the reference's number for a cell
            // linked in both before comparing whole cells.
            assert_eq!(linked(cell), linked(other), "{context}: link in row {row}");
            if linked(cell) {
                cell.set_hyperlink(other.hyperlink());
            }
        }
        // Line equality covers every cell, its flags and the incoming soft-wrap mark.
        assert_eq!(&line, reference, "{context}: row {row}");
        assert_eq!(
            actual.row_content_seq_at_abs(row),
            expected.row_content_seq_at_abs(row),
            "{context}: stamp of row {row}"
        );
    }
}

/// A run that wraps is written row by row: only the character that starts each new row is printed
/// alone. One that fits needs no single write, and one byte past the margin needs one.
#[test]
fn wrapped_runs_print_one_character_per_wrap() {
    for (length, single_writes) in [(80, 0), (81, 1), (160, 1), (161, 2), (4096, 51)] {
        let mut parser = parser(80, 24, 100);
        SCALAR_GRAPHICS.set(0);
        parser.advance(&vec![b'x'; length]);
        assert_eq!(SCALAR_GRAPHICS.get(), single_writes, "{length} bytes at 80 columns");
    }
}

/// A row that refuses the bulk write (here a wide pair) is asked once: its own columns are
/// printed one by one, and the rows after it are written whole again.
#[test]
fn a_refusing_row_does_not_slow_the_rows_after_it() {
    let mut parser = parser(80, 24, 100);
    parser.advance("\x1b[1;40H界\x1b[1;1H".as_bytes());
    SCALAR_GRAPHICS.set(0);
    parser.advance(&[b'x'; 800]);
    assert_eq!(SCALAR_GRAPHICS.get(), 80 + 9, "one refusing row, then nine wraps");
}

/// Whatever is on screen and whatever modes are set, a run written in pieces of any size leaves
/// exactly what printing its bytes one at a time leaves.
#[test]
fn runs_split_anywhere_equal_byte_by_byte_printing() {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut pick = |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % bound as u64) as usize
    };
    // Wide cells, styles, links, margins, autowrap off, a prompt's typed input, REP, erases, an
    // insertion, history-packing scrolls and the alternate screen, between the printed runs.
    let controls = [
        "界é",
        "\x1b[31;44m",
        "\x1b[m",
        "\x1b[4:3m",
        "\x1b]8;;https://example.com/\x07",
        "\x1b]8;;\x07",
        "\x1b[2;3r",
        "\x1b[r",
        "\x1b[?7l",
        "\x1b[?7h",
        "\x1b]133;A\x07$ \x1b]133;B\x07",
        "\x1b]133;C\x07",
        "\x1b[5b",
        "\x1b[K",
        "\x1b[2J",
        "\x1b[3@",
        "\x1b[4;1H",
        "\x1b[2;4H",
        "\r\n",
        "\x1b[2S",
        "\x1b[?1049h",
        "\x1b[?1049l",
        "\r",
        "\u{301}",
    ];
    for round in 0..400 {
        let cols = [1, 2, 3, 7, 20, 81][pick(6)];
        let history = [0, 3, 50][pick(3)];
        let mut runs = parser(cols, 4, history);
        let mut single = parser(cols, 4, history);
        let _runs_tap = runs.arm_output_tap();
        let _single_tap = single.arm_output_tap();
        for step in 0..12 {
            let mut input = Vec::new();
            if pick(3) > 0 {
                input.extend_from_slice(controls[pick(controls.len())].as_bytes());
            }
            let length = pick(usize::from(cols) * 6 + 2);
            input.extend((0..length).map(|_| b' ' + pick(95) as u8));
            for &byte in &input {
                single.advance(&[byte]);
            }
            let mut rest = input.as_slice();
            while !rest.is_empty() {
                let (piece, after) = rest.split_at(1 + pick(rest.len()));
                runs.advance(piece);
                rest = after;
            }
            assert_same(&runs, &single, &format!("round {round} step {step} cols {cols}"));
        }
    }
}
