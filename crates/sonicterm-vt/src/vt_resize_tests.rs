//! Pins `Parser::resize`: when the window loses rows, rows above the cursor scroll into history so
//! the newest output and the cursor's row stay visible, with or without a shell's prompt marks;
//! nothing is blanked; and the alternate screen is cut at the bottom. A new width wraps the output
//! again and leaves the prompt a shell edits to that shell.

use super::*;

/// OSC 133 `body`, terminated by BEL.
fn mark(body: &str) -> String {
    format!("\x1b]133;{body}\x07")
}

/// A 20x10 parser with output `o0`..`o4` on rows 0-4, a prompt (A with `options`) on row 5 and
/// input on rows 5-8, the cursor at the end of row 8 (`ln3`).
fn prompt_with_input(options: &str) -> Parser {
    let mut parser = Parser::new(Grid::new(20, 10));
    let a_mark = if options.is_empty() { mark("A") } else { mark(&format!("A;{options}")) };
    let text =
        format!("o0\r\no1\r\no2\r\no3\r\no4\r\n{a_mark}$ {}ln0\r\nln1\r\nln2\r\nln3", mark("B"));
    parser.advance(text.as_bytes());
    parser
}

/// Every retained row's text, history then screen, trailing blanks trimmed.
fn all_rows(parser: &Parser) -> Vec<String> {
    let grid = parser.grid();
    let count = grid.scrollback_len() as u64 + u64::from(grid.rows);
    (0..count)
        .map(|abs| {
            let row = grid.row_at_abs(abs).expect("retained row");
            row.iter().map(|cell| cell.ch).collect::<String>().trim_end().to_owned()
        })
        .collect()
}

/// The cursor as `(row, col)`.
fn cursor(parser: &Parser) -> (u16, u16) {
    (parser.grid().cursor.row, parser.grid().cursor.col)
}

#[test]
fn cursor_mid_multiline_input_keeps_the_input_below_it() {
    // The cursor on the second of four input rows: just enough rows above it scroll into history
    // that the input rows below it stay too.
    let mut parser = prompt_with_input("");
    parser.advance(b"\x1b[7;4H");
    assert_eq!(cursor(&parser), (6, 3));
    parser.resize(20, 5);
    assert_eq!(parser.grid().scrollback_len(), 4);
    assert_eq!(cursor(&parser), (2, 3));
    assert_eq!(crate::vt::vt_test_support::row_text(&parser, 2).trim_end(), "ln1");
    assert_eq!(all_rows(&parser), ["o0", "o1", "o2", "o3", "o4", "$ ln0", "ln1", "ln2", "ln3"]);
}

#[test]
fn height_smaller_than_prompt_keeps_cursor_row() {
    // A one-row window still shows the cursor's row; the prompt's start goes to history.
    let mut parser = prompt_with_input("redraw=last");
    parser.resize(20, 1);
    assert_eq!(parser.grid().scrollback_len(), 8);
    assert_eq!(cursor(&parser), (0, 3));
    assert_eq!(crate::vt::vt_test_support::row_text(&parser, 0).trim_end(), "ln3");
    assert_eq!(parser.grid().prompts().last().and_then(|region| region.start_row), Some(5));
}

#[test]
fn no_cell_ever_blanked() {
    // Every row up to the cursor survives in order, in history or on screen, for each redraw
    // value; nothing is erased to make room.
    for options in ["", "redraw=0", "redraw=1", "redraw=last"] {
        let mut parser = prompt_with_input(options);
        let before = all_rows(&parser);
        parser.resize(20, 3);
        assert_eq!(all_rows(&parser), before[..9].to_vec(), "{options:?}");
    }
}

#[test]
fn rows_above_go_to_scrollback_in_order() {
    // Earlier history stays first, then the scrolled rows in screen order.
    let mut parser = Parser::new(Grid::new(20, 10));
    let output: String = (0..12).map(|line| format!("o{line}\r\n")).collect();
    parser.advance(format!("{output}{}$ ", mark("A")).as_bytes());
    assert_eq!((parser.grid().scrollback_len(), cursor(&parser)), (3, (9, 2)));
    parser.resize(20, 4);
    assert_eq!(parser.grid().scrollback_len(), 9);
    let expected: Vec<String> =
        (0..12).map(|line| format!("o{line}")).chain(["$".to_owned()]).collect();
    assert_eq!(all_rows(&parser), expected);
    assert_eq!(cursor(&parser), (3, 2));
}

#[test]
fn no_scrollback_rows_above_discarded_cursor_row_kept() {
    // With scrollback off the scrolled rows are discarded, as the scroll path recycles them, and
    // the cursor's row is still kept; the semantic anchor moves up with its row.
    let mut parser = Parser::new(Grid::new(20, 10));
    parser.grid_mut().set_scrollback_limit(0);
    parser.advance(format!("o0\r\no1\r\no2\r\no3\r\no4\r\no5\r\n{}$ ab", mark("A")).as_bytes());
    assert_eq!(cursor(&parser), (6, 4));
    parser.resize(20, 3);
    assert_eq!(parser.grid().scrollback_len(), 0);
    assert_eq!(all_rows(&parser), ["o4", "o5", "$ ab"]);
    assert_eq!(cursor(&parser), (2, 4));
    assert_eq!(parser.grid().semantic().anchor, Some(2));
}

