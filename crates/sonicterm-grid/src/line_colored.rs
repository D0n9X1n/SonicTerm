//! History rows of colored ASCII text, stored as one two-byte code per character.
//!
//! In a colored log nearly every pair of character and color occurs once in its row, so a palette of
//! the row's own cells would be as large as the cells. Tables that all rows share hold those pairs
//! instead: a fixed one for the palette colors, and one that takes in the other styles that programs
//! keep using ([`learned`]). Readers borrow their cells, and a row holds nothing but codes.

use super::{line_packed::plain_ascii, same_as_fill, Cell, CellFlags, Ejected, Line, LineStorage};
use sonicterm_types::cell::Color;

#[path = "line_colored_learned.rs"]
mod learned;

/// Codes below this are plain ASCII characters in the default colors.
const FIRST_STYLED_CODE: u16 = 128;
/// Scratch codes a row is priced from before anything is reserved: enough for a usual window, and for
/// the longest text stored this way. Clearing the longer one for every row would cost more than the row.
const USUAL_CODES: usize = 256;
const MAX_CODES: usize = 1024;
/// The most runs, the row's end included, that history stores a row as.
const MAX_RUNS: usize = 4;
/// The characters each style has a cell for: a blank up to `~`.
const FIRST_CHARACTER: u32 = 0x20;
const CHARACTERS: usize = 95;
/// Every palette foreground; then bold in the default color and in each of the sixteen ANSI colors,
/// which is how compilers, `git` and `ls` print.
const BOLD_DEFAULT: usize = 256;
const BOLD_COLORS: usize = 16;
const STYLES: usize = BOLD_DEFAULT + 1 + BOLD_COLORS;

/// Built by the compiler, so its pages come from the program's file and no pane reserves memory for it.
static STYLED_CELLS: [Cell; STYLES * CHARACTERS] = styled_cells();

const fn styled_cells() -> [Cell; STYLES * CHARACTERS] {
    let mut table = [const { Cell::plain(' ', Color::Default, Color::Default, CellFlags::empty()) };
        STYLES * CHARACTERS];
    let mut index = 0;
    while index < table.len() {
        let style = index / CHARACTERS;
        let (color, flags) = if style < BOLD_DEFAULT {
            (Color::Indexed(style as u8), CellFlags::empty())
        } else if style == BOLD_DEFAULT {
            // When: style is BOLD_DEFAULT, the character is bold in the default color.
            (Color::Default, CellFlags::BOLD)
        } else {
            // When: style is past BOLD_DEFAULT, it counts the ANSI colors.
            (Color::Indexed((style - BOLD_DEFAULT - 1) as u8), CellFlags::BOLD)
        };
        let character = (FIRST_CHARACTER as usize + index % CHARACTERS) as u8 as char;
        let blank = std::mem::replace(
            &mut table[index],
            Cell::plain(character, color, Color::Default, flags),
        );
        // A constant cannot drop the replaced cell, which owns nothing.
        std::mem::forget(blank);
        index += 1;
    }
    table
}

/// Codes from here on are cells of [`learned`] styles.
const FIRST_LEARNED_CODE: u16 = FIRST_STYLED_CODE + (STYLES * CHARACTERS) as u16;

/// The code of a blank in `cell`'s style, if a table has that style. The default style's codes are
/// the characters themselves, so its blank is where its printable characters start.
#[inline]
fn style_of(cell: &Cell) -> Option<u16> {
    if cell.bg != Color::Default {
        // When: `bg` is not Default, the fixed table lacks the style.
        return learned::first_code_of(cell);
    }
    let style = match cell.fg {
        Color::Default if cell.flags.is_empty() => {
            // When: fg is Default and no flag is set, the codes are plain characters.
            return Some(FIRST_CHARACTER as u16);
        }
        Color::Indexed(color) if cell.flags.is_empty() => usize::from(color),
        Color::Default if cell.flags == CellFlags::BOLD => BOLD_DEFAULT,
        Color::Indexed(color)
            if cell.flags == CellFlags::BOLD && usize::from(color) < BOLD_COLORS =>
        {
            BOLD_DEFAULT + 1 + usize::from(color)
        }
        _ => {
            // When: cell.fg with these flags is no listed style, only a learned one can match.
            return learned::first_code_of(cell);
        }
    };
    Some(FIRST_STYLED_CODE + (style * CHARACTERS) as u16)
}

/// `cell`'s character as an offset in its style, if the table has it and `cell` owns nothing.
#[inline]
fn character_of(cell: &Cell) -> Option<u16> {
    let offset = (cell.ch as u32).wrapping_sub(FIRST_CHARACTER);
    (offset < CHARACTERS as u32 && !cell.has_fat()).then_some(offset as u16)
}

