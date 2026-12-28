//! Colored history rows: which cells have a code, that a stored row reads as the cells it replaced,
//! which rows stay in other forms, and later resizes.

use super::*;
use crate::hyperlink::HyperlinkId;
use crate::line::RowBuffers;

fn styled(character: char, color: Color, flags: CellFlags) -> Cell {
    Cell::plain(character, color, Color::Default, flags)
}

/// `words` in turn, each in the next palette color from `color` on, with plain blanks between them and
/// up to `width`: a line as a colored log prints it.
fn log_line(words: &str, color: u8, width: usize) -> Vec<Cell> {
    let mut row = Vec::new();
    for (index, word) in words.split(' ').enumerate() {
        let color = Color::Indexed(color.wrapping_add(index as u8));
        row.extend(word.chars().map(|character| styled(character, color, CellFlags::empty())));
        row.push(Cell::default());
    }
    row.resize(width, Cell::default());
    row
}

const WORDS: &str = "0042 task 08 total=007266 log data 0123456789 abcdef";

fn stored(line: &Line) -> &ColoredRow {
    let LineStorage::Colored(row) = line.storage() else {
        panic!("the row must be stored as codes")
    };
    row
}

/// A code is worth storing only if it names exactly the cell it replaced: each cell of the table must
/// lead back to its own place, and no two places may hold the same cell.
#[test]
fn every_code_names_one_cell_and_that_cell_only() {
    for (index, cell) in STYLED_CELLS.iter().enumerate() {
        assert_eq!(code_of(cell), Some(FIRST_STYLED_CODE + index as u16), "{cell:?}");
    }
    for character in ' '..='~' {
        assert_eq!(
            code_of(&styled(character, Color::Default, CellFlags::empty())),
            Some(character as u16)
        );
    }
}

/// A cell outside the table keeps its row in another form, because a near match would change what is
/// drawn, copied or opened.
#[test]
fn a_cell_the_table_lacks_keeps_its_row_in_another_form() {
    let mut linked = styled('x', Color::Indexed(1), CellFlags::empty());
    linked.set_hyperlink(Some(HyperlinkId(1)));
    let mut marked = styled('x', Color::Indexed(1), CellFlags::empty());
    marked.set_extras(Some("\u{301}".into()));
    let odd = [
        linked,
        marked,
        styled('é', Color::Indexed(1), CellFlags::empty()),
        styled('x', Color::Rgb(1, 2, 3), CellFlags::empty()),
        styled('x', Color::Indexed(1), CellFlags::UNDERLINE),
        styled('x', Color::Indexed(16), CellFlags::BOLD),
        styled('x', Color::Default, CellFlags::PROMPT_INPUT),
        Cell::plain('x', Color::Indexed(1), Color::Indexed(2), CellFlags::empty()),
    ];
    for cell in odd {
        let mut row = log_line(WORDS, 20, 120);
        row[10] = cell;
        let mut line = Line::from_flat(row.clone());
        assert!(
            line.color_for_history(&mut false, &mut None, &mut RowBuffers::default()).is_none(),
            "{:?}",
            row[10]
        );
        assert_eq!(line.to_vec(), row, "a refused row is left as it was");
    }
}

/// Text without color packs in half the space as bytes, and a bar of one character as a run.
#[test]
fn rows_that_another_form_stores_in_less_stay_there() {
    let mut plain = log_line(WORDS, 20, 120);
    for cell in &mut plain {
        cell.fg = Color::Default;
    }
    let bar = vec![styled('=', Color::Indexed(4), CellFlags::empty()); 120];
    for row in [plain, bar] {
        let mut line = Line::from_flat(row.clone());
        line.compact_for_history(&mut None, &mut RowBuffers::default())
            .expect("both have a compact form");
        assert!(!matches!(line.storage(), LineStorage::Colored(_)));
        assert_eq!(line.to_vec(), row);
    }
}

