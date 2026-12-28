//! Independently owned rows let a viewport pin one row without pinning a whole cold block.

use std::sync::LazyLock;

use super::{
    count_comparison, line_storage::cell_fat_bytes, refill_prefix, same_as_fill, Cell, CellFlags,
    Ejected, Line, LineStorage, RowBuffers,
};
use crate::grid::MAX_GRID_AXIS;
use sonicterm_types::cell::Color;

// Plain ASCII uses the byte itself as the code. The table is static, never heap allocated,
// and supplies stable references without a different palette size for each counter value.
static ASCII_CELLS: LazyLock<[Cell; 128]> = LazyLock::new(|| {
    std::array::from_fn(|index| {
        Cell::plain(char::from(index as u8), Color::Default, Color::Default, CellFlags::empty())
    })
});

/// The plain cell of an ASCII character.
#[inline]
pub(super) fn ascii_cell(code: u8) -> &'static Cell {
    &ASCII_CELLS[usize::from(code)]
}

pub(super) fn plain_ascii(cell: &Cell) -> bool {
    cell.ch.is_ascii()
        & matches!(cell.fg, Color::Default)
        & matches!(cell.bg, Color::Default)
        & cell.flags.is_empty()
        & !cell.has_fat()
}

/// Codes below this select a plain ASCII cell in a row whose palette starts above them.
pub(super) const FIRST_PALETTE_CODE: u8 = 128;
/// A larger palette would save little over the cells themselves.
pub(super) const MAX_PALETTE_CELLS: usize = 64;
/// Room a reused palette may leave unused, so rows of similar text keep one buffer.
pub(super) const SPARE_PALETTE_CELLS: usize = 8;

/// Each byte selects one exact styled cell. The last code repeats to the logical width.
/// Private slices keep all indices valid and let every reader borrow the same representatives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedRow {
    pub(super) cells: Vec<Cell>,
    pub(super) codes: Vec<u8>,
    // The code of `cells[0]`: zero for a palette of every cell, else FIRST_PALETTE_CODE, below
    // which a code is a plain ASCII character.
    pub(super) palette_start: u8,
    // What `cells` own for rare attributes. A row is priced when it enters history and again when it
    // leaves, and reading a whole palette for that would cost more than storing it.
    pub(super) fat: u32,
}

impl PackedRow {
    /// No text and no buffers. A reader needs at least one code, so the caller adds the text.
    pub(super) fn empty() -> Self {
        Self { cells: Vec::new(), codes: Vec::new(), palette_start: FIRST_PALETTE_CODE, fat: 0 }
    }

    /// Forget the row and keep its buffers.
    pub(super) fn restart(&mut self) {
        if self.fat == 0 {
            // When: `fat` is zero, no cell owns anything, so none needs reading to be dropped.
            // SAFETY: zero is within capacity, and cells without rare attributes own no box that would leak.
            unsafe { self.cells.set_len(0) };
        } else {
            // When: `fat` is not zero, the palette drops what its cells own.
            self.cells.clear();
        }
        self.palette_start = FIRST_PALETTE_CODE;
        self.fat = 0;
        self.codes.clear();
    }

    pub(super) fn bytes(&self) -> usize {
        size_of::<Self>() + self.cells.len() * size_of::<Cell>() + self.codes.len()
    }

    /// Bytes reserved, including what a reused buffer has to spare.
    pub(super) fn capacity_bytes(&self) -> usize {
        size_of::<Self>() + self.cells.capacity() * size_of::<Cell>() + self.codes.capacity()
    }

    /// Release what the buffers have to spare.
    pub(super) fn shrink_to_fit(&mut self) {
        self.cells.shrink_to_fit();
        self.codes.shrink_to_fit();
    }

    /// Whether a buffer for `capacity` codes can hold `stored` without much waste.
    #[inline]
    pub(super) fn fits(capacity: usize, stored: usize) -> bool {
        const SPARE_CODES: usize = 64;
        (stored..=stored * 2 + SPARE_CODES).contains(&capacity)
    }

    /// An empty row in `spare`'s buffers when they fit `stored` codes without much waste, else in
    /// new ones. Returns whether it allocated.
    pub(super) fn reuse(spare: &mut Option<LineStorage>, stored: usize) -> (Box<Self>, bool) {
        let mut row = match spare.take() {
            Some(LineStorage::Packed { row, .. }) => row,
            other => {
                // When: `spare` holds no Packed row, leave it for the caller and allocate.
                *spare = other;
                let codes = Vec::with_capacity(stored);
                let row = Self { codes, ..Self::empty() };
                return (Box::new(row), true);
            }
        };
        row.restart();
        let fits = Self::fits(row.codes.capacity(), stored);
        if !fits {
            row.codes = Vec::with_capacity(stored);
        }
        (row, !fits)
    }

