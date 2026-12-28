use super::super::vt_test_support::{assert_same_output, assert_same_row_stamps, row_text};
use super::*;

/// A small generator, so a failing round can be named by its seed.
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

/// Print each character alone, as the general writer does.
fn print_scalars(parser: &mut Parser, text: impl Iterator<Item = char>) {
    text.for_each(|character| parser.performer.print_graphic(character));
}

/// Moves, erases, colors, links and repeats leave the same screen, counters and stamps whether they
/// run in bulk from ground or one byte and one character at a time.
#[test]
fn edits_and_repeats_match_the_general_parser() {
    const MODES: [&str; 6] =
        ["\x1b[?7l", "\x1b[?7h", "\x1b[2;4r", "\x1b[r", "\x1b[?1049h", "\x1b[?1049l"];
    const STYLES: [&str; 13] = [
        "\x1b[m",
        "\x1b[1;31m",
        "\x1b[48;5;17m",
        "\x1b[38:2::1:2:3m",
        "\x1b[4:3m",
        "\x1b[58;5;44;2m",
        "\x1b[58:2::9:8:7;7m",
        "\x1b[4:0;59m",
        "\x1b[;4m",
        "\x1b[38:5m",
        "\x1b]8;id=one;https://example.com/\x1b\\",
        "\x1b]8;;\x1b\\",
        "\x1b[0;1;2;3;4;5;6;7;8;9;10;11;12;13;14;15;16;17;18;19;20;21;22;23;24;25;26;27;28;29;30;31;32m",
    ];
    for seed in 1..=300u64 {
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let (cols, rows) = (5 + random.below(30) as u16, 3 + random.below(5) as u16);
        let mut bulk = Parser::new(Grid::new(cols, rows));
        let mut scalar = Parser::new(Grid::new(cols, rows));
        for step in 0..60 {
            let context = format!("seed {seed} step {step}");
            match random.below(9) {
                0 | 1 => {
                    let text = random.pick(&[
                        "a",
                        "plain text",
                        "long enough to wrap a narrow row",
                        "中文",
                        "e\u{301}",
                        "\u{301}",
                        "界面文字很长所以要换行",
                        "a\u{300}\u{301}界\u{302}é─│🚀",
                        "x\u{85}y",
                    ]);
                    bulk.advance(text.as_bytes());
                    print_scalars(&mut scalar, text.chars());
                }
                2 | 3 => {
                    let count = random.below(300);
                    bulk.advance(format!("\x1b[{count}b").as_bytes());
                    if let Some(last) = scalar.performer.last_printed_char {
                        print_scalars(&mut scalar, std::iter::repeat_n(last, count.max(1)));
                    }
                }
                4 => {
                    let (first, second) = (random.below(40), random.below(40));
                    let action = random.pick(&[
                        "A", "B", "C", "D", "E", "F", "G", "`", "d", "X", "P", "@", "L", "M",
                    ]);
                    let whole =
                        format!("\x1b[{first}{action}\x1b[{first};{second}H\x1b[;{second}f");
                    bulk.advance(whole.as_bytes());
                    whole.bytes().for_each(|byte| drop(scalar.advance(&[byte])));
                }
                kind => {
                    let whole = match kind {
                        5 => random.pick(&[
                            "\x1b[K", "\x1b[1K", "\x1b[2K", "\x1b[J", "\x1b[1J", "\x1b[2J",
                            "\x1b[9K",
                        ]),
                        6 => random.pick(&["\r\n", "\n", "\t", "\x08", "\r"]),
                        7 => random.pick(&MODES),
                        _ => random.pick(&STYLES),
                    };
                    bulk.advance(whole.as_bytes());
                    whole.bytes().for_each(|byte| drop(scalar.advance(&[byte])));
                }
            }
            assert_same_output(&bulk, &scalar, &context);
            assert_same_row_stamps(&bulk, &scalar, &context);
        }
    }
}

/// A repeat of plain or linked text costs one write a row, not one a character.
#[test]
fn a_repeat_is_written_by_rows() {
    use crate::vt::vt_performer::SCALAR_GRAPHICS;
    for style in ["", "\x1b[58;5;44m", "\x1b[4:3m", "\x1b]8;;https://example.com/\x07"] {
        let mut parser = Parser::new(Grid::new(80, 5));
        parser.advance(style.as_bytes());
        parser.advance(b"=");
        SCALAR_GRAPHICS.set(0);
        parser.advance(b"\x1b[200b");
        assert_eq!(SCALAR_GRAPHICS.get(), 0, "{style:?}");
        assert_eq!(row_text(&parser, 0), "=".repeat(80), "{style:?}");
        assert_eq!(row_text(&parser, 2).trim_end(), "=".repeat(41), "{style:?}");
    }
}

/// Linked text written over linked text again and again keeps the boxes it has.
#[test]
fn replaced_links_hand_their_boxes_on() {
    let mut parser = Parser::new(Grid::new(40, 3));
    let screen = "\x1b[H\x1b[4;58;5;44mcurly\x1b[m plain \x1b[4:3mcurly\x1b[m\x1b[2K";
    for _ in 0..3 {
        parser.advance(screen.as_bytes());
    }
    for _ in 0..50 {
        parser.advance(screen.as_bytes());
    }
    let retained = parser.grid().retained_amount();
    for _ in 0..50 {
        parser.advance(screen.as_bytes());
    }
    assert_eq!(parser.grid().retained_amount(), retained, "the kept boxes do not pile up");
}

/// An underline color or style that outlives its underline is kept as state, not in each cell, until
/// an underline is drawn again. A Kitty placeholder keeps it, because it names the placement.
#[test]
fn text_without_an_underline_keeps_no_underline_color() {
    let mut parser = Parser::new(Grid::new(20, 2));
    parser.advance("\x1b[4:3;58;5;44ma\x1b[24mbc\x1b[2bé\u{10eeee}\x1b[4md".as_bytes());
    let row = parser.grid().row(0);
    let colors: Vec<_> = row.iter().take(8).map(|cell| cell.underline_color()).collect();
    let color = Some(Color::Indexed(44));
    assert_eq!(colors, [color, None, None, None, None, color, color, color]);
    assert!(!row[1].has_fat() && !row[4].has_fat());
}