/// Two bars that fill the row have no blank end to trim, so runs do not apply and codes must: left as
/// cells, the row would keep twelve times the memory.
#[test]
fn repeats_without_a_blank_end_are_stored_as_codes() {
    let bar =
        |color| std::iter::repeat_n(styled('=', Color::Indexed(color), CellFlags::empty()), 60);
    let row: Vec<Cell> = bar(4)
        .chain(bar(5).take(59))
        .chain([styled('>', Color::Indexed(5), CellFlags::empty())])
        .collect();
    let mut line = Line::from_flat(row.clone());
    line.compact_for_history(&mut None, &mut RowBuffers::default()).unwrap();
    assert_eq!(stored(&line).bytes(), 2 * 121);
    assert_eq!(line.to_vec(), row);
}

/// The stored row must read as its cells through every reader, and give back a buffer of blanks: the
/// grid writes the next screen row into it without clearing it.
#[test]
fn a_colored_row_reads_as_before_and_returns_its_buffer_blank() {
    let mut full = log_line(&WORDS.repeat(3), 20, 200);
    full.truncate(120);
    let bold = log_line(WORDS, 0, 120)
        .into_iter()
        .map(|mut cell| {
            cell.flags.set(CellFlags::BOLD, cell.fg != Color::Default);
            cell
        })
        .collect();
    for (row, codes) in [(log_line(WORDS, 20, 120), 53), (bold, 53), (full, 120)] {
        let mut line = Line::from_flat(row.clone());
        line.set_content_seq(7);
        line.set_soft_wrapped_from_previous(true);
        let ejected = line
            .compact_for_history(&mut None, &mut RowBuffers::default())
            .expect("the row has a compact form");
        assert_eq!(stored(&line).bytes(), 2 * (codes + 1));
        assert_eq!(ejected.cells, vec![row[119].clone(); 120]);
        assert_eq!(
            (line.len(), line.content_seq(), line.soft_wrapped_from_previous()),
            (120, 7, true)
        );
        assert_eq!(line.to_vec(), row);
        assert!(line.iter().rev().eq(row.iter().rev()));
        assert!(line.get_range(50, 60).eq(&row[50..60]));
        assert_eq!((line.get(119), line.get(120)), (Some(&row[119]), None));
        assert_eq!(line.storage().iter().collect::<Vec<_>>(), row);
        assert_eq!(line.fat_attribute_bytes(), 0);
        // An edit needs cells of its own; the table is shared by every row.
        line[3] = styled('!', Color::Indexed(9), CellFlags::empty());
        assert_eq!((line[2].clone(), line[3].ch), (row[2].clone(), '!'));
    }
}

/// History at its limit stores one row and drops one for every line printed, so a log of similar lines
/// must not allocate for each. A buffer far too large is not kept, because the row would hold it.
#[test]
fn an_evicted_colored_row_lends_its_buffer_to_one_of_similar_length() {
    let mut oldest = Line::from_flat(log_line(WORDS, 20, 120));
    oldest.compact_for_history(&mut None, &mut RowBuffers::default()).unwrap();
    let mut spare = Some(oldest.take_emptied(&mut RowBuffers::default()));
    let mut line = Line::from_flat(log_line(&WORDS[5..], 90, 120));
    assert!(!line.compact_for_history(&mut spare, &mut RowBuffers::default()).unwrap().allocated);
    assert!(spare.is_none());
    assert_eq!(line.to_vec(), log_line(&WORDS[5..], 90, 120));

    let mut wide = Line::from_flat(log_line(&WORDS.repeat(9), 20, 500));
    wide.compact_for_history(&mut None, &mut RowBuffers::default()).unwrap();
    let mut spare = Some(wide.take_emptied(&mut RowBuffers::default()));
    assert!(line_after(&mut spare).allocated && spare.is_some());
}

fn line_after(spare: &mut Option<LineStorage>) -> Ejected {
    Line::from_flat(log_line(WORDS, 20, 120))
        .compact_for_history(spare, &mut RowBuffers::default())
        .unwrap()
}

/// A row a view was reading leaves the screen as cells, or trimmed. The later pass must store it the
/// same way, or one look at the screen would keep the larger form for good.
#[test]
fn the_cold_pass_stores_a_row_as_leaving_the_screen_would() {
    let row = log_line(WORDS, 20, 120);
    let mut ejected = Line::from_flat(row.clone());
    ejected.compact_for_history(&mut None, &mut RowBuffers::default()).unwrap();
    let mut trimmed = Line::from_flat(row.clone());
    assert!(trimmed.try_trim().is_some() && trimmed.is_trimmed());
    for mut late in [Line::from_flat(row.clone()), trimmed] {
        assert!(late.pack_cold());
        assert_eq!(stored(&late), stored(&ejected));
        assert_eq!(late.to_vec(), row);
    }
}