#[test]
fn output_and_shells_without_marks_keep_their_newest_rows() {
    // A running command and a shell that sends no marks lose nothing either.
    let mut output = prompt_with_input("");
    output.advance(mark("C").as_bytes());
    let mut unmarked = Parser::new(Grid::new(20, 10));
    unmarked.advance(b"o0\r\no1\r\no2\r\no3\r\no4\r\n$ ln0\r\nln1\r\nln2\r\nln3");
    for (label, mut parser) in [("output", output), ("no marks", unmarked)] {
        parser.resize(20, 5);
        let rows = all_rows(&parser);
        assert_eq!(rows[..4], ["o0", "o1", "o2", "o3"], "{label}");
        assert_eq!(rows[4..], ["o4", "$ ln0", "ln1", "ln2", "ln3"], "{label}");
        assert_eq!(cursor(&parser), (4, 3), "{label}");
    }
}

#[test]
fn a_resize_that_cuts_no_text_moves_nothing() {
    // An unchanged or higher screen, a request the bounds raise to the current height, and the
    // alternate screen, whose program draws again, scroll nothing.
    for rows in [10, 12] {
        let mut parser = prompt_with_input("");
        parser.resize(20, rows);
        assert_eq!(parser.grid().scrollback_len(), 0, "{rows}");
    }
    let mut alt = Parser::new(Grid::new(20, 10));
    alt.advance(format!("\x1b[?1049h\x1b[9;1H{}$ ", mark("A")).as_bytes());
    alt.resize(20, 5);
    assert_eq!((alt.grid().scrollback_len(), cursor(&alt)), (0, (4, 2)));
    let mut one_row = Parser::new(Grid::new(20, 1));
    one_row.advance(format!("{}$ ", mark("A")).as_bytes());
    one_row.resize(20, 0);
    assert_eq!((one_row.grid().scrollback_len(), cursor(&one_row)), (0, (0, 2)));
}

#[test]
fn a_saved_cursor_moves_with_its_row() {
    // DECSC on the primary screen and the save `?1049h` makes name a row of text. When rows scroll
    // into history, the restore still finds that row; a row that left the screen gives the top one.
    let mut parser = Parser::new(Grid::new(20, 6));
    parser.advance(b"o0\r\no1\r\no2\r\no3\r\no4\r\n$ \x1b[?1049hfull screen");
    parser.resize(20, 3);
    parser.advance(b"\x1b[?1049l");
    assert_eq!(cursor(&parser), (2, 2));
    parser.advance(b"\x1b[2;2H\x1b7\x1b[3;3H");
    parser.resize(20, 2);
    parser.advance(b"\x1b8");
    assert_eq!(crate::vt::vt_test_support::row_text(&parser, 0).trim_end(), "o4");
    assert_eq!(cursor(&parser), (0, 1));
    parser.advance(b"\x1b[2;1H");
    parser.resize(20, 1);
    parser.advance(b"\x1b8");
    assert_eq!(cursor(&parser), (0, 1));
}

#[test]
fn a_saved_cursor_moves_with_its_text_when_lines_wrap_again() {
    // `?1049` saves the cursor on the primary screen, whose lines wrap again while a full-screen
    // program runs. The restore must find the same place in the text.
    let sizes = [(5, 6), (30, 6), (4, 3), (12, 6)];
    for count in 1..=sizes.len() {
        let mut parser = Parser::new(Grid::new(12, 6));
        parser.advance(b"0123456789AB\r\nlong output\r\n$ vi\x1b[?1049hfull screen");
        for (cols, rows) in &sizes[..count] {
            parser.resize(*cols, *rows);
        }
        let (cols, rows) = sizes[count - 1];
        let mut shown = Parser::new(Grid::new(cols, rows));
        shown.advance(b"0123456789AB\r\nlong output\r\n$ vi!");
        parser.advance(b"\x1b[?1049l!");
        assert_eq!(all_rows(&parser), all_rows(&shown), "{cols}x{rows}");
    }
}

#[test]
fn output_wraps_again_and_a_marked_prompt_does_not() {
    // A shell that marks its input draws it again after the size change, from the row it was on.
    let mut parser = Parser::new(Grid::new(10, 5));
    let prompt = format!("{}$ {}", mark("A"), mark("B"));
    parser.advance(format!("0123456789ABC\r\n{prompt}echo 12345").as_bytes());
    assert_eq!(all_rows(&parser), ["0123456789", "ABC", "$ echo 123", "45", ""]);
    parser.resize(6, 5);
    assert_eq!(all_rows(&parser), ["012345", "6789AB", "C", "$ echo", "45"]);
    assert_eq!(cursor(&parser), (4, 2));
    // Without the marks the whole line wraps.
    let mut plain = Parser::new(Grid::new(10, 5));
    plain.advance(b"0123456789ABC\r\n$ echo 12345");
    plain.resize(6, 5);
    assert_eq!(all_rows(&plain), ["012345", "6789AB", "C", "$ echo", " 12345", ""]);
}