/// The code whose cell equals `cell`, if there is one.
fn code_of(cell: &Cell) -> Option<u16> {
    Some(style_of(cell)? + character_of(cell)?)
}

/// The row's logical width, then its codes. The last code repeats to that width. The width shares the
/// buffer so that this form does not make the storage of every other row larger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColoredRow {
    width_and_codes: Vec<u16>,
}

impl ColoredRow {
    pub(super) fn bytes(&self) -> usize {
        self.width_and_codes.len() * size_of::<u16>()
    }

    /// Bytes reserved, including what a reused buffer has to spare.
    pub(super) fn capacity_bytes(&self) -> usize {
        self.width_and_codes.capacity() * size_of::<u16>()
    }

    pub(super) fn shrink_to_fit(&mut self) {
        self.width_and_codes.shrink_to_fit();
    }

    /// Columns stored; the last one repeats to the width.
    pub(super) fn stored(&self) -> usize {
        self.width_and_codes.len() - 1
    }

    /// The logical width.
    #[inline]
    pub(super) fn width(&self) -> usize {
        usize::from(self.width_and_codes[0])
    }

    #[inline]
    pub(super) fn cell(&self, column: usize) -> &'static Cell {
        let code = self.width_and_codes[(column + 1).min(self.width_and_codes.len() - 1)];
        if code >= FIRST_LEARNED_CODE {
            // When: code is FIRST_LEARNED_CODE or more, a program's own style holds the cell.
            return learned::cell(code);
        }
        match code.checked_sub(FIRST_STYLED_CODE) {
            Some(index) => &STYLED_CELLS[usize::from(index)],
            None => super::line_packed::ascii_cell(code as u8),
        }
    }

    /// Encode `cells`, the start of a row of `width` columns, into `spare`'s buffer when it fits without
    /// much waste, else into a new one. Returns whether it allocated. `None`, with nothing reserved or
    /// taken, when some cell has no code or another form is smaller. While `runs_apply` is set, a row of
    /// at most [`MAX_RUNS`] repeats is declined too; it stays set only if that alone declined the row.
    fn encode(
        cells: &[Cell],
        width: usize,
        runs_apply: &mut bool,
        spare: &mut Option<LineStorage>,
    ) -> Option<(Self, bool)> {
        if cells.len() < USUAL_CODES {
            Self::encode_in::<USUAL_CODES>(cells, width, runs_apply, spare)
        } else {
            // When: cells and the width before them exceed USUAL_CODES, only the longest scratch may do.
            Self::encode_in::<MAX_CODES>(cells, width, runs_apply, spare)
        }
    }

    #[inline(never)]
    fn encode_in<const SCRATCH: usize>(
        cells: &[Cell],
        width: usize,
        runs_apply: &mut bool,
        spare: &mut Option<LineStorage>,
    ) -> Option<(Self, bool)> {
        let ask_for_runs = std::mem::take(runs_apply);
        const SPARE_CODES: usize = 32;
        let mut scratch = [0u16; SCRATCH];
        let len = cells.len() + 1;
        let codes = scratch.get_mut(..len)?;
        codes[0] = u16::try_from(width).ok()?;
        let (mut styled, mut runs) = (0, 0);
        let (mut style, mut blank, mut previous) = (cells.first()?, 0, 0);
        for (index, (cell, slot)) in cells.iter().zip(&mut codes[1..]).enumerate() {
            if index == 0 || cell.fg != style.fg || cell.bg != style.bg || cell.flags != style.flags
            {
                // When: `cell` differs from `style`, its place in the tables is looked up, once for the run.
                let Some(code) = style_of(cell) else {
                    // When: style_of finds none, the row's styles may earn a place for the rows to come.
                    learned::note(&cells[index..]);
                    return None;
                };
                blank = code;
                style = cell;
            }
            let code = blank + character_of(cell)?;
            *slot = code;
            styled += usize::from(code >= FIRST_STYLED_CODE);
            runs += usize::from(code != previous);
            previous = code;
        }
        // A row of bytes has a header and one cell for each styled character. Text without any stays
        // there, so that how the output was split cannot decide a row's form and with it its size.
        let bytes = len * size_of::<u16>();
        let packed = size_of::<super::PackedRow>() + cells.len() + styled * size_of::<Cell>();
        if styled == 0 || bytes > packed {
            // When: `styled` is zero or `packed` is less than `bytes`, leave the row to that form.
            return None;
        }
        if ask_for_runs && runs <= MAX_RUNS && runs * size_of::<super::Cluster>() < bytes {
            // When: ask_for_runs is set and `runs` are few, they may store the row in less.
            *runs_apply = true;
            return None;
        }
        let reused = match spare.take() {
            Some(LineStorage::Colored(row))
                if (len..=len * 2 + SPARE_CODES).contains(&row.width_and_codes.capacity()) =>
            {
                Some(row.width_and_codes)
            }
            other => {
                // Another form or an unsuitable size stays with the caller.
                *spare = other;
                None
            }
        };
        let allocated = reused.is_none();
        let mut stored = reused.unwrap_or_else(|| Vec::with_capacity(len));
        stored.clear();
        stored.extend_from_slice(codes);
        Some((Self { width_and_codes: stored }, allocated))
    }
}

