//! Row storage in five forms, read through one transparent API.
//!
//! A terminal row frequently ends in a long run of identical cells (the
//! blanks after a short prompt), and is sometimes uniform throughout (an empty
//! alt-screen page). Storing every column as a 24-byte `Cell` wastes memory
//! once the row has left the screen.
//!
//! `LineStorage` has five forms:
//!
//! * `Flat(Vec<Cell>)` — the dense form. Every row is Flat while the parser
//!   writes it, and any in-place edit of another form expands it to Flat first.
//! * `Cluster(Vec<Cluster>)` — RLE runs of identical cells. `Grid` stores a
//!   uniform row as one cluster. On eject, up to four runs including the fill
//!   can replace a trim if they save another quarter and 256 bytes. Widening
//!   a trimmed row with different padding can produce up to eight runs.
//! * `Trimmed { cells, len }` — the cells up to the last one that differs from
//!   the row's fill (its last cell), then the fill once, plus the logical
//!   width. `Grid` stores other ejected rows this way when that saves at least
//!   a quarter of the row and 256 bytes.
//! * `Packed` — a cold row of byte indices into exact styled cells, with an implicit tail.
//! * `Colored` — a cold row of colored or non-Latin text: two-byte indices into shared tables of cells.
//!
//! `Line` exposes a transparent `iter`/`get`/`len`/`set` API, and equality,
//! hashing and debug output that ignore the form, so callers never see which
//! form a row is in.

use sonicterm_types::cell::{Cell, CellFlags};

const MIN_EXACT_HALF_COMPACTION_ITEMS: usize = 1024;
/// Fill columns a trimmed row must leave; one would save nothing over storing it.
const MIN_TRIMMED_FILL_COLUMNS: usize = 2;
/// Bytes a trim must save; smaller rows keep their plain form.
const MIN_TRIM_SAVING_BYTES: usize = 256;

fn shrink_vec_if_excessive<T>(items: &mut Vec<T>) {
    let len = items.len();
    let capacity = items.capacity();
    let twice_len = len.saturating_mul(2);
    let exact_half_is_material =
        capacity == twice_len && capacity.saturating_sub(len) >= MIN_EXACT_HALF_COMPACTION_ITEMS;
    if capacity > len && (len == 0 || capacity > twice_len || exact_half_is_material) {
        items.shrink_to_fit();
    }
}

/// A run of `count` consecutive cells that are byte-identical to `cell`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cluster {
    pub cell: Cell,
    pub count: usize,
}

#[path = "line_packed.rs"]
mod line_packed;
pub use line_packed::PackedRow;

#[path = "line_colored.rs"]
mod line_colored;
pub use line_colored::{shared_table_bytes, ColoredRow};
pub(crate) use line_colored::{starts_with_mark, MarkedText};

#[path = "line_text.rs"]
mod line_text;
pub(crate) use line_text::{character_columns, RowBuffers, TextRun};

#[path = "line_tail.rs"]
mod line_tail;
use line_tail::{uniform_before, StampedStorage};
pub(crate) use line_tail::{Facts, MAX_LINE_CONTENT_SEQ};

#[path = "line_extent.rs"]
mod line_extent;
#[path = "line_fill.rs"]
mod line_fill;
#[cfg(test)]
pub(crate) use line_fill::FILL_COMPARISONS;
use line_fill::{count_comparison, take_trimmed};
pub(crate) use line_fill::{fill_to, refill_prefix, same_as_fill, stamp_cell};

/// Storage for a row of cells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineStorage {
    /// RLE form. Invariant: every `Cluster.count > 0`, no two adjacent
    /// clusters are equal-cell (otherwise they'd be merged). Sum of counts
    /// equals the logical line length.
    Cluster(Vec<Cluster>),
    /// Independently addressable cold payload; each byte selects an immutable cell.
    Packed { row: Box<PackedRow>, len: usize },
    /// Dense form. Length equals the logical line length.
    Flat(Vec<Cell>),
    /// History form. `cells` holds the stored prefix, then the row's fill cell
    /// as its last element; every column from `cells.len() - 1` to `len` reads
    /// as that fill. Invariant: at least two fill columns, a fill that is
    /// neither `WIDE` nor `WIDE_CONT`, and a prefix whose last cell differs
    /// from the fill. Zero length is always `Flat`.
    Trimmed {
        /// The stored prefix, then the fill once.
        cells: Vec<Cell>,
        /// The logical width.
        len: usize,
    },
    /// Cold colored text; each two-byte code selects a cell of a table every row shares.
    Colored(ColoredRow),
}

/// What a row leaving the screen handed back when it was stored compactly.
pub(crate) struct Ejected {
    /// The row's buffer, holding only copies of its fill.
    pub(crate) cells: Vec<Cell>,
    /// Whether the compact form needed a new buffer.
    pub(crate) allocated: bool,
}

