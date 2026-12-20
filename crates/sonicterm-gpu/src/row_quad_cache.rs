//! Per-row quad cache for background / underline / hyperlink tint
//! quads.
//!
//! Caches projected `QuadInstance` output for same-slot row repaints.
//! A row that moves within the viewport must be projected again even
//! when its absolute identity and cell content have not changed.
//!
//! The cache owns `QuadInstance` output, so it stays on the GPU side of the
//! renderer-model boundary rather than leaking GPU records into shared types.
//!
//! On a cache hit the renderer can `extend_from_slice` the cached
//! `Vec<QuadInstance>` directly into the frame's quad vector and skip
//! the per-cell run-length-encode + `cell_bg_rgba` lookup loop in
//! `emit_cell_bg_quads_clipped`. For an 80×24 grid that removes one of
//! the worst hot paths in dense-cell workloads.
//!
//! Per-pane keying: a `pane_id` is folded into the cache key so split
//! panes never read each other's slot when they happen to have the
//! same `(abs_row, content_hash)` pair, which keeps invalidation pane-local
//! where it matters.
//!
//! What is NOT cached:
//! * Cursor quads — frame-specific position; drawn after the per-row
//!   pass anyway.
//! * Selection highlight quads — they are emitted later into the overlay
//!   buffer. Background rows remain cacheable while selected. The key still
//!   includes selection overlap conservatively, so changing selection state
//!   cannot reuse an entry across that transition.
//! * Search-match / quick-select overlays — same story; emitted into
//!   a separate `quads_overlay` buffer and not part of this cache.

use crate::quad::QuadInstance;
use sonicterm_types::{retained_hash_table_bytes, Cell, ResourceAmount};
use std::borrow::Borrow;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

const CACHE_HEADROOM_FACTOR: usize = 4;

/// Opaque per-pane identifier (mirrors `sonicterm_text::row_glyph_cache::PaneId`).
pub type PaneId = u64;

/// One cached row's background-quad output. Replayed verbatim into
/// the frame's quad vector when the cache hits.
#[derive(Clone, Default, Debug)]
pub struct CachedRowQuads {
    /// `QuadInstance` records covering this row's coalesced background
    /// runs. Already in NDC; pushed straight into the frame quad vec.
    pub quads: Vec<QuadInstance>,
}

/// One projected row per `(pane_id, abs_row)`, validated by its content and viewport hash.
#[derive(Default, Debug)]
pub struct LineQuadCache {
    entries: HashMap<(PaneId, u64), (u64, CachedRowQuads)>,
    /// Soft cap so long sessions with heavy scrollback don't grow
    /// without bound. Sized to `rows * CACHE_HEADROOM_FACTOR`.
    cap: usize,
}

impl LineQuadCache {
    /// Construct an empty cache. Call [`resize`](Self::resize) before use.
    #[must_use]
    pub fn new() -> Self {
        Self { entries: HashMap::new(), cap: 0 }
    }

    /// Resize to match the current visible grid height (sum across
    /// panes when multiple grids share this cache).
    #[inline]
    pub fn resize(&mut self, rows: u16) {
        let new_cap = usize::from(rows).saturating_mul(CACHE_HEADROOM_FACTOR).max(1);
        if self.cap != new_cap {
            self.cap = new_cap;
            self.entries.clear();
        }
    }

    /// Release every cached row and the table itself, for a covered window's trim; the next frame
    /// inserts again.
    pub fn release_all(&mut self) {
        self.entries = HashMap::new();
    }

    /// Drop every cache entry. Called on theme / font / scale / resize
    /// — anything that invalidates colors or geometry across the grid.
    /// The table keeps its allocation.
    #[inline]
    pub fn invalidate_all(&mut self) {
        self.entries.clear();
    }

    /// Drop every cache entry belonging to a specific pane.
    #[inline]
    pub fn invalidate_pane(&mut self, pane_id: PaneId) {
        self.entries.retain(|(p, _), _| *p != pane_id);
        self.entries.shrink_to_fit();
    }

    /// Return retained table, entry, and nested quad-vector storage.
    #[must_use]
    pub fn retained_amount(&self) -> ResourceAmount {
        let table = retained_hash_table_bytes::<(PaneId, u64), (u64, CachedRowQuads)>(
            self.entries.capacity(),
        );
        let payload = self.entries.values().fold(0usize, |total, (_, row)| {
            total.saturating_add(
                row.quads.capacity().saturating_mul(std::mem::size_of::<QuadInstance>()),
            )
        });
        ResourceAmount { bytes: table.saturating_add(payload), items: self.entries.len() }
    }

    /// Drop the cache entry for absolute row `abs_row` in pane
    /// `pane_id` regardless of hash. Called per-dirty-row from the
    /// renderer using `grid.dirty_rows()`.
    #[inline]
    pub fn invalidate_row_abs(&mut self, pane_id: PaneId, abs_row: u64) {
        self.entries.remove(&(pane_id, abs_row));
    }

    /// Number of cached rows. Useful for tests and tracing.
    #[inline]
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when no rows are cached.
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Look up a cached row by key. None on miss.
    #[inline]
    #[must_use]
    pub fn get(&self, pane_id: PaneId, abs_row: u64, hash: u64) -> Option<&CachedRowQuads> {
        self.entries
            .get(&(pane_id, abs_row))
            .filter(|(stored_hash, _)| *stored_hash == hash)
            .map(|(_, cached)| cached)
    }

