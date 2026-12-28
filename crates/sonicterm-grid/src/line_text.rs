//! Rows written as text codes from their first character.
//!
//! A program that prints a lot scrolls most rows away before anything reads them. Written as
//! cells, each such row is stored at 24 bytes a column, packed into about one byte a character as
//! it leaves, and blanked again. The bottom row therefore starts as codes, in one buffer with room
//! for a whole row, and becomes cells only when something other than plain text reaches it. History
//! gets an exact copy, stored as packing the same cells would store it.

use super::{
    line_packed::{plain_ascii, FIRST_PALETTE_CODE, MAX_PALETTE_CELLS},
    Cell, CellFlags, Line, LineStorage, PackedRow,
};
use crate::grid::{printable_ascii_len, MAX_GRID_AXIS};
use sonicterm_types::cell::{Color, MARK_BOX_BYTES};

const BLANK: u8 = b' ';
/// The widths a text row can have.
const TEXT_COLUMNS: std::ops::RangeInclusive<usize> = 3..=MAX_GRID_AXIS as usize;

/// Emptied row buffers that wait for the next row, so a flood allocates nothing. At most one of
/// each is kept.
#[derive(Debug, Default)]
pub(crate) struct RowBuffers {
    /// The buffer text is written in, which has room for a whole row.
    codes: Option<Box<PackedRow>>,
    /// A whole row of default blanks.
    blank: Option<Vec<Cell>>,
    /// Replaced cells that own only a box, which the next combining mark, link or underline color
    /// can use.
    marked: Vec<Cell>,
    /// A line whose tabs are written as blanks, on its way to history.
    pub(crate) expanded: Vec<u8>,
}

/// The most boxes kept: about one row of linked text.
const MAX_MARKED_CELLS: usize = 128;
impl RowBuffers {
    /// Drop the cells of an evicted row, whose buffer another row takes next, and keep their boxes.
    pub(crate) fn empty(&mut self, cells: &mut Vec<Cell>) {
        for cell in cells.drain(..) {
            self.keep(cell);
        }
    }

    /// Make the first `stored` cells copies of the last one, and keep the boxes they owned. When the last
    /// one owns a box itself, no cell is a blank to go on with, and all are dropped.
    pub(super) fn blank_prefix(&mut self, cells: &mut Vec<Cell>, stored: usize) {
        let Some(fill) = cells.last().filter(|fill| !fill.has_fat()).cloned() else {
            // When: the last cell has a box, or there is none, the buffer alone is left.
            self.empty(cells);
            return;
        };
        for cell in &mut cells[..stored] {
            self.replace(cell, fill.clone());
        }
    }

    /// Keep `cell` for its box when it owns only one and there is room, else drop it.
    #[inline]
    fn keep(&mut self, cell: Cell) {
        if self.marked.len() < MAX_MARKED_CELLS && cell.rare_heap_bytes() == MARK_BOX_BYTES {
            // One allocation serves the grid's whole life.
            self.marked.reserve_exact(MAX_MARKED_CELLS - self.marked.len());
            self.marked.push(cell);
        }
    }

    /// Put `cell` in the place of `slot`, and keep a box that `slot` owned.
    #[inline]
    pub(crate) fn replace(&mut self, slot: &mut Cell, cell: Cell) {
        let old = std::mem::replace(slot, cell);
        self.keep(old);
    }

    /// Join a combining `mark` to `cell`, in a kept box when it needs one. Returns false when its
    /// cluster is full.
    #[inline]
    pub(crate) fn append_mark(&mut self, cell: &mut Cell, mark: char) -> bool {
        if !cell.has_fat() {
            // When: has_fat is false, the mark needs a box this cell does not own yet.
            if let Some(mut boxed) = self.marked.pop() {
                // When: marked had a box, it holds the mark and nothing is allocated.
                boxed.reuse_with_mark(cell, mark);
                *cell = boxed;
                return true;
            }
        }
        crate::grid::append_mark(cell, mark)
    }

    /// Give `slot`, which is about to be written with rare attributes, a kept box if it has none.
    #[inline]
    pub(crate) fn lend_box(&mut self, slot: &mut Cell) {
        if !slot.has_fat() {
            if let Some(kept) = self.marked.pop() {
                *slot = kept;
            }
        }
    }

    /// Keep `cells`, a whole row of default blanks, unless one is already waiting.
    fn keep_blank(&mut self, cells: Vec<Cell>) {
        self.blank.get_or_insert(cells);
    }

