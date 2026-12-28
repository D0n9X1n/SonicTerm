//! Inline-image events for the host: the images a program sent, and the cells it erased under them.
//!
//! The host owns the images, so an erase reaches it as one [`ImageErase`]. A cell is named by its
//! line, the grid's `lines_scrolled` plus its row, which stays the same while the text scrolls and
//! never repeats between the primary and an alternate screen.

use super::*;

/// Inline-media escape protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaProtocol {
    /// Sixel graphics payload from `DCS ... q`.
    Sixel,
    /// iTerm2 `OSC 1337 ; File=... : <base64>` inline file/image payload.
    Iterm2File,
    /// Kitty graphics payload from `APC G...`.
    Kitty,
}

/// Captured media payload plus protocol metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaEvent {
    /// Protocol that produced this payload.
    pub protocol: MediaProtocol,
    /// Cursor row when the media sequence completed.
    pub row: u16,
    /// Cursor column when the media sequence completed.
    pub col: u16,
    /// Protocol-specific metadata before the binary/base64 payload. For Kitty
    /// this is the comma-separated control section; for iTerm2 this is the
    /// `File=...` attribute section; for Sixel this is currently empty.
    pub metadata: String,
    /// Raw protocol payload bytes, capped at 16 MiB to keep untrusted PTY output
    /// from growing memory without bound.
    ///
    /// Always the whole payload the sequence carried. A payload that could not
    /// be staged whole is not dispatched at all — see
    /// [`Parser::cancel_capture`] for why a fragment is worse than nothing —
    /// so a consumer never has to ask whether what it received is complete.
    pub data: Vec<u8>,
    /// The grid's [`Grid::lines_scrolled`] when the sequence completed, so the host can move an
    /// image anchored at `row` up with the text it was drawn beside as the screen scrolls.
    pub scroll_mark: u64,
}

/// Which images an [`ImageErase`] is about, and what becomes of their data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EraseScope {
    /// The text under the images was erased: images of every protocol go, with their data.
    Text,
    /// kitty's `d=a`: only kitty placements go, and their images can be placed again.
    KittyPlacements,
    /// kitty's `d=A`: kitty placements go, and an image without another placement goes too.
    KittyPlacementsAndData,
}

/// Cells a program erased, for the host to remove the images that were drawn on them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImageErase {
    scope: EraseScope,
    /// First and last erased cell in reading order, each a line and a column.
    cells: [(u64, u16); 2],
    /// The lines an image is judged by; its rows outside them neither keep nor remove it.
    lines: [u64; 2],
    /// The screen's last column: an image is not judged by what is cut off past it.
    last_col: u16,
    cell_px: Option<(f32, f32)>,
}

impl ImageErase {
    /// Which images this erase is about.
    #[must_use]
    pub fn scope(&self) -> EraseScope {
        self.scope
    }

    /// The first and last erased cell, and the first cell of the first and last judged line, for a host
    /// that resizes the screen before it applies the erase. An erase to the end of a row names column
    /// `u16::MAX`, whatever the width.
    #[must_use]
    pub fn corners(&self) -> [(u64, u16); 4] {
        let [first, (line, col)] = self.cells;
        let last = (line, if col >= self.last_col { u16::MAX } else { col });
        [first, last, (self.lines[0], 0), (self.lines[1], 0)]
    }

    /// This erase after a resize moved its [`Self::corners`] to `corners` on a screen whose last column
    /// is `last_col`.
    #[must_use]
    pub fn moved(self, corners: [(u64, u16); 4], last_col: u16) -> Self {
        let [first, last, top, bottom] = corners;
        Self { cells: [first, last], lines: [top.0, bottom.0], last_col, ..self }
    }

