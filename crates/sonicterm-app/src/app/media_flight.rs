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

/// The cells in flight, and where a resize moved them.
#[derive(Debug, Default)]
pub(in crate::app) struct FlightCells {
    /// By the name the section used.
    cells: HashMap<NamedCell, ImageAnchor>,
    /// The screen's last column after a resize; `None` while every cell is where it was named.
    last_col: Option<u16>,
}

impl FlightCells {
    /// Name the cells of a new section, all of them where they are now.
    pub(in crate::app) fn name(&mut self, cells: impl Iterator<Item = NamedCell>) {
        self.last_col = None;
        self.cells.clear();
        self.cells.extend(cells.map(|cell| (cell, (0, cell.1, cell.0))));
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
    pub(in crate::app) fn anchors(&mut self) -> impl Iterator<Item = &mut ImageAnchor> {
        self.cells.values_mut()
    }

    /// Note that the screen was resized and its last column is `last_col` now.
    pub(in crate::app) fn note_resize(&mut self, last_col: u16) {
        self.last_col = Some(last_col);
    }

    /// Where the anchor `named` by the section is now.
    fn now(&self, named: ImageAnchor) -> ImageAnchor {
        let (row, col, mark) = named;
        let moved = self.cells.get(&(mark.saturating_add(u64::from(row)), col));
        moved.filter(|_| self.moved()).copied().unwrap_or(named)
    }

    /// Move an image from the cell the section named to where that cell is now.
    pub(in crate::app) fn move_image(&self, image: &mut InlineImage) {
        (image.row, image.col, image.scroll_mark) =
            self.now((image.row, image.col, image.scroll_mark));
    }

    /// Move the cell a kitty command draws at.
    pub(in crate::app) fn move_kitty(&self, operation: &mut KittyOp) {
        match operation {
            KittyOp::Transmit(_, image, _) => self.move_image(image),
            KittyOp::Place(_, row, col, mark) => {
                (*row, *col, *mark) = self.now((*row, *col, *mark));
            }
            KittyOp::Delete(_) => {
                // When: operation is Delete, it names an image and no cell.
            }
        }
    }

    /// `erase` with its cells where they are now. `None` when its first row is gone, and with it every
    /// image it could cover.
    pub(in crate::app) fn move_erase(&self, erase: ImageErase) -> Option<ImageErase> {
        let Some(last_col) = self.last_col else {
            // When: last_col is None, no resize moved a cell.
            return Some(erase);
        };
        let [first, last, top, bottom] =
            erase.corners().map(|(line, col)| self.now((0, col, line)));
        let corner = |(row, col, mark): ImageAnchor| (mark.saturating_add(u64::from(row)), col);
        // A cut last row leaves the erase open to the end of the screen.
        let last = Some(last).filter(|last| last.2 != NOWHERE.2);
        let last = last.map_or((u64::MAX, u16::MAX), corner);
        (first.2 != NOWHERE.2 && top.2 != NOWHERE.2)
            .then(|| erase.moved([corner(first), last, corner(top), corner(bottom)], last_col))
    }
}
