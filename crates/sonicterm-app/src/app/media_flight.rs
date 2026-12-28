//! The cells that one section of terminal output names in its images and erases.
//!
//! The VT worker decodes images outside every lock, so the pane can be resized before it stores them.
//! The worker keeps the numbers the section used. Here a resize notes where each of those cells went,
//! under the parser lock, and the worker asks for them before it changes the pane's image store.

use std::collections::HashMap;

use sonicterm_render_model::InlineImage;
use sonicterm_vt::vt::ImageErase;

use super::KittyOp;

/// A cell by the line it is on, counted over the pane's lifetime, and its column.
pub(in crate::app) type NamedCell = (u64, u16);

/// Where an image is anchored: its row, its column and the scroll count that row is counted from.
pub(in crate::app) type ImageAnchor = (u16, u16, u64);

/// The anchor of an image whose row is gone. No scroll count comes near it, so it is never drawn.
pub(in crate::app) const NOWHERE: ImageAnchor = (0, 0, u64::MAX);

/// The anchor of `cell` on a screen that has scrolled `lines_scrolled` lines.
pub(in crate::app) fn anchor_at((line, col): NamedCell, lines_scrolled: u64) -> ImageAnchor {
    let mark = line.min(lines_scrolled);
    (u16::try_from(line - mark).unwrap_or(u16::MAX), col, mark)
}

/// Where a cell in flight is.
#[derive(Clone, Copy, Debug)]
pub(in crate::app) struct FlightCell {
    /// The cell, or the end of its screen's last row once it is cut.
    pub(in crate::app) at: ImageAnchor,
    /// A resize cut the cell off, for good.
    pub(in crate::app) cut: bool,
}

/// The cells in flight, and where a resize moved them.
#[derive(Debug, Default)]
pub(in crate::app) struct FlightCells {
    /// By the name the section used.
    cells: HashMap<NamedCell, FlightCell>,
    /// The screen's last column after a resize; `None` while every cell is where it was named.
    last_col: Option<u16>,
}

impl FlightCells {
    /// Name the cells of a new section, all of them where they are now.
    pub(in crate::app) fn name(&mut self, cells: impl Iterator<Item = NamedCell>) {
        self.last_col = None;
        self.cells.clear();
        let unmoved = |cell: NamedCell| FlightCell { at: (0, cell.1, cell.0), cut: false };
        self.cells.extend(cells.map(|cell| (cell, unmoved(cell))));
    }

    /// Forget all cells and their storage.
    pub(in crate::app) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Whether a resize moved the screen since the section was parsed.
    pub(in crate::app) fn moved(&self) -> bool {
        self.last_col.is_some()
    }

    /// Every cell where it is now, for a resize to replace; the order is the same at each call.
    pub(in crate::app) fn cells(&mut self) -> impl Iterator<Item = &mut FlightCell> {
        self.cells.values_mut()
    }

    /// Note that the screen was resized and its last column is `last_col` now.
    pub(in crate::app) fn note_resize(&mut self, last_col: u16) {
        self.last_col = Some(last_col);
    }

    /// Where the anchor `named` by the section is now.
    fn now(&self, named: ImageAnchor) -> FlightCell {
        let (row, col, mark) = named;
        let moved = self.cells.get(&(mark.saturating_add(u64::from(row)), col));
        let moved = moved.filter(|_| self.moved()).copied();
        moved.unwrap_or(FlightCell { at: named, cut: false })
    }

    /// Where an image goes that the section anchored at `named`.
    fn image_now(&self, named: ImageAnchor) -> ImageAnchor {
        let cell = self.now(named);
        if cell.cut {
            NOWHERE
        } else {
            // When: `cut` is clear, the image is drawn where its cell is.
            cell.at
        }
    }

    /// Move an image from the cell the section named to where that cell is now.
    pub(in crate::app) fn move_image(&self, image: &mut InlineImage) {
        (image.row, image.col, image.scroll_mark) =
            self.image_now((image.row, image.col, image.scroll_mark));
    }

    /// Move the cell a kitty command draws at.
    pub(in crate::app) fn move_kitty(&self, operation: &mut KittyOp) {
        match operation {
            KittyOp::Transmit(_, image, _) => self.move_image(image),
            KittyOp::Place(_, row, col, mark) => {
                (*row, *col, *mark) = self.image_now((*row, *col, *mark));
            }
            KittyOp::Delete(_) => {
                // When: operation is Delete, it names an image and no cell.
            }
        }
    }

    /// `erase` with its cells where they are now. `None` when its first row was cut, and with it every
    /// image it could cover. One whose last rows were cut ends with the last row of its own screen, so it
    /// never reaches the lines of the other one.
    pub(in crate::app) fn move_erase(&self, erase: ImageErase) -> Option<ImageErase> {
        let Some(last_col) = self.last_col else {
            // When: last_col is None, no resize moved a cell.
            return Some(erase);
        };
        let [first, last, top, bottom] =
            erase.corners().map(|(line, col)| self.now((0, col, line)));
        let corners = [first, last, top, bottom]
            .map(|FlightCell { at: (row, col, mark), .. }| (mark.saturating_add(row.into()), col));
        (!first.cut && !top.cut).then(|| erase.moved(corners, last_col))
    }
}