    /// What the row stores beside its codes: its header, and its own cells with what they own.
    pub(super) fn palette_bytes(&self) -> usize {
        size_of::<Self>() + self.cells.len() * size_of::<Cell>() + self.fat_bytes()
    }

    pub(super) fn fat_bytes(&self) -> usize {
        debug_assert_eq!(self.fat as usize, self.cells.iter().map(cell_fat_bytes).sum::<usize>());
        self.fat as usize
    }

    /// Drop the palette, and keep the boxes its cells owned in `buffers`.
    pub(super) fn empty_palette(&mut self, buffers: &mut RowBuffers) {
        if self.fat == 0 {
            // When: `fat` is zero, no cell has a box, and the row that takes the buffers empties them.
            return;
        }
        buffers.empty(&mut self.cells);
        self.fat = 0;
    }

    /// Read what the palette owns after a change to it.
    fn recount_fat(&mut self) {
        self.fat = self.cells.iter().map(cell_fat_bytes).sum::<usize>() as u32;
    }

    #[inline]
    pub(super) fn cell(&self, column: usize) -> &Cell {
        let code = self.codes[column.min(self.codes.len() - 1)];
        match code.checked_sub(self.palette_start) {
            Some(index) => &self.cells[usize::from(index)],
            None => ascii_cell(code),
        }
    }

    fn ascii(cells: &[Cell]) -> Box<Self> {
        let codes = cells.iter().map(|cell| cell.ch as u8).collect();
        Box::new(Self { codes, ..Self::empty() })
    }

    /// Encode mostly plain text into this empty row in one pass: its ASCII directly, and each other
    /// cell in the palette. The first `plain_until` cells are known to be plain. Moves the other
    /// cells out of `cells` bitwise, so on success the caller must overwrite all of `cells` without
    /// dropping them. Returns whether the palette needed a new buffer; on `None` it moved nothing.
    fn take_text(&mut self, cells: &[Cell], plain_until: usize) -> Option<bool> {
        let (plain, rest) = cells.split_at(plain_until.min(cells.len()));
        self.codes.extend(plain.iter().map(|cell| cell.ch as u8));
        self.codes.extend(rest.iter().map(|cell| cell.ch as u8));
        let codes = &mut self.codes[plain.len()..];
        let mut columns = [0u16; MAX_PALETTE_CELLS];
        let mut count = 0;
        let mut follower: Option<(u8, usize)> = None;
        for (column, (cell, code)) in rest.iter().zip(codes).enumerate() {
            if plain_ascii(cell) {
                // When: `cell` is plain_ascii, its code is already the character.
                continue;
            }
            // The second halves of plain wide characters are all the same cell.
            let follows = cell.flags == CellFlags::WIDE_CONT && !cell.has_fat();
            if let Some((known, first)) = follower.filter(|_| follows) {
                // When: follower has a palette code, an equal second half can share it.
                if same_as_fill(cell, &rest[first]) {
                    // When: same_as_fill matches and neither half owns anything, one copy serves both.
                    *code = known;
                    continue;
                }
            }
            if count == MAX_PALETTE_CELLS {
                // When: count fills the palette, the row is mostly styled or non-ASCII cells.
                return None;
            }
            columns[count] = column as u16;
            *code = FIRST_PALETTE_CODE + count as u8;
            if follows {
                follower = Some((*code, column));
            }
            count += 1;
        }
        let saved = (cells.len() - count) * size_of::<Cell>();
        if count > 0 && saved <= size_of::<Self>() + cells.len() {
            // When: `saved` cannot pay for the header and codes, the cells themselves are smaller.
            return None;
        }
        let allocates = self.reserve_palette(count);
        self.cells.extend(columns[..count].iter().map(|&column| {
            // SAFETY: each column is within `rest` and listed once, and the caller overwrites it without a
            // drop, so the box it may own has one owner.
            unsafe { std::ptr::read(&rest[usize::from(column)]) }
        }));
        self.recount_fat();
        Some(allocates)
    }

    /// Make room for `count` palette cells in this empty row. Returns whether it allocated.
    fn reserve_palette(&mut self, count: usize) -> bool {
        if self.cells.capacity() > count * 2 + SPARE_PALETTE_CELLS {
            // The evicted row's palette is far larger, and history would hold it for this whole row.
            self.cells = Vec::new();
        }
        let allocates = self.cells.capacity() < count;
        self.cells.reserve_exact(count);
        allocates
    }

