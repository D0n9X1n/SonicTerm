//! A deterministic differential fuzz: how a stream is cut into chunks must never show.
//!
//! One byte per chunk sends every escape sequence and every multibyte character through `vte`, so
//! it is the oracle for the whole-unit paths a longer chunk takes.
use super::*;
use crate::vt::{vt_fuzz_tests::Xorshift, vt_test_support::*};

/// Streams the gate compares; `SONICTERM_FUZZ_ITERS` raises the count for a longer local run.
const GATE_STREAMS: usize = 6_000;

/// Text of every width class, with the characters that join, overflow or act as controls.
const TEXT: &[&str] = &[
    "plain words ",
    "x",
    "日本語",
    "界",
    "é",
    "e\u{301}",
    "\u{301}",
    "\u{200d}",
    "👨\u{200d}👩\u{200d}👧",
    "🙂",
    "🇫🇷",
    "─│┌█▓",
    "\u{17d8}",
    "한글",
    "\u{ad}",
    "\u{85}",
    "\u{9b}",
    "\u{fffd}",
    "a\u{300}\u{301}\u{302}\u{303}b",
];

/// Whole sequences: the ones a chunk may take directly, the ones it must hand over, and the mode
/// changes that alter what the text after them does, insert mode and the character sets included.
const SEQUENCES: &[&str] = &[
    "\x1b[m",
    "\x1b[0;1;31;44m",
    "\x1b[38;5;200m",
    "\x1b[48;2;1;2;300;4m",
    "\x1b[38;2;7m",
    "\x1b[;;7;m",
    "\x1b[99999999;1m",
    "\x1b[4:3;58:5:2m",
    "\x1b[38:2::1:2:3m",
    "\x1b[4m",
    "\x1b[24;59m",
    "\x1b[>4;1m",
    "\x1b[?4m",
    "\x1b[1$m",
    "\x1b[ m",
    "\x1b[1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;31m",
    "\x1b[1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;32m",
    "\x1b[3b",
    "\x1b[b",
    "\x1b[47b",
    "\x1b[2K",
    "\x1b[23X",
    "\x1b[X",
    "\x1b[19G",
    "\x1b[H",
    "\x1b[2;3H",
    "\x1b[9999C",
    "\x1b[2D",
    "\x1b[A",
    "\x1b[2B",
    "\x1b[K",
    "\x1b[1K",
    "\x1b[J",
    "\x1b[2J",
    "\x1b[3J",
    "\x1b[2@",
    "\x1b[2P",
    "\x1b[3X",
    "\x1b[L",
    "\x1b[M",
    "\x1b[2S",
    "\x1b[T",
    "\x1b[2;3r",
    "\x1b[r",
    "\x1b[53;8m",
    "\x1b[?5h",
    "\x1b[?5l",
    "\x1b[?6h",
    "\x1b[?6l",
    "\x1b[?7l",
    "\x1b[?7h",
    "\x1b[4h",
    "\x1b[4l",
    "\x1b[4$p",
    "\x1b[s",
    "\x1b[u",
    "\x1b[2I",
    "\x1b[Z",
    "\x1b[g",
    "\x1b[3g",
    "\x1bH",
    "\x1b[!p",
    "\x1b[20h",
    "\x1b[20l",
    "\x1b[?25l",
    "\x1b[?1;1000;1006;2004h",
    "\x1b[?1049h",
    "\x1b[?1049l",
    "\x1b[?2026h",
    "\x1b[?2026l",
    "\x1b[?2026$p",
    "\x1b[6n",
    "\x1b[c",
    "\x1b[>q",
    "\x1b[>1u",
    "\x1b[?u",
    "\x1b[<u",
    "\x1b[3 q",
    "\x1b7",
    "\x1b8",
    "\x1bD",
    "\x1bM",
    "\x1bE",
    "\x1bc",
    "\x1b(0",
    "\x1b(B",
    "\x1b)0",
    "\x1b#8",
    "\x0e",
    "\x0f",
    "\x1b]0;title\x07",
    "\x1b]2;title 界\x1b\\",
    "\x1b]8;id=one;https://example.com/\x07",
    "\x1b]8;;https://example.org/\x1b\\",
    "\x1b]8;;\x07",
    "\x1b]133;A\x07$ \x1b]133;B\x07",
    "\x1b]133;C\x07",
    "\x1b]133;D;1\x07",
    "\x1b]9;note\x07",
    "\x1b]4;1;#102030\x07",
    "\x1b]12;red\x1b\\",
    "\x1bP$qm\x1b\\",
    "\x1bP$q r\x1b\\",
    "\x1bP$qr\x1b\\",
    "\x1bP+q436F;zz\x1b\\",
    "\x1b[18t",
    "\x1bPq#1~~\x1b\\",
    "\x1bP1;2|ignored\x1b\\",
    "\x1b_Ga=q,i=1,f=24,s=1,v=1;AAAA\x1b\\",
    "\x1b_other\x1b\\",
    "\x1b^private\x1b\\",
];