#[test]
fn a_prompt_row_keeps_its_name_when_its_first_character_is_cut() {
    // The row a prompt starts on, the screen's first row and the row of a saved cursor are rows, not
    // characters. A clip that cuts a wide character in half still leaves the row, whatever was on it.
    for above in ["", "aaaaaaaaaaaaaaaaaaaa\r\n"] {
        for lead in 0..8 {
            for cols in 1..=16 {
                let mut parser = Parser::new(Grid::new(16, 6));
                let text = format!("{}\u{4e2d}\u{6587}", "p".repeat(lead));
                parser.advance(format!("{above}{}{text} {}", mark("A"), mark("B")).as_bytes());
                // Save the cursor on the first half of the wide character, then go on below it.
                let row = cursor(&parser).0 + 1;
                parser.advance(format!("\x1b[{row};{}H\x1b7\x1b[{row};1H", lead + 1).as_bytes());
                parser.resize(cols, 6);
                let context = format!("{above:?}, {lead} columns before, {cols} columns");
                let grid = parser.grid();
                let start = grid.prompts().last().and_then(|prompt| prompt.start_row);
                let start = start.unwrap_or_else(|| panic!("{context}: the prompt lost its row"));
                assert_eq!(grid.semantic().anchor, Some(start), "{context}");
                let first = grid.row_at_abs(start).unwrap().get(0).unwrap().ch;
                let expected =
                    if lead > 0 { 'p' } else { ['\u{4e2d}', ' '][usize::from(cols == 1)] };
                assert_eq!(first, expected, "{context}");
                parser.advance(b"\x1b8");
                let at = parser.grid().scrollback_len() as u64 + u64::from(cursor(&parser).0);
                assert_eq!(at, start, "{context}: the saved cursor's row");
                assert_eq!(cursor(&parser).1, (lead as u16).min(cols - 1), "{context}");
            }
        }
    }
}

#[test]
fn random_sizes_never_break_what_the_screen_holds() {
    // Any program can print this and any drag can ask for these sizes, on both kinds of host.
    const PIECES: [&str; 20] = [
        "\u{4e2d}",
        "\u{6587}\u{5b57}",
        "text",
        "a longer piece of text ",
        "\r\n",
        "\r\n",
        "\n",
        "\t",
        "e\u{301}",
        "\x1b]133;A\x07",
        "\x1b]133;B\x07",
        "\x1b]133;C\x07",
        "\x1b]133;D;0\x07",
        "\x1b7",
        "\x1b8",
        "\x1b[H",
        "\x1b[2;3H",
        "\x1b[?1049h",
        "\x1b[?1049l",
        "\x1b[J",
    ];
    for seed in 1..=600u64 {
        let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut below = |limit: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as usize % limit
        };
        let mut parser = Parser::new(Grid::new(below(20) as u16 + 1, below(7) as u16 + 1));
        parser.grid_mut().set_scrollback_limit([0, 3, 200][below(3)]);
        for _ in 0..below(12) + 2 {
            for _ in 0..below(30) {
                parser.advance(PIECES[below(PIECES.len())].as_bytes());
            }
            let (cols, rows) = (below(20) as u16 + 1, below(7) as u16 + 1);
            let host = [ResizeHost::Pty, ResizeHost::Console][below(2)];
            let primary = parser.grid().primary_screen();
            let evicted = parser.grid().scrollback_evicted();
            let rows_held = primary.scrollback_len() + usize::from(parser.grid().rows);
            let mut anchors = [0; 6].map(|_| {
                let (row, col) = (below(rows_held) as u64, below(22) as u16);
                [
                    CellAnchor::cell(row, col),
                    CellAnchor::after(Some(row), col),
                    CellAnchor::row(Some(row)),
                ][below(3)]
            });
            parser.resize_for(host, cols, rows, &mut anchors);
            let grid = parser.grid();
            assert_eq!((grid.cols, grid.rows), (cols, rows), "seed {seed}");
            assert!(grid.cursor.row < rows && grid.cursor.col <= cols, "seed {seed}");
            let primary = grid.primary_screen();
            // Anchors still count the rows that the resize itself gave up.
            let gone = grid.scrollback_evicted() - evicted;
            let last = gone + primary.scrollback_len() as u64 + u64::from(rows);
            for row in anchors.iter().filter_map(|anchor| anchor.row) {
                assert!(row < last, "seed {seed}: row {row} of {last}");
            }
            for row in 0..rows {
                assert_eq!(grid.row(row).len(), usize::from(cols), "seed {seed}");
            }
        }
    }
}
