use super::*;

/// The box and any separately allocated cluster text follow each stored representative.
#[inline]
pub(super) fn cell_fat_bytes(cell: &Cell) -> usize {
    cell.rare_heap_bytes()
}

impl LineStorage {
    /// Build a `Cluster` storage from a flat slice, collapsing runs of equal
    /// cells. Always succeeds; for an all-distinct slice the result is the
    /// same length as the input and offers no saving (callers can check that
    /// via [`Self::approx_byte_size`]).
    pub fn cluster_from_flat(cells: &[Cell]) -> Self {
        let mut clusters: Vec<Cluster> = Vec::new();
        for cell in cells {
            match clusters.last_mut() {
                Some(last) if &last.cell == cell => last.count += 1,
                _ => clusters.push(Cluster { cell: cell.clone(), count: 1 }),
            }
        }
        LineStorage::Cluster(clusters)
    }

    /// Logical length (number of cells the line presents to its consumer).
    pub fn len(&self) -> usize {
        match self {
            LineStorage::Flat(cells) => cells.len(),
            LineStorage::Cluster(clusters) => clusters.iter().map(|cluster| cluster.count).sum(),
            LineStorage::Trimmed { len, .. } | LineStorage::Packed { len, .. } => *len,
            LineStorage::Colored(row) => row.width(),
        }
    }

    /// Return whether the storage contains no logical cells.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Approximate byte footprint of the storage payload (excluding the
    /// enum discriminant): the stored items, whatever the form.
    pub fn approx_byte_size(&self) -> usize {
        match self {
            LineStorage::Flat(cells) | LineStorage::Trimmed { cells, .. } => {
                cells.len() * std::mem::size_of::<Cell>()
            }
            LineStorage::Cluster(clusters) => clusters.len() * std::mem::size_of::<Cluster>(),
            LineStorage::Packed { row, .. } => row.bytes(),
            LineStorage::Colored(row) => row.bytes(),
        }
    }

    /// Approximate reserved heap payload bytes for the inner storage Vec.
    /// Unlike [`Self::approx_byte_size`], this uses `Vec::capacity()` so
    /// reporting code counts bytes actually reserved from the allocator.
    pub fn approx_capacity_byte_size(&self) -> usize {
        match self {
            LineStorage::Flat(cells) | LineStorage::Trimmed { cells, .. } => {
                cells.capacity() * std::mem::size_of::<Cell>()
            }
            LineStorage::Cluster(clusters) => clusters.capacity() * std::mem::size_of::<Cluster>(),
            LineStorage::Packed { row, .. } => row.capacity_bytes(),
            LineStorage::Colored(row) => row.capacity_bytes(),
        }
    }

    /// Heap bytes held by cells' rare-attribute boxes.
    ///
    /// [`Cell`] keeps hyperlink ids, grapheme extras, and non-default
    /// underline metadata behind an `Option<Box<FatAttributes>>`, so a linked
    /// cell costs its inline 24 bytes *plus* a heap allocation twice that size.
    /// [`Self::approx_capacity_byte_size`] multiplies capacity by the inline
    /// size and therefore counts only the pointer, never what it points at —
    /// a row of linked cells under-reports by one box per cell, which is
    /// larger than the figure it does report.
    ///
    /// The box is not the whole cost. `FatAttributes::extras` holds a cell's
    /// trailing zero-width codepoints, up to
    /// [`MAX_CELL_EXTRAS_BYTES`](crate::grid::MAX_CELL_EXTRAS_BYTES) of them.
    /// A lone combining mark fits inside the box, but a longer sequence such as
    /// a ZWJ emoji moves to a second allocation the box's own size does not
    /// describe, so the payload is measured per cell rather than assumed small.
    ///
    /// Counted per *stored* cell rather than per logical column: in cluster
    /// form a run of N identical linked cells holds one `Cell`, hence one box.
    /// Multiplying by the logical length would over-report a long link span by
    /// the run length.
    ///
    /// Walks the row, so it is O(stored cells). Callers on a per-frame path
    /// should not use it; it exists for the retention sampling pass, which
    /// runs on an interval rather than per wake or per frame. That cadence is
    /// enforced by the caller — this figure is uncached, so each call pays the
    /// full walk.
    pub fn fat_attribute_bytes(&self) -> usize {
        match self {
            LineStorage::Packed { row, .. } => row.fat_bytes(),
            // A code stands for a cell without rare attributes.
            LineStorage::Colored(_) => 0,
            // A trimmed row stores its fill once, so a rare-attribute fill counts once.
            LineStorage::Flat(cells) | LineStorage::Trimmed { cells, .. } => {
                cells.iter().map(cell_fat_bytes).sum()
            }
            LineStorage::Cluster(clusters) => {
                clusters.iter().map(|cluster| cell_fat_bytes(&cluster.cell)).sum()
            }
        }
    }

