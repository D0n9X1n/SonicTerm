//! A viewport shares only the displayed lines. History coordinates and live damage remain distinct.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A grid's view-only heap charge. Keep one handle per owner, not one charge per reader.
/// The counter block survives the grid when a frame or a reaper still holds it.
#[derive(Debug, Clone, Default)]
pub struct ViewRetention {
    bytes: Arc<AtomicUsize>,
}

impl ViewRetention {
    /// Bytes outside `Grid::retained_amount`: the counter block, viewport slot vectors and
    /// displaced rows. Items are zero: only grid-owned row containers count toward row limits.
    /// The enclosing publication owns the inline GridView value and any outer Arc header.
    // Ordering: a Relaxed load of bytes reads a gauge, not the contents of any row.
    #[must_use]
    pub fn retained_amount(&self) -> ResourceAmount {
        let bytes = self.bytes.load(Ordering::Relaxed);
        // One atomic byte gauge plus Arc's strong and weak counts, independent of subscriber count.
        ResourceAmount {
            bytes: bytes + size_of::<AtomicUsize>() + 2 * size_of::<usize>(),
            items: 0,
        }
    }

    // Ordering: Relaxed adds bytes only; publication synchronizes the actual rows.
    fn add(&self, bytes: usize) {
        self.bytes.fetch_add(bytes, Ordering::Relaxed);
    }

    // Ordering: Relaxed subtracts bytes only; it does not order access to view data.
    fn release(&self, bytes: usize) {
        self.bytes.fetch_sub(bytes, Ordering::Relaxed);
    }
}

/// The grid slot is the sole writer. Only its departure can transfer ownership to views.
#[derive(Debug)]
pub(crate) struct SharedLine {
    pub(super) line: Line,
    retention: ViewRetention,
    displaced: AtomicUsize,
}

impl SharedLine {
    pub(super) const BYTES: usize = size_of::<Self>() + 2 * size_of::<usize>();

    pub(super) fn new(line: Line, retention: &ViewRetention) -> Self {
        Self { line, retention: retention.clone(), displaced: AtomicUsize::new(0) }
    }
}

impl std::ops::Deref for SharedLine {
    type Target = Line;

    fn deref(&self) -> &Line {
        &self.line
    }
}

// Lifecycle: dropping a RowSlot transfers a pinned row to view retention. Moving it to history does not.
impl Drop for RowSlot {
    // Ordering: Relaxed is enough for displaced because final Arc drop synchronizes with this slot.
    fn drop(&mut self) {
        if let Self::Shared(shared) = self {
            if Arc::get_mut(shared).is_none() {
                let bytes = SharedLine::BYTES
                    + shared.approx_capacity_byte_size()
                    + shared.fat_attribute_bytes();
                shared.retention.add(bytes);
                shared.displaced.store(bytes, Ordering::Relaxed);
            }
        }
    }
}

// Lifecycle: only the last Arc to SharedLine retires the displaced charge, even after Grid dies.
impl Drop for SharedLine {
    fn drop(&mut self) {
        let bytes = *self.displaced.get_mut();
        if bytes != 0 {
            self.retention.release(bytes);
        }
    }
}

/// An immutable frame's viewport and the grid state that produced it.
/// Absolute row lookups outside the captured viewport return `None`, even for retained history.
#[derive(Debug)]
pub struct GridView {
    identity: u64,
    cols: u16,
    rows: u16,
    cursor: Pos,
    is_alt: bool,
    view_top_abs: u64,
    scrollback_len: usize,
    scrollback_evicted: u64,
    lines_scrolled: u64,
    budget_trimmed_rows: u64,
    budget_trimmed_at_clear: u64,
    revision: u64,
    content_seq: u64,
    screen_epoch: u64,
    size_generation: u64,
    dirty_generation: u64,
    history_ceiling: u64,
    reusable: bool,
    continues_below: bool,
    slots: Vec<ViewSlot>,
    retention: ViewRetention,
}

const LIVE_DIRTY: u64 = 1 << 63;

#[derive(Debug)]
struct ViewSlot {
    line: Arc<SharedLine>,
    // The displayed row's stamp leaves the high bit free; wrap stays on the line.
    // Both dirty fields use the live row index, even when that row is offscreen.
    content_seq_and_dirty: u64,
    live_dirty_stamp: u64,
}

