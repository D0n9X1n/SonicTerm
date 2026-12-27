//! Printable ASCII runs longer than the row they start on.
use super::*;
use crate::vt::{vt_test_support::*, Parser};

fn parser(cols: u16, rows: u16, history: usize) -> Parser {
    let mut grid = Grid::new(cols, rows);
    grid.set_scrollback_limit(history);
    Parser::new_with_staging_pool(grid, None, CaptureStagingPool::new())
}

/// A run that wraps is written row by row, with no character alone. Under margins only the scalar
/// writer knows which rows a wrap scrolls, so there the first character of each row is.
#[test]
fn wrapped_runs_print_no_character_alone_without_margins() {
    for (length, wraps) in [(80, 0), (81, 1), (160, 1), (161, 2), (4096, 51)] {
        for (margins, single_writes) in [("", 0), ("\x1b[1;20r", wraps)] {
            let mut parser = parser(80, 24, 100);
            parser.advance(margins.as_bytes());
            SCALAR_GRAPHICS.set(0);
            parser.advance(&vec![b'x'; length]);
            assert_eq!(SCALAR_GRAPHICS.get(), single_writes, "{length} bytes, margins {margins:?}");
        }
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
    assert_eq!(SCALAR_GRAPHICS.get(), 80, "only the refusing row");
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
            let context = format!("round {round} step {step} cols {cols}");
            assert_same_output(&runs, &single, &context);
            assert_same_row_stamps(&runs, &single, &context);
        }
    }
}
