use super::*;
use crate::vt::vt_test_support::assert_same_output;

/// A small generator, so every failure can be repeated from its seed.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % limit
    }

    fn pick<'item>(&mut self, items: &[&'item str]) -> &'item str {
        items[self.below(items.len())]
    }
}

fn parser(columns: u16, rows: u16, history: usize) -> Parser {
    let mut parser =
        Parser::new_with_staging_pool(Grid::new(columns, rows), None, CaptureStagingPool::new());
    parser.grid_mut().set_scrollback_limit(history);
    parser
}

/// Feed `stream` whole to one parser and byte by byte to another, which can never look ahead, and
/// compare everything a caller can see. Returns how many bytes the first one did not write.
fn check(columns: u16, rows: u16, history: usize, stream: &str, context: &str) -> usize {
    let mut whole = parser(columns, rows, history);
    let mut cut = parser(columns, rows, history);
    whole.advance(stream.as_bytes());
    for byte in stream.as_bytes() {
        cut.advance(std::slice::from_ref(byte));
    }
    assert_eq!(cut.performer.unseen_bytes, 0, "{context}: one byte is no screen");
    assert_same_output(&whole, &cut, context);
    let (grid, reference) = (whole.grid(), cut.grid());
    assert_eq!(grid.scrollback_evicted(), reference.scrollback_evicted(), "{context}: evicted");
    whole.performer.unseen_bytes
}

fn lines(count: usize) -> String {
    (0..count).map(|number| format!("line {number}\r\n")).collect()
}

/// Plain lines that history keeps are stored without the screen, whatever the depth of history.
#[test]
fn a_flood_of_lines_reaches_history_unwritten() {
    for history in [1, 7, 40, 10_000] {
        let taken = check(20, 6, history, &lines(300), &format!("history {history}"));
        assert!(taken > 2_500, "{taken} bytes with history {history}");
    }
}

/// Without history, on the alternate screen or in a region, text that scrolls away leaves nothing.
#[test]
fn a_flood_that_no_history_keeps_is_skipped() {
    let cases = [
        ("no history", 0, ""),
        ("alternate screen", 50, "\x1b[?1049h"),
        ("region", 50, "top\r\n\x1b[2;4r\x1b[4;1H"),
        ("region without history", 0, "\x1b[3;6r\x1b[6;1H"),
    ];
    for (context, history, setup) in cases {
        let taken = check(20, 6, history, &format!("{setup}{}after", lines(300)), context);
        assert!(taken > 2_500, "{taken} bytes: {context}");
    }
}

/// Lines longer than the screen, tabs, wide characters, marks and bare line feeds end up in the same
/// columns and rows as when each is written.
#[test]
fn lines_of_every_kind_end_where_the_writer_puts_them() {
    let kinds = [
        "y\r\n",
        "\r\n",
        "exactly twenty chars\r\n",
        "a line that is longer than one row of the screen, and than two of them\r\n",
        "xxxxxxxxxxxxxxxxxxxx\r\n",
        "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\r\n",
        "one\ttab\r\n",
        "\t\t\tthree tabs past the end\r\n",
        "trailing blanks     \r\n",
        "\u{4e2d}\u{6587} and more\r\n",
        "\u{4e2d}\u{6587}\u{4e2d}\u{6587}\u{4e2d}\u{6587}\u{4e2d}\u{6587}\u{4e2d}\u{6587}\u{4e2d}\u{6587}\r\n",
        "odd \u{4e2d}\u{6587}\u{4e2d}\u{6587}\u{4e2d}\u{6587}\u{4e2d}\u{6587}\u{4e2d}\u{6587}\r\n",
        "caf\u{65}\u{301} \u{1f600}\r\n",
        "no return\n",
        "two returns\r\r\n",
        "\r\r\r\n",
        "back\rover\r\n",
        "\u{17d8} is three columns\r\n",
        "next\u{85}line\r\n",
    ];
    for setup in ["", "\x1b[?1049h", "\x1b[2;5r\x1b[5;1H", "\x1b[?2027h", "\x1b[3g", "\x1b[?7l"] {
        for (index, kind) in kinds.iter().enumerate() {
            for columns in [2, 3, 19, 20, 21] {
                let stream = format!("{setup}{}{}", kind.repeat(60), "end");
                check(
                    columns,
                    6,
                    30,
                    &stream,
                    &format!("{setup:?}, kind {index}, {columns} columns"),
                );
            }
        }
    }
}

