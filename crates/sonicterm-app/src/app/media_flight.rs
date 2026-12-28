//! Where images are that one section of terminal output is about, when the pane is resized before the VT
//! worker has stored and erased them.
//!
//! The worker decodes images outside every lock. A resize in between moves the stored images and the cells
//! that the section names for new ones. An erase stays in the numbers the section used: which images it
//! covers cannot be told from the cells of a screen that wrapped its lines again. So this keeps, for every
//! image, where it was in those numbers. A resize updates both under the parser lock.

use std::collections::HashMap;

use sonicterm_render_model::{InlineImage, KittyTag};

use super::KittyOp;

/// A cell by the line it is on, counted over the pane's lifetime, and its column.
pub(in crate::app) type NamedCell = (u64, u16);

/// Where an image is anchored: its row, its column and the scroll count that row is counted from.
pub(in crate::app) type ImageAnchor = (u16, u16, u64);

/// The scroll count of an image whose cell is gone. No screen comes near it, so the image is never drawn.
pub(in crate::app) const NOWHERE: u64 = u64::MAX;

/// The anchor of `cell` on a screen that has scrolled `lines_scrolled` lines.
pub(in crate::app) fn anchor_at((line, col): NamedCell, lines_scrolled: u64) -> ImageAnchor {
    let mark = line.min(lines_scrolled);
    (u16::try_from(line - mark).unwrap_or(u16::MAX), col, mark)
}

/// The anchor of `image`.
pub(in crate::app) fn anchor_of(image: &InlineImage) -> ImageAnchor {
    (image.row, image.col, image.scroll_mark)
}

/// What tells one image of a pane from the others: its pixels, its kitty names and where it is now.
// shortcut: two unnamed placements of one image on both halves of a wide character share a key in one column,
// so an erase of only one half treats them alike.
pub(in crate::app) type ImageKey = (u64, Option<KittyTag>, ImageAnchor);

/// The [`ImageKey`] of `image`.
pub(in crate::app) fn key_of(image: &InlineImage) -> ImageKey {
    (image.id, image.kitty, anchor_of(image))
}

/// The section in flight, and what a resize moved since it was parsed.
#[derive(Debug, Default)]
pub(in crate::app) struct FlightCells {
    /// The worker is not done with the section.
    in_flight: bool,
    /// Where each cell that an image of the section names is now, by its name.
    cells: HashMap<NamedCell, ImageAnchor>,
    /// Where each stored image was when the section was parsed; `None` while nothing moved.
    parsed_at: Option<HashMap<ImageKey, ImageAnchor>>,
}

impl FlightCells {
    /// Start a section whose images name `cells`, all of them where they are now.
    pub(in crate::app) fn name(&mut self, cells: impl Iterator<Item = NamedCell>) {
        self.in_flight = true;
        self.parsed_at = None;
        self.cells.clear();
        self.cells.extend(cells.map(|cell| (cell, (0, cell.1, cell.0))));
    }

    /// Forget all cells and their storage.
    pub(in crate::app) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Whether the worker still has a section to store and erase.
    pub(in crate::app) fn in_flight(&self) -> bool {
        self.in_flight
    }

    /// Whether a resize moved the screen since the section was parsed.
    pub(in crate::app) fn moved(&self) -> bool {
        self.parsed_at.is_some()
    }

    /// Every cell where it is now, for a resize to replace; the order is the same at each call.
    pub(in crate::app) fn cells(&mut self) -> impl Iterator<Item = &mut ImageAnchor> {
        self.cells.values_mut()
    }

    /// Note a resize, with where each stored image is now and was when the section was parsed.
    pub(in crate::app) fn note_resize(
        &mut self,
        images: impl Iterator<Item = (ImageKey, ImageAnchor)>,
    ) {
        if self.in_flight {
            self.parsed_at = Some(images.collect());
        }
    }

    /// Where `image` was when the section was parsed, in the numbers its erases use.
    pub(in crate::app) fn parsed_at(&self, image: &InlineImage) -> ImageAnchor {
        let known = self.parsed_at.as_ref().and_then(|images| images.get(&key_of(image)));
        known.copied().unwrap_or_else(|| anchor_of(image))
    }

    /// Note that the section stored the image `stored`, which it anchored at `named`.
    pub(in crate::app) fn note_stored(&mut self, stored: ImageKey, named: ImageAnchor) {
        if let Some(images) = &mut self.parsed_at {
            images.insert(stored, named);
        }
    }

    /// Where the anchor `named` by the section is now.
    fn now(&self, named: ImageAnchor) -> ImageAnchor {
        let (row, col, mark) = named;
        let moved = self.cells.get(&(mark.saturating_add(u64::from(row)), col));
        moved.filter(|_| self.moved()).copied().unwrap_or(named)
    }

    /// Move an image from the cell the section named to where that cell is now.
    pub(in crate::app) fn move_image(&mut self, image: &mut InlineImage) {
        let named = anchor_of(image);
        (image.row, image.col, image.scroll_mark) = self.now(named);
        self.note_stored(key_of(image), named);
    }

    /// Move the cell a kitty command draws at, returning where the section named it. A delete names none.
    pub(in crate::app) fn move_kitty(&self, operation: &mut KittyOp) -> Option<ImageAnchor> {
        let (row, col, mark) = match operation {
            KittyOp::Transmit(_, image, _) => {
                (&mut image.row, &mut image.col, &mut image.scroll_mark)
            }
            KittyOp::Place(_, row, col, mark) => (row, col, mark),
            KittyOp::Delete(_) => {
                // When: operation is Delete, it names an image and no cell.
                return None;
            }
        };
        let named = (*row, *col, *mark);
        (*row, *col, *mark) = self.now(named);
        Some(named)
    }
}