    /// Give up the waiting row of blanks.
    pub(crate) fn take_blank(&mut self) -> Option<Vec<Cell>> {
        self.blank.take()
    }

    /// The heap bytes waiting here.
    pub(crate) fn capacity_bytes(&self) -> usize {
        self.codes.as_ref().map_or(0, |row| row.capacity_bytes())
            + self.blank.as_ref().map_or(0, |cells| cells.capacity() * size_of::<Cell>())
            + self.marked.capacity() * size_of::<Cell>()
            + self.marked.len() * MARK_BOX_BYTES
            + self.expanded.capacity()
    }

    /// An empty text row of `len` columns.
    fn text(&mut self, len: usize) -> LineStorage {
        let mut row = self.codes.take().unwrap_or_else(|| Box::new(PackedRow::empty()));
        row.codes.reserve_exact(len);
        row.codes.push(BLANK);
        LineStorage::Packed { row, len }
    }
}

/// The codes a row of `columns` that starts with ASCII `text` keeps, and the one that fills its rest.
#[inline]
fn text_and_fill(text: &[u8], columns: usize) -> (&[u8], u8) {
    let fill = text.get(columns - 1).copied().unwrap_or(BLANK);
    let kept = text.iter().rposition(|code| *code != fill).map_or(0, |last| last + 1);
    (&text[..kept], fill)
}

/// What a run of characters did to a text row.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct TextRun {
    /// Columns filled.
    pub(crate) columns: usize,
    /// Bytes of the text taken.
    pub(crate) bytes: usize,
    /// Characters taken, combining marks included.
    pub(crate) characters: u64,
    /// The last character taken.
    pub(crate) last: Option<char>,
    /// The next character needs a palette cell, and none is left.
    pub(crate) full: bool,
}

/// How many columns `character` takes; `usize::MAX` for a control character.
#[inline]
pub(crate) fn character_columns(character: char) -> usize {
    match character {
        ' '..='~' => 1,
        '\u{4e00}'..='\u{9fff}' => 2,
        '\u{2500}'..='\u{259f}' => 1,
        '\u{300}'..='\u{36f}' => 0,
        '\u{3041}'..='\u{3096}' | '\u{30a1}'..='\u{30fa}' | '\u{ac00}'..='\u{d7a3}' => 2,
        // A control character has no width, and only the scalar writer gives it a cell.
        _ => unicode_width::UnicodeWidthChar::width(character).unwrap_or(usize::MAX),
    }
}

impl Line {
    /// Move the boxes this flat row's cells own into `buffers`, before all of them are replaced.
    pub(crate) fn keep_boxes(&mut self, buffers: &mut RowBuffers) {
        if self.row.unboxed() || !matches!(self.row.storage(), LineStorage::Flat(_)) {
            // When: the row is unboxed or not Flat, there is no box to move.
            return;
        }
        for slot in self.as_vec_mut().iter_mut().filter(|slot| slot.has_fat()) {
            buffers.replace(slot, Cell::default());
        }
        self.row.set_unboxed();
    }

    /// Whether nothing is written on this row yet, and plain text would be written as codes.
    pub(crate) fn is_blank_text(&self) -> bool {
        match self.row.storage() {
            LineStorage::Packed { row, .. } => row.codes == [BLANK],
            _ => self.starts_text(),
        }
    }

    /// A row of `columns` that starts with printable ASCII `text`, stored as [`Self::pack_text_for_history`]
    /// would, in the buffers of `spare` when they fit. Returns whether it allocated as well.
    pub(crate) fn history_text(
        text: &[u8],
        columns: usize,
        spare: &mut Option<LineStorage>,
    ) -> (Self, bool) {
        let (kept, fill) = text_and_fill(text, columns);
        let (mut row, allocated) = PackedRow::reuse(spare, kept.len() + 1);
        row.codes.extend_from_slice(kept);
        row.codes.push(fill);
        let mut line = Self::from_flat(Vec::new());
        *line.row.storage_mut() = LineStorage::Packed { row, len: columns };
        (line, allocated)
    }