impl ViewSlot {
    fn live_dirty(&self) -> bool {
        self.content_seq_and_dirty & LIVE_DIRTY != 0
    }
}

impl Grid {
    /// Shared accounting for this grid's entire family of views, including its saved primary.
    #[must_use]
    pub fn view_retention(&self) -> ViewRetention {
        self.views.clone()
    }

    /// New headers and slots needed to freeze this viewport under the same exclusive grid borrow.
    /// Excludes capacity returned by promotion and later writes, resize or an alternate screen.
    #[must_use]
    pub fn view_allocation_bytes(&self, top: Option<u64>) -> usize {
        let history = self.scrollback_len();
        let start = top.unwrap_or(history as u64).min(history as u64) as usize;
        let rows = usize::from(self.rows);
        let headers = (start..start + rows)
            .filter(|&index| {
                if index < history {
                    self.scrollback.needs_promotion(index)
                } else {
                    // When: index is beyond history, price only still-inline live rows.
                    matches!(self.visible[index - history], RowSlot::Owned(_))
                }
            })
            .count();
        rows * size_of::<ViewSlot>() + headers * SharedLine::BYTES
    }

    /// Freeze the screen-height range starting at `top`, clamped to the live bottom (`None`).
    /// Release excessive spare capacity before pinning unique rows. Cells and stamps are unchanged.
    #[must_use]
    pub fn freeze_view(&mut self, top: Option<u64>) -> GridView {
        self.capture_view(top, false)
    }

    /// Freeze a display publication, packing short plain text before its first pin.
    /// Search loans and raw captures do not change live row storage for a transient reader.
    #[must_use]
    pub fn freeze_display_view(&mut self, top: Option<u64>) -> GridView {
        self.capture_view(top, !self.is_alt())
    }

    fn capture_view(&mut self, top: Option<u64>, pack_text: bool) -> GridView {
        let scrollback_len = self.scrollback_len();
        let live = scrollback_len as u64;
        let view_top_abs = top.unwrap_or(live).min(live);
        let mut slots = Vec::with_capacity(usize::from(self.rows));
        for slot in 0..usize::from(self.rows) {
            let abs = view_top_abs + slot as u64;
            // A donor row can reserve arbitrarily more than its width. Check only displayed
            // rows, before the new reader prevents in-place compaction.
            if abs < live {
                self.scrollback.compact_for_view(abs as usize, pack_text);
            } else {
                // When: `abs` is at or beyond `live`, the row has no history charge to adjust.
                let index = (abs - live) as usize;
                let slot = &mut self.visible[index];
                // A published row can enter history still pinned, or survive a console repaint.
                // A batch may end before the line feed. Never detach an existing reader to save space.
                if let Some(line) = slot.unique() {
                    // A pinned line must be copied to take a newer stamp, so it takes it now.
                    let stamp = self.row_content_seq[index];
                    if stamp > line.content_seq() {
                        line.set_content_seq(stamp);
                    }
                    line.settle_text(&mut self.row_buffers);
                    if pack_text {
                        line.pack_display_text();
                    }
                }
                slot.compact_for_view();
            }
            // Clamping to live guarantees a full viewport. Visible stamps belong to the slot,
            // not necessarily to its line: row_mut permits assignment of a whole donor line.
            let line = self.freeze_row(abs).expect("a clamped viewport fits the grid");
            let content_seq = match abs.checked_sub(live) {
                Some(row) => self.row_content_seq[row as usize],
                None => line.content_seq(),
            };
            debug_assert!(content_seq <= MAX_LINE_CONTENT_SEQ);
            let dirty = if self.dirty_rows[slot] { LIVE_DIRTY } else { 0 };
            slots.push(ViewSlot {
                line,
                content_seq_and_dirty: content_seq | dirty,
                live_dirty_stamp: self.dirty_stamps[slot],
            });
        }
        self.views.add(slots.capacity() * size_of::<ViewSlot>());
        GridView {
            retention: self.views.clone(),
            identity: self.identity,
            cols: self.cols,
            rows: self.rows,
            cursor: self.cursor,
            is_alt: self.is_alt(),
            view_top_abs,
            scrollback_len,
            scrollback_evicted: self.scrollback_evicted(),
            lines_scrolled: self.lines_scrolled(),
            budget_trimmed_rows: self.budget_trimmed_rows(),
            budget_trimmed_at_clear: self.budget_trimmed_at_clear(),
            revision: self.revision(),
            content_seq: self.content_seq(),
            screen_epoch: self.screen_epoch(),
            size_generation: self.size_generation(),
            dirty_generation: self.dirty_generation(),
            history_ceiling: self.scrollback.stamp_ceiling(),
            reusable: self.selection_content_key().is_some(),
            continues_below: self
                .row_at_abs(view_top_abs + u64::from(self.rows))
                .is_some_and(Line::soft_wrapped_from_previous),
            slots,
        }
    }
}

