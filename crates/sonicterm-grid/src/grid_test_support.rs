use super::{Cell, CellFlags, Color, Grid};
use crate::line::{Line, LineStorage};

pub(super) fn text(grid: &Grid, row: u16) -> String {
    grid.row(row).iter().map(|cell| cell.ch).collect()
}

/// A cell holding `character` in the default rendition.
pub(super) fn plain(character: char) -> Cell {
    Cell::plain(character, Color::Default, Color::Default, CellFlags::empty())
}

/// A cell in a color no code has. A row that starts or ends with one leaves the screen as runs, trimmed
/// or flat, because packing at eject is for text in the default rendition.
pub(super) fn tinted(character: char) -> Cell {
    Cell::plain(character, Color::Rgb(1, 2, 3), Color::Default, CellFlags::empty())
}

/// Whether `line` is stored as byte codes.
pub(super) fn is_packed(line: &Line) -> bool {
    matches!(line.storage(), LineStorage::Packed { .. })
}

/// Whether `line` is stored as codes of colored text.
pub(super) fn is_colored(line: &Line) -> bool {
    matches!(line.storage(), LineStorage::Colored(_))
}

pub(super) fn dirty_rows_vec(grid: &Grid) -> Vec<usize> {
    grid.dirty_rows().collect()
}

/// Source pins cover every production split; grid keeps its legacy test marker last for the writer parser.
pub(super) const GRID_SOURCE: &str = concat!(
    include_str!("grid_view.rs"),
    "\n",
    include_str!("grid_dirty.rs"),
    "\n",
    include_str!("grid_screens.rs"),
    "\n",
    include_str!("grid_write.rs"),
    "\n",
    include_str!("grid_scroll.rs"),
    "\n",
    include_str!("grid_flood.rs"),
    "\n",
    include_str!("grid_erase.rs"),
    "\n",
    include_str!("grid_history.rs"),
    "\n",
    include_str!("grid_retention.rs"),
    "\n",
    include_str!("grid.rs"),
);