    /// A row of `columns` with `text`, which [`Self::pack_text_for_history`] can store as text. `None` when it
    /// does not fit on one row, its cells would be smaller, or a letter has marks: how such a row is stored depends on how
    /// it was written.
    pub(crate) fn text_of(text: &str, columns: usize, buffers: &mut RowBuffers) -> Option<Self> {
        let mut line = Self::from_flat(Vec::new());
        *line.row.storage_mut() = buffers.text(columns);
        let run = line.write_text(0, text, false, buffers);
        let LineStorage::Packed { row, .. } = line.row.storage_mut() else {
            unreachable!("written as text above")
        };
        // Packing judges the row without its trailing blanks, so they must not count here either.
        row.drop_repeated_fill();
        if run.bytes == text.len() && row.fat == 0 && row.saves() && row.ends_plain() {
            // When: the whole run fits, needs no box and `row` saves memory, history can take it.
            return Some(line);
        }
        let mut row = std::mem::replace(row, Box::new(PackedRow::empty()));
        row.empty_palette(buffers);
        row.restart();
        buffers.codes = Some(row);
        None
    }

    /// Give the buffer of a text row that is not needed back to `buffers`.
    pub(crate) fn discard_text(mut self, buffers: &mut RowBuffers) {
        if let LineStorage::Packed { mut row, .. } =
            std::mem::replace(self.row.storage_mut(), LineStorage::Flat(Vec::new()))
        {
            row.restart();
            buffers.codes = Some(row);
        }
    }

    /// Replace this history row of plain text with `text`, or return false when it holds anything else, or its
    /// buffer does not fit.
    #[inline]
    pub(crate) fn replace_history_text(&mut self, text: &[u8], columns: usize) -> bool {
        let (kept, fill) = text_and_fill(text, columns);
        let fits = matches!(self.row.storage(), LineStorage::Packed { row, len } if *len == columns
            && row.cells.capacity() == 0
            && PackedRow::fits(row.codes.capacity(), kept.len() + 1));
        if fits {
            // What was known about the old text, such as a wrap before a wide character, is not true of the new.
            self.row.reset_stamp_keeping_unboxed();
            if let LineStorage::Packed { row, .. } = self.row.storage_mut() {
                row.codes.clear();
                row.codes.extend_from_slice(kept);
                row.codes.push(fill);
            }
        }
        fits
    }

    /// Whether this is a flat row of default blanks that can become a text row.
    #[inline]
    pub(crate) fn starts_text(&self) -> bool {
        self.row.plain()
            && self.row.tail_start() == 0
            && matches!(self.row.storage(), LineStorage::Flat(cells)
                if TEXT_COLUMNS.contains(&cells.len()) && cells[0].ch == ' ')
    }

    /// Turn a row that [`Self::starts_text`] into an empty text row, and keep its cells.
    pub(crate) fn start_text(&mut self, buffers: &mut RowBuffers) {
        let blank = std::mem::take(self.as_vec_mut());
        *self.row.storage_mut() = buffers.text(blank.len());
        buffers.keep_blank(blank);
    }

    /// An empty text row in place of this one, which [`Self::starts_text`] and a view still reads.
    pub(crate) fn text_like(&self, buffers: &mut RowBuffers) -> Self {
        Self { row: self.row.with_storage(buffers.text(self.len())) }
    }

    /// Whether plain ASCII can be written over columns `[start, end)` as codes.
    #[inline]
    pub(crate) fn takes_ascii(&self, start: usize, end: usize) -> bool {
        let LineStorage::Packed { row, .. } = self.row.storage() else {
            // When: the storage is not Packed, the row holds cells.
            return false;
        };
        let codes = &row.codes[start.min(row.codes.len() - 1)..end.min(row.codes.len())];
        row.palette_start == FIRST_PALETTE_CODE
            && row.codes[row.codes.len() - 1] < FIRST_PALETTE_CODE
            && codes.iter().all(|code| *code < FIRST_PALETTE_CODE)
    }

    /// Write printable ASCII from column `start` on, into a row that [`Self::takes_ascii`] there.
    #[inline]
    pub(crate) fn write_ascii(&mut self, start: usize, bytes: &[u8]) {
        let LineStorage::Packed { row, len } = self.row.storage_mut() else {
            unreachable!("a text writer checks that the row holds codes")
        };
        let (len, end) = (*len, start + bytes.len());
        let codes = &mut row.codes;
        let stored = codes.len();
        if end < stored || stored == len {
            // The fill stays behind the text, or there is none: the codes only change in place.
            codes[start..end].copy_from_slice(bytes);
        } else {
            // When: `end` reaches the fill, the text grows and the fill moves behind it.
            let fill = codes[stored - 1];
            codes.truncate(start);
            codes.resize(start, fill);
            codes.extend_from_slice(bytes);
            if end < len {
                codes.push(fill);
            }
        }
    }