/// Bytes that are not whole: cut and malformed characters, unfinished and cancelled sequences.
const FRAGMENTS: &[&[u8]] = &[
    b"\x80",
    b"\x9b",
    b"\x9c",
    b"\xc0\xaf",
    b"\xc3",
    b"\xe2",
    b"\xe2\x94",
    b"\xe2\xc3",
    b"\xed\xa0\x80",
    b"\xf0\x9f",
    b"\xf0\x9f\x99",
    b"\xf0\x80",
    b"\xf5",
    b"\xff",
    b"\x7f",
    b"\x00",
    b"\x18",
    b"\x1a",
    b"\x1b",
    b"\x1b[",
    b"\x1b[3",
    b"\x1b[31",
    b"\x1b[3\x181m",
    b"\x1b[3\n1m",
    b"\x1b[3\x7f1m",
    b"\x1b[3\xe21m",
    b"\x1b[3?1m",
    b"\x1b[1 1m",
    b"\x1b]0;cut",
    b"\x1bPcut",
    b"\x1b\\",
];

const CONTROLS: &[u8] = b"\r\n\t\x08\x07\x0b\x0c";

/// One stream of up to a few hundred bytes, weighted towards text and valid sequences.
fn stream(rng: &mut Xorshift) -> Vec<u8> {
    let mut bytes = Vec::new();
    for _ in 0..1 + rng.below(40) {
        match rng.below(16) {
            0..=2 => bytes.extend((0..rng.below(60)).map(|_| b' ' + rng.below(95) as u8)),
            3..=6 => {
                for _ in 0..1 + rng.below(6) {
                    bytes.extend_from_slice(TEXT[rng.below(TEXT.len())].as_bytes());
                }
            }
            7..=8 => bytes.push(CONTROLS[rng.below(CONTROLS.len())]),
            9 => bytes.extend_from_slice(b"\r\n"),
            10..=13 => {
                bytes.extend_from_slice(SEQUENCES[rng.below(SEQUENCES.len())].as_bytes());
            }
            14 => bytes.extend_from_slice(FRAGMENTS[rng.below(FRAGMENTS.len())]),
            _ => {
                // A CSI of random parameter and intermediate bytes, often longer than a whole one.
                bytes.extend_from_slice(b"\x1b[");
                bytes.extend((0..rng.below(90)).map(|_| b"0123456789;;;:?>$ "[rng.below(18)]));
                bytes.push(b"mmmmHJKbrhl@"[rng.below(12)]);
            }
        }
    }
    bytes
}

/// A parser and everything it has handed to its host.
struct Fed {
    parser: Parser,
    events: Vec<VtEvent>,
    replies: Vec<u8>,
}

impl Fed {
    fn new(cols: u16, rows: u16, history: usize) -> Self {
        let mut grid = Grid::new(cols, rows);
        grid.set_scrollback_limit(history);
        let mut parser = Parser::new_with_staging_pool(grid, None, CaptureStagingPool::new());
        parser.set_cell_pixel_size(8.0, 16.0);
        parser.set_theme_fg(1, 2, 3);
        Self { parser, events: Vec::new(), replies: Vec::new() }
    }

    /// Parse one chunk as the PTY worker does: whatever a call leaves is offered again.
    fn chunk(&mut self, mut chunk: &[u8]) {
        let mut idle_calls = 0;
        while !chunk.is_empty() {
            let (consumed, events, replies) = self.parser.advance_with_replies(chunk);
            self.events.extend(events);
            self.replies.extend(replies);
            // A call may stop for the host before its first byte, but never twice in a row.
            idle_calls = if consumed == 0 { idle_calls + 1 } else { 0 };
            assert!(idle_calls < 2, "the parser stalled on {chunk:?}");
            chunk = &chunk[consumed..];
        }
    }