/// A style, a link or shell input reaches the cells that history keeps, and an old row under the
/// first line shows through where that line is shorter.
#[test]
fn text_that_is_not_plain_or_covers_old_text_is_written() {
    let setups = [
        "\x1b[31m",
        "\x1b[44m",
        "\x1b[4m",
        "\x1b]8;;https://example.org\x1b\\",
        "\x1b]133;B\x1b\\",
        "\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\cat\r\n\x1b]133;C\x1b\\",
        "\x1b[6;1Hold text on the row\x1b[5;1H\r\n",
        "\x1b[4h",
        "\x1b(0",
    ];
    for setup in setups {
        for screen in ["", "\x1b[?1049h"] {
            let stream = format!("{screen}{setup}{}\x1b]133;D;0\x1b\\", lines(200));
            check(20, 6, 40, &stream, &format!("{screen:?} {setup:?}"));
        }
    }
}

/// Random mixes of everything above, on screens and histories of many sizes.
#[test]
fn random_floods_match_the_writer() {
    let pieces = [
        "y\r\n",
        "\r\n",
        "\n",
        "\r",
        "\t",
        "word ",
        "a longer piece of text ",
        "\u{4e2d}",
        "\u{6587}\u{5b57}",
        "e\u{301}",
        "\u{1f600}",
        "\u{2500}\u{2502}",
        "\r\n",
        "\r\n",
        "\r\n",
        "text\r\n",
        "text\r\n",
    ];
    let functions = [
        "\x1b[31m",
        "\x1b[m",
        "\x1b[2A",
        "\x1b[H",
        "\x1b[2;4r",
        "\x1b[r",
        "\x1b[J",
        "\x1b[?1049h",
        "\x1b[?1049l",
        "\x1b[?7l",
        "\x1b[?7h",
        "\x1bH",
        "\x1b[S",
        "\x1b]133;A\x07",
        "\x1b]133;B\x07",
        "\x1b]133;C\x07",
        "\u{8}",
    ];
    let mut taken = 0;
    for seed in 1..=400u64 {
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let mut stream = String::new();
        for _ in 0..random.below(12) + 1 {
            stream.push_str(random.pick(&functions));
            for _ in 0..random.below(200) {
                stream.push_str(random.pick(&pieces));
            }
        }
        let (columns, rows) = (random.below(24) as u16 + 1, random.below(8) as u16 + 1);
        let history = [0, 1, 5, 50, 1000][random.below(5)];
        let context = format!("seed {seed}, {columns}x{rows}, history {history}");
        taken += check(columns, rows, history, &stream, &context);
    }
    assert!(taken > 20_000, "only {taken} bytes were taken");
}

/// A stream reader records every line, so its lines are printed one by one.
#[test]
fn a_recorded_stream_is_written() {
    let mut parser = parser(20, 6, 50);
    let _reader = parser.arm_output_tap();
    parser.advance(lines(200).as_bytes());
    assert_eq!(parser.performer.unseen_bytes, 0);
}

/// A row that was stored or uncovered without being written still counts as changed for a reader that saw the
/// screen before.
#[test]
fn unwritten_rows_are_newer_than_what_was_seen() {
    for setup in ["", "\x1b[?1049h", "\x1b[2;6r\x1b[6;1H"] {
        let mut parser = parser(20, 6, 50);
        parser.advance(setup.as_bytes());
        let seen = parser.grid().content_seq();
        parser.grid_mut().clear_dirty();
        parser.advance(lines(200).as_bytes());
        assert!(parser.performer.unseen_bytes > 0);
        let grid = parser.grid();
        let first = grid.scrollback_len() as u64 + u64::from(setup.contains('r'));
        for row in (0..grid.scrollback_len() as u64).chain(first..first + 5) {
            assert!(grid.row_content_seq_at_abs(row).unwrap() > seen, "{setup:?}: row {row}");
        }
        assert!(grid.dirty_count() >= 5, "{setup:?}");
    }
}