    // Cluster-aware accessors. These cover every operation a `Line` caller
    // needs without forcing the storage back to Flat, which is what makes
    // compressed scrollback worth keeping compressed.

    /// `true` if storage is currently in cluster (RLE) form.
    pub fn is_cluster(&self) -> bool {
        matches!(self, LineStorage::Cluster(_))
    }

    /// `true` if storage is currently in flat (dense `Vec<Cell>`) form.
    pub fn is_flat(&self) -> bool {
        matches!(self, LineStorage::Flat(_))
    }

    /// `true` if storage is currently in trimmed (prefix plus fill) form.
    pub fn is_trimmed(&self) -> bool {
        matches!(self, LineStorage::Trimmed { .. })
    }

    /// Expand a trimmed row to `Flat` in its own buffer: one exact reserve, then the fill to the
    /// logical width. No-op for any other form.
    pub(super) fn expand_trimmed(&mut self) {
        let LineStorage::Trimmed { cells, len } = self else {
            // When: the storage is not `Trimmed`, there is nothing to expand.
            return;
        };
        let len = *len;
        let mut cells = std::mem::take(cells);
        if let Some(fill) = cells.last().cloned() {
            cells.reserve_exact(len - cells.len());
            cells.resize(len, fill);
        }
        *self = LineStorage::Flat(cells);
    }

    /// Shorten a trimmed row to `new_len`, below its length and above zero. It stays trimmed
    /// while two fill columns remain; otherwise its buffer becomes the `Flat` row, with no
    /// allocation.
    pub(super) fn truncate_trimmed(&mut self, new_len: usize) {
        let LineStorage::Trimmed { cells, len } = self else {
            // When: the storage is not `Trimmed`, the caller's own path truncates it.
            return;
        };
        let stored = cells.len() - 1;
        if new_len >= stored + MIN_TRIMMED_FILL_COLUMNS {
            // When: `new_len >= stored + MIN_TRIMMED_FILL_COLUMNS`, two fill columns remain; only `len` shrinks.
            *len = new_len;
            return;
        }
        let mut cells = std::mem::take(cells);
        // At `stored + 1` the buffer already holds exactly `new_len` cells, the fill last.
        cells.truncate(new_len);
        shrink_vec_if_excessive(&mut cells);
        *self = LineStorage::Flat(cells);
    }