    /// Replace a row's projection, clearing capacity only when admitting a new absolute row.
    pub fn insert(&mut self, pane_id: PaneId, abs_row: u64, hash: u64, cached: CachedRowQuads) {
        let key = (pane_id, abs_row);
        if let Some(entry) = self.entries.get_mut(&key) {
            // When: `key` already exists, replace its projection without charging another slot or evicting peers.
            *entry = (hash, cached);
            return;
        }
        if self.entries.len() >= self.cap {
            self.entries.clear();
        }
        self.entries.insert(key, (hash, cached));
    }
}

/// Compute the cache key for a row's quad output.
///
/// Inputs folded in:
/// * `view_top_abs + r` — absolute content identity.
/// * `r` — viewport row slot, because cached quads retain projected coordinates.
/// * row cell contents (Cell already derives Hash; bg is derived from
///   the cell's color attribute so hashing the cell covers it).
/// * `style_rev` — opaque counter bumped on theme / palette change.
/// * `cell_w`, `cell_h` — geometry change repositions every quad.
/// * `origin_x`, `origin_y` — pane origin (so a re-laid-out pane
///   moving on screen invalidates its rows).
/// * `pane_w`, `pane_h` — pane rect dimensions (clipping affects the
///   last quad on the row when the pane is narrower than the grid).
/// * `selection_overlap` — conservatively partitions entries when the active
///   selection starts, moves, or ends on row `r`. Selection is painted in a
///   separate overlay pass, so the cached background payload itself remains
///   independent of the highlight.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn row_quad_hash(
    view_top_abs: u64,
    r: usize,
    row_cells: &[Cell],
    style_rev: u64,
    cell_w: f32,
    cell_h: f32,
    origin_x: f32,
    origin_y: f32,
    pane_w: f32,
    pane_h: f32,
    selection: Option<(u64, u16, u64, u16)>,
) -> u64 {
    row_quad_hash_cells(
        view_top_abs,
        r,
        row_cells.iter(),
        style_rev,
        cell_w,
        cell_h,
        origin_x,
        origin_y,
        pane_w,
        pane_h,
        selection,
    )
}

#[cfg(test)]
thread_local! {
    // Count only cells actually visited to form background keys, not quad emission.
    pub(crate) static BACKGROUND_HASH_CELLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Hash row cells and every geometry/style input that changes cached background quads.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn row_quad_hash_cells<I, C>(
    view_top_abs: u64,
    r: usize,
    row_cells: I,
    style_rev: u64,
    cell_w: f32,
    cell_h: f32,
    origin_x: f32,
    origin_y: f32,
    pane_w: f32,
    pane_h: f32,
    selection: Option<(u64, u16, u64, u16)>,
) -> u64
where
    I: IntoIterator<Item = C>,
    C: Borrow<Cell>,
{
    row_quad_hash_with_staged_key(
        view_top_abs,
        r,
        row_cells,
        None,
        style_rev,
        cell_w,
        cell_h,
        origin_x,
        origin_y,
        pane_w,
        pane_h,
        selection,
    )
}

/// Use this pass's glyph content hash when available, keeping projection inputs independent.
#[allow(clippy::too_many_arguments)]
pub(crate) fn row_quad_hash_with_staged_key<I, C>(
    view_top_abs: u64,
    slot: usize,
    row_cells: I,
    staged_key: Option<u64>,
    style_rev: u64,
    cell_w: f32,
    cell_h: f32,
    origin_x: f32,
    origin_y: f32,
    pane_w: f32,
    pane_h: f32,
    selection: Option<(u64, u16, u64, u16)>,
) -> u64
where
    I: IntoIterator<Item = C>,
    C: Borrow<Cell>,
{
    let mut h = DefaultHasher::new();
    let row_abs = view_top_abs + slot as u64;
    row_abs.hash(&mut h);
    slot.hash(&mut h);
    // A glyph key covers the complete cell hash, including inverse and background colors.
    // Tag the two forms so a key never has the same input encoding as a raw cell sequence.
    let content = staged_key.filter(|key| *key != 0);
    content.hash(&mut h);
    if content.is_none() {
        // An untracked pane or an unstaged slot still needs a content-sensitive key.
        for cell in row_cells {
            #[cfg(test)]
            BACKGROUND_HASH_CELLS.set(BACKGROUND_HASH_CELLS.get() + 1);
            cell.borrow().hash(&mut h);
        }
    }
    style_rev.hash(&mut h);
    cell_w.to_bits().hash(&mut h);
    cell_h.to_bits().hash(&mut h);
    origin_x.to_bits().hash(&mut h);
    origin_y.to_bits().hash(&mut h);
    pane_w.to_bits().hash(&mut h);
    pane_h.to_bits().hash(&mut h);
    if let Some((s_row, s_col, e_row, e_col)) = selection {
        // Rows are scrollback-ABSOLUTE; compare against this row's absolute
        // index so background-fill invalidation tracks the selected TEXT as
        // the viewport scrolls. The glyph cache keys rows by content instead.
        let (lo, hi) = if (s_row, s_col) <= (e_row, e_col) {
            ((s_row, s_col), (e_row, e_col))
        } else {
            // When: `(s_row, s_col)` follows `(e_row, e_col)`, normalize endpoints so drag direction cannot change the key.
            ((e_row, e_col), (s_row, s_col))
        };
        if row_abs >= lo.0 && row_abs <= hi.0 {
            0x71D5_5E1E_u64.hash(&mut h);
            lo.0.hash(&mut h);
            lo.1.hash(&mut h);
            hi.0.hash(&mut h);
            hi.1.hash(&mut h);
        }
    }
    h.finish()
}

#[cfg(test)]
#[path = "row_quad_cache_tests.rs"]
mod row_quad_cache_tests;