    /// The parser state later output depends on and the grid does not show.
    fn state(&self) -> String {
        let (parser, performer) = (&self.parser, &self.parser.performer);
        let rendition = (
            performer.fg,
            performer.bg,
            performer.flags,
            performer.underline_style,
            performer.underline_color,
        );
        let modes = (
            (performer.scroll_top, performer.scroll_bottom, performer.newline_mode),
            (performer.app_cursor_keys, performer.app_keypad, performer.bracketed_paste),
            (performer.mouse_tracking, performer.mouse_format, performer.cursor_visible),
            (performer.modify_other_keys, &performer.kitty_kbd_flags, performer.cursor_request),
            (parser.synchronized_output(), parser.grid().is_alt()),
        );
        let stream = (
            parser.escape_family,
            parser.pending_esc,
            parser.raw_osc.is_some(),
            parser.live_capture_count(),
            performer.fast_path_ready,
        );
        format!("{rendition:?} {modes:?} {:?} {stream:?}", (parser.title(), parser.icon_title()))
    }
}

fn assert_same_effects(actual: &Fed, expected: &Fed, context: &str) {
    assert_eq!(
        String::from_utf8_lossy(&actual.replies),
        String::from_utf8_lossy(&expected.replies),
        "{context}: replies"
    );
    let (events, reference) = (&actual.events, &expected.events);
    assert_eq!(format!("{events:?}"), format!("{reference:?}"), "{context}: events");
    assert_eq!(actual.state(), expected.state(), "{context}: parser state");
    assert_same_output(&actual.parser, &expected.parser, context);
}

/// The rows whose content stamp moved past `since`. A run stamps its row once for several writes,
/// so the stamps may differ in order; which rows a reader finds changed may not.
fn changed_rows(fed: &Fed, since: u64) -> Vec<u64> {
    let grid = fed.parser.grid();
    let rows = grid.scrollback_len() as u64 + u64::from(grid.rows);
    (0..rows)
        .filter(|row| grid.row_content_seq_at_abs(*row).is_some_and(|stamp| stamp > since))
        .collect()
}