    /// Matching padding changes only the width. A different pad can join a short prefix and
    /// its stored fill as runs; longer or unprofitable rows expand with one exact reserve.
    pub(super) fn grow_trimmed(&mut self, new_len: usize, fill: Cell) {
        let LineStorage::Trimmed { cells, len } = self else {
            // When: the storage is not `Trimmed`, the caller's own path grows it.
            return;
        };
        if cells.last() == Some(&fill) {
            // When: the pad is the stored fill, the row reads correctly with a wider width.
            *len = new_len;
            return;
        }
        let old_len = *len;
        if (1..=7).contains(&cells.len()) && cells.len() <= old_len {
            // When: `cells` holds at most six prefix cells and one fill, the pad fits in eight runs.
            // Only inline bytes count toward the savings floors.
            let run_count = cells.chunk_by(same_as_fill).count() + 1;
            let flat_bytes = new_len.saturating_mul(std::mem::size_of::<Cell>());
            let saving = flat_bytes.saturating_sub(run_count * std::mem::size_of::<Cluster>());
            if saving >= MIN_TRIM_SAVING_BYTES && saving >= flat_bytes.div_ceil(4) {
                // When: saving meets both floors, move representatives straight into the final buffer.
                let mut runs: Vec<Cluster> = Vec::with_capacity(run_count);
                let repeats = old_len - cells.len();
                for cell in std::mem::take(cells) {
                    match runs.last_mut() {
                        Some(last) if last.cell == cell => last.count += 1,
                        _ => runs.push(Cluster { cell, count: 1 }),
                    }
                }
                runs.last_mut().expect("trim includes one fill").count += repeats;
                runs.push(Cluster { cell: fill, count: new_len - old_len });
                *self = LineStorage::Cluster(runs);
                return;
            }
        }
        let mut cells = std::mem::take(cells);
        if let Some(stored_fill) = cells.last().cloned() {
            cells.reserve_exact(new_len - cells.len());
            cells.resize(old_len, stored_fill);
        }
        cells.resize(new_len, fill);
        *self = LineStorage::Flat(cells);
    }

    /// Force the storage to `Flat`. No-op if already flat.
    #[allow(clippy::wrong_self_convention)]
    pub fn to_flat(&mut self) {
        if let LineStorage::Packed { row, len } = self {
            *self = LineStorage::Flat(LineIter::Packed(row, 0..*len).cloned().collect());
        }
        if let LineStorage::Colored(row) = self {
            *self = LineStorage::Flat(LineIter::Colored(row, 0..row.width()).cloned().collect());
        }
        self.expand_trimmed();
        if let LineStorage::Cluster(clusters) = self {
            let total: usize = clusters.iter().map(|cluster| cluster.count).sum();
            let mut flat = Vec::with_capacity(total);
            // Resize moves the representative into one column and clones only the other cells.
            for cluster in clusters.drain(..) {
                flat.resize(flat.len() + cluster.count, cluster.cell);
            }
            *self = LineStorage::Flat(flat);
        }
    }

    /// Get the cell at logical column `idx`, materializing from cluster if
    /// needed. Returns `None` if out of range.
    pub fn get(&self, idx: usize) -> Option<Cell> {
        match self {
            LineStorage::Flat(cells) => cells.get(idx).cloned(),
            LineStorage::Packed { row, len } => (idx < *len).then(|| row.cell(idx).clone()),
            LineStorage::Colored(row) => (idx < row.width()).then(|| row.cell(idx).clone()),
            LineStorage::Trimmed { cells, len } => {
                // storage is `Trimmed`, columns past the prefix read as its fill.
                (idx < *len).then(|| cells[idx.min(cells.len() - 1)].clone())
            }
            LineStorage::Cluster(clusters) => {
                // When: storage is `Cluster`, locate `idx` by accumulating run lengths.
                let mut off = 0;
                for cluster in clusters {
                    if idx < off + cluster.count {
                        // When: `idx < off + cluster.count`, this cluster contains the requested cell.
                        return Some(cluster.cell.clone());
                    }
                    off += cluster.count;
                }
                None
            }
        }
    }

    /// Iterate over cells in `[start, end)`, cloning cells for a uniform return
    /// type across storage forms. `end` is clamped to `len()`; empty or reversed
    /// ranges yield no cells.
    pub fn get_range(&self, start: u16, end: u16) -> impl Iterator<Item = Cell> + '_ {
        let start = usize::from(start);
        let end = usize::from(end).min(self.len());
        if start >= end {
            // When: `start >= end`, the clamped range contains no cells.
            return StorageRangeIter::Empty;
        }