    /// Whether text of any kind can be appended at column `start`: nothing but blanks follows it.
    #[inline]
    pub(crate) fn takes_text_at(&self, start: usize) -> bool {
        let LineStorage::Packed { row, .. } = self.row.storage() else {
            // When: the storage is not Packed, the row holds cells.
            return false;
        };
        row.palette_start == FIRST_PALETTE_CODE
            && row.codes[start.min(row.codes.len() - 1)..].iter().all(|code| *code == BLANK)
    }

    /// Append the leading characters of `text` at column `start`, where the row
    /// [`Self::takes_text_at`]. It stops at a character that does not fit on the row, that would
    /// combine with one this run did not write, or for which the palette has no room. A mark on the
    /// last column is left too when `margin_marks` is false.
    pub(crate) fn write_text(
        &mut self,
        start: usize,
        text: &str,
        margin_marks: bool,
        buffers: &mut RowBuffers,
    ) -> TextRun {
        let LineStorage::Packed { row, len } = self.row.storage_mut() else {
            unreachable!("a text writer checks that the row holds codes")
        };
        let len = *len;
        row.codes.truncate(start);
        row.codes.resize(start, BLANK);
        let mut run = TextRun::default();
        let mut follower = None;
        while let Some(character) = text[run.bytes..].chars().next() {
            if character.is_ascii() {
                // When: `character` is_ascii, it is its own code, and a run of them is copied.
                let ascii = printable_ascii_len(&text.as_bytes()[run.bytes..]);
                let taken = ascii.min(len - row.codes.len());
                if taken == 0 {
                    // When: `taken` is zero, the row is full or the character is a control.
                    break;
                }
                let codes = &text.as_bytes()[run.bytes..run.bytes + taken];
                row.codes.extend_from_slice(codes);
                run.columns += taken;
                run.bytes += taken;
                run.characters += taken as u64;
                run.last = Some(char::from(codes[taken - 1]));
                continue;
            }
            let width = character_columns(character);
            if width == 0 && run.columns > 0 {
                // When: `width` is zero, the mark joins the character this run just wrote.
                if row.codes.len() == len && !margin_marks {
                    // When: `margin_marks` is false, filling the row changes the next one before the mark.
                    break;
                }
                let combined = row.combine(character, follower, &mut buffers.marked);
                run.full = combined == Combined::NoRoom;
                if combined != Combined::Joined {
                    // When: `combined` is not Joined, the scalar writer drops the mark or writes cells.
                    break;
                }
            } else if !(1..=2).contains(&width) || row.codes.len() + width > len {
                // When: `width` does not fit here, only the scalar writer may wrap, clip or combine.
                break;
            } else {
                // When: `width` fits, the character takes a palette cell, and a wide one a second half.
                let wide = width == 2;
                if wide && follower.is_none() {
                    follower = row.find_follower();
                }
                if row.cells.len() + 1 + usize::from(wide && follower.is_none()) > MAX_PALETTE_CELLS
                {
                    // When: MAX_PALETTE_CELLS leaves no room, the row must hold cells first.
                    run.full = true;
                    break;
                }
                let mut lead = CellFlags::empty();
                lead.set(CellFlags::WIDE, wide);
                row.push_cell(Cell::plain(character, Color::Default, Color::Default, lead));
                if wide {
                    // Every second half of the row shares one cell.
                    match follower {
                        Some(code) => row.codes.push(code),
                        None => {
                            let half = CellFlags::WIDE_CONT;
                            row.push_cell(Cell::plain(' ', Color::Default, Color::Default, half));
                            follower = row.codes.last().copied();
                        }
                    }
                }
            }
            run.columns += width;
            run.bytes += character.len_utf8();
            run.characters += 1;
            run.last = Some(character);
        }
        if row.codes.len() < len {
            row.codes.push(BLANK);
        }
        run
    }

    /// Blank the columns from `start` on, all of which hold plain ASCII codes.
    pub(crate) fn blank_text_from(&mut self, start: usize) {
        let LineStorage::Packed { row, len } = self.row.storage_mut() else {
            unreachable!("a row that takes text holds codes")
        };
        if start < *len {
            row.codes.truncate(start);
            row.codes.resize(start, BLANK);
            row.codes.push(BLANK);
        }
    }

