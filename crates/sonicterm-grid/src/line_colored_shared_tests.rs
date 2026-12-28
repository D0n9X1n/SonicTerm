use super::*;
use crate::line::line_colored::learned::allow_learning;
use crate::line::{Line, LineStorage, RowBuffers};

/// The cells of `text`, padded with blanks to `width` columns.
fn row_of(text: &str, width: usize) -> Vec<Cell> {
    let mut grid = crate::grid::Grid::new(width as u16, 1);
    for character in text.chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
    grid.row(0).to_vec()
}

/// The bytes a flat row of `cells` takes after the pass over cold history.
fn cold_bytes(cells: &[Cell]) -> usize {
    let mut line = Line::from_flat(cells.to_vec());
    line.pack_cold();
    assert_eq!(line.to_vec(), cells, "any form reads the same");
    line.storage().approx_capacity_byte_size() + line.storage().fat_attribute_bytes()
}

/// Texts that fill most of a row, and the bytes that a row of their own cells must take at least.
const TEXTS: [&str; 3] = [
    "界面文字很长所以要用两个字节来保存每一列而不是二十四个字节这样历史记录就小得多了",
    "Съешь же ещё этих мягких французских булок, да выпей чаю",
    "Phở bò tái nạm gầu, bún chả Hà Nội và cà phê sữa đá",
];

/// A text whose characters came back often enough takes two bytes a column. Before that, and always for
/// a style or a link, the row keeps its own cells.
#[test]
fn a_known_script_takes_two_bytes_a_column() {
    let _guard = allow_learning();
    for text in TEXTS {
        let decomposed: String = text
            .chars()
            .flat_map(|character| match character {
                'ở' => vec!['ơ', '\u{309}'],
                'ạ' => vec!['a', '\u{323}'],
                'ầ' => vec!['a', '\u{302}', '\u{300}'],
                other => vec![other],
            })
            .collect();
        let cells = row_of(&decomposed, 100);
        let first = cold_bytes(&cells);
        for _ in 0..SIGHTINGS {
            cold_bytes(&cells);
        }
        let known = cold_bytes(&cells);
        assert!(known <= 2 * 101 && known < first, "{text}: {first} bytes, then {known}");
    }
    let mut linked = row_of(TEXTS[0], 100);
    for cell in &mut linked {
        cell.set_hyperlink(Some(crate::hyperlink::HyperlinkId(7)));
    }
    let mut red = row_of(TEXTS[0], 100);
    red.iter_mut().for_each(|cell| cell.fg = Color::Indexed(1));
    for row in [linked, red] {
        assert!((0..=SIGHTINGS).all(|_| cold_bytes(&row) > 2 * 101));
    }
}

/// Letters with marks are named by codes as their row leaves the screen, and their boxes are kept for the
/// letters to come. Other text waits, because a lookup for each character would slow a flood.
#[test]
fn marked_letters_are_named_as_their_row_leaves() {
    let _guard = allow_learning();
    let marked = row_of(&"e\u{301}o\u{323}\u{302}u\u{31b}".repeat(20), 100);
    let mut buffers = RowBuffers::default();
    let mut eject = |cells: &[Cell]| {
        let mut line = Line::from_flat(cells.to_vec());
        line.compact_for_history(&mut None, &mut buffers).expect("the row has blanks");
        assert_eq!(line.to_vec(), cells);
        matches!(line.storage(), LineStorage::Colored(_))
    };
    let named: Vec<bool> = (0..3).map(|_| eject(&marked)).collect();
    assert_eq!(named, [false, true, true], "each letter comes twenty times in one row");
    let mut chinese = Line::from_flat(row_of(TEXTS[0], 100));
    // Written text is known to own no boxes, which a test's cells must be told.
    chinese.row.set_unboxed();
    for _ in 0..=SIGHTINGS {
        let mut line = chinese.clone();
        line.compact_for_history(&mut None, &mut RowBuffers::default());
        assert!(!matches!(line.storage(), LineStorage::Colored(_)));
    }
}

/// A cell that never comes back gets no place, however many of them there are, so random output cannot
/// take the table from the texts of this session.
#[test]
fn random_characters_take_no_places() {
    let _guard = allow_learning();
    let mut named = 0;
    for number in 0..40_000u32 {
        let mut cell = Cell::plain('a', Color::Default, Color::Default, CellFlags::empty());
        for mark in [number % 112, number / 112 % 112, number / 12_544] {
            cell.push_extra(char::from_u32(0x300 + mark).expect("a combining mark"));
        }
        named += u32::from(code_of(&cell).is_some());
    }
    assert!(named < 40, "{named} of 40,000 cells seen once got a place");
}

/// A code names exactly the cell it was given for: the character, all its marks, and which half of a wide
/// character it is.
#[test]
fn every_code_names_its_own_cell() {
    let _guard = allow_learning();
    let cells = row_of("ąa\u{328}a\u{328}\u{301}漢汉ßẞ─│", 20);
    let codes: Vec<Option<u16>> =
        cells.iter().map(|cell| (0..=SIGHTINGS).filter_map(|_| code_of(cell)).last()).collect();
    for (cell, code) in cells.iter().zip(&codes).filter(|(cell, _)| outside_styles(cell)) {
        assert_eq!(super::cell(code.expect("the cell came back")), cell);
    }
    let mut long = cells[0].clone();
    (0..12).for_each(|_| long.push_extra('\u{301}'));
    assert!((0..=SIGHTINGS).all(|_| code_of(&long).is_none()), "the table's size stays bounded");
}

/// Cutting a row of codes inside a wide character leaves no half of it.
#[test]
fn a_cut_wide_character_is_repaired() {
    let _guard = allow_learning();
    let cells = row_of(&"漢".repeat(30), 80);
    let mut line = Line::from_flat(cells);
    (0..=SIGHTINGS).for_each(|_| {
        line.pack_cold();
    });
    assert!(matches!(line.storage(), LineStorage::Colored(_)));
    for (columns, last) in [(40, '漢'), (31, '漢')] {
        let mut cut = line.clone();
        cut.resize(columns, Cell::default());
        assert_eq!(cut.len(), columns);
        let cut = cut.to_vec();
        assert!(!cut[columns - 1].flags.contains(CellFlags::WIDE), "{columns} columns");
        assert_eq!(cut[columns - 2 - columns % 2].ch, last);
        let mut grown = line.clone();
        grown.resize(100, Cell::default());
        assert_eq!(grown.to_vec()[..80], line.to_vec());
    }
}