// Lifecycle: GridView owns its slots; the last SharedLine reference releases each displaced row.
impl Drop for GridView {
    fn drop(&mut self) {
        let bytes = self.slots.capacity() * size_of::<ViewSlot>();
        drop(std::mem::take(&mut self.slots));
        self.retention.release(bytes);
    }
}

/// Identity of the searchable content. Damage acknowledgements cannot change this key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SearchDocument {
    grid: u64,
    screen: u64,
    size: u64,
    revision: u64,
    evicted: u64,
    content: u64,
}

/// A bounded, read-only loan of cold or live rows from one display revision.
pub struct SearchRows {
    document: SearchDocument,
    first: usize,
    rows: Vec<Arc<SharedLine>>,
    // Live stamps describe slots, not imported lines. Keep them inline, never in another heap buffer.
    stamps: [u64; 64],
    retention: ViewRetention,
}

impl SearchRows {
    /// The immutable source of this segment, independent of the caller's range.
    pub fn document(&self) -> SearchDocument {
        self.document
    }

    /// Absolute index of the first borrowed row.
    pub fn first(&self) -> usize {
        self.first
    }

    /// Number of rows lent in this segment.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether this segment contains no rows.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Borrow the line at a segment-relative index.
    pub fn row(&self, index: usize) -> &Row {
        &self.rows[index].line
    }

    /// Content stamp at capture, including live slot overrides.
    pub fn stamp(&self, index: usize) -> u64 {
        self.stamps[index]
    }
}

// Lifecycle: SearchRows releases its handle vector before retiring its share of retention.
impl Drop for SearchRows {
    fn drop(&mut self) {
        let bytes = self.rows.capacity() * size_of::<Arc<SharedLine>>();
        drop(std::mem::take(&mut self.rows));
        self.retention.release(bytes);
    }
}

/// A complete bounded document for matching outside a parser critical section.
pub struct SmallSearch {
    view: GridView,
    segments: Vec<SearchRows>,
    bytes: usize,
}

impl SmallSearch {
    /// Borrow the viewport with the ordered, disjoint rows above and below it, or with every
    /// row when a line crosses one of its edges.
    pub fn parts(&self) -> (&GridView, &[SearchRows]) {
        (&self.view, &self.segments)
    }
}

// Lifecycle: SmallSearch drops segments before returning their bytes to the shared gauge.
impl Drop for SmallSearch {
    fn drop(&mut self) {
        drop(std::mem::take(&mut self.segments));
        self.view.retention.release(self.bytes);
    }
}

impl Grid {
    /// Whether the entire search input fits the immediate edit budget, including wide rows.
    pub fn small_search(&self) -> bool {
        let rows = self.scrollback_len() + usize::from(self.rows);
        rows <= 512 && rows * usize::from(self.cols) <= 32_768
    }

    /// Capture a small search in the same bounded row loans as a worker. Large inputs
    /// cannot take this path, even if the configured history limit is much larger.
    pub fn freeze_small_search(&mut self, top: u64) -> Option<SmallSearch> {
        if !self.small_search() {
            // When: small_search rejects the document, no history-sized allocation is permitted.
            return None;
        }
        let view = self.freeze_view(Some(top));
        let mut segments = Vec::new();
        let top = view.view_top_abs() as usize;
        let rows = usize::from(self.rows);
        let total = self.scrollback_len() + rows;
        let crosses_top =
            top != 0 && view.row_at_abs(top as u64).is_some_and(Line::soft_wrapped_from_previous);
        let ranges = if crosses_top || view.continues_below() {
            [(0, total), (total, total)]
        } else {
            // When: crosses_top and continues_below are false, no line needs its displayed rows again.
            [(0, top), (top + rows, total)]
        };
        for (mut first, end) in ranges {
            while first < end {
                let loan = self.freeze_search_rows(&view, first, end)?;
                first += loan.len();
                segments.push(loan);
            }
        }
        let bytes = segments.capacity() * size_of::<SearchRows>();
        self.views.add(bytes);
        Some(SmallSearch { view, segments, bytes })
    }