impl LineStorage {
    /// Resize a colored row. Returns false only after converting one whose new `fill` has no code to
    /// flat storage.
    pub(super) fn resize_colored(&mut self, width: usize, fill: &Cell) -> bool {
        let Self::Colored(row) = self else { unreachable!("colored resize") };
        if width == 0 {
            // When: width is zero, no code is left to repeat.
            self.clear();
            return true;
        }
        let Ok(stored_width) = u16::try_from(width) else {
            // When: `width` is wider than a grid can be, the row takes the ordinary flat path.
            self.to_flat();
            return false;
        };
        let len = row.width();
        let codes = &mut row.width_and_codes;
        if width < len {
            // No code is half of a wide pair, so any column can be the last one.
            codes.truncate(width + 1);
            super::shrink_vec_if_excessive(codes);
        } else if code_of(fill) != codes.last().copied() {
            // When: `fill` differs from the repeated end, that end must be written out before it.
            let Some(code) = code_of(fill) else {
                // When: `fill` has no code, the row takes the ordinary flat path.
                self.to_flat();
                return false;
            };
            let end = codes[codes.len() - 1];
            codes.reserve_exact(len + 2 - codes.len());
            codes.resize(len + 1, end);
            codes.push(code);
        }
        codes[0] = stored_width;
        true
    }
}

impl Line {
    /// Store a flat row of colored text as codes, reusing `spare`'s buffer when it fits. Any other row
    /// is left as it is, and so is one of a few repeats while `runs_apply`, which stays set only then.
    pub(super) fn color_for_history(
        &mut self,
        runs_apply: &mut bool,
        spare: &mut Option<LineStorage>,
    ) -> Option<Ejected> {
        let ask_for_runs = std::mem::take(runs_apply);
        let LineStorage::Flat(cells) = self.row.storage() else {
            // When: storage is not Flat, the row already has a compact representation.
            return None;
        };
        let fill = cells.last()?;
        // Most rows of another kind already differ in their first cell, which saves reading the rest.
        if style_of(&cells[0]).is_none() {
            // When: style_of finds none, the row's styles may earn a place for the rows to come.
            learned::note(cells);
            return None;
        }
        character_of(&cells[0])?;
        let text = &cells[..self.row.tail_start()];
        if self.row.plain() || text.iter().chain([fill]).all(plain_ascii) {
            // When: the row is plain, bytes store it in less.
            return None;
        }
        let last = text.iter().rposition(|cell| !same_as_fill(cell, fill))?;
        let stored = (last + 2).min(cells.len());
        *runs_apply = ask_for_runs;
        let (row, allocated) =
            ColoredRow::encode(&cells[..stored], cells.len(), runs_apply, spare)?;
        let mut released = std::mem::take(self.as_vec_mut());
        // SAFETY: every stored cell has a code, so none owns rare attributes, and the fill is one of them.
        unsafe { super::refill_prefix(&mut released, stored) };
        self.row.set_unboxed_storage(LineStorage::Colored(row));
        Some(Ejected { cells: released, allocated })
    }

    /// The same for a row that has already left the screen, flat or trimmed. Returns whether it changed.
    pub(super) fn color_cold(&mut self) -> bool {
        let (cells, len) = match self.row.storage() {
            LineStorage::Flat(cells) => (cells, cells.len()),
            LineStorage::Trimmed { cells, len } => (cells, *len),
            _ => {
                // When: storage has another form, it is compact already.
                return false;
            }
        };
        let Some(fill) = cells.last() else {
            // When: `cells` is empty, there is nothing to store.
            return false;
        };
        let last = cells.iter().rposition(|cell| !same_as_fill(cell, fill));
        let stored = last.map_or(1, |index| index + 2).min(cells.len());
        let Some((row, _)) = ColoredRow::encode(&cells[..stored], len, &mut false, &mut None)
        else {
            // When: encode declines, keep the source's exact storage.
            return false;
        };
        self.row.set_unboxed_storage(LineStorage::Colored(row));
        true
    }
}

#[cfg(test)]
#[path = "line_colored_tests.rs"]
mod line_colored_tests;