    /// Copy this text row into `spare`'s buffers when they fit, moving its palette. Returns whether
    /// it allocated.
    pub(super) fn copy_for_history(
        &mut self,
        spare: &mut Option<LineStorage>,
    ) -> (Box<Self>, bool) {
        let (mut copy, allocated) = Self::reuse(spare, self.codes.len());
        copy.codes.extend_from_slice(&self.codes);
        let palette_allocated = copy.reserve_palette(self.cells.len());
        copy.cells.append(&mut self.cells);
        copy.fat = std::mem::take(&mut self.fat);
        (copy, allocated || palette_allocated)
    }

    /// Price the exact payload on the stack. Full equality, including prompt provenance,
    /// resolves both hash collisions and the same glyph in different attribute runs.
    fn pack(input: &mut [Cell], stored: usize) -> Option<Box<Self>> {
        if input[..stored].iter().all(plain_ascii) {
            // When: every stored cell is plain_ascii, the codes need no row-local dictionary.
            return Some(Self::ascii(&input[..stored]));
        }
        let mut slots = [0u16; 512];
        let mut representatives = [0usize; 256];
        let mut codes: Vec<u8> = Vec::with_capacity(stored);
        let mut unique = 0;
        let mut saved_fat = 0;
        for (column, cell) in input[..stored].iter().enumerate() {
            let mut slot = (cell.ch as usize).wrapping_mul(0x9e37) & 511;
            while slots[slot] != 0 {
                let index = usize::from(slots[slot] - 1);
                if same_as_fill(&input[representatives[index]], cell) {
                    // When: same_as_fill matches, this duplicate's rare payload can be released.
                    saved_fat += cell_fat_bytes(cell);
                    break;
                }
                slot = (slot + 1) & 511;
            }
            if slots[slot] == 0 {
                // When: slots has no match, add a cell but reserve one code for default padding.
                if unique == 255 {
                    // When: unique reaches 255, leave the source intact rather than dropping a style.
                    return None;
                }
                representatives[unique] = column;
                unique += 1;
                slots[slot] = unique as u16;
            }
            codes.push((slots[slot] - 1) as u8);
        }
        let saved = (input.len() - unique) * size_of::<Cell>() + saved_fat;
        if saved <= size_of::<Self>() + stored {
            // When: saved bytes cannot pay for the directory and codes, retain the ordinary row.
            return None;
        }
        // First occurrences are in input order. Move each representative and its boxes once.
        let mut cells = Vec::with_capacity(unique);
        for &column in &representatives[..unique] {
            cells.push(std::mem::take(&mut input[column]));
        }
        let mut row = Box::new(Self { cells, codes, palette_start: 0, fat: 0 });
        row.recount_fat();
        Some(row)
    }

    /// Clip codes first and discard unreachable representatives, including removed links.
    /// A wide lead loses just its final column on a line resize, not on a raw truncate.
    pub(super) fn clip(&mut self, width: usize, repair: Option<Cell>) {
        if width >= self.codes.len() && repair.is_none() {
            // When: width still ends inside the fill, no code or cell changes.
            return;
        }
        if self.cells.is_empty() {
            // When: cells is empty, ASCII cannot carry a wide lead or any payload to remap.
            self.codes.truncate(width);
            self.codes.shrink_to_fit();
            return;
        }
        let prefix = width - usize::from(repair.is_some());
        let mut codes = Vec::with_capacity(width);
        codes.extend_from_slice(&self.codes[..prefix.min(self.codes.len())]);
        codes.resize(prefix, self.codes[self.codes.len() - 1]);
        let start = self.palette_start;
        let mut used = [false; 256];
        for index in codes.iter().filter_map(|code| code.checked_sub(start)) {
            used[usize::from(index)] = true;
        }
        let mut remap = [0u8; 256];
        let mut cells = Vec::with_capacity(
            used.iter().filter(|&&keep| keep).count() + usize::from(repair.is_some()),
        );
        for (index, cell) in std::mem::take(&mut self.cells).into_iter().enumerate() {
            if used[index] {
                remap[index] = start + cells.len() as u8;
                cells.push(cell);
            }
        }
        for code in &mut codes {
            if let Some(index) = code.checked_sub(start) {
                *code = remap[usize::from(index)];
            }
        }
        if let Some(fill) = repair {
            // A clipped lead is itself the last explicit code, so its removal frees a slot
            // unless another occurrence remains. A custom pad can exhaust a full palette.
            let index = cells.iter().position(|cell| *cell == fill).unwrap_or_else(|| {
                cells.push(fill);
                cells.len() - 1
            });
            codes.push(start + u8::try_from(index).expect("repair has a free code"));
        }
        self.codes = codes;
        self.cells = cells;
        self.recount_fat();
    }