    /// Lend at most 64 rows and 16,384 cells from `[first, end)` if the viewport is still current.
    /// The row payloads stay shared with their owning slots, even in compact history storage.
    pub fn freeze_search_rows(
        &mut self,
        view: &GridView,
        first: usize,
        end: usize,
    ) -> Option<SearchRows> {
        if !view.matches_search(self)
            || first >= end
            || end > self.scrollback_len() + usize::from(self.rows)
        {
            // When: view or range no longer names this document, never mix two revisions.
            return None;
        }
        let count = (end - first).min(64).min(16_384 / usize::from(self.cols));
        let mut rows = Vec::with_capacity(count);
        let mut stamps = [0; 64];
        for (index, stamp) in stamps.iter_mut().take(count).enumerate() {
            let absolute = (first + index) as u64;
            // Donor rows can have much more reserved storage than their logical width.
            if first + index < self.scrollback_len() {
                self.scrollback.compact_for_view(first + index, false);
            } else {
                // When: index names a live row, trim only its unique storage, never copy a pinned row.
                let live = first + index - self.scrollback_len();
                if let Some(line) = self.visible[live].unique() {
                    line.settle_text(&mut self.row_buffers);
                }
                self.visible[live].compact_for_view();
            }
            *stamp = self.row_content_seq_at_abs(absolute)?;
            rows.push(self.freeze_row(absolute)?);
        }
        self.views.add(rows.capacity() * size_of::<Arc<SharedLine>>());
        Some(SearchRows {
            document: view.search_document(),
            first,
            rows,
            stamps,
            retention: self.views.clone(),
        })
    }
}

impl GridView {
    /// The revision a history continuation must carry across every loan.
    pub fn search_document(&self) -> SearchDocument {
        SearchDocument {
            grid: self.identity,
            screen: self.screen_epoch,
            size: self.size_generation,
            revision: self.revision,
            evicted: self.scrollback_evicted,
            content: self.content_seq,
        }
    }

    /// Whether a prior scan may trust content stamps, including those on imported history.
    pub fn reusable_stamps(&self) -> bool {
        self.reusable
    }

    /// Whether the row below this viewport continues the last displayed row's line.
    pub fn continues_below(&self) -> bool {
        self.continues_below
    }

    /// Conservative high-water mark of history stamps at capture.
    pub fn history_stamp_ceiling(&self) -> u64 {
        self.history_ceiling
    }

    /// Source grid identity; zero cannot authorize reuse.
    pub fn identity(&self) -> u64 {
        self.identity
    }

    /// Validate searchable content separately from dirty-only invalidation and receipt clearance.
    pub fn matches_search(&self, grid: &Grid) -> bool {
        self.identity != 0
            && self.identity == grid.identity()
            && self.revision == grid.revision()
            && self.content_seq == grid.content_seq()
            && self.screen_epoch == grid.screen_epoch()
            && self.size_generation == grid.size_generation()
            && self.scrollback_len == grid.scrollback_len()
            && self.scrollback_evicted == grid.scrollback_evicted()
            && self.is_alt == grid.is_alt()
            && (self.cols, self.rows) == (grid.cols, grid.rows)
    }

    /// Check the source and captured grid state while pairing a fresh view with parser metadata.
    /// This is not a cache key: imported line stamps or saturated counters can rule out reuse
    /// without invalidating a view frozen under the current guard.
    #[must_use]
    pub fn matches_grid(&self, grid: &Grid) -> bool {
        self.identity != 0
            && self.identity == grid.identity
            && self.content_seq == grid.content_seq()
            && self.screen_epoch == grid.screen_epoch()
            && self.size_generation == grid.size_generation()
            && self.scrollback_evicted == grid.scrollback_evicted()
            && self.scrollback_len == grid.scrollback_len()
            && self.revision == grid.revision()
            && self.dirty_generation() == grid.dirty_generation()
            && self.cursor == grid.cursor
            && self.is_alt == grid.is_alt()
            && (self.cols, self.rows) == (grid.cols, grid.rows)
    }

