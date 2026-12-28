//! Text rows against the same rows written as cells: nothing a reader, the heap or a later edit
//! sees may tell them apart.
use super::*;
use crate::grid::{Color, Grid};

const PLAIN: CellFlags = CellFlags::empty();

/// A small repeatable random sequence.
struct Picks(u64);

impl Picks {
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % bound as u64) as usize
    }
}

/// Text, wide characters, marks that join or do not fit, blanks at the end, and enough different
/// characters to fill a palette.
const PIECES: [&str; 11] = [
    "plain words 0123456789",
    "x",
    "   ",
    "中文界面",
    "e\u{301}",
    "界\u{301}\u{302}",
    "🚀",
    "─│┌",
    "\u{301}",
    "ÀÁÂÃÄÅÆÇÈÉÊËÌÍÎÏÐÑÒÓÔÕÖØÙÚÛÜÝÞßàáâãäåæçèéêëìíîïðñòóôõöøùúûüýþÿĀāĂăĄą",
    "a\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}",
];

fn print_run(grid: &mut Grid, text: &str) {
    let mut rest = text;
    while let Some(character) = rest.chars().next() {
        let ascii = crate::grid::printable_ascii_len(rest.as_bytes());
        let room = usize::from(grid.cols.saturating_sub(grid.cursor.col));
        let segment = ascii.min(room);
        let taken = if segment > 0
            && grid.try_put_ascii_run(
                &rest.as_bytes()[..segment],
                Color::Default,
                Color::Default,
                PLAIN,
            ) {
            segment
        } else {
            grid.put_text_run(rest, Color::Default, Color::Default, PLAIN).0
        };
        if taken == 0 {
            grid.put_char(character, Color::Default, Color::Default, PLAIN);
        }
        rest = &rest[if taken == 0 { character.len_utf8() } else { taken }..];
    }
}

fn print_characters(grid: &mut Grid, text: &str) {
    for character in text.chars() {
        grid.put_char(character, Color::Default, Color::Default, PLAIN);
    }
}

fn next_line(grid: &mut Grid) {
    grid.carriage_return();
    grid.linefeed();
}

/// History holds the same bytes whether a line was written in runs or in characters, so the memory
/// budget gives up the same rows however a program splits its output.
#[test]
fn a_text_row_leaves_the_screen_as_its_packed_cells_would() {
    let mut picks = Picks(0x9e37_79b9_7f4a_7c15);
    for cols in [1, 2, 3, 7, 40, 80, 125, 300] {
        let (mut runs, mut characters) = (Grid::new(cols, 3), Grid::new(cols, 3));
        for grid in [&mut runs, &mut characters] {
            grid.set_scrollback_limit(60);
        }
        for line in 0..400 {
            for _ in 0..picks.below(5) {
                let piece = PIECES[picks.below(PIECES.len())];
                print_run(&mut runs, piece);
                print_characters(&mut characters, piece);
            }
            next_line(&mut runs);
            next_line(&mut characters);
            assert_eq!(runs.scrollback_len(), characters.scrollback_len());
            for index in runs.scrollback_len().saturating_sub(4)..runs.scrollback_len() {
                let (left, right) = (
                    runs.scrollback_row(index).unwrap(),
                    characters.scrollback_row(index).unwrap(),
                );
                assert_eq!(left.storage(), right.storage(), "cols {cols} line {line} row {index}");
            }
        }
    }
}

/// A flood of plain or mixed lines keeps no cells and allocates no row once history is full.
#[test]
fn a_flood_reuses_its_row_buffers() {
    for text in ["one plain line of output", "log 0123456789 abcdef 中文 日本 ─│┌ 🚀"] {
        let mut grid = Grid::new(120, 8);
        grid.set_scrollback_limit(40);
        for _ in 0..100 {
            print_run(&mut grid, text);
            next_line(&mut grid);
        }
        let allocations = grid.row_storage_allocs();
        for _ in 0..500 {
            print_run(&mut grid, text);
            next_line(&mut grid);
        }
        assert_eq!(grid.row_storage_allocs(), allocations, "{text}");
        let packed = |row: &Line| row.packed();
        assert!(grid.scrollback_iter().all(packed), "{text}");
        assert_eq!(
            grid.rows_iter().filter(|row| packed(row)).count(),
            8,
            "{text}: the blank at the bottom waits for text too"
        );
    }
}

/// Only the bottom row becomes text, with history or without: a full-screen program keeps the cells
/// of the rows it edits in place.
#[test]
fn only_a_row_about_to_scroll_away_is_text() {
    let is_text = |history: usize, row: u16, col: u16| {
        let mut grid = Grid::new(40, 4);
        grid.set_scrollback_limit(history);
        grid.goto(row, col);
        print_run(&mut grid, "text");
        grid.row(row).packed()
    };
    assert!(is_text(100, 3, 0));
    assert!(!is_text(100, 2, 0), "a row above the bottom");
    assert!(!is_text(100, 3, 5), "a run that starts inside the row");
    assert!(is_text(0, 3, 0), "a screen without history");
    assert!(!is_text(0, 1, 0), "a row above the bottom of one");
}