    /// A matching pad extends the implicit tail. A different pad makes the old tail explicit
    /// once; later growth with that same pad again needs no storage.
    fn grow(&mut self, width: usize, fill: &Cell) -> bool {
        if self.cell(width - 1) == fill {
            // When: fill matches the final code, only the logical width needs to change.
            return true;
        }
        let start = usize::from(self.palette_start);
        let code = if start > 0 && plain_ascii(fill) {
            fill.ch as usize
        } else if self.cells.is_empty() {
            // When: cells is empty, a custom styled pad requires the flat fallback.
            return false;
        } else {
            // When: cells holds a local palette, reuse an existing pad or add its exact cell.
            start
                + match self.cells.iter().position(|cell| cell == fill) {
                    Some(index) => index,
                    None if start + self.cells.len() == 256 => {
                        // When: cells already use every byte code, the new pad needs flat storage.
                        return false;
                    }
                    None => {
                        self.cells.reserve_exact(1);
                        self.cells.push(fill.clone());
                        self.fat += cell_fat_bytes(fill) as u32;
                        self.cells.len() - 1
                    }
                }
        };
        let mut codes = Vec::with_capacity(width + 1);
        codes.extend_from_slice(&self.codes);
        codes.resize(width, self.codes[self.codes.len() - 1]);
        codes.push(code as u8);
        self.codes = codes;
        true
    }
}

impl LineStorage {
    /// Return false only after converting an exceptional donor or custom pad to flat storage.
    pub(super) fn resize_packed(&mut self, width: usize, fill: &Cell, repair_wide: bool) -> bool {
        let Self::Packed { row, len } = self else { unreachable!("packed resize") };
        if width == 0 {
            // When: width is zero, there is neither a final code nor a wide boundary to repair.
            self.clear();
            return true;
        }
        if width < *len {
            // When: width shrinks, a cut through the right edge can leave an orphaned wide lead.
            let repair = repair_wide && row.cell(width - 1).flags.contains(CellFlags::WIDE);
            let free = 256 - usize::from(row.palette_start);
            if repair && row.cells.len() == free && !row.cells.contains(fill) {
                // When: repair needs a distinct fill outside the palette, resize a single flat row.
                self.to_flat();
                return false;
            }
            row.clip(width, repair.then(|| fill.clone()));
        } else if *len == 0 || !row.grow(*len, fill) {
            // When: len is empty or grow needs another code, preserve a custom pad via flat growth.
            self.to_flat();
            return false;
        }
        *len = width;
        true
    }
}

impl Line {
    /// Pack only short plain output before display readers can pin the entire blank tail.
    /// Leave empty rows writable and avoid a dictionary trial on the publication path.
    pub(crate) fn pack_display_text(&mut self) {
        let LineStorage::Flat(cells) = self.row.storage() else {
            // When: storage is not Flat, the row already has a compact representation.
            return;
        };
        let len = cells.len();
        if !(3..=usize::from(MAX_GRID_AXIS)).contains(&len) || cells[len / 2].ch != ' ' {
            // When: len is outside packing bounds or the midpoint contains text, skip the tail scan.
            return;
        }
        let blank = &ASCII_CELLS[usize::from(b' ')];
        // From the remembered column on every cell is the same, so the last one speaks for them all.
        let tail = self.row.tail_start();
        if tail < len && !same_as_fill(&cells[len - 1], blank) {
            // When: the remembered `tail` is not `blank`, the last column counts as text, too long to pack.
            return;
        }
        let Some(last) = cells[..tail].iter().rposition(|cell| !same_as_fill(cell, blank)) else {
            // When: all cells equal blank, the next write can reuse this empty row.
            return;
        };
        let stored = last + 2;
        if stored <= len / 2 && cells[..stored].iter().all(plain_ascii) {
            *self.row.storage_mut() =
                LineStorage::Packed { row: PackedRow::ascii(&cells[..stored]), len };
        }
    }

    /// A cell edit needs a writable buffer, not a second copy of the packed codes.
    pub(crate) fn clone_for_write(&self) -> Self {
        if self.packed() {
            Self { row: self.row.with_storage(LineStorage::Flat(self.to_vec())) }
        } else {
            // When: the row is not packed, preserve the ordinary copy-on-write representation.
            self.clone()
        }
    }