    /// Turn a text row into cells before a view or the memory budget reads it, unless it already is
    /// what [`Self::pack_display_text`] makes. Both then see the row a scalar writer would have left,
    /// so neither the memory a view holds nor the rows a budget gives up depend on how output arrived.
    pub(crate) fn settle_text(&mut self, buffers: &mut RowBuffers) {
        if self.unsettled_text() {
            self.expand_text(buffers);
        }
    }

    /// Whether this is a text row whose buffers are the writer's.
    fn unsettled_text(&self) -> bool {
        let LineStorage::Packed { row, len } = self.row.storage() else {
            // When: the storage is not Packed, the row holds cells or runs.
            return false;
        };
        let display_form = row.cells.capacity() == 0
            && row.codes.capacity() == row.codes.len()
            && row.codes.len() <= len / 2;
        row.palette_start == FIRST_PALETTE_CODE && !display_form
    }

    /// The bytes this row reserves once [`Self::settle_text`] made it cells.
    pub(crate) fn settled_capacity_bytes(&self) -> usize {
        if self.unsettled_text() {
            self.len() * size_of::<Cell>()
        } else {
            // When: unsettled_text is false, the row stays as it is.
            self.approx_capacity_byte_size()
        }
    }

    /// Turn a text row into cells, in the waiting row of blanks when there is one.
    pub(crate) fn expand_text(&mut self, buffers: &mut RowBuffers) {
        let LineStorage::Packed { row, len } = self.row.storage() else {
            // When: the storage is not Packed, the row already holds cells or runs.
            return;
        };
        let len = *len;
        let text =
            row.palette_start == FIRST_PALETTE_CODE && row.codes[row.codes.len() - 1] == BLANK;
        let blank = text.then(|| buffers.take_blank()).flatten().filter(|cells| cells.len() == len);
        let Some(mut cells) = blank else {
            // When: no `blank` waits or the fill is not one, the cells are collected into a new buffer.
            self.row.storage_mut().to_flat();
            return;
        };
        let LineStorage::Packed { mut row, .. } =
            std::mem::replace(self.row.storage_mut(), LineStorage::Flat(Vec::new()))
        else {
            unreachable!("matched above")
        };
        let mut boxed = false;
        for (cell, &code) in cells.iter_mut().zip(&row.codes) {
            match code.checked_sub(FIRST_PALETTE_CODE) {
                None => cell.ch = char::from(code),
                Some(index) => {
                    let known = &row.cells[usize::from(index)];
                    boxed |= known.has_fat();
                    *cell = known.clone();
                }
            }
        }
        let tail = row.codes.len() - 1;
        let plain = row.cells.is_empty();
        row.restart();
        buffers.codes = Some(row);
        self.row.set_text_cells(cells, tail, plain, !boxed);
    }

    /// Make a text row that leaves the screen exactly what packing its cells would have made it, in
    /// the evicted row's buffers when they fit, and keep the buffer it was written in. Returns whether
    /// that allocated. A row that saves too little becomes cells instead, for the caller to pack or
    /// trim.
    pub(crate) fn pack_text_for_history(
        &mut self,
        evicted: &mut Option<LineStorage>,
        buffers: &mut RowBuffers,
    ) -> Option<bool> {
        if !matches!(self.row.storage(), LineStorage::Packed { row, .. }
            if row.palette_start == FIRST_PALETTE_CODE)
        {
            // When: matches! fails, the row holds cells, or a resize brought back a row history had packed.
            return None;
        }
        // Only now: asking for the storage to change forgets what is known about a row's cells.
        let LineStorage::Packed { row, len } = self.row.storage_mut() else {
            unreachable!("matched above")
        };
        row.drop_repeated_fill();
        if !(row.saves() && row.ends_plain()) {
            // When: the palette is too large, or no plain cell ends the row, history keeps cells.
            self.expand_text(buffers);
            return None;
        }
        let len = *len;
        let (packed, allocated) = row.copy_for_history(evicted);
        let packed = LineStorage::Packed { row: packed, len };
        if let LineStorage::Packed { mut row, .. } =
            std::mem::replace(self.row.storage_mut(), packed)
        {
            row.restart();
            buffers.codes = Some(row);
        }
        Some(allocated)
    }

    /// Make a text row that scrolled off a screen without history an empty one again. Returns false
    /// for a row that holds cells, or when `fill` is no plain blank.
    pub(crate) fn blank_text(&mut self, fill: &Cell) -> bool {
        let reusable = fill.ch == ' '
            && plain_ascii(fill)
            && matches!(self.row.storage(), LineStorage::Packed { row, .. }
                if row.palette_start == FIRST_PALETTE_CODE);
        if reusable {
            self.row.reset_stamp();
            if let LineStorage::Packed { row, .. } = self.row.storage_mut() {
                row.restart();
                row.codes.push(BLANK);
            }
        }
        reusable
    }