        match self {
            LineStorage::Flat(cells) => StorageRangeIter::Flat(cells[start..end].iter()),
            LineStorage::Packed { row, .. } => {
                StorageRangeIter::Packed(LineIter::Packed(row, start..end))
            }
            LineStorage::Colored(row) => {
                StorageRangeIter::Packed(LineIter::Colored(row, start..end))
            }
            LineStorage::Cluster(clusters) => StorageRangeIter::cluster(clusters, start, end),
            LineStorage::Trimmed { cells, .. } => {
                let (prefix, fill, fill_remaining) = trimmed_window(cells, start, end);
                StorageRangeIter::Trimmed { prefix: prefix.iter(), fill, fill_remaining }
            }
        }
    }

    /// Set the cell at `idx`. Degrades to `Flat` on first write. Returns
    /// `true` if the index was in range.
    pub fn set(&mut self, idx: usize, cell: Cell) -> bool {
        self.to_flat();
        match self {
            LineStorage::Flat(cells) => {
                if let Some(slot) = cells.get_mut(idx) {
                    *slot = cell;
                    true
                } else {
                    // When: `cells.get_mut(idx)` is `None`, the requested index is out of range.
                    false
                }
            }
            _ => unreachable!("just flattened"),
        }
    }

    /// Append a cell to the right end. Degrades to Flat first.
    pub fn push(&mut self, cell: Cell) {
        self.to_flat();
        match self {
            LineStorage::Flat(cells) => cells.push(cell),
            _ => unreachable!("just flattened"),
        }
    }

    /// Truncate to `new_len`. No-op if already shorter or equal. Preserves
    /// the current storage form, except that a trimmed row left with fewer
    /// than two fill columns becomes `Flat`.
    pub fn truncate(&mut self, new_len: usize) {
        if new_len >= self.len() {
            // When: `new_len >= self.len()`, truncation would not shorten the storage.
            return;
        }
        if new_len == 0 {
            // When: `new_len == 0`, every form becomes an empty flat row.
            *self = LineStorage::Flat(Vec::new());
            return;
        }
        match self {
            LineStorage::Trimmed { .. } => self.truncate_trimmed(new_len),
            LineStorage::Packed { row, len } => {
                row.clip(new_len, None);
                *len = new_len;
            }
            LineStorage::Colored(_) => {
                // Shortening writes no fill, so any cell will do.
                self.resize_colored(new_len, &Cell::default(), false);
            }
            LineStorage::Flat(cells) => {
                cells.truncate(new_len);
                shrink_vec_if_excessive(cells);
            }
            LineStorage::Cluster(clusters) => {
                // When: storage is `Cluster`, trim whole runs and then the boundary run.
                let mut remaining = new_len;
                let mut keep = 0;
                for cluster in clusters.iter_mut() {
                    if remaining == 0 {
                        // When: `remaining == 0`, no later cluster contributes to the new length.
                        break;
                    }
                    if cluster.count <= remaining {
                        remaining -= cluster.count;
                        keep += 1;
                    } else {
                        // When: `cluster.count > remaining`, shorten this boundary cluster.
                        cluster.count = remaining;
                        remaining = 0;
                        keep += 1;
                    }
                }
                clusters.truncate(keep);
                shrink_vec_if_excessive(clusters);
            }
        }
    }

    /// Resize to `new_len`, padding the right with `fill` if growing. Different padding
    /// can turn a short-prefix trim into runs. Existing runs extend or append a run.
    pub fn resize(&mut self, new_len: usize, fill: Cell) {
        let cur = self.len();
        if new_len == cur {
            // When: `new_len == cur`, resizing would leave the logical length unchanged.
            return;
        }
        if new_len < cur {
            // When: `new_len < cur`, delegate the shrink to cluster-aware truncation.
            self.truncate(new_len);
            return;
        }
        let extra = new_len - cur;
        match self {
            LineStorage::Flat(cells) => cells.resize(cur + extra, fill),
            LineStorage::Cluster(clusters) => match clusters.last_mut() {
                Some(last) if last.cell == fill => last.count += extra,
                _ => clusters.push(Cluster { cell: fill, count: extra }),
            },
            LineStorage::Trimmed { .. } => self.grow_trimmed(new_len, fill),
            LineStorage::Packed { .. } => {
                if !self.resize_packed(new_len, &fill, false) {
                    self.resize(new_len, fill);
                }
            }
            LineStorage::Colored(_) => {
                if !self.resize_colored(new_len, &fill, false) {
                    self.resize(new_len, fill);
                }
            }
        }
    }

    /// Drop all cells, leaving an empty Flat storage.
    pub fn clear(&mut self) {
        *self = LineStorage::Flat(Vec::new());
    }

    /// Iterate over all cells (cloned for uniform return type across forms).
    pub fn iter(&self) -> StorageIter<'_> {
        match self {
            LineStorage::Flat(cells) => StorageIter::Flat(cells.iter()),
            LineStorage::Packed { row, len } => StorageIter::Packed(LineIter::Packed(row, 0..*len)),
            LineStorage::Colored(row) => {
                StorageIter::Packed(LineIter::Colored(row, 0..row.width()))
            }
            LineStorage::Cluster(clusters) => {
                StorageIter::Cluster { clusters: clusters.iter(), current: None, remaining: 0 }
            }
            LineStorage::Trimmed { cells, len } => {
                let (prefix, fill, fill_remaining) = trimmed_window(cells, 0, *len);
                StorageIter::Trimmed { prefix: prefix.iter(), fill, fill_remaining }
            }
        }
    }

    /// Iterate mutably. Forces Flat first so callers always get `&mut Cell`.
    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, Cell> {
        self.to_flat();
        match self {
            LineStorage::Flat(cells) => cells.iter_mut(),
            _ => unreachable!("just flattened"),
        }
    }

    /// Fill cells in `[start, end)` with `cell`. Degrades to Flat. `end` is
    /// clamped to `len()`; an empty range is a no-op.
    pub fn fill_range(&mut self, start: usize, end: usize, cell: Cell) {
        let len = self.len();
        let end = end.min(len);
        if start >= end {
            // When: `start >= end`, the clamped fill range contains no cells.
            return;
        }
        self.to_flat();
        match self {
            LineStorage::Flat(cells) => {
                for slot in &mut cells[start..end] {
                    *slot = cell.clone();
                }
            }
            _ => unreachable!("just flattened"),
        }
    }

    /// Clone the range `src` to the position starting at `dst`. Same
    /// semantics as `slice::copy_within` (overlap-safe) but uses `Clone`
    /// because `Cell` is not `Copy`. Degrades to Flat.
    pub fn copy_within(&mut self, src: std::ops::Range<usize>, dst: usize) {
        self.to_flat();
        match self {
            LineStorage::Flat(cells) => {
                // When: storage is `Flat`, clone the source so overlapping writes are safe.
                let snapshot: Vec<Cell> = cells[src.clone()].to_vec();
                let len = snapshot.len();
                for (offset, cell) in snapshot.into_iter().enumerate() {
                    cells[dst + offset] = cell;
                }
                let _ = len; // silence unused warning if optimizer drops it
            }
            _ => unreachable!("just flattened"),
        }
    }

    /// Try to re-compress into Cluster form.
    ///
    /// Switches only when Cluster storage is smaller than the current Flat
    /// storage. Returns `true` if storage changed.
    pub fn try_compress(&mut self) -> bool {
        let flat = match self {
            LineStorage::Flat(cells) => cells,
            _ => {
                // When: storage is not `Flat`, it is compact already, so compression does not apply.
                return false;
            }
        };
        if flat.is_empty() {
            // When: `flat.is_empty()`, there are no cells to compress.
            return false;
        }
        let candidate = Self::cluster_from_flat(flat);
        if candidate.approx_byte_size() < self.approx_byte_size() {
            *self = candidate;
            true
        } else {
            // When: `candidate` is not smaller than `self`, retain flat storage.
            false
        }
    }
}