/// The same bytes as one chunk, in random pieces, and one byte at a time leave the same cells,
/// history, cursor, modes, change counters, events and replies.
#[test]
fn a_stream_means_the_same_however_it_is_cut() {
    let streams = std::env::var("SONICTERM_FUZZ_ITERS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(GATE_STREAMS);
    let mut rng = Xorshift(0x05EE_DC07_5EED);
    for round in 0..streams {
        let cols = [1, 2, 3, 8, 20, 81][rng.below(6)];
        let rows = [1, 2, 4, 9][rng.below(4)];
        let history = [0, 3, 200][rng.below(3)];
        let [mut whole, mut pieces, mut single] = [(); 3].map(|()| Fed::new(cols, rows, history));
        // An armed tap turns some whole-run writes off, so most rounds leave it unarmed.
        let _taps = (rng.below(4) == 0)
            .then(|| [&mut whole, &mut pieces, &mut single].map(|fed| fed.parser.arm_output_tap()));
        // Several streams on one screen, so later ones overwrite wide, linked and packed rows.
        for step in 0..3 {
            let bytes = stream(&mut rng);
            // Text skipped unseen advances no counter, so each parser has its own.
            let since = [&whole, &pieces, &single].map(|fed| fed.parser.grid().content_seq());
            whole.chunk(&bytes);
            let mut rest = bytes.as_slice();
            while !rest.is_empty() {
                let (piece, after) = rest.split_at(1 + rng.below(rest.len().min(40)));
                pieces.chunk(piece);
                rest = after;
            }
            for byte in &bytes {
                single.chunk(std::slice::from_ref(byte));
            }
            let context = format!(
                "round {round} step {step} at {cols}x{rows}+{history}: \"{}\"",
                bytes.escape_ascii()
            );
            assert_same_effects(&whole, &single, &format!("whole, {context}"));
            assert_same_effects(&pieces, &single, &format!("pieces, {context}"));
            let changed = changed_rows(&single, since[2]);
            assert_eq!(changed_rows(&whole, since[0]), changed, "whole, {context}");
            assert_eq!(changed_rows(&pieces, since[1]), changed, "pieces, {context}");
        }
        // End any open sequence, then print through both saved cursors to compare them too.
        let probe = b"\x18\x1b8Q\x1b[?1049l\x1b8R\x1b[2b";
        for fed in [&mut whole, &mut pieces, &mut single] {
            fed.chunk(probe);
        }
        assert_same_effects(&whole, &single, &format!("whole, round {round} saved cursors"));
        assert_same_effects(&pieces, &single, &format!("pieces, round {round} saved cursors"));
    }
}

/// Small updates all over the screen, over wide characters, links and older updates, mean the same cut at
/// every byte, and in pieces of every small size.
#[test]
fn small_updates_mean_the_same_cut_at_every_byte() {
    let styles = ["1;32", "38;5;208", "4;34", "38;2;120;200;80", "7", "3;48;5;60", "4:3", ""];
    let erases =
        ["\x1b[K", "\x1b[7X", "\x1b[1K", "\x1b[23X", "\x1b[2K", "\x1b[X", "\x1b[J", "\x1b[1J"];
    let words = ["window", "of", "\u{4e2d}\u{6587}", "a", "e\u{301}t", "\u{1f680}x"];
    let mut updates = Vec::new();
    for number in 0..96 {
        let (row, column, step) = (number * 5 % 7 + 1, number * 7 % 23 + 1, number % 9 + 1);
        let (style, other) = (styles[number % 8], styles[number * 3 % 8]);
        let (word, erase) = (words[number % 6], erases[number / 3 % 8]);
        updates.push(format!(
            "\x1b[{row};{column}H\x1b[{style}m{word}\x1b[0m-\x1b[{}b{erase}\x1b[{}D{step}\x1b[{step}A\x1b[{}G\
             \x1b[{other}m{number}%\x1b[m\x1b[{}B\x1b[{step}C|",
            number * 13 % 17 + 1,
            number % 3 + 1,
            number * 11 % 29 + 1,
            step % 4 + 1,
        ));
    }
    let single = |bytes: &[u8]| {
        let mut fed = Fed::new(30, 7, 0);
        bytes.iter().for_each(|byte| fed.chunk(std::slice::from_ref(byte)));
        fed
    };
    let whole = updates.concat();
    let expected = single(whole.as_bytes());
    for size in 1..=70 {
        let mut fed = Fed::new(30, 7, 0);
        whole.as_bytes().chunks(size).for_each(|piece| fed.chunk(piece));
        assert_same_effects(&fed, &expected, &format!("pieces of {size}"));
    }
    let start = updates[..88].concat();
    let whole = updates[..92].concat();
    let expected = single(whole.as_bytes());
    for split in start.len()..=whole.len() {
        let mut fed = Fed::new(30, 7, 0);
        fed.chunk(&whole.as_bytes()[..split]);
        fed.chunk(&whole.as_bytes()[split..]);
        assert_same_effects(&fed, &expected, &format!("cut at {split}"));
    }
}

/// How many rows history keeps under its memory budget must not depend on how a flood was cut: a
/// large chunk leaves packing behind, and packing has to catch up before any row is given up. The
/// first text fits once packed. The second has no two equal cells in a row, so it cannot be packed
/// and the oldest rows go.
#[test]
fn a_flood_keeps_the_same_history_however_it_is_cut() {
    let distinct: String = ('\u{100}'..'\u{174}').collect();
    for (lines, text, gives_up_rows) in [(3_650, "aZ".repeat(58), false), (4_500, distinct, true)] {
        // A colored double underline gives each cell rare attributes of its own.
        let mut stream = b"\x1b[4:2;58;5;9m".to_vec();
        for line in 0..lines {
            stream.extend_from_slice(format!("{line:04}{text}\r\n").as_bytes());
        }
        let mut reference: Option<Fed> = None;
        for chunk_bytes in [1_024, 4_096, 65_536] {
            let mut fed = Fed::new(120, 32, 8_000);
            for chunk in stream.chunks(chunk_bytes) {
                fed.chunk(chunk);
            }
            while fed.parser.grid_mut().compact_cold_history() {}
            let grid = fed.parser.grid();
            assert_eq!(grid.budget_trimmed_rows() > 0, gives_up_rows, "{lines} by {chunk_bytes}");
            if let Some(reference) = &reference {
                let context = format!("{lines} lines by {chunk_bytes} bytes");
                let kept = reference.parser.grid();
                assert_eq!(grid.scrollback_len(), kept.scrollback_len(), "{context}");
                assert_eq!(grid.scrollback_evicted(), kept.scrollback_evicted(), "{context}");
                assert_eq!(grid.budget_trimmed_rows(), kept.budget_trimmed_rows(), "{context}");
                assert!(grid.scrollback_iter().eq(kept.scrollback_iter()), "{context}");
                assert_eq!(grid.retained_amount(), kept.retained_amount(), "{context}");
            } else {
                reference = Some(fed);
            }
        }
    }
}

/// A row being read cannot be packed when its turn comes, and how many rows have had their turn
/// depends on the chunk size. A view therefore packs the cold rows it captures, and rows it let go
/// are packed before any row is given up, so history still does not depend on how the output was
/// cut: neither for a view released early nor for one held through the whole flood.
#[test]
fn a_view_leaves_the_same_history_however_output_is_cut() {
    let distinct: String = ('\u{100}'..'\u{174}').collect();
    let lines: Vec<String> = (0..3_615)
        .map(|line| {
            let text = if line < 800 { "abcd".repeat(29) } else { distinct.clone() };
            format!("{line:04}{text}\r\n")
        })
        .collect();
    for (capture_at, top, release_at) in [(256, 0, 512), (768, 320, lines.len())] {
        let mut kept_rows = Vec::new();
        for chunk_bytes in [1_024, 4_096, 65_536] {
            let mut fed = Fed::new(120, 32, 8_000);
            // A colored double underline gives each cell rare attributes of its own.
            fed.chunk(b"\x1b[4:2;58;5;9m");
            let feed = |fed: &mut Fed, range: std::ops::Range<usize>| {
                for chunk in lines[range].concat().as_bytes().chunks(chunk_bytes) {
                    fed.chunk(chunk);
                }
            };
            feed(&mut fed, 0..capture_at);
            let view = fed.parser.grid_mut().freeze_display_view(Some(top));
            feed(&mut fed, capture_at..release_at);
            drop(view);
            feed(&mut fed, release_at..lines.len());
            while fed.parser.grid_mut().compact_cold_history() {}
            let grid = fed.parser.grid();
            kept_rows.push((
                grid.scrollback_len(),
                grid.scrollback_evicted(),
                grid.budget_trimmed_rows(),
            ));
        }
        assert!(kept_rows.iter().all(|kept| *kept == kept_rows[0]), "{top}: {kept_rows:?}");
    }
}

/// A row too varied to pack at one width can be worth packing once the window is wider. Every row
/// must get that second look, not only those packing had yet to reach, or widening a window during
/// a flood would keep a history that depends on how the output was cut.
#[test]
fn widening_during_a_flood_leaves_the_same_history_however_output_is_cut() {
    let lines: Vec<Vec<u8>> = (0..4_631)
        .map(|line| {
            let text = (0..80).map(|column| 33 + ((line + column) % 90) as u8);
            text.chain(*b"\r\n").collect()
        })
        .collect();
    let mut kept_rows = Vec::new();
    for chunk_bytes in [1_024, 4_096, 65_536] {
        let mut fed = Fed::new(80, 24, 8_000);
        fed.chunk(b"\x1b[4:2m");
        lines[..3_607].concat().chunks(chunk_bytes).for_each(|chunk| fed.chunk(chunk));
        fed.parser.resize(120, 24);
        // The rest arrives the same way every time, so only the first cut can make a difference.
        lines[3_607..].concat().chunks(1_024).for_each(|chunk| fed.chunk(chunk));
        while fed.parser.grid_mut().compact_cold_history() {}
        let grid = fed.parser.grid();
        assert!(grid.budget_trimmed_rows() > 0, "the flood must reach the budget");
        kept_rows.push((grid.scrollback_len(), grid.scrollback_evicted()));
    }
    assert!(kept_rows.iter().all(|kept| *kept == kept_rows[0]), "{kept_rows:?}");
}

/// A malformed character prints while the lead byte that exposed it waits for its own rest. What
/// follows keeps its place behind that byte: text never overtakes it, a rendition does not color
/// it, and a continuation byte that looks like a C1 introducer completes it.
#[test]
fn a_lead_byte_after_a_malformed_character_is_not_overtaken() {
    for (input, text) in [
        (b"\xe2\xc3A".as_slice(), "\u{fffd}\u{fffd}A"),
        (b"\xe2\xc3\x1b[31mA", "\u{fffd}\u{fffd}A"),
        (b"\xe2\xc3\xc3\xa9A", "\u{fffd}\u{fffd}éA"),
        (b"\xe2\xc3\x9fA", "\u{fffd}ßA"),
    ] {
        for split in 0..input.len() {
            let mut fed = Fed::new(8, 1, 0);
            fed.chunk(&input[..split]);
            fed.chunk(&input[split..]);
            let context = format!("\"{}\" split {split}", input.escape_ascii());
            assert_eq!(row_text(&fed.parser, 0).trim_end(), text, "{context}");
            assert_eq!(fed.parser.grid().row(0)[1].fg, Color::Default, "{context}");
        }
    }
}