    /// Whether every judged cell of an image was erased. The image was anchored at `row` and `col`
    /// when the grid's scroll count was `scroll_mark`; its size is its `cols` x `rows` box, or, for a
    /// side that is 0, the cells its `source_px` pixels cover, as when it moved the cursor.
    #[must_use]
    pub fn covers(
        &self,
        (row, col, scroll_mark): (u16, u16, u64),
        (cols, rows): (u32, u32),
        source_px: (u32, u32),
    ) -> bool {
        // Without a known cell size nothing was drawn yet, so the anchor cell stands for the image.
        let (cols, rows) =
            vt_kitty_cursor::placement_cells(cols, rows, source_px, self.cell_px).unwrap_or((1, 1));
        let [first_line, last_line] = self.lines;
        let top = scroll_mark.saturating_add(u64::from(row));
        let bottom = top.saturating_add(u64::from(rows.saturating_sub(1)));
        if bottom < first_line || top > last_line {
            // When: bottom or top is outside the judged lines, the image is in history or on another screen.
            return false;
        }
        let right = u32::from(col).saturating_add(cols.saturating_sub(1));
        let right = u16::try_from(right).unwrap_or(u16::MAX).min(self.last_col);
        self.cells[0] <= (top.max(first_line), col)
            && (bottom.min(last_line), right) <= self.cells[1]
    }
}

impl Performer {
    /// Queue a media event stamped with the grid's scroll count, so the host can keep an image
    /// anchored at the event's row beside the text it was drawn with as the screen scrolls.
    pub(super) fn push_media(&mut self, mut event: MediaEvent) {
        event.scroll_mark = self.grid.lines_scrolled();
        // A Sixel or iTerm2 image ends the prefix; a kitty command decides that itself.
        self.image_yield |=
            matches!(event.protocol, MediaProtocol::Sixel | MediaProtocol::Iterm2File);
        self.may_hold_images = true;
        self.told_image_erase = None;
        self.events.push(VtEvent::Media(event));
    }

    /// Tell the host that `CSI mode J` erased the text from or up to `cursor`, returning what it was
    /// told, or `None` when no image can lose a row.
    pub(super) fn erase_images_in_display(
        &mut self,
        mode: u16,
        cursor: (u16, u16),
    ) -> Option<ImageErase> {
        let top = self.grid.lines_scrolled();
        let bottom = top + u64::from(self.grid.rows.saturating_sub(1));
        let cursor = (top + u64::from(cursor.0), cursor.1);
        let (first, last, lines) = match mode {
            0 => (cursor, (bottom, u16::MAX), [top, bottom]),
            1 => ((top, 0), cursor, [top, bottom]),
            2 => ((top, 0), (bottom, u16::MAX), [top, bottom]),
            3 if top > 0 && !self.grid.is_alt() => {
                // An image that reaches from history onto the screen keeps its last rows, so it stays.
                ((0, 0), (top - 1, u16::MAX), [0, u64::MAX])
            }
            _ => {
                // When: mode erases nothing here, no image loses a row.
                return None;
            }
        };
        self.push_image_erase(EraseScope::Text, [first, last], lines)
    }

    /// Queue kitty's delete of every placement on the screen.
    pub(super) fn delete_visible_placements(&mut self, free: bool) {
        let scope =
            if free { EraseScope::KittyPlacementsAndData } else { EraseScope::KittyPlacements };
        let top = self.grid.lines_scrolled();
        let bottom = top + u64::from(self.grid.rows.saturating_sub(1));
        self.push_image_erase(scope, [(top, 0), (bottom, u16::MAX)], [top, bottom]);
    }

    /// Queue one erase, unless this pane never received an image or the host knows this one.
    fn push_image_erase(
        &mut self,
        scope: EraseScope,
        cells: [(u64, u16); 2],
        lines: [u64; 2],
    ) -> Option<ImageErase> {
        if !self.may_hold_images {
            // When: may_hold_images is false, programs that only draw text pay nothing for an erase.
            return None;
        }
        let last_col = self.grid.cols.saturating_sub(1);
        let erase = ImageErase { scope, cells, lines, last_col, cell_px: self.report_cell_px };
        if self.told_image_erase.replace(erase) != Some(erase) {
            // A program that erases the same screen every frame sends nothing while no image arrives.
            self.events.push(VtEvent::ImagesErased(erase));
        }
        Some(erase)
    }
}

impl Parser {
    /// Drop the scrollback for the host, as `CSI 3 J` does for a program; the alternate screen has
    /// none. Returns the erase for the host to apply to the images it holds now. It is queued as
    /// well, so an image that is still being decoded goes with the next output.
    pub fn clear_scrollback(&mut self) -> Option<ImageErase> {
        self.performer.grid.clear_scrollback();
        self.performer.erase_images_in_display(3, (0, 0))
    }
}

#[cfg(test)]
#[path = "vt_media_tests.rs"]
mod vt_media_tests;
