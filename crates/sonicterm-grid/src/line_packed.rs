//! Independently owned rows let a viewport pin one row without pinning a whole cold block.

use std::mem::size_of_val;
use std::sync::LazyLock;

use super::{line_storage::cell_fat_bytes, same_as_fill, Cell, CellFlags, Line, LineStorage};
use crate::grid::MAX_GRID_AXIS;
use sonicterm_types::cell::Color;

// Plain ASCII uses the byte itself as the code. The table is static, never heap allocated,
// and supplies stable references without a different palette size for each counter value.
static ASCII_CELLS: LazyLock<[Cell; 128]> = LazyLock::new(|| {
    std::array::from_fn(|index| {
        Cell::plain(char::from(index as u8), Color::Default, Color::Default, CellFlags::empty())
    })
});

fn plain_ascii(cell: &Cell) -> bool {
    cell.ch.is_ascii() && same_as_fill(cell, &ASCII_CELLS[cell.ch as usize])
}

/// Each byte selects one exact styled cell. The last code repeats to the logical width.
/// Private slices keep all indices valid and let every reader borrow the same representatives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedRow {
    // Empty only for direct ASCII codes; a local palette always has at least one cell.
    cells: Box<[Cell]>,
    codes: Box<[u8]>,
}

impl PackedRow {
    pub(super) fn bytes(&self) -> usize {
        size_of::<Self>() + size_of_val(self.cells.as_ref()) + self.codes.len()
    }

    pub(super) fn fat_bytes(&self) -> usize {
        self.cells.iter().map(cell_fat_bytes).sum()
    }

    #[inline]
    pub(super) fn cell(&self, column: usize) -> &Cell {
        let index = usize::from(self.codes[column.min(self.codes.len() - 1)]);
        if self.cells.is_empty() {
            &ASCII_CELLS[index]
        } else {
            // When: cells holds a local palette, codes index its exact styled representatives.
            &self.cells[index]
        }
    }

    fn ascii(cells: &[Cell]) -> Box<Self> {
        let codes = cells.iter().map(|cell| cell.ch as u8).collect();
        Box::new(Self { cells: Box::default(), codes })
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
        let mut codes = [0u8; MAX_GRID_AXIS as usize];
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
            codes[column] = (slots[slot] - 1) as u8;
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
        Some(Box::new(Self { cells: cells.into_boxed_slice(), codes: codes[..stored].into() }))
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
            self.codes = self.codes[..width].into();
            return;
        }
        let prefix = width - usize::from(repair.is_some());
        let mut codes = Vec::with_capacity(width);
        codes.extend_from_slice(&self.codes[..prefix.min(self.codes.len())]);
        codes.resize(prefix, self.codes[self.codes.len() - 1]);
        let mut used = [false; 256];
        for &code in &codes {
            used[usize::from(code)] = true;
        }
        let mut remap = [0u8; 256];
        let mut cells = Vec::with_capacity(
            used.iter().filter(|&&keep| keep).count() + usize::from(repair.is_some()),
        );
        for (index, cell) in std::mem::take(&mut self.cells).into_vec().into_iter().enumerate() {
            if used[index] {
                remap[index] = cells.len() as u8;
                cells.push(cell);
            }
        }
        for code in &mut codes {
            *code = remap[usize::from(*code)];
        }
        if let Some(fill) = repair {
            // A clipped lead is itself the last explicit code, so its removal frees a slot
            // unless another occurrence remains. A custom pad can exhaust a full palette.
            let index = cells.iter().position(|cell| *cell == fill).unwrap_or_else(|| {
                cells.push(fill);
                cells.len() - 1
            });
            codes.push(u8::try_from(index).expect("repair has a free code"));
        }
        self.codes = codes.into_boxed_slice();
        self.cells = cells.into_boxed_slice();
    }

    /// A matching pad extends the implicit tail. A different pad makes the old tail explicit
    /// once; later growth with that same pad again needs no storage.
    fn grow(&mut self, width: usize, fill: &Cell) -> bool {
        if self.cell(width - 1) == fill {
            // When: fill matches the final code, only the logical width needs to change.
            return true;
        }
        let index = if self.cells.is_empty() {
            // When: cells is empty, raw codes can represent only plain ASCII padding.
            if !plain_ascii(fill) {
                // When: fill is not plain_ascii, a custom styled pad requires the flat fallback.
                return false;
            }
            fill.ch as usize
        } else {
            // When: cells holds a local palette, reuse an existing pad or add its exact cell.
            match self.cells.iter().position(|cell| cell == fill) {
                Some(index) => index,
                None if self.cells.len() == 256 => {
                    // When: cells already use every byte code, the new pad needs flat storage.
                    return false;
                }
                None => {
                    let mut cells = std::mem::take(&mut self.cells).into_vec();
                    cells.push(fill.clone());
                    self.cells = cells.into_boxed_slice();
                    self.cells.len() - 1
                }
            }
        };
        let mut codes = Vec::with_capacity(width + 1);
        codes.extend_from_slice(&self.codes);
        codes.resize(width, self.codes[self.codes.len() - 1]);
        codes.push(index as u8);
        self.codes = codes.into_boxed_slice();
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
            if repair && row.cells.len() == 256 && !row.cells.contains(fill) {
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
        if matches!(self.row.storage(), LineStorage::Packed { .. }) {
            Self { row: self.row.with_storage(LineStorage::Flat(self.to_vec())) }
        } else {
            // When: matches! excludes Packed, preserve the ordinary copy-on-write representation.
            self.clone()
        }
    }

    /// Keep each row separately addressable. A rejected encoding has not moved any cells.
    pub(crate) fn pack_cold(&mut self) -> bool {
        let (cells, len) = match self.row.storage_mut() {
            LineStorage::Flat(cells) => {
                let len = cells.len();
                (cells, len)
            }
            LineStorage::Trimmed { cells, len } => (cells, *len),
            LineStorage::Cluster(_) | LineStorage::Packed { .. } => {
                // When: Cluster runs or Packed codes already share representatives, skip this row.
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