/// The part of a trimmed row's stored `cells` that `[start, end)` covers, its fill, and how many
/// fill columns of the window lie past the prefix. `end` must not exceed the logical width.
fn trimmed_window(cells: &[Cell], start: usize, end: usize) -> (&[Cell], &Cell, usize) {
    let stored = cells.len() - 1;
    let prefix = &cells[start.min(stored)..end.min(stored)];
    (prefix, &cells[stored], end.saturating_sub(start.max(stored)))
}

/// Price a trim-eligible prefix against its trim, leaving the buffer untouched on rejection.
fn history_runs(cells: &mut Vec<Cell>, stored: usize) -> Option<Vec<Cluster>> {
    // The fill is the fourth possible run. Stop at the start of any excess prefix run
    // so indexed reads stay bounded and ordinary text needs only a few comparisons.
    let mut lengths = [0; 3];
    let mut run_count = 0;
    let mut start = 0;
    let fill_bytes = line_storage::cell_fat_bytes(&cells[stored]);
    let mut trimmed_bytes = (stored + 1) * std::mem::size_of::<Cell>() + fill_bytes;
    let mut run_bytes = std::mem::size_of::<Cluster>() + fill_bytes;
    while start < stored {
        let length = lengths.get_mut(run_count)?;
        let cell = &cells[start];
        let mut end = start + 1;
        while end < stored && same_as_fill(&cells[end], cell) {
            end += 1;
        }
        *length = end - start;
        let fat = line_storage::cell_fat_bytes(cell);
        trimmed_bytes += *length * fat;
        run_bytes += std::mem::size_of::<Cluster>() + fat;
        run_count += 1;
        start = end;
    }
    let saving = trimmed_bytes.saturating_sub(run_bytes);
    if saving < MIN_TRIM_SAVING_BYTES || saving < trimmed_bytes.div_ceil(4) {
        // When: saving misses either floor, keep the ordinary trim without allocating a trial buffer.
        return None;
    }

    // Move the last cell of each measured run, dropping its duplicates and leaving only fills.
    let mut runs = Vec::with_capacity(run_count + 1);
    let fill_columns = cells.len() - stored;
    let mut prefix = cells.drain(..=stored);
    for &count in &lengths[..run_count] {
        let cell = prefix.nth(count - 1).expect("run lengths partition the prefix");
        runs.push(Cluster { cell, count });
    }
    runs.push(Cluster {
        cell: prefix.next().expect("trim includes one fill"),
        count: fill_columns,
    });
    Some(runs)
}

/// A line with storage-independent borrowed cell access.
#[derive(Clone)]
pub struct Line {
    /// The cells, with the last content sequence and the automatic-wrap provenance mark.
    ///
    /// Keeping those with the row lets change and logical-line identity survive
    /// moves between visible storage and scrollback without enlarging `Line`.
    row: StampedStorage,
}

/// Equality reads cells through the transparent iterator, so a compressed or trimmed row equals
/// its flat original, as its `Hash` already does.
impl PartialEq for Line {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len()
            && self.soft_wrapped_from_previous() == other.soft_wrapped_from_previous()
            && self.iter().eq(other.iter())
    }
}

/// Debug output lists the logical cells, whatever form stores them.
impl std::fmt::Debug for Line {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Line")
            .field("cells", &self.iter().collect::<Vec<_>>())
            .field("content_seq", &self.content_seq())
            .field("soft_wrapped_from_previous", &self.soft_wrapped_from_previous())
            .finish()
    }
}

impl Eq for Line {}

impl Line {
    /// Build a flat line of `len` clones of `fill`.
    pub fn flat_filled(len: usize, fill: Cell) -> Self {
        let mut cells = Vec::with_capacity(len);
        fill_to(&mut cells, len, fill);
        Self::from_uniform(cells)
    }

    /// Build directly from a `Vec<Cell>` in flat form.
    pub fn from_flat(cells: Vec<Cell>) -> Self {
        Self { row: StampedStorage::new(LineStorage::Flat(cells)) }
    }

    /// Build a flat blank row from cells that are all equal, so leaving the screen need not
    /// compare the columns nothing writes.
    pub(crate) fn from_uniform(cells: Vec<Cell>) -> Self {
        Self { row: StampedStorage::uniform(cells) }
    }

    /// Build directly from clusters. The caller is responsible for the
    /// "no adjacent equal cells" invariant; in debug builds we assert it.
    pub fn from_clusters(clusters: Vec<Cluster>) -> Self {
        debug_assert!(
            clusters.windows(2).all(|pair| pair[0].cell != pair[1].cell),
            "adjacent clusters must differ"
        );
        debug_assert!(clusters.iter().all(|cluster| cluster.count > 0));
        Self { row: StampedStorage::new(LineStorage::Cluster(clusters)) }
    }

    pub(crate) fn content_seq(&self) -> u64 {
        self.row.content_seq()
    }

    pub(crate) fn set_content_seq(&mut self, seq: u64) {
        self.row.set_content_seq(seq);
    }