/// Transparent iterator over either `LineStorage` form (clones cells for a
/// uniform return type).
pub enum StorageIter<'a> {
    Packed(LineIter<'a>),
    Flat(std::slice::Iter<'a, Cell>),
    Cluster {
        clusters: std::slice::Iter<'a, Cluster>,
        current: Option<&'a Cell>,
        remaining: usize,
    },
    /// A trimmed row's prefix, then its fill `fill_remaining` times.
    Trimmed {
        prefix: std::slice::Iter<'a, Cell>,
        fill: &'a Cell,
        fill_remaining: usize,
    },
}

impl<'a> Iterator for StorageIter<'a> {
    type Item = Cell;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            StorageIter::Flat(it) => it.next().cloned(),
            StorageIter::Packed(cells) => cells.next().cloned(),
            StorageIter::Trimmed { prefix, fill, fill_remaining } => {
                // iterating `Trimmed` storage, the prefix comes first, then the fill.
                prefix.next().cloned().or_else(|| {
                    (*fill_remaining > 0).then(|| {
                        *fill_remaining -= 1;
                        (*fill).clone()
                    })
                })
            }
            StorageIter::Cluster { clusters, current, remaining } => {
                if *remaining == 0 {
                    let cluster = clusters.next()?;
                    *current = Some(&cluster.cell);
                    *remaining = cluster.count;
                }
                *remaining -= 1;
                current.cloned()
            }
        }
    }
}