/// Styled text, a link, an edit inside the row and a colored erase each turn the row into cells
/// that read the same, and the row a view holds keeps what it showed.
#[test]
fn anything_but_plain_text_turns_the_row_into_cells() {
    type Edit = fn(&mut Grid);
    let edits: [(&str, Edit); 6] = [
        ("style", |grid| {
            assert!(grid.try_put_ascii_run(b"red", Color::Indexed(1), Color::Default, PLAIN));
        }),
        ("link", |grid| {
            let link = Some(crate::hyperlink::HyperlinkId(4));
            grid.put_char_linked('l', Color::Default, Color::Default, PLAIN, link);
        }),
        ("wide edit", |grid| {
            grid.goto(3, 1);
            grid.put_char('界', Color::Default, Color::Default, PLAIN);
        }),
        ("erase in color", |grid| {
            grid.goto(3, 2);
            grid.erase_line_to_end_with(Cell::plain(' ', Color::Default, Color::Indexed(2), PLAIN));
        }),
        ("insert", |grid| grid.insert_cells(3, 1, 2)),
        ("erase start", |grid| grid.erase_line_to_start()),
    ];
    for (name, edit) in edits {
        for pinned in [false, true] {
            let make = || {
                let mut grid = Grid::new(40, 4);
                grid.set_scrollback_limit(10);
                grid.goto(3, 0);
                grid
            };
            let (mut text, mut cells) = (make(), make());
            print_run(&mut text, "abc 中 e\u{301} def");
            print_characters(&mut cells, "abc 中 e\u{301} def");
            assert!(text.row(3).packed() && !cells.row(3).packed());
            let before = cells.row(3).clone();
            let view = pinned.then(|| text.freeze_view(None));
            edit(&mut text);
            edit(&mut cells);
            assert!(!text.row(3).packed(), "{name} pinned {pinned}");
            assert!(text.rows_iter().eq(cells.rows_iter()), "{name} pinned {pinned}");
            if let Some(view) = view {
                assert_eq!(view.row_at_abs(3), Some(&before), "{name}: the view changed");
            }
        }
    }
}

/// Erasing to the end keeps a text row text. A wide character or a mark there needs its cells.
#[test]
fn an_erase_keeps_plain_text_and_its_row() {
    for (text, col, stays) in [("some words", 4, true), ("ab 中文", 3, false), ("ab 中文", 7, true)]
    {
        let mut grid = Grid::new(20, 2);
        grid.set_scrollback_limit(10);
        grid.goto(1, 0);
        print_run(&mut grid, text);
        grid.goto(1, col);
        grid.erase_line_to_end();
        assert_eq!(grid.row(1).packed(), stays, "{text} from {col}");
        assert!(grid.row(1).get_range(usize::from(col), 20).all(|cell| *cell == Cell::default()));
        print_run(&mut grid, "XY");
        let shown: String = grid.row(1).iter().map(|cell| cell.ch).collect();
        assert_eq!(shown.trim_end().chars().last(), Some('Y'), "{text} from {col}");
    }
}

/// History reserves the same bytes for a line however a program splits it, so a full budget gives
/// up the same rows. Blanks, rules and marks are where a writer's own buffers would differ.
#[test]
fn history_reserves_the_same_for_runs_and_characters() {
    let marked = format!("é{}abcdef", "e\u{301}".repeat(40));
    let (rule, blanks) = ("-".repeat(120), " ".repeat(120));
    let short = "x".to_string();
    let lines = [&marked, &rule, &blanks, &short];
    for picked in 0..=lines.len() {
        let (mut runs, mut pieces) = (Grid::new(80, 24), Grid::new(80, 24));
        let mut characters = Grid::new(80, 24);
        for grid in [&mut runs, &mut pieces, &mut characters] {
            grid.set_scrollback_limit(300);
        }
        for count in 0..700 {
            let line = lines.get(picked).unwrap_or(&lines[count % lines.len()]);
            print_run(&mut runs, line);
            for character in line.chars() {
                print_run(&mut pieces, character.encode_utf8(&mut [0; 4]));
            }
            print_characters(&mut characters, line);
            for grid in [&mut runs, &mut pieces, &mut characters] {
                next_line(grid);
            }
        }
        let expected = characters.scrollback_heap_bytes();
        assert_eq!(runs.scrollback_heap_bytes(), expected, "runs of {picked}");
        assert_eq!(pieces.scrollback_heap_bytes(), expected, "pieces of {picked}");
        assert_eq!(runs.scrollback_len(), characters.scrollback_len());
    }
}

