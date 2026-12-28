//! `text_columns` reads the end of a row from its storage; it must agree with reading every column,
//! whatever form the row is in.

use super::*;
use sonicterm_types::cell::Color;

/// The columns through the last cell that is not blank, by reading all of them.
fn by_reading(line: &Line) -> usize {
    line.iter().rposition(|cell| !droppable(cell)).map_or(0, |last| last + 1)
}

/// Every storage form of rows with text, without any, with a painted end and full to the last column.
#[test]
fn text_columns_agree_with_reading_each_column() {
    let plain =
        |character, background, flags| Cell::plain(character, Color::Default, background, flags);
    let none = CellFlags::empty();
    let blank = Cell::default();
    let ends = [
        blank.clone(),
        plain(' ', Color::Indexed(3), none),
        plain(' ', Color::Default, CellFlags::UNDERLINE),
        plain(' ', Color::Default, CellFlags::OVERLINE),
        plain('=', Color::Default, none),
    ];
    for end in ends {
        for text in ["", "a", "hello world", "=====", "x   y  "] {
            for color in [Color::Default, Color::Indexed(2)] {
                let mut cells: Vec<_> = text
                    .chars()
                    .map(|character| Cell::plain(character, color, Color::Default, none))
                    .collect();
                cells.resize(80, end.clone());
                let flat = Line::from_flat(cells);
                let expected = by_reading(&flat);
                assert_eq!(flat.text_columns(), expected, "flat {text:?} {end:?}");
                let mut trimmed = flat.clone();
                let mut ejected = flat.clone();
                let mut packed = flat.clone();
                let mut runs = Line::from_flat(Vec::new());
                *runs.row.storage_mut() = LineStorage::cluster_from_flat(flat.as_flat_slice());
                let _ = trimmed.try_trim();
                let _ =
                    ejected.compact_for_history(&mut None, &mut crate::line::RowBuffers::default());
                packed.pack_cold();
                for line in [trimmed, ejected, packed, runs] {
                    assert_eq!(line.text_columns(), expected, "{:?}", line.storage());
                }
            }
        }
    }
    assert_eq!(Line::from_flat(Vec::new()).text_columns(), 0);
}