/// A window that changes width resizes all of history. Every width and every new fill must read as the
/// same row of cells would, and a fill with a code must not expand the row.
#[test]
fn a_resized_colored_row_reads_as_its_cells_would() {
    let red = styled(' ', Color::Indexed(1), CellFlags::empty());
    let background = Cell::plain(' ', Color::Default, Color::Indexed(4), CellFlags::empty());
    let source = log_line(WORDS, 20, 120);
    for (fill, coded) in [(Cell::default(), true), (red, true), (background, false)] {
        for first in [0, 1, 20, 53, 54, 119, 121, 200] {
            for second in [1, 60, 121, 300] {
                let mut line = Line::from_flat(source.clone());
                line.compact_for_history(&mut None, &mut RowBuffers::default()).unwrap();
                let mut model = Line::from_flat(source.clone());
                for width in [first, second] {
                    line.resize(width, fill.clone());
                    model.resize(width, fill.clone());
                    assert_eq!(line.to_vec(), model.to_vec(), "{first} then {second}: {fill:?}");
                }
                if coded && first > 0 {
                    assert!(matches!(line.storage(), LineStorage::Colored(_)));
                }
            }
        }
    }
}

/// `text` as a syntax highlighter prints it: each word in the next of five 24-bit colors, on a background
/// that reaches the window's edge.
fn highlighted(text: &str, blue: u8, width: usize) -> Vec<Cell> {
    let background = Color::Rgb(30, 30, blue);
    let mut row = Vec::new();
    for (index, word) in text.split(' ').enumerate() {
        let color = Color::Rgb(200, 40 * (index % 5) as u8, blue);
        let cell = |character| Cell::plain(character, color, background, CellFlags::empty());
        row.extend(word.chars().map(cell));
        row.push(Cell::plain(' ', Color::Default, background, CellFlags::empty()));
    }
    row.resize(width, Cell::plain(' ', Color::Default, background, CellFlags::empty()));
    row
}

/// Highlighted source is the output with the most colors, and a program prints it in the same few styles.
/// Once they are known, a row takes two bytes for each character, reads back as it was, and grows and
/// shrinks with the window.
#[test]
fn a_programs_own_styles_become_codes_once_they_keep_coming_back() {
    let _learning = learned::allow_learning();
    let row = highlighted("let total = items.iter().map(price).sum(); // cents", 77, 120);
    let store = || {
        let mut line = Line::from_flat(row.clone());
        line.color_for_history(&mut false, &mut None, &mut RowBuffers::default()).map(|_| line)
    };
    assert!(store().is_none(), "styles seen once stay in the row");
    let mut line = (0..400).find_map(|_| store()).expect("styles that come back get codes");
    assert_eq!(line.to_vec(), row);
    assert!(line.approx_byte_size() * 8 < 120 * size_of::<Cell>());

    let fill = row[119].clone();
    line.resize(60, fill.clone());
    assert_eq!(line.to_vec(), row[..60]);
    line.resize(100, fill.clone());
    let mut grown = row[..60].to_vec();
    grown.resize(100, fill);
    assert_eq!(line.to_vec(), grown);
    assert!(matches!(line.storage(), LineStorage::Colored(_)));
}

/// A color gradient has a new color in every column. Its styles must stay with the row, or a few screens of
/// it would take the room that a program's lasting styles need.
#[test]
fn a_gradient_takes_no_shared_room() {
    let _learning = learned::allow_learning();
    let row: Vec<Cell> = (0..120)
        .map(|column| styled('#', Color::Rgb(column, 255 - column, 99), CellFlags::empty()))
        .collect();
    for _ in 0..100 {
        let mut line = Line::from_flat(row.clone());
        assert!(line
            .color_for_history(&mut false, &mut None, &mut RowBuffers::default())
            .is_none());
        assert_eq!(line.to_vec(), row);
    }
}
