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

    fn pick<'item>(&mut self, items: &[&'item [u8]]) -> &'item [u8] {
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
fn check(
    columns: u16,
    rows: u16,
    history: usize,
    stream: impl AsRef<[u8]>,
    context: &str,
) -> usize {
    let stream = stream.as_ref();
    let mut whole = parser(columns, rows, history);
    let mut cut = parser(columns, rows, history);
    whole.advance(stream);
    for byte in stream {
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
        let taken = check(20, 6, history, lines(300), &format!("history {history}"));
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
        let taken = check(20, 6, history, format!("{setup}{}after", lines(300)), context);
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

/// Lines that wrap over several rows end up the same cut at every byte. Some characters hold the byte that
/// opens a string, and a string at the end holds line feeds that end no line.
#[test]
fn wrapped_lines_mean_the_same_cut_at_every_byte() {
    let line = "0123456789 log data with several words that go on over the edge ";
    for tail in ["", "\u{4e1f}\u{df}\u{1f600}", "\ttab", "\u{9f}\n\n\n\u{9c}"] {
        let stream = (0..9).map(|number| line[number..].repeat(number % 4 + 1) + tail + "\r\n");
        let stream: String = stream.chain(["the end".to_owned()]).collect();
        for columns in [19, 20, 21] {
            let mut reference = parser(columns, 3, 12);
            stream.as_bytes().chunks(1).for_each(|byte| drop(reference.advance(byte)));
            for split in 0..=stream.len() {
                let mut cut = parser(columns, 3, 12);
                cut.advance(&stream.as_bytes()[..split]);
                cut.advance(&stream.as_bytes()[split..]);
                assert_same_output(&cut, &reference, &format!("{tail:?}, {columns}, {split}"));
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
        "\x1b[20h",
        "\x1b[58;5;44m",
        "\x1b[4:3m\x1b[24m",
    ];
    for setup in setups {
        for screen in ["", "\x1b[?1049h"] {
            let text = lines(200).replace("line 1", "l\u{ed}ne 1");
            let stream = format!("{screen}{setup}{text}\x1b]133;D;0\x1b\\");
            check(20, 6, 40, stream, &format!("{screen:?} {setup:?}"));
        }
    }
}

/// A byte that opens a string swallows the line feeds behind it, so they push nothing off the screen.
#[test]
fn line_feeds_inside_a_string_are_not_counted() {
    for string in [
        &b"\x9fignored;\n\n\n\n\n\n\n\n\x9c"[..],
        b"\xc2\x9f\n\n\n\n\n\n\n\n",
        b"\xff\n\n\n\n\n\n\n",
        b"\xe4\x9f\n\n\n\n\n\n\n\n\x9c",
    ] {
        // Behind much text, the string lies in a later block of bytes than the first.
        for (setup, count) in [("", 1), ("\x1b[?1049h", 1), ("", 20), ("\x1b[?1049h", 20)] {
            let lines = b"A\r\nB\r\nC\r\nD\r\n".repeat(count);
            let stream = [setup.as_bytes(), &lines, string].concat();
            let context = format!("{setup:?} {count} {:?}", string.escape_ascii().to_string());
            check(8, 3, 40, stream, &context);
        }
    }
}

/// A row that said that the one above it ends in padding holds none of that once other text is in it.
#[test]
fn a_reused_history_row_forgets_the_wrap_it_had() {
    for feeds in 0..8 {
        let mut whole = parser(4, 2, 4);
        let mut cut = parser(4, 2, 4);
        let old = ["abc\u{4e2d}\rxyzz"].into_iter().chain(std::iter::repeat_n("\r\n", feeds));
        for piece in old.chain(["\r\nABCDEFGH\r\nx\r\ny\r\n"]) {
            whole.advance(piece.as_bytes());
            for byte in piece.as_bytes() {
                cut.advance(std::slice::from_ref(byte));
            }
        }
        assert!(whole.performer.unseen_bytes > 0);
        assert_same_output(&whole, &cut, &format!("{feeds} line feeds"));
    }
}

/// Random mixes of everything above, on screens and histories of many sizes, in several pieces.
#[test]
fn random_floods_match_the_writer() {
    let pieces: [&[u8]; 24] = [
        b"y\r\n",
        b"\r\n",
        b"\n",
        b"\r",
        b"\t",
        b"word ",
        b"a longer piece of text ",
        "\u{4e2d}".as_bytes(),
        "\u{6587}\u{5b57}".as_bytes(),
        "e\u{301}".as_bytes(),
        "\u{1f600}".as_bytes(),
        "\u{2500}\u{2502}".as_bytes(),
        b"\r\n",
        b"\r\n",
        b"\r\n",
        b"text\r\n",
        b"text\r\n",
        b"\r\r\n",
        b"abcdefghijklmnopqrstuvwxyz\r\n",
        "\u{4e2d}\u{6587}\r\n".as_bytes(),
        b"tab\tbed\r\n",
        b"\r\n\r\n",
        "e\u{301}o\u{323}\u{302}u\u{31b} n\u{303}\r\n".as_bytes(),
        "a\u{30a}".as_bytes(),
    ];
    let functions: [&[u8]; 27] = [
        b"\x1b[31m",
        b"\x1b[m",
        b"\x1b[2A",
        b"\x1b[H",
        b"\x1b[2;4r",
        b"\x1b[r",
        b"\x1b[J",
        b"\x1b[?1049h",
        b"\x1b[?1049l",
        b"\x1b[?7l",
        b"\x1b[?7h",
        b"\x1bH",
        b"\x1b[S",
        b"\x1b]133;A\x07",
        b"\x1b]133;B\x07",
        b"\x1b]133;C\x07",
        b"\x08",
        b"\x1b[20h",
        b"\x1b[20l",
        b"\x1b[58;5;44m",
        b"\x1b[59m",
        b"\x9f\n\n\n\n\x9c",
        b"\xc2\x85",
        b"\xe4\xb8",
        b"\xff",
        b"\x1b[?2027h",
        b"\x1b[?2027l",
    ];
    let mut taken = 0;
    for seed in 1..=400u64 {
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let (columns, rows) = (random.below(24) as u16 + 1, random.below(8) as u16 + 1);
        let history = [0, 1, 5, 50, 1000][random.below(5)];
        let mut whole = parser(columns, rows, history);
        let mut cut = parser(columns, rows, history);
        for step in 0..random.below(12) + 1 {
            let mut stream = random.pick(&functions).to_vec();
            for _ in 0..random.below(200) {
                stream.extend_from_slice(random.pick(&pieces));
            }
            whole.advance(&stream);
            for byte in &stream {
                cut.advance(std::slice::from_ref(byte));
            }
            let context = format!("seed {seed} step {step}, {columns}x{rows}, history {history}");
            assert_same_output(&whole, &cut, &context);
            let evicted = [&whole, &cut].map(|parser| parser.grid().scrollback_evicted());
            assert_eq!(evicted[0], evicted[1], "{context}: evicted");
        }
        taken += whole.performer.unseen_bytes;
    }
    assert!(taken > 20_000, "only {taken} bytes were taken");
}

/// Letters with marks that came back a few times are stored unwritten too, on a row of any length that has a
/// blank left. Under mode 2027 only the writer knows what joins a letter.
#[test]
fn a_flood_of_marked_letters_reaches_history_unwritten() {
    let word = "e\u{301}o\u{323}\u{302}u\u{31b}\u{309} n\u{303}a\u{30a}";
    for (columns, words) in [(20, 3), (120, 8), (120, 19), (120, 20), (120, 21), (250, 40)] {
        for (setup, stored) in [("", words * 6 < columns), ("\x1b[?2027h", false)] {
            let line = format!("{}\r\n", word.repeat(words));
            let stream = format!("{setup}{}end", line.repeat(400));
            let context = format!("{words} words in {columns} columns, {setup:?}");
            let taken = check(columns as u16, 6, 100, &stream, &context);
            assert_eq!(taken > stream.len() / 2, stored, "{context}: {taken} bytes");
        }
    }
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

/// How much history the memory budget leaves does not depend on how the text was cut: it is checked after the
/// same rows, and a line stored unseen takes no more than one that was written.
#[test]
fn the_memory_budget_gives_up_the_same_rows() {
    let cases = [
        ("blanks behind the text", 4_000, 10_000, "\u{e9}   \r\n".to_owned(), 600),
        ("words and blanks", 4_000, 10_000, "\u{e9}cole ".repeat(9) + "     \r\n", 600),
        ("only blanks", 4_000, 10_000, "      \r\n".to_owned(), 600),
        ("a full row of one letter", 4_000, 10_000, "x".repeat(4_000) + "\r\n", 600),
        ("plain rows past the budget", 160, 250_000, "ab".repeat(60) + "\r\n", 116_000),
        (
            "marks past the budget",
            160,
            250_000,
            "ab".repeat(55) + &"e\u{301}".repeat(3) + "\r\n",
            116_000,
        ),
        ("letters past the budget", 160, 250_000, "ab \u{e9}\u{4e2d}".repeat(18) + "\r\n", 90_000),
        ("tabs past the budget", 160, 250_000, "ab\tcd ef ".repeat(9) + "\r\n", 116_000),
        ("wrapped rows past the budget", 160, 250_000, "ab".repeat(130) + "\r\n", 60_000),
    ];
    for (context, columns, history, line, count) in cases {
        let mut whole = parser(columns, 24, history);
        let mut cut = parser(columns, 24, history);
        let text = line.repeat(count);
        // A piece must hold more than a screen of the longest line.
        text.as_bytes()
            .chunks(usize::from(columns) * 400)
            .for_each(|piece| drop(whole.advance(piece)));
        // One line at a time never holds a screen of lines.
        (0..count).for_each(|_| drop(cut.advance(line.as_bytes())));
        // One letter of its own costs more as text than as cells, so the writer stores that line.
        let stores = context != "blanks behind the text";
        assert_eq!(whole.performer.unseen_bytes > text.len() / 2, stores, "{context}");
        assert_eq!(cut.performer.unseen_bytes, 0, "{context}");
        let counts = |parser: &Parser| {
            let grid = parser.grid();
            (grid.scrollback_len(), grid.scrollback_evicted(), grid.lines_scrolled())
        };
        assert_eq!(counts(&whole), counts(&cut), "{context}");
    }
}