    /// An empty text row of `cols` columns, for the row below one that was text to its end: the next
    /// line of a program that prints a lot is text as well. `None` when it must hold cells.
    pub(crate) fn next_text(
        cols: usize,
        fill: &Cell,
        content_seq: u64,
        buffers: &mut RowBuffers,
    ) -> Option<Self> {
        let blank = fill.ch == ' ' && plain_ascii(fill) && buffers.codes.is_some();
        if !blank || !TEXT_COLUMNS.contains(&cols) {
            // When: the fill is no plain `blank`, or `cols` is no width text rows have, cells hold it.
            return None;
        }
        let mut line = Self::from_flat(Vec::new());
        *line.row.storage_mut() = buffers.text(cols);
        line.set_content_seq(content_seq);
        Some(line)
    }
}

/// What became of a combining mark.
#[derive(PartialEq, Eq)]
enum Combined {
    Joined,
    Refused,
    NoRoom,
}

impl PackedRow {
    /// Append a character that needs its own palette cell.
    fn push_cell(&mut self, cell: Cell) {
        self.codes.push(FIRST_PALETTE_CODE + self.cells.len() as u8);
        self.cells.push(cell);
    }

    /// The code of the second half every wide character of this row shares.
    fn find_follower(&self) -> Option<u8> {
        let shared = |cell: &Cell| cell.flags == CellFlags::WIDE_CONT && !cell.has_fat();
        self.cells.iter().position(shared).map(|index| FIRST_PALETTE_CODE + index as u8)
    }

    /// Join a combining `mark` to the last character, in a box of `marked` when it needs a new one.
    fn combine(&mut self, mark: char, follower: Option<u8>, marked: &mut Vec<Cell>) -> Combined {
        let mut last = self.codes.len() - 1;
        if follower == Some(self.codes[last]) {
            // The mark belongs to the first half of a wide character.
            last -= 1;
        }
        let code = self.codes[last];
        let index = match code.checked_sub(FIRST_PALETTE_CODE) {
            Some(index) => usize::from(index),
            None if self.cells.len() == MAX_PALETTE_CELLS => {
                // When: `cells` is full, the plain character cannot get a cell to hold the mark.
                return Combined::NoRoom;
            }
            None => {
                let character = char::from(code);
                let plain = CellFlags::empty();
                self.cells.push(Cell::plain(character, Color::Default, Color::Default, plain));
                self.codes[last] = FIRST_PALETTE_CODE + (self.cells.len() - 1) as u8;
                self.cells.len() - 1
            }
        };
        let cell = &mut self.cells[index];
        if !cell.has_fat() {
            // When: has_fat is false, the mark needs a box.
            if let Some(mut boxed) = marked.pop() {
                // When: pop finds a box of an evicted row, nothing is allocated.
                boxed.reuse_with_mark(cell, mark);
                *cell = boxed;
                self.fat += MARK_BOX_BYTES as u32;
                return Combined::Joined;
            }
        }
        let held = cell.rare_heap_bytes();
        if crate::grid::append_mark(cell, mark) {
            self.fat += (cell.rare_heap_bytes() - held) as u32;
            Combined::Joined
        } else {
            // When: append_mark is false, the cluster is full.
            Combined::Refused
        }
    }

    /// Keep one copy of the fill, as packing the cells would.
    fn drop_repeated_fill(&mut self) {
        let codes = &mut self.codes;
        let fill = codes[codes.len() - 1];
        while codes.len() > 1 && codes[codes.len() - 2] == fill {
            codes.pop();
        }
    }

    /// Whether the codes and the palette are smaller than the cells they stand for.
    pub(super) fn saves(&self) -> bool {
        let (stored, count) = (self.codes.len(), self.cells.len());
        count == 0 || (stored - count.min(stored)) * size_of::<Cell>() > size_of::<Self>() + stored
    }

    /// Whether the last column is plain ASCII, as packing the cells asks of a row's fill.
    fn ends_plain(&self) -> bool {
        self.codes.last().is_some_and(|code| *code < FIRST_PALETTE_CODE)
    }
}

#[cfg(test)]
#[path = "line_text_tests.rs"]
mod line_text_tests;