/// Transparent range iterator over either `LineStorage` form (clones cells for
/// a uniform return type).
pub enum StorageRangeIter<'a> {
    Packed(LineIter<'a>),
    Empty,
    Flat(std::slice::Iter<'a, Cell>),
    /// A window of a trimmed row: part of its prefix, then its fill `fill_remaining` times.
    Trimmed {
        prefix: std::slice::Iter<'a, Cell>,
        fill: &'a Cell,
        fill_remaining: usize,
    },
    Cluster {
        clusters: std::slice::Iter<'a, Cluster>,
        current: Option<&'a Cell>,
        remaining_in_cluster: usize,
        remaining_total: usize,
    },
}

impl<'a> StorageRangeIter<'a> {
    fn cluster(clusters: &'a [Cluster], start: usize, end: usize) -> Self {
        let total = end - start;
        let mut off = 0;
        let mut idx = 0;
        while let Some(cluster) = clusters.get(idx) {
            let next_off = off + cluster.count;
            if start < next_off {
                // When: `start < next_off`, this cluster contains the range's first cell.
                let skip_in_cluster = start - off;
                return StorageRangeIter::Cluster {
                    clusters: clusters[idx + 1..].iter(),
                    current: Some(&cluster.cell),
                    remaining_in_cluster: (cluster.count - skip_in_cluster).min(total),
                    remaining_total: total,
                };
            }
            off = next_off;
            idx += 1;
        }
        StorageRangeIter::Empty
    }
}

impl<'a> Iterator for StorageRangeIter<'a> {
    type Item = Cell;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            StorageRangeIter::Empty => None,
            StorageRangeIter::Flat(it) => it.next().cloned(),
            StorageRangeIter::Packed(cells) => cells.next().cloned(),
            StorageRangeIter::Trimmed { prefix, fill, fill_remaining } => {
                // iterating a `Trimmed` window, the prefix comes first, then the fill.
                prefix.next().cloned().or_else(|| {
                    (*fill_remaining > 0).then(|| {
                        *fill_remaining -= 1;
                        (*fill).clone()
                    })
                })
            }
            StorageRangeIter::Cluster {
                clusters,
                current,
                remaining_in_cluster,
                remaining_total,
            } => {
                // When: iterating `Cluster` storage, honor both range and run boundaries.
                if *remaining_total == 0 {
                    // When: `*remaining_total == 0`, the requested range is exhausted.
                    return None;
                }
                if *remaining_in_cluster == 0 {
                    let cluster = clusters.next()?;
                    *current = Some(&cluster.cell);
                    *remaining_in_cluster = cluster.count.min(*remaining_total);
                }
                *remaining_in_cluster -= 1;
                *remaining_total -= 1;
                current.cloned()
            }
        }
    }
}

#[cfg(test)]
#[path = "line_storage_tests.rs"]
mod line_storage_tests;
