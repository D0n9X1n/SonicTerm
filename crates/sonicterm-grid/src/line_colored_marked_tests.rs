use super::*;
use crate::line::{line_colored::learned::allow_learning, RowBuffers};
use sonicterm_types::cell::{CellFlags, Color};

/// The row that writing `text` leaves in history. Its letters are known once it was written often enough.
fn written(text: &str, columns: usize) -> Line {
    let mut grid = crate::grid::Grid::new(columns as u16, 1);
    for character in text.chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
    let mut line = Line::from_flat(grid.row(0).to_vec());
    line.compact_for_history(&mut None, &mut RowBuffers::default());
    line
}

/// The table of letters is the process's, so these tests use letters that no other test marks.
///
/// Whether a line is read from its bytes or written must not show in what history holds, so each line that is
/// read gets the very storage that writing gives it, and every line that writing stores as codes is read.
#[test]
fn a_line_that_is_read_is_stored_as_if_it_was_written() {
    let _guard = allow_learning();
    let accents = "k\u{301}p\u{323}\u{302}j\u{31b} ";
    let every_mark: String =
        (0x300..=0x36f).filter_map(char::from_u32).fold(String::new(), |mut text, mark| {
            text.extend(['b', mark]);
            text
        });
    let texts = [
        accents.repeat(9),
        format!("{}   ", accents.repeat(9)),
        "plain words and one mark at the end k\u{301}".to_owned(),
        format!("   {}", accents.repeat(5)),
        "k\u{301}".repeat(63),
        "k\u{301}".repeat(64),
        "k\u{301}".repeat(65) + "x",
        every_mark,
        " \u{301} \u{302} \u{303}x".repeat(4),
        format!("k{}bp{}", "\u{301}".repeat(11), "\u{302}".repeat(3)),
        // These keep another form: a few repeats, one mark in much text, no mark, and more than one row.
        "k\u{301}".repeat(3),
        "k\u{301}".to_owned(),
        "no marks".to_owned(),
        accents.repeat(30),
        // Only the writer knows these: too many marks for a key, a mark of another block, no letter first.
        format!("k{}", "\u{301}".repeat(12)).repeat(4),
        "k\u{5b0}p\u{301}".repeat(9),
        "\u{e9}\u{301}".repeat(9),
    ];
    let mut read_count = 0;
    for columns in [24, 80, 120, 200, 300] {
        for text in &texts {
            let context = format!("{text:?} in {columns} columns");
            if text.chars().filter(|letter| (' '..='~').contains(letter)).count() > columns {
                assert!(MarkedText::read(text.as_bytes(), columns).is_none(), "{context}");
                continue;
            }
            let stored = (0..6).fold(written(text, columns), |_, _| written(text, columns));
            // A control ends the line, and the bytes behind it are not looked at.
            let output = format!("{text}\r\nmore");
            let whole = MarkedText::read(output.as_bytes(), columns)
                .filter(|read| read.bytes == text.len());
            match whole {
                Some(read) => {
                    read_count += 1;
                    let (line, allocated) = read.into_line(&mut None);
                    assert!(allocated);
                    assert_eq!(line.storage(), stored.storage(), "{context}");
                }
                None => {
                    let ascii_letters = !text.contains(['\u{5b0}', '\u{e9}']);
                    // A few repeats that fill the row are stored as codes for want of a blank to repeat.
                    let few_repeats = text.starts_with(&"k\u{301}".repeat(3));
                    let coded = matches!(stored.storage(), LineStorage::Colored(_));
                    let other_form = !coded || few_repeats || columns > USUAL_CODES;
                    assert!(other_form || !ascii_letters, "{context}");
                }
            }
        }
    }
    assert!(read_count > 25, "only {read_count} lines were read");
}

/// Reading counts no letter, or a line that is read in vain and then written would earn its letters a place
/// in half the time.
#[test]
fn a_line_read_in_vain_is_not_counted() {
    let _guard = allow_learning();
    let text = "z\u{345}\u{346}\u{347}y\u{348}\u{349}\u{34a}".to_owned() + "and more";
    for _ in 0..50 {
        assert!(MarkedText::read(text.as_bytes(), 80).is_none());
    }
    assert!(!matches!(written(&text, 80).storage(), LineStorage::Colored(_)));
}

/// A row pushed out of history lends its buffer to the next one.
#[test]
fn a_fitting_buffer_is_used_again() {
    let _guard = allow_learning();
    let text = "q\u{351}w\u{352}r\u{353}".repeat(6);
    (0..6).for_each(|_| drop(written(&text, 80)));
    let read = || MarkedText::read(text.as_bytes(), 80).expect("known letters");
    let (first, _) = read().into_line(&mut None);
    let mut spare = Some(first.storage().clone());
    let (second, allocated) = read().into_line(&mut spare);
    assert!(!allocated && spare.is_none());
    assert_eq!(first.storage(), second.storage());
}