    /// Number of columns in the captured screen.
    pub fn cols(&self) -> u16 {
        self.cols
    }

    /// Number of displayed rows.
    pub fn rows(&self) -> u16 {
        self.rows
    }

    /// Cursor position in live-screen coordinates, even when scrolled away.
    pub fn cursor(&self) -> Pos {
        self.cursor
    }

    /// Absolute cursor row at capture, which may lie outside this viewport.
    pub fn cursor_absolute_row(&self) -> u64 {
        self.scrollback_len as u64 + u64::from(self.cursor.row)
    }

    /// Whether the captured screen is the alternate screen.
    pub fn is_alt(&self) -> bool {
        self.is_alt
    }

    /// Clamped absolute row at the top of this viewport.
    pub fn view_top_abs(&self) -> u64 {
        self.view_top_abs
    }

    /// Full retained history depth at capture, not just the displayed history rows.
    pub fn scrollback_len(&self) -> usize {
        self.scrollback_len
    }

    /// History rows evicted by capture time.
    pub fn scrollback_evicted(&self) -> u64 {
        self.scrollback_evicted
    }

    /// Full-screen scroll count used to position inline images.
    pub fn lines_scrolled(&self) -> u64 {
        self.lines_scrolled
    }

    /// Rows trimmed by the retained-byte budget.
    pub fn budget_trimmed_rows(&self) -> u64 {
        self.budget_trimmed_rows
    }

    /// Budget-trim count acknowledged by the last scrollback clear.
    pub fn budget_trimmed_at_clear(&self) -> u64 {
        self.budget_trimmed_at_clear
    }

    /// Coarse revision of the rendered terminal state.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Latest cell-content change sequence at capture.
    pub fn content_seq(&self) -> u64 {
        self.content_seq
    }

    /// Active screen incarnation at capture.
    pub fn screen_epoch(&self) -> u64 {
        self.screen_epoch
    }

    /// Bounded grid resize generation at capture.
    pub fn size_generation(&self) -> u64 {
        self.size_generation
    }

    /// Latest dirty-bit write at capture, for generation-bounded acknowledgement.
    pub fn dirty_generation(&self) -> u64 {
        self.dirty_generation
    }

    /// Dirty live row indices, including dirt scrolled outside the viewport.
    pub fn dirty_rows(&self) -> impl Iterator<Item = usize> + '_ {
        self.slots.iter().enumerate().filter_map(|(row, slot)| slot.live_dirty().then_some(row))
    }

    /// Whether a live screen row was dirty at capture.
    pub fn is_row_dirty(&self, row: u16) -> bool {
        self.slots.get(usize::from(row)).is_some_and(ViewSlot::live_dirty)
    }

    /// Map a displayed slot to a scrollback-absolute row, rejecting slots past the bottom.
    pub fn slot_abs(&self, slot: u16) -> Option<u64> {
        (slot < self.rows).then_some(self.view_top_abs + u64::from(slot))
    }

    /// Last dirty write for the displayed live row. History has no live dirty slot.
    pub fn slot_dirty_stamp(&self, slot: u16) -> Option<u64> {
        let row = self.slot_abs(slot)?.checked_sub(self.scrollback_len as u64)?;
        Some(self.slots[row as usize].live_dirty_stamp)
    }

    fn slot_at_abs(&self, abs: u64) -> Option<&ViewSlot> {
        self.slots.get(usize::try_from(abs.checked_sub(self.view_top_abs)?).ok()?)
    }

    /// Borrow a displayed row in the captured grid's absolute coordinates.
    pub fn row_at_abs(&self, abs: u64) -> Option<&Row> {
        self.slot_at_abs(abs).map(|slot| &slot.line.line)
    }

    /// Content sequence of the displayed absolute row, or `None` outside the view.
    pub fn row_content_seq_at_abs(&self, abs: u64) -> Option<u64> {
        self.slot_at_abs(abs).map(|slot| slot.content_seq_and_dirty & MAX_LINE_CONTENT_SEQ)
    }
}

#[cfg(test)]
#[path = "grid_view_tests.rs"]
mod grid_view_tests;