/// Filling a row takes the wrap from the next one, which stamps that row. A combining mark after it
/// changes the first row again, so the first row's stamp stays the later one.
#[test]
fn a_mark_on_the_last_column_stamps_its_row_after_the_next() {
    for history in [0, 50] {
        for base in ["界\u{301}", "xy\u{301}\u{302}", "xy"] {
            let make = || {
                let mut grid = Grid::new(10, 2);
                grid.set_scrollback_limit(history);
                print_run(&mut grid, "abc       ");
                print_characters(&mut grid, "G");
                grid.goto(0, 8);
                grid
            };
            let (mut runs, mut characters) = (make(), make());
            let start = runs.row(0).content_seq().max(runs.row(1).content_seq());
            assert_eq!(start, characters.row(0).content_seq().max(characters.row(1).content_seq()));
            print_run(&mut runs, base);
            print_characters(&mut characters, base);
            for row in 0..2 {
                let stamps = (runs.row(row).content_seq(), characters.row(row).content_seq());
                assert_eq!(stamps.0, stamps.1, "{base} row {row} history {history}");
            }
            assert!(runs.rows_iter().eq(characters.rows_iter()));
        }
    }
}

/// Which lines a full budget gives up must not depend on how a program splits its output, also when
/// a window or a search reads the rows as they pass and when the grids stop just under or over the
/// budget. Each
/// line either arrives whole or with its first character apart, as a cut inside it would deliver it.
#[test]
fn a_budget_gives_up_the_same_lines_however_output_is_split() {
    #[derive(Clone, Copy, Debug)]
    enum Views {
        None,
        Released,
        Held,
        Searched,
    }
    let marked = format!("é{}abcdef", "e\u{301}".repeat(40));
    for (views, tail) in [
        (Views::None, 22),
        (Views::None, 21),
        (Views::Released, 0),
        (Views::Held, 0),
        (Views::Searched, 22),
    ] {
        let retained = [false, true].map(|split| {
            let mut grid = Grid::new(80, 24);
            grid.set_scrollback_limit(10_000);
            grid.goto(23, 0);
            let (mut held, mut searched) = (None, None);
            for count in 0..8_192 {
                // The first lines are one character longer, which puts the total at the edge.
                let extra = tail - usize::from(tail > 0 && count >= 3_000 && tail == 22);
                let line = format!("{marked}{}", "Q".repeat(extra));
                let rest = if split {
                    let first = line.chars().next().unwrap();
                    print_characters(&mut grid, first.encode_utf8(&mut [0; 4]));
                    &line[first.len_utf8()..]
                } else {
                    &line
                };
                print_run(&mut grid, rest);
                next_line(&mut grid);
                if count % 24 == 0 {
                    match views {
                        Views::None => {}
                        Views::Released => drop(grid.freeze_display_view(None)),
                        Views::Held => held = Some(grid.freeze_display_view(None)),
                        // The search borrows live rows, which then enter history still borrowed.
                        Views::Searched => searched = grid.freeze_small_search(0),
                    }
                }
            }
            drop((held, searched));
            (grid.scrollback_len(), grid.budget_trimmed_rows())
        });
        assert_eq!(retained[0], retained[1], "{views:?} with {tail} more characters");
    }
}

/// A full history evicts one row for each new one, so text of marked letters must not free every
/// letter's box and allocate it again. The boxes of an evicted row are kept in every form it can
/// have, and never more of them than one row needs.
#[test]
fn an_evicted_row_lends_the_boxes_of_its_marks() {
    let letters = |count: usize| {
        Line::from_flat({
            let mut cells = vec![Cell::default(); 120];
            for (index, cell) in cells[..count].iter_mut().enumerate() {
                cell.ch = char::from(b'a' + index as u8 % 26);
                cell.push_extra('\u{301}');
            }
            cells
        })
    };
    for (count, compact, kept) in [
        (40, true, 40), // packed as it left the screen
        (80, true, 80), // trimmed: more letters than a palette holds
        (119, false, 119),
    ] {
        let mut line = letters(count);
        if compact {
            line.compact_for_history(&mut None, &mut RowBuffers::default())
                .expect("the row has blanks to give up");
        }
        let mut buffers = RowBuffers::default();
        line.take_emptied(&mut buffers);
        assert_eq!(buffers.marked.len(), kept);
        letters(119).take_emptied(&mut buffers);
        assert_eq!(buffers.marked.len(), MAX_MARKED_CELLS);
        let mut cell = Cell::plain('x', Color::Default, Color::Default, CellFlags::empty());
        assert!(buffers.append_mark(&mut cell, '\u{302}'));
        assert_eq!((cell.ch, cell.extras()), ('x', Some("\u{302}")));
        assert_eq!(buffers.marked.len(), MAX_MARKED_CELLS - 1);
    }
}