    /// Pack a flat row of mostly plain text into `spare`'s buffers when they fit. Any other row is
    /// left as it is.
    pub(super) fn pack_for_history(&mut self, spare: &mut Option<LineStorage>) -> Option<Ejected> {
        let LineStorage::Flat(cells) = self.row.storage() else {
            // When: storage is not Flat, the row already has a compact representation.
            return None;
        };
        let len = cells.len();
        if !(3..=usize::from(MAX_GRID_AXIS)).contains(&len) {
            // When: len is outside packing bounds, the row stays as it is or is trimmed.
            return None;
        }
        let fill = &cells[len - 1];
        let plain = self.row.plain();
        let default_style = |cell: &Cell| {
            cell.fg == Color::Default
                && cell.bg == Color::Default
                && !cell.flags.intersects(!CellFlags::WIDE)
        };
        if !plain && !(plain_ascii(fill) && default_style(&cells[0])) {
            // When: the row starts or ends in a style, most of its cells would need the palette.
            return None;
        }
        let text = &cells[..self.row.tail_start()];
        let last = if plain {
            // Plain cells differ only in their character.
            text.iter().rposition(|cell| {
                count_comparison();
                cell.ch != fill.ch
            })
        } else {
            // When: some cell is not plain, it differs from the fill in more than its character.
            text.iter().rposition(|cell| !same_as_fill(cell, fill))
        };
        let stored = last.map_or(1, |index| (index + 2).min(len));
        let (mut row, allocated) = PackedRow::reuse(spare, stored);
        let Some(palette_allocated) = row.take_text(&cells[..stored], self.row.plain_until())
        else {
            // When: take_text finds too many styled cells to save by packing, the row is trimmed instead.
            *spare = Some(LineStorage::Packed { row, len: 0 });
            return None;
        };
        let allocated = allocated || palette_allocated;
        Some(Ejected { cells: self.store_packed(row, stored), allocated })
    }

    /// Store `row` in place of the flat cells, and blank the first `stored` of them without a drop:
    /// none owns rare attributes unless it moved into `row`.
    fn store_packed(&mut self, row: Box<PackedRow>, stored: usize) -> Vec<Cell> {
        let mut released = std::mem::take(self.as_vec_mut());
        let len = released.len();
        // SAFETY: the fill is plain, and every cell that owned a box moved into `row`.
        unsafe { refill_prefix(&mut released, stored) };
        *self.row.storage_mut() = LineStorage::Packed { row, len };
        released
    }

    /// Whether the cold pass may store the row in less: any form but codes that own no cell.
    pub(crate) fn wants_cold_pass(&self) -> bool {
        match self.row.storage() {
            LineStorage::Packed { row, .. } => !row.cells.is_empty(),
            LineStorage::Colored(_) => false,
            _ => true,
        }
    }

    /// Keep each row separately addressable. A rejected encoding has not moved any cells.
    pub(crate) fn pack_cold(&mut self) -> bool {
        if self.color_cold() {
            // When: color_cold stored the row, its codes are all it needs.
            return true;
        }
        let (cells, len) = match self.row.storage_mut() {
            LineStorage::Flat(cells) => {
                let len = cells.len();
                (cells, len)
            }
            LineStorage::Trimmed { cells, len } => (cells, *len),
            LineStorage::Cluster(_) | LineStorage::Packed { .. } | LineStorage::Colored(_) => {
                // When: Cluster runs or codes already share representatives, skip this row.
                return false;
            }
        };
        if cells.len() < 3 || cells.len() > usize::from(MAX_GRID_AXIS) {
            // When: cells cannot save the directory cost or exceed a grid row, skip this donor.
            return false;
        }
        let fill = &cells[cells.len() - 1];
        let stored = if len == cells.len()
            && !fill.flags.intersects(CellFlags::WIDE | CellFlags::WIDE_CONT)
        {
            cells.iter().rposition(|cell| !same_as_fill(cell, fill)).map_or(1, |index| index + 2)
        } else {
            // When: len already includes a trimmed tail or fill is wide, keep every stored code.
            cells.len()
        };
        let Some(row) = PackedRow::pack(cells, stored) else {
            // When: pack declines this palette, keep the source's exact storage and attributes.
            return false;
        };
        *self.row.storage_mut() = LineStorage::Packed { row, len };
        true
    }
}

#[cfg(test)]
#[path = "line_packed_tests.rs"]
mod line_packed_tests;

#[cfg(test)]
#[path = "line_packed_eject_tests.rs"]
mod line_packed_eject_tests;