    /// Whether automatic terminal wrapping made this row continue its predecessor.
    #[must_use]
    pub fn soft_wrapped_from_previous(&self) -> bool {
        self.row.soft_wrapped()
    }

    pub(crate) fn set_soft_wrapped_from_previous(&mut self, wrapped: bool) -> bool {
        if self.soft_wrapped_from_previous() == wrapped {
            // When: the retained wrap bit already equals `wrapped`, preserve the sequence word unchanged.
            return false;
        }
        self.row.set_soft_wrapped(wrapped);
        true
    }

    /// Logical cell count.
    pub fn len(&self) -> usize {
        self.row.storage().len()
    }

    /// Return whether the line contains no logical cells.
    pub fn is_empty(&self) -> bool {
        self.row.storage().is_empty()
    }

    /// Approximate payload byte size.
    pub fn approx_byte_size(&self) -> usize {
        self.row.storage().approx_byte_size()
    }

    /// Approximate reserved heap payload bytes for this line's storage.
    pub fn approx_capacity_byte_size(&self) -> usize {
        self.row.storage().approx_capacity_byte_size()
    }

    /// Heap bytes held by this row's rare-attribute boxes.
    ///
    /// See [`LineStorage::fat_attribute_bytes`]. Separate from
    /// [`Self::approx_capacity_byte_size`] rather than folded into it because
    /// that function is `capacity`-based and O(1); this one walks the row.
    // History prices every row as it arrives and as it leaves, so a call here slows all output.
    #[inline(always)]
    pub fn fat_attribute_bytes(&self) -> usize {
        if self.row.unboxed() {
            // When: the row is known to be unboxed, no cell needs reading.
            return 0;
        }
        self.row.storage().fat_attribute_bytes()
    }

    /// Release all unused inner storage capacity.
    pub(crate) fn shrink_capacity_to_fit(&mut self) {
        match self.row.storage_mut() {
            LineStorage::Flat(cells) | LineStorage::Trimmed { cells, .. } => cells.shrink_to_fit(),
            LineStorage::Cluster(clusters) => clusters.shrink_to_fit(),
            LineStorage::Packed { row, .. } => row.shrink_to_fit(),
            LineStorage::Colored(row) => row.shrink_to_fit(),
        }
    }

    /// Whether the row is already stored as codes.
    pub(crate) fn packed(&self) -> bool {
        matches!(self.row.storage(), LineStorage::Packed { .. } | LineStorage::Colored(_))
    }

    /// Returns `true` if the line is currently in cluster form.
    pub fn is_clustered(&self) -> bool {
        matches!(self.row.storage(), LineStorage::Cluster(_))
    }

    /// Returns `true` if the line is currently in trimmed (prefix plus fill) form.
    pub fn is_trimmed(&self) -> bool {
        self.row.storage().is_trimmed()
    }

    /// Store this flat row as its cells up to the last one that differs from its fill (its last
    /// cell), then the fill once.
    ///
    /// Trims only when that leaves at least two fill columns, saves at least a quarter of the row
    /// and 256 bytes, and the fill is not half of a wide pair. The prefix and the fill move into a
    /// new buffer of exact capacity, so no rare-attribute box is cloned. Returns the released
    /// buffer, which now holds only fill copies, for the caller to reuse; `None` leaves the row
    /// unchanged.
    pub fn try_trim(&mut self) -> Option<Vec<Cell>> {
        self.trim_releasing(false)
    }

    /// Compact an unpinned eject, reusing `spare`'s buffers when they fit, and return its
    /// full-capacity buffer with only fill copies left.
    pub(crate) fn compact_for_history(
        &mut self,
        spare: &mut Option<LineStorage>,
        buffers: &mut RowBuffers,
    ) -> Option<Ejected> {
        let mut few_repeats = true;
        self.color_for_history(&mut few_repeats, spare, buffers)
            .or_else(|| self.pack_for_history(spare))
            .or_else(|| {
                let cells = self.compress_uniform(true).or_else(|| self.trim_releasing(true))?;
                Some(Ejected { cells, allocated: true })
            })
            // A few repeats that reach the row's end have no fill to trim, so they were not made runs.
            .or_else(|| {
                few_repeats.then(|| self.color_for_history(&mut false, spare, buffers)).flatten()
            })
    }

    /// See [`StampedStorage::take_emptied`].
    pub(crate) fn take_emptied(&mut self, buffers: &mut RowBuffers) -> LineStorage {
        self.row.take_emptied(buffers)
    }

