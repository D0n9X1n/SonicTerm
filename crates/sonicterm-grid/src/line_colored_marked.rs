//! History rows made from output directly, for lines of ASCII letters with combining marks.
//!
//! Writing such a line gives each marked letter a box, which its row needs only until history names the letter
//! by its code. A line that scrolls away unseen is therefore named from its bytes, as long as every one of its
//! letters is known already. Any other line is written, which also counts the letters it lacks.

use super::{
    shared, Cell, ColoredRow, Line, LineStorage, PackedRow, CODE_BYTES, MAX_RUNS, USUAL_CODES,
};
use crate::line::Cluster;
use sonicterm_types::{cell::MARK_BOX_BYTES, ClusterText};

/// A line's codes before anything is reserved for them.
pub(crate) struct MarkedText {
    /// The row's width, then its codes.
    width_and_codes: [u16; USUAL_CODES],
    /// How many of those are used.
    len: usize,
    /// The bytes of output the line took, without its end.
    pub(crate) bytes: usize,
}

/// The length of the combining marks at the start of `text`: those of the block U+0300 to U+036F, which join
/// any letter before them and which most accents in Latin text are.
#[inline]
fn marks_len(text: &[u8]) -> usize {
    let marks = text.as_chunks::<2>().0.iter();
    2 * marks.take_while(|mark| matches!(mark, [0xcc, 0x80..=0xbf] | [0xcd, 0x80..=0xaf])).count()
}

/// Whether the character at the start of `text` can be such a mark.
pub(crate) fn starts_with_mark(text: &[u8]) -> bool {
    marks_len(&text[..text.len().min(2)]) > 0
}

impl MarkedText {
    /// The line at the start of `text`, or `None` unless its row of `columns` would be stored as codes once
    /// written: it has marks, fits with a blank behind it, and each marked letter has a code.
    pub(crate) fn read(text: &[u8], columns: usize) -> Option<Self> {
        let mut width_and_codes = [0u16; USUAL_CODES];
        width_and_codes[0] = u16::try_from(columns).ok()?;
        let codes = &mut width_and_codes[1..];
        let limit = codes.len().min(columns);
        // Columns up to the last that is not blank, and those with marks.
        let (mut column, mut used, mut marked, mut bytes) = (0, 0, 0, 0);
        while let Some(&letter @ b' '..=b'~') = text.get(bytes) {
            if column == limit {
                // When: `column` reaches the limit, the line needs another row or a longer form.
                return None;
            }
            bytes += 1;
            let marks = marks_len(&text[bytes..]);
            codes[column] = if marks == 0 {
                u16::from(letter)
            } else {
                // When: `marks` follow, the letter and they are one cell.
                let key = ClusterText::short_key_of(&text[bytes..bytes + marks])?;
                bytes += marks;
                marked += 1;
                shared::known_code(char::from(letter), key)?
            };
            column += 1;
            if marks > 0 || letter != b' ' {
                used = column;
            }
        }
        // The blank that repeats to the width.
        *codes[..limit].get_mut(used)? = u16::from(b' ');
        let stored = used + 1;
        let runs = 1 + codes[..stored].windows(2).filter(|pair| pair[0] != pair[1]).count();
        let len = stored + 1;
        // The same choice between the forms of a row as in `ColoredRow::encode`.
        let packed =
            size_of::<PackedRow>() + stored + marked * (size_of::<Cell>() + MARK_BOX_BYTES);
        let few_runs = runs <= MAX_RUNS && runs * size_of::<Cluster>() < len * CODE_BYTES;
        (marked > 0 && len * CODE_BYTES <= packed && !few_runs).then_some(Self {
            width_and_codes,
            len,
            bytes,
        })
    }

    /// The row, in `spare`'s buffer when that fits, and whether it allocated.
    pub(crate) fn into_line(self, spare: &mut Option<LineStorage>) -> (Line, bool) {
        let (row, allocated) = ColoredRow::store(&self.width_and_codes[..self.len], spare);
        let mut line = Line::from_flat(Vec::new());
        line.row.set_unboxed_storage(LineStorage::Colored(row));
        (line, allocated)
    }
}

#[cfg(test)]
#[path = "line_colored_marked_tests.rs"]
mod line_colored_marked_tests;
