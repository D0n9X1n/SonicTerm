//! Validate the entire visible layout before borrowing publications or probing images.

use super::*;
use std::rc::Rc;

const INLINE_ENTRIES: usize = 8;
pub(in crate::app) type Entries = smallvec::SmallVec<[DisplayEntry; INLINE_ENTRIES]>;

// Only the event loop lends these buffers. The cell holds no publications between draws.
#[derive(Default)]
pub(in crate::app) struct EntryHome(std::cell::Cell<Vec<DisplayEntry>>);

impl std::fmt::Debug for EntryHome {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("EntryHome")
    }
}

// Taking the buffer, not a borrow, lets a second capture coexist with a held frame.
pub(super) fn take_entries(
    window: &WindowState,
    visible: usize,
) -> (Entries, Option<Rc<EntryHome>>) {
    if !(INLINE_ENTRIES + 1..=crate::app::redraw::RETAINED_PANES).contains(&visible) {
        // When: visible fits inline or exceeds the retained limit, leave the warm spill alone.
        return (Entries::with_capacity(visible), None);
    }
    let home = window.redraw.entry_home.get_or_init(Rc::default);
    let mut spare = home.0.take();
    spare.reserve_exact(visible);
    (Entries::from_vec(spare), Some(Rc::clone(home)))
}

// Lifecycle: DisplayFrame releases all entries before returning empty storage to entry_home, even on unwind.
impl Drop for DisplayFrame {
    fn drop(&mut self) {
        if let Some(home) = &self.entry_home {
            self.entries.clear();
            home.0.set(std::mem::take(&mut self.entries).into_vec());
        }
    }
}

/// Validate live topology using ids only; hidden parser and image state is never read.
pub(super) fn validate_layout(
    leaves: &[u64],
    rects: Vec<(u64, Rect)>,
    active: u64,
    zoom: Option<u64>,
    exists: impl Fn(u64) -> bool,
) -> Result<VisibleLayout, LayoutInvalid> {
    // At most six comparisons for four leaves. Index larger trees, even when zoom hides all but one.
    let mut unique = (leaves.len() > 4).then(|| HashSet::with_capacity(leaves.len()));
    let mut has_active = false;
    for (index, &id) in leaves.iter().enumerate() {
        let duplicate =
            unique.as_mut().map_or_else(|| leaves[..index].contains(&id), |set| !set.insert(id));
        if duplicate {
            // When: a duplicate precedes a missing leaf, report the first structural error in tree order.
            return Err(LayoutInvalid::DuplicatePane(id));
        }
        if !exists(id) {
            // When: `exists` rejects a leaf, presenting a subset would conceal broken topology.
            return Err(LayoutInvalid::MissingPane(id));
        }
        has_active |= id == active;
    }
    if !has_active {
        // When: `has_active` is false, no coherent active pane index can be supplied.
        return Err(LayoutInvalid::ActiveNotLeaf(active));
    }
    if let Some(zoom) = zoom {
        // When: `zoom` is set, its owner must also be the active live leaf.
        if zoom != active {
            // When: `zoom` does not identify the active live leaf, do not guess another pane.
            return Err(LayoutInvalid::ZoomDisagrees(zoom));
        }
    }
    let expected = zoom.as_ref().map_or(leaves, std::slice::from_ref);
    if rects.iter().map(|(id, _)| id).ne(expected) {
        // When: `rects` differs from `expected` in length or order, a matching prefix is not enough.
        return Err(LayoutInvalid::VisibleDisagrees);
    }
    let Some(active_pos) = rects.iter().position(|(id, _)| *id == active) else {
        // When: `active_pos` is absent, even a nonempty layout cannot supply the active grid.
        return Err(LayoutInvalid::ActiveNotLeaf(active));
    };
    Ok(VisibleLayout { rects, active_pos })
}

impl DisplayFrame {
    /// Headless windows have no surface; use the incoming layout's far edges, not event geometry.
    #[cfg(test)]
    pub(in crate::app) fn projected_surface_size(&self) -> (u32, u32) {
        ((self.outer.x + self.outer.w).ceil() as u32, (self.outer.y + self.outer.h).ceil() as u32)
    }

    /// Hit-test a physical pixel against the same pane rectangles and frozen cells lent to assembly.
    pub(in crate::app) fn projected_cell_at(
        &self,
        (pixel_x, pixel_y): (f32, f32),
        (cell_width, cell_height): (f32, f32),
        padding: [f32; 4],
        (width, height): (u32, u32),
    ) -> Option<(&DisplayEntry, u16, u16)> {
        if !(0.0..width as f32).contains(&pixel_x)
            || !(0.0..height as f32).contains(&pixel_y)
            || !cell_width.is_finite()
            || !cell_height.is_finite()
            || cell_width <= 0.0
            || cell_height <= 0.0
            || padding.iter().any(|inset| !inset.is_finite() || *inset < 0.0)
        {
            // When: pixel_x or pixel_y is outside the surface or the cell metrics are invalid, no cell owns the point.
            return None;
        }
        for entry in &self.entries {
            let rect = entry.rect;
            if ![rect.x, rect.y, rect.w, rect.h].into_iter().all(f32::is_finite) {
                // When: rect is non-finite, casting to pixels could invent an origin or saturate a size.
                continue;
            }
            let rect = crate::app::frame_projection::projected_rect_px(rect);
            let grid = &entry.view.payload.grid;
            let area = sonicterm_render_model::pane_content_geometry(
                rect,
                padding,
                cell_height,
                grid.rows(),
            )
            .grid;
            if !area.contains(pixel_x, pixel_y) {
                // When: area excludes the pixel, padding and alignment slack cannot claim a hit.
                continue;
            }
            // Surface clipping limits the point, never the origin used for a partially visible cell.
            let col =
                sonicterm_gpu::core::snapped_col_at(pixel_x, area.x, cell_width, grid.cols())?;
            let row = ((pixel_y - area.y) / cell_height).floor();
            return (row < f32::from(grid.rows())).then_some((entry, row as u16, col));
        }
        None
    }
}

#[cfg(test)]
#[path = "visible_frame_layout_tests.rs"]
mod visible_frame_layout_tests;