    fn trim_releasing(&mut self, allow_runs: bool) -> Option<Vec<Cell>> {
        let LineStorage::Flat(cells) = self.row.storage() else {
            // When: the row is not `Flat`, it is already in a compact form.
            return None;
        };
        let row_len = cells.len();
        let stored = {
            let fill = cells.last()?;
            if fill.flags.intersects(CellFlags::WIDE | CellFlags::WIDE_CONT) {
                // When: the fill is half of a wide pair, repeating it would split the pair.
                return None;
            }
            let text = &cells[..self.row.tail_start()];
            text.iter().rposition(|cell| !same_as_fill(cell, fill)).map_or(0, |index| index + 1)
        };
        let fill_columns = row_len - stored;
        let cell_bytes = std::mem::size_of::<Cell>();
        let saving = fill_columns.saturating_sub(1) * cell_bytes;
        if fill_columns < MIN_TRIMMED_FILL_COLUMNS
            || saving * 4 < row_len * cell_bytes
            || saving < MIN_TRIM_SAVING_BYTES
        {
            // When: `fill_columns` is under two or `saving` is under a quarter of the row or 256 bytes, keep `Flat`.
            return None;
        }
        let unboxed = self.row.unboxed();
        let cells = self.as_vec_mut();
        let runs = if allow_runs {
            history_runs(cells, stored)
        } else {
            // When: allow_runs is false, public try_trim must produce Trimmed even for long repeats.
            None
        };
        let storage = if let Some(runs) = runs {
            LineStorage::Cluster(runs)
        } else {
            // When: runs are disabled or unprofitable, move the prefix and one fill into the trim.
            LineStorage::Trimmed { cells: take_trimmed(cells, stored)?, len: row_len }
        };
        let released = std::mem::take(cells);
        if unboxed {
            self.row.set_unboxed_storage(storage);
        } else {
            // When: unboxed is unknown, some cell may own rare attributes.
            *self.row.storage_mut() = storage;
        }
        Some(released)
    }

    /// Get the cell at logical column `idx`, if in range.
    pub fn get(&self, idx: usize) -> Option<&Cell> {
        match self.row.storage() {
            LineStorage::Flat(cells) => cells.get(idx),
            LineStorage::Packed { row, len } => (idx < *len).then(|| row.cell(idx)),
            LineStorage::Colored(row) => (idx < row.width()).then(|| row.cell(idx)),
            LineStorage::Trimmed { cells, len } => {
                // storage is `Trimmed`, columns past the prefix read as its fill.
                (idx < *len).then(|| &cells[idx.min(cells.len() - 1)])
            }
            LineStorage::Cluster(clusters) => {
                // When: storage is `Cluster`, locate `idx` by accumulating run lengths.
                let mut off = 0;
                for cluster in clusters {
                    if idx < off + cluster.count {
                        // When: `idx < off + cluster.count`, this cluster contains the requested cell.
                        return Some(&cluster.cell);
                    }
                    off += cluster.count;
                }
                None
            }
        }
    }

    /// Set the cell at logical column `idx`.
    ///
    /// Smart-degrade: when the storage is a single uniform
    /// Cluster and the new cell is byte-identical to the cluster's
    /// representative, this is a no-op and storage stays in Cluster form.
    /// Otherwise the storage is degraded to Flat before the write. This
    /// preserves the RAM win for the very common pattern of pty-output
    /// rewriting already-blank cells (cursor repositioning, repeated
    /// prompts, clearing a region that's already cleared).
    ///
    /// Multi-cluster split (the "punch a hole" optimisation) is
    /// intentionally not attempted here — the full-Flat fallback is
    /// always correct and is simpler. Returns `true` if `idx` was in
    /// range.
    pub fn set(&mut self, idx: usize, cell: Cell) -> bool {
        if idx >= self.len() {
            // When: `idx >= self.len()`, the requested logical column is out of range.
            return false;
        }
        // Smart-degrade fast path: same-cell write on a uniform Cluster
        // stays Cluster.
        if let Some(rep) = self.cluster_representative() {
            // When: `self.cluster_representative()` returns `Some(rep)`, compare before degrading.
            if rep == cell {
                // When: `rep == cell`, the write is already represented and remains clustered.
                return true;
            }
        }
        self.cells_mut(idx, idx + 1)[0] = cell;
        true
    }

    /// If the line is currently a single uniform Cluster (one entry),
    /// return a clone of its representative cell. `None` for Flat
    /// storage, empty storage, or multi-Cluster storage.
    pub fn cluster_representative(&self) -> Option<Cell> {
        match self.row.storage() {
            LineStorage::Cluster(clusters) if clusters.len() == 1 => Some(clusters[0].cell.clone()),
            _ => None,
        }
    }

    /// Fill cells in `[start, end)` with `cell`. `end` is clamped to
    /// `len()`; empty/reversed ranges are no-ops.
    ///
    /// Smart-degrade: matches [`Self::set`]'s policy. If the line
    /// is a single uniform Cluster whose representative equals `cell`,
    /// the write is a no-op and storage stays Cluster. Otherwise
    /// degrade to Flat then bulk-fill the range.
    pub fn fill_range(&mut self, start: usize, end: usize, cell: Cell) {
        let len = self.len();
        let end = end.min(len);
        if start >= end {
            // When: `start >= end`, the clamped fill range contains no cells.
            return;
        }
        if let Some(rep) = self.cluster_representative() {
            // When: `self.cluster_representative()` returns `Some(rep)`, compare before degrading.
            if rep == cell {
                // When: `rep == cell`, the fill is already represented and remains clustered.
                return;
            }
        }
        if self.row.unboxed()
            && !cell.has_fat()
            && matches!(self.row.storage(), LineStorage::Flat(_))
        {
            // Columns in the row's blank end that already repeat `cell` need no write.
            let tail = self.row.tail_start().max(start);
            let blank_end = end == len && tail < len && self.get(len - 1) == Some(&cell);
            let (cells, facts) = self.row.run_cells_mut(start, if blank_end { tail } else { end });
            for slot in cells {
                stamp_cell(slot, &cell);
            }
            self.row.restore_facts(facts, start, end, line_packed::plain_ascii(&cell));
        } else {
            // When: the row is not known to be unboxed, each cell drops what it owns.
            for slot in self.cells_mut(start, end) {
                *slot = cell.clone();
            }
        }
        if start == 0 && end == len {
            // The fill replaced every cell, so all that is known follows from it.
            self.row.set_uniform();
        } else if end == len {
            // When: `end` is the row's length, the fill is its blank end from `start` on.
            self.row.set_tail(start);
        }
    }

    /// Fill every cell with `cell`.
    pub(crate) fn fill_all(&mut self, cell: Cell) {
        self.fill_range(0, self.len(), cell);
    }

    /// Borrow columns `[start, end)` for writing, expanding the row to flat first. Prefer this to
    /// a borrow of the whole row, after which nothing is known about the columns left alone.
    #[inline]
    pub(crate) fn cells_mut(&mut self, start: usize, end: usize) -> &mut [Cell] {
        self.row.cells_mut(start, end)
    }

    /// See [`StampedStorage::run_cells_mut`].
    #[inline]
    pub(crate) fn run_cells_mut(&mut self, start: usize, end: usize) -> (&mut [Cell], Facts) {
        self.row.run_cells_mut(start, end)
    }

    /// See [`StampedStorage::restore_facts`].
    #[inline]
    pub(crate) fn restore_facts(&mut self, facts: Facts, start: usize, end: usize, plain: bool) {
        self.row.restore_facts(facts, start, end, plain);
    }

    /// Store `cell` at `column`, keeping what is known about the rest of the row.
    #[inline]
    pub(crate) fn put(&mut self, column: usize, cell: Cell) {
        self.row.put(column, cell);
    }

    /// Whether every cell is known to be plain ASCII in the default colors.
    #[inline]
    pub(crate) fn plain(&self) -> bool {
        self.row.plain()
    }

    /// The column from which every cell is known to be the same; the row's length when unknown.
    #[inline]
    pub(crate) fn tail_start(&self) -> usize {
        self.row.tail_start()
    }

    /// Overwrite an unpinned flat row with `fill` in its own buffer, or return false with nothing
    /// changed. A row whose known end already repeats `fill` has only the columns before it written.
    pub(crate) fn blank_in_place(&mut self, cols: usize, fill: &Cell) -> bool {
        let tail = self.row.tail_start();
        let flat = matches!(self.row.storage(), LineStorage::Flat(cells) if cells.len() == cols);
        if !flat || cols == 0 || fill.has_fat() || !self.row.unboxed() {
            // When: the row is not flat at `cols`, or either side owns attributes, cells need dropping.
            return false;
        }
        self.row.reset_stamp_keeping_unboxed();
        let (cells, _) = self.row.run_cells_mut(0, cols);
        let mut written = tail;
        if tail == cols || !same_as_fill(&cells[cols - 1], fill) {
            // The blank end is not known to hold `fill`, so the last column starts it.
            stamp_cell(&mut cells[cols - 1], fill);
            written = cols - 1;
        }
        // SAFETY: the row was unboxed, so no cell in it owns rare attributes, and neither does `fill`.
        unsafe { refill_prefix(cells, written) };
        self.row.set_uniform();
        true
    }

    /// Force the storage to `Flat`. No-op if already flat. A trimmed row expands in its own
    /// buffer; a clustered row is rebuilt.
    #[inline]
    pub fn degrade_to_flat(&mut self) {
        if matches!(self.row.storage(), LineStorage::Flat(_)) {
            // When: `matches!(self.row.storage(), LineStorage::Flat(_))`, the write path needs no conversion.
            return;
        }
        self.row.storage_mut().to_flat();
    }

    /// Iterator over cells in logical order. Cluster-transparent: yields
    /// `&Cell` regardless of storage form without materializing the flat
    /// representation.
    ///
    /// This used to route through `as_flat_slice()`, which panicked on
    /// Cluster lines via `as_vec()` — so producing Cluster lines from
    /// scrollback eject was impossible without rewriting every downstream
    /// call site. The iterator now lazily walks either form
    /// and implements `DoubleEndedIterator` + `ExactSizeIterator` so the
    /// existing `iter().rev()` / `iter().len()` call sites (copy_mode,
    /// search, etc.) keep working unchanged.
    pub fn iter(&self) -> LineIter<'_> {
        self.iter_storage()
    }

    /// Transparent cluster-or-flat iterator. Same as [`Self::iter`] —
    /// kept as an explicit name for the hot paths that want
    /// to call it for clarity.
    pub fn iter_storage(&self) -> LineIter<'_> {
        match self.row.storage() {
            LineStorage::Flat(cells) => LineIter::Flat(cells.iter()),
            LineStorage::Packed { row, len } => LineIter::Packed(row, 0..*len),
            LineStorage::Colored(row) => LineIter::Colored(row, 0..row.width()),
            LineStorage::Cluster(clusters) => {
                let total: usize = clusters.iter().map(|cluster| cluster.count).sum();
                LineIter::new_cluster(clusters, total)
            }
            LineStorage::Trimmed { cells, len } => {
                let (prefix, fill, fill_remaining) = trimmed_window(cells, 0, *len);
                LineIter::Trimmed { prefix: prefix.iter(), fill, fill_remaining }
            }
        }
    }

    /// Iterator over cells in `[start, end)` returning `&Cell` references
    /// without cloning. `end` is clamped to `len()`. Empty / reversed
    /// ranges yield no cells. Replaces the removed `Index<Range<usize>>`
    /// impl: that one couldn't return a real `&[Cell]` slice from a
    /// Cluster line without materialising, so the trait surface was
    /// fundamentally incompatible with Cluster storage. Callers that
    /// truly need a `&[Cell]` slice should `as_flat_slice_after_materialise()`
    /// instead.
    pub fn get_range(&self, start: usize, end: usize) -> LineIter<'_> {
        let len = self.len();
        let end = end.min(len);
        if start >= end {
            // When: `start >= end`, the clamped range contains no cells.
            return LineIter::empty();
        }
        let take = end - start;
        match self.row.storage() {
            LineStorage::Flat(cells) => LineIter::Flat(cells[start..end].iter()),
            LineStorage::Packed { row, .. } => LineIter::Packed(row, start..end),
            LineStorage::Colored(row) => LineIter::Colored(row, start..end),
            LineStorage::Cluster(clusters) => LineIter::cluster_range(clusters, start, take),
            LineStorage::Trimmed { cells, .. } => {
                let (prefix, fill, fill_remaining) = trimmed_window(cells, start, end);
                LineIter::Trimmed { prefix: prefix.iter(), fill, fill_remaining }
            }
        }
    }

    /// Materialise into a flat `Vec<Cell>` (cloning). Equivalent to
    /// `self.iter().cloned().collect()` but a hair faster for the cluster
    /// case because it pre-sizes.
    pub fn to_vec(&self) -> Vec<Cell> {
        let mut out = Vec::with_capacity(self.len());
        for cell in self.iter() {
            out.push(cell.clone());
        }
        out
    }

    /// Read-only access to the underlying storage form. Useful for tests
    /// and for the eventual `Grid` integration that wants to fast-path
    /// the cluster case.
    pub fn storage(&self) -> &LineStorage {
        self.row.storage()
    }

    // ----- Shim accessors for callers that still pass &Vec<Cell> / &[Cell]
    // around. These force the storage to Flat and expose the inner Vec
    // directly, so the lifetime chain
    // `&Grid → &VecDeque<Line> → &Line → &Vec<Cell>` works without copies.
    //
    // History can hold clustered and trimmed rows. Prefer the borrowing accessors
    // above to avoid expanding either form when walking scrollback.

    /// Borrow the underlying flat `Vec<Cell>`. **PANICS** on Cluster storage:
    /// there is no `Vec<Cell>` to lend without first materialising into
    /// Flat, which requires `&mut self`. Use [`Self::iter`] / [`Self::get`] /
    /// [`Self::get_range`] for read-only access that works for either form,
    /// or call [`Self::as_vec_mut`] / [`Self::degrade_to_flat`] first if a
    /// borrowed `Vec` reference is truly needed.
    ///
    /// `iter` / `Hash` / range-index used to route through this method and
    /// panic on Cluster lines. They now use cluster-transparent paths; this
    /// method remains for the few legitimately-flat-only callers (e.g.
    /// `as_flat_slice_mut` for mutation), but reading it on a Cluster line
    /// is a programming error.
    pub fn as_vec(&self) -> &Vec<Cell> {
        match self.row.storage() {
            LineStorage::Flat(cells) => cells,
            _ => {
                unreachable!(
                    "Line::as_vec()/as_flat_slice() requires Flat storage; \
                     call iter()/get()/get_range() for transparent access"
                )
            }
        }
    }

    /// Mutably borrow the underlying flat `Vec<Cell>`. Degrades any Cluster
    /// storage to Flat first.
    pub fn as_vec_mut(&mut self) -> &mut Vec<Cell> {
        self.degrade_to_flat();
        match self.row.storage_mut() {
            LineStorage::Flat(cells) => cells,
            _ => unreachable!("just degraded"),
        }
    }

    /// Borrow the cells as a slice (read-only).
    pub fn as_flat_slice(&self) -> &[Cell] {
        self.as_vec().as_slice()
    }

    /// Borrow the cells as a mutable slice. Degrades to Flat first.
    pub fn as_flat_slice_mut(&mut self) -> &mut [Cell] {
        self.as_vec_mut().as_mut_slice()
    }

    /// Resize without reflow, using `fill` for padding or a clipped wide lead while preserving clusters.
    pub fn resize(&mut self, new_len: usize, fill: Cell) {
        let cur = self.len();
        if new_len == cur {
            // When: `new_len == cur`, resizing would leave the logical length unchanged.
            return;
        }
        if let LineStorage::Packed { .. } = self.row.storage() {
            // When: Packed codes can be resized directly, avoid expanding history to repair the right edge.
            if self.row.storage_mut().resize_packed(new_len, &fill, true) {
                // When: resize_packed succeeds, the codes already describe the resized row.
                return;
            }
        }
        if let LineStorage::Colored(_) = self.row.storage() {
            // When: Colored codes can be resized directly, a cut wide character aside, nothing is expanded.
            if self.row.storage_mut().resize_colored(new_len, &fill, true) {
                // When: resize_colored succeeds, the codes already describe the resized row.
                return;
            }
        }
        if new_len < cur {
            // When: `new_len < cur`, truncation may remove the continuation of the new trailing cell.
            self.truncate(new_len);
            match self.row.storage_mut() {
                LineStorage::Trimmed { .. }
                | LineStorage::Packed { .. }
                | LineStorage::Colored(_) => {
                    // When: Trimmed ends at a safe fill and a coded row repairs its own edge, no flat repair is needed.
                }
                LineStorage::Flat(cells) => {
                    if let Some(edge) =
                        cells.last_mut().filter(|cell| cell.flags.contains(CellFlags::WIDE))
                    {
                        *edge = fill;
                    }
                }
                LineStorage::Cluster(clusters) => {
                    // When: storage is `Cluster`, repair only the final column so unaffected runs stay compressed.
                    let Some(edge) =
                        clusters.last_mut().filter(|run| run.cell.flags.contains(CellFlags::WIDE))
                    else {
                        // When: the last run has no WIDE lead, the truncated boundary needs no repair or materialization.
                        return;
                    };
                    edge.count -= 1;
                    if edge.count == 0 {
                        clusters.pop();
                    }
                    match clusters.last_mut() {
                        Some(last) if last.cell == fill => last.count += 1,
                        _ => clusters.push(Cluster { cell: fill, count: 1 }),
                    }
                }
            }
            return;
        }
        match self.row.storage_mut() {
            LineStorage::Flat(cells) => {
                fill_to(cells, new_len, fill);
                if cur == 0 {
                    // the row was empty, so the fill is all it holds.
                    self.row.set_uniform();
                }
            }
            LineStorage::Cluster(clusters) => {
                let extra = new_len - cur;
                match clusters.last_mut() {
                    Some(last) if last.cell == fill => last.count += extra,
                    _ => clusters.push(Cluster { cell: fill, count: extra }),
                }
            }
            LineStorage::Trimmed { .. } => self.row.storage_mut().grow_trimmed(new_len, fill),
            LineStorage::Packed { .. } | LineStorage::Colored(_) => {
                unreachable!("a coded row's resize handles growth or flattens")
            }
        }
    }

    /// Truncate the line to `new_len`. No-op if already shorter or
    /// equal. Cluster-preserving: reduces the trailing cluster's run-len
    /// and drops any clusters past the new boundary.
    pub fn truncate(&mut self, new_len: usize) {
        let cur = self.len();
        if new_len >= cur {
            // When: `new_len >= cur`, truncation would not shorten the line.
            return;
        }
        if new_len == 0 {
            // When: `new_len == 0`, replace all storage with an empty flat line.
            *self.row.storage_mut() = LineStorage::Flat(Vec::new());
            return;
        }
        match self.row.storage_mut() {
            LineStorage::Flat(cells) => {
                cells.truncate(new_len);
                shrink_vec_if_excessive(cells);
            }
            LineStorage::Trimmed { .. } => self.row.storage_mut().truncate_trimmed(new_len),
            LineStorage::Packed { .. } | LineStorage::Colored(_) => {
                self.row.storage_mut().truncate(new_len)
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

    /// Mutable iterator over cells. Degrades to Flat first.
    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, Cell> {
        self.as_flat_slice_mut().iter_mut()
    }

    /// Compress a uniform flat row into one cluster. This operation never splits
    /// a nonuniform row into runs.
    ///
    /// Returns `true` if storage changed.
    ///
    /// * No-op if already Cluster.
    /// * No-op on empty Flat (nothing to compress).
    /// * No-op if any two cells differ — keeps Flat to avoid degrading
    ///   on the first edit.
    pub fn try_compress(&mut self) -> bool {
        self.compress_releasing().is_some()
    }

    /// Compress a uniform flat row to one `Cluster`, as [`Line::try_compress`] does, and return
    /// its original cell buffer intact for reuse. `None` leaves the row unchanged.
    pub fn compress_releasing(&mut self) -> Option<Vec<Cell>> {
        self.compress_uniform(false)
    }

    fn compress_uniform(&mut self, for_history: bool) -> Option<Vec<Cell>> {
        let LineStorage::Flat(flat) = self.row.storage() else {
            // When: storage is already `Cluster` or `Trimmed`, compression does not apply.
            return None;
        };
        if !uniform_before(flat, self.row.tail_start()) {
            // When: uniform_before finds a different cell, single-cluster compression is invalid.
            return None;
        }
        let flat = self.as_vec_mut();
        let count = flat.len();
        let cell = if for_history {
            // Moving one equal cell keeps the buffer capacity even for a singleton.
            flat.pop()?
        } else {
            // When: for_history is false, the public caller gets every original cell back.
            flat.first()?.clone()
        };
        let released = std::mem::take(flat);
        *self.row.storage_mut() = LineStorage::Cluster(vec![Cluster { cell, count }]);
        Some(released)
    }

    /// Empty this row into a flat buffer that can hold `cols` cells, without reading its old
    /// cells, and reset its stamp and soft wrap. Returns `true` when that took an allocation.
    ///
    /// A flat buffer already large enough is cleared in place; a trimmed row's buffer is cleared
    /// and grown once by exactly `cols`; a clustered row gets a new buffer of `cols`.
    pub fn clear_for_reuse(&mut self, cols: usize) -> bool {
        self.row.reset_stamp();
        match self.row.storage_mut() {
            LineStorage::Flat(cells) if cells.capacity() >= cols => {
                // the flat buffer already holds `cols` cells, clearing it needs no allocation.
                cells.clear();
                false
            }
            LineStorage::Flat(cells) | LineStorage::Trimmed { cells, .. } => {
                let mut cells = std::mem::take(cells);
                cells.clear();
                cells.reserve_exact(cols);
                *self.row.storage_mut() = LineStorage::Flat(cells);
                true
            }
            LineStorage::Cluster(_) | LineStorage::Packed { .. } | LineStorage::Colored(_) => {
                *self.row.storage_mut() = LineStorage::Flat(Vec::with_capacity(cols));
                true
            }
        }
    }

    /// force the storage to Flat. Use at any mutation site
    /// that may operate on a scrollback Line that could now be in
    /// Cluster form (the Grid produces Cluster lines on eject). All
    /// existing `as_vec_mut` / `set` / `iter_mut` paths already degrade,
    /// but call sites that hold a `&mut Line` and intend to do bulk
    /// in-place edits can call this once up front for clarity.
    pub fn ensure_flat(&mut self) {
        self.degrade_to_flat();
    }
}

impl<'a> IntoIterator for &'a Line {
    type Item = &'a Cell;
    type IntoIter = LineIter<'a>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a> IntoIterator for &'a mut Line {
    type Item = &'a mut Cell;
    type IntoIter = std::slice::IterMut<'a, Cell>;
    fn into_iter(self) -> Self::IntoIter {
        self.as_flat_slice_mut().iter_mut()
    }
}

impl std::ops::Index<usize> for Line {
    type Output = Cell;
    fn index(&self, idx: usize) -> &Cell {
        self.get(idx).expect("Line index out of bounds")
    }
}

impl std::ops::IndexMut<usize> for Line {
    fn index_mut(&mut self, idx: usize) -> &mut Cell {
        &mut self.cells_mut(idx, idx + 1)[0]
    }
}

// NOTE: `Index<Range<usize>>` and friends were
// removed because they fundamentally cannot return a real `&[Cell]` slice
// from a Cluster line without materialising. Callers that want a windowed
// view must use `Line::get_range(start, end)` which returns a
// cluster-transparent iterator. Call sites updated: selection.rs,
// window_event.rs, child_window.rs, render_line_direct_smoke.rs.

impl std::hash::Hash for Line {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // Hash the materialised cell sequence so cluster vs flat storage
        // produces the same hash for the same logical content. We
        // emulate `<[Cell]>::hash`: length prefix + each element, so a
        // Flat line and an equivalent Cluster line hash identically.
        self.len().hash(state);
        self.soft_wrapped_from_previous().hash(state);
        for cell in self.iter() {
            cell.hash(state);
        }
    }
}

#[cfg(test)]
#[path = "line_tests.rs"]
mod line_tests;

#[path = "line_storage.rs"]
mod line_storage;

#[path = "line_iter.rs"]
mod line_iter;

pub use line_iter::LineIter;
pub use line_storage::{StorageIter, StorageRangeIter};

#[cfg(test)]
#[path = "line_test_support.rs"]
mod line_test_support;
