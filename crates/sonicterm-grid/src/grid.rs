//! Terminal screen grid: cells, attributes, scrollback.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

pub(crate) use grid_view::SharedLine;

// Value types live in `sonicterm-types` so non-engine crates can use them
// without depending on this crate. Re-exported here for source compatibility:
// every existing `use sonicterm_grid::grid::{Cell, CellFlags, Color, Pos}` keeps
// compiling unchanged.
pub use sonicterm_types::{Cell, CellFlags, Color, Pos, UnderlineStyle};
// Governor accounting type, consumed rather than republished: the grid reports
// what it retains, it does not own the resource contract.
use sonicterm_types::ResourceAmount;

use crate::history::History;
use crate::hyperlink::HyperlinkId;
use crate::line::{Line, RowBuffers, MAX_LINE_CONTENT_SEQ};

/// A row of cells.
///
/// The public type alias is `Line`. Public accessors
/// (`row`, `row_mut`, `rows_iter`, `scrollback_row`, `scrollback_iter`,
/// `row_at_abs`) return `&Line` / `&mut Line` directly. Callers index cells
/// via `Line::Index<usize>` / `Index<Range<usize>>`, iterate via
/// `Line::iter`, and use `Line::len`. A row may be stored flat, as clusters or
/// trimmed, or in a cold dictionary; the read API is the same for each.
pub type Row = Line;

/// Rows stay inline until a view needs an independent lifetime. The slot, not `Line`, owns sharing.
#[derive(Debug)]
pub(crate) enum RowSlot {
    Owned(Line),
    Shared(Arc<SharedLine>),
}

impl RowSlot {
    #[inline]
    pub(crate) fn read(&self) -> &Line {
        match self {
            Self::Owned(line) => line,
            Self::Shared(line) => line,
        }
    }

    #[inline]
    pub(crate) fn edit(&mut self) -> &mut Line {
        self.detach_with(Line::clone)
    }

    /// Cell writes can expand packed rows directly. Stamp-only edits and resizes must not.
    #[inline]
    fn edit_cells(&mut self) -> &mut Line {
        self.detach_with(Line::clone_for_write)
    }

    #[inline]
    fn detach_with(&mut self, copy: impl FnOnce(&Line) -> Line) -> &mut Line {
        if let Self::Shared(shared) = self {
            if Arc::strong_count(shared) > 1 {
                // A pinned payload needs a new writable row, but no Arc until the next freeze.
                *self = Self::Owned(copy(&shared.line));
            }
        }
        // Only this slot can create a reader of a unique line, and no Weak handles escape.
        self.unique().expect("exclusive grid row")
    }

    /// Count a row buffer only if a scroll edit actually detached it. A concurrent view drop can
    /// make the line unique between a reference-count check and the edit.
    fn scroll_edit(&mut self, allocations: &mut u64) -> &mut Line {
        let before = std::ptr::from_ref(self.read());
        let line = self.edit();
        if !std::ptr::eq(before, line) && !line.is_empty() {
            *allocations = allocations.saturating_add(1);
        }
        line
    }

    /// Optional space savings must never copy a row held by a frame.
    pub(crate) fn unique(&mut self) -> Option<&mut Line> {
        match self {
            Self::Owned(line) => Some(line),
            Self::Shared(line) => Arc::get_mut(line).map(|shared| &mut shared.line),
        }
    }

    pub(crate) fn freeze(&mut self, retention: &ViewRetention) -> Arc<SharedLine> {
        if let Self::Owned(line) = self {
            // An empty Vec has no buffer; move the entire existing payload into the shared header.
            let payload = std::mem::replace(line, Line::from_flat(Vec::new()));
            *self = Self::Shared(Arc::new(SharedLine::new(payload, retention)));
        }
        let Self::Shared(line) = self else { unreachable!() };
        Arc::clone(line)
    }

    /// The shared allocation holds the line, accounting fields and Arc counters, not a second cell buffer.
    pub(crate) fn shared_bytes(&self) -> usize {
        match self {
            Self::Owned(_) => 0,
            Self::Shared(_) => SharedLine::BYTES,
        }
    }

    /// Keep normal resize slack and never detach a row to recover capacity.
    pub(crate) fn compact_for_view(&mut self) {
        let line = self.read();
        if line.approx_capacity_byte_size() > line.approx_byte_size().saturating_mul(2) {
            self.shrink_capacity_to_fit();
        }
    }

    /// A pinned buffer stays charged at its full capacity until it can be compacted or evicted.
    pub(crate) fn shrink_capacity_to_fit(&mut self) {
        if let Some(line) = self.unique() {
            line.shrink_capacity_to_fit();
        }
    }

    /// Check the actual line width before taking a mutable borrow. A height-only resize can
    /// restamp live positions without copying their cells, but a replacement line may need repair.
    fn resize_to_cols(&mut self, cols: u16) {
        let width = usize::from(cols);
        if self.read().len() != width {
            self.edit().resize(width, Cell::default());
        }
    }

    /// A scan clearing wrap boundaries must leave unrelated frozen rows shared.
    fn set_soft_wrapped_from_previous(&mut self, wrapped: bool) -> bool {
        self.read().soft_wrapped_from_previous() != wrapped
            && self.edit().set_soft_wrapped_from_previous(wrapped)
    }
}

/// Maximum column or row count accepted by a grid allocation.
pub const MAX_GRID_AXIS: u16 = 4096;
/// Maximum visible + scrollback cells retained by one grid (roughly 24 MiB at
/// 24 bytes/cell, excluding container overhead).
pub const MAX_GRID_CELLS: u32 = 1024 * 1024;
/// Maximum visible cells in one primary or alternate screen.
pub const MAX_VISIBLE_GRID_CELLS: u32 = MAX_GRID_CELLS / 2;
/// Maximum UTF-8 bytes of zero-width cluster data retained by one cell.
pub const MAX_CELL_EXTRAS_BYTES: usize = 64;

/// A grid's retained storage split by the region holding it.
///
/// The three parts are disjoint and sum to [`Grid::retained_amount`], so a
/// caller may charge them to separate `ResourceClass` rows without changing
/// the total charged.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GridRegionAmounts {
    /// The on-screen rows, their prompt regions, and their rare-attribute
    /// boxes.
    pub visible: ResourceAmount,
    /// Scrollback history.
    pub history: ResourceAmount,
    /// The saved primary screen held while an alternate screen is active.
    ///
    /// Named for the `ResourceClass` it maps to. What is stored is the
    /// *primary* screen the alternate displaced — the alternate screen itself
    /// is the live `visible`/`history` pair while it is showing.
    pub alternate: ResourceAmount,
}

impl GridRegionAmounts {
    /// Sum of the three regions, equal to [`Grid::retained_amount`].
    #[must_use]
    pub fn total(&self) -> ResourceAmount {
        [self.visible, self.history, self.alternate].into_iter().fold(
            ResourceAmount::default(),
            |acc, part| ResourceAmount {
                bytes: acc.bytes.saturating_add(part.bytes),
                items: acc.items.saturating_add(part.items),
            },
        )
    }
}

/// Scrolls between retained-budget checks on the scroll path.
///
/// The check walks every row, so running it per scroll would make a long
/// `cat` quadratic in history depth. This bounds the overshoot to roughly this
/// many rows of content — kilobytes at ordinary widths — while keeping
/// scrolling linear.
const ROWS_BETWEEN_BUDGET_CHECKS: usize = 512;

/// Smallest aggregate capacity excess worth a reallocation pass.
///
/// Below this, walking every row to reclaim it costs more than the memory is
/// worth. Sized so an ordinary screen-sized overshoot is ignored and a
/// scrollback-sized one is not.
const CAPACITY_EXCESS_FLOOR_BYTES: usize = 512 * 1024;

/// Excess must exceed live bytes divided by this before rows are compacted.
///
/// Four gives a 25% band. The hysteresis is the point: a user dragging a
/// window edge emits a continuous stream of ±1 resizes, and a threshold
/// tight enough to fire on each one would reallocate every row per frame.
const CAPACITY_EXCESS_DIVISOR: usize = 4;

/// Clamp requested grid dimensions to a non-zero, memory-bounded shape.
///
/// Columns are bounded first, then rows are reduced to keep the total cell
/// count within [`MAX_GRID_CELLS`]. This preserves wide-terminal behavior
/// while preventing malformed window/config dimensions from allocating
/// multi-gigabyte grids.
#[must_use]
pub fn bounded_grid_size(cols: u64, rows: u64) -> (u16, u16) {
    let cols = cols.clamp(1, u64::from(MAX_GRID_AXIS)) as u16;
    let row_cap =
        (MAX_VISIBLE_GRID_CELLS / u32::from(cols)).clamp(1, u32::from(MAX_GRID_AXIS)) as u16;
    let rows = rows.clamp(1, u64::from(row_cap)) as u16;
    (cols, rows)
}

/// Clamp retained scrollback rows so visible cells plus history share one
/// per-pane memory budget.
#[must_use]
pub fn bounded_scrollback_rows(cols: u16, visible_rows: u16, requested_rows: usize) -> usize {
    let cols = u64::from(cols.max(1));
    let visible_cells = cols.saturating_mul(u64::from(visible_rows));
    let remaining_cells = u64::from(MAX_GRID_CELLS).saturating_sub(visible_cells);
    let row_budget = remaining_cells / cols;
    requested_rows.min(usize::try_from(row_budget).unwrap_or(usize::MAX))
}

/// A single shell prompt region recorded from OSC 133 markers. Rows are
/// expressed in **scrollback-absolute coordinates** — `scrollback_len() +
/// visible_row` at the time the marker was emitted — so the region remains
/// addressable after content scrolls into history. Callers convert back to
/// a visible row by subtracting the current `scrollback_len()`. A coordinate
/// whose row has left history is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptRegion {
    /// Per-grid identity that only grows, so a waiter can name a region after
    /// older ones were evicted and the deque shifted.
    pub seq: u64,
    /// Absolute row of the prompt start (OSC 133 ; A); `None` once that row
    /// left history while the command had not yet finished.
    pub start_row: Option<u64>,
    /// Absolute row and column where the user's input begins (OSC 133 ; B).
    pub input_start: Option<(u64, u16)>,
    /// A physical clip or scroll made the open region's input cells untrustworthy for starting a run.
    pub input_proof_lost: bool,
    /// When the first B marker was parsed; retained even after its input_start row is evicted.
    pub input_start_at: Option<std::time::Instant>,
    /// Absolute row where the command's output begins (OSC 133 ; C).
    pub output_start_row: Option<u64>,
    /// The column on `output_start_row` where C arrived: typed text on that row ends there.
    pub output_start_col: u16,
    /// When the C marker was parsed.
    pub output_start_at: Option<std::time::Instant>,
    /// Whether C was seen, kept apart from its row, which can leave history.
    pub output_seen: bool,
    /// Absolute row where the command output ended (OSC 133 ; D), if any.
    pub end_row: Option<u64>,
    /// The column on `end_row` where D arrived: output on that row ends there.
    pub end_col: u16,
    /// Whether D was seen, kept apart from its row, which can leave history.
    pub completed: bool,
    /// Exit code reported by `OSC 133 ; D ; <code>`, if any.
    pub exit_code: Option<i32>,
    /// When the latest D was parsed; a later D replaces it with its code and trust.
    pub end_at: Option<std::time::Instant>,
    /// The latest D carried the pane's shell token.
    pub end_authenticated: bool,
    /// A newer prompt opened on this screen after the region's D, so the shell took control back
    /// and the command is finished; a D printed by a running program alone never sets it.
    pub settled: bool,
}

/// Maximum number of prompt regions retained per grid. Older ones are
/// discarded FIFO — terminals only need scroll-by-prompt access to the
/// recent past.
pub const PROMPT_REGION_LIMIT: usize = 256;

/// A set of visible row slots, as a bitset; the rows a presented frame drew, for
/// [`Grid::clear_dirty_rows`].
#[derive(Clone)]
pub struct RowSet {
    words: RowWords,
}

enum RowWords {
    Inline([u64; 2]),
    // A nonempty Vec clone has capacity equal to its length until it grows.
    Cloned([u64; 2]),
    Heap(Vec<u64>),
}

impl Clone for RowWords {
    fn clone(&self) -> Self {
        match self {
            Self::Inline([0, 0]) => Self::Inline([0, 0]),
            Self::Inline(words) | Self::Cloned(words) => Self::Cloned(*words),
            Self::Heap(words) => Self::Heap(words.clone()),
        }
    }
}

impl PartialEq for RowSet {
    fn eq(&self, other: &Self) -> bool {
        self.words() == other.words()
    }
}

impl Eq for RowSet {}

impl Default for RowSet {
    fn default() -> Self {
        Self { words: RowWords::Inline([0; 2]) }
    }
}

impl std::fmt::Debug for RowSet {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("RowSet").field("words", &self.words()).finish()
    }
}

impl std::hash::Hash for RowSet {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.words().hash(state);
    }
}

impl RowSet {
    /// An empty set.
    pub fn new() -> Self {
        Self::default()
    }

    // Equality, hashing, debug output and iteration depend only on the selected bits.
    fn words(&self) -> &[u64] {
        match &self.words {
            RowWords::Inline([0, 0]) => &[],
            RowWords::Inline(words @ [_, 0]) | RowWords::Cloned(words @ [_, 0]) => &words[..1],
            RowWords::Inline(words) | RowWords::Cloned(words) => words,
            RowWords::Heap(words) => words,
        }
    }

    /// Add row slot `row`.
    pub fn insert(&mut self, row: usize) {
        let word = row / 64;
        let bit = 1_u64 << (row % 64);
        let fresh = matches!(self.words, RowWords::Inline(_));
        match &mut self.words {
            // Extending a one-word clone into its second word restores normal Vec growth.
            RowWords::Cloned([first, 0]) if word == 1 => {
                self.words = RowWords::Inline([*first, bit]);
            }
            RowWords::Inline(inline) | RowWords::Cloned(inline) if word < inline.len() => {
                inline[word] |= bit;
            }
            RowWords::Inline(inline) | RowWords::Cloned(inline) => {
                // Only a fresh low prefix has four words of capacity to double. A tight clone
                // or a direct sparse insertion needs only the minimum or the requested length.
                let minimum = if fresh && *inline != [0, 0] && word >= 4 { 8 } else { 4 };
                let mut words = Vec::with_capacity((word + 1).max(minimum));
                words.extend_from_slice(inline);
                words.resize(word + 1, 0);
                words[word] = bit;
                self.words = RowWords::Heap(words);
            }
            RowWords::Heap(words) => {
                if words.len() <= word {
                    words.resize(word + 1, 0);
                }
                words[word] |= bit;
            }
        }
    }

    /// Whether row slot `row` is in the set.
    pub fn contains(&self, row: usize) -> bool {
        self.words().get(row / 64).is_some_and(|word| word & (1 << (row % 64)) != 0)
    }

    /// The highest selected row in constant time, or `None` for an empty set.
    #[must_use]
    pub fn last(&self) -> Option<usize> {
        // Canonical words end at the highest selected bit's nonzero word, even after a clone.
        let (last, prefix) = self.words().split_last()?;
        Some(prefix.len() * 64 + (63 - last.leading_zeros()) as usize)
    }

    /// The row slots in the set, ascending.
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.words().iter().enumerate().flat_map(|(word_index, word)| {
            let mut remaining = *word;
            std::iter::from_fn(move || {
                #[cfg(test)]
                ROW_MASK_STEPS.set(ROW_MASK_STEPS.get().wrapping_add(1));
                if remaining == 0 {
                    // When: remaining is zero, end this word before subtracting from an empty mask.
                    return None;
                }
                // Clear only the lowest set bit so the next row is higher, skipping gaps.
                let bit = remaining.trailing_zeros() as usize;
                remaining &= remaining - 1;
                Some(word_index * 64 + bit)
            })
        })
    }

    /// Whether the set holds no row.
    pub fn is_empty(&self) -> bool {
        self.words().is_empty()
    }
}

impl FromIterator<usize> for RowSet {
    fn from_iter<Rows: IntoIterator<Item = usize>>(rows: Rows) -> Self {
        let mut set = RowSet::new();
        for row in rows {
            set.insert(row);
        }
        set
    }
}

// Grid-local stamps restart on construction. Zero disables reuse if identities run out.
static NEXT_GRID_IDENTITY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

// Ordering: Relaxed suffices because next issues unique identities and publishes no grid data.
fn issue_grid_identity(next: &std::sync::atomic::AtomicU64) -> u64 {
    use std::sync::atomic::Ordering::Relaxed;
    let mut current = next.load(Relaxed);
    while let Some(following) = current.checked_add(1) {
        match next.compare_exchange_weak(current, following, Relaxed, Relaxed) {
            Ok(_) => {
                // When: compare_exchange_weak reserves current for this grid, no peer can reuse it.
                return current;
            }
            Err(observed) => current = observed,
        }
    }
    0
}

/// Terminal grid with scrollback.
#[derive(Debug)]
pub struct Grid {
    // One counter block per grid, shared by both screens and surviving frame leases.
    views: ViewRetention,
    identity: u64,
    /// Number of columns in the visible region.
    pub cols: u16,
    /// Number of rows in the visible region.
    pub rows: u16,
    /// Visible region: `rows` rows of `cols` cells.
    ///
    /// `VecDeque` (rather than `Vec`) so that `scroll_up`/`scroll_down`
    /// are O(1) amortized — a single `pop_front` + `push_back` rotates
    /// the ring-buffer head rather than memmove-ing every row. At 200×
    /// rows this turns a 200-row × N-cell memcpy into a pointer bump.
    visible: VecDeque<RowSlot>,
    /// Scrollback buffer (oldest at front).
    scrollback: History,
    /// User-requested history depth before applying the total cell budget.
    scrollback_requested_limit: usize,
    scrollback_limit: usize,
    /// Cursor position within the visible region.
    pub cursor: Pos,
    /// Default attributes used for new cells.
    pub default: Cell,
    /// Saved primary screen when the alt screen is active.
    alt_screen: Option<Box<Grid>>,
    /// Per-grid wrapping revision used for coarse renderer change detection.
    ///
    /// Mutation paths that affect rendered terminal state advance it. Dirty-only
    /// invalidation and metadata maintenance may leave it unchanged.
    revision: u64,
    /// Monotonic sequence for cell-content changes only.
    ///
    /// Unlike `revision` and `dirty_rows`, cursor motion and presentation-only
    /// invalidation do not advance this. Selections record the current value and
    /// ask which rows changed afterward, matching WezTerm's selection seqno
    /// policy without clearing on a blinking cursor or theme redraw.
    content_seq: u64,
    /// Monotonic identity of the active primary or alternate screen incarnation.
    ///
    /// Every real screen transition advances it, including a complete
    /// primary-to-alternate-to-primary round trip whose restored cells compare
    /// equal. Selection fingerprints retain this value so buffer ABA cannot make
    /// replacement screen identity look unchanged.
    screen_epoch: u64,
    /// Resizes that changed the bounded rows or columns; see [`Grid::size_generation`].
    size_generation: u64,
    /// Last content sequence for each visible row. This follows row identity
    /// during primary-screen scrolling, where `scrollback_len()` advances with
    /// the text, but screen-position scrolls (alternate screen and DECSTBM
    /// regions) restamp the affected positions. It is the stamp of a visible row: the line's own
    /// may be older, and is brought up to it before a view pins the line or it enters history.
    row_content_seq: VecDeque<u64>,
    /// A visible row may continue the row above it. False means that none does, so a scroll need
    /// not ask every row; it becomes false only after a look at all of them.
    visible_may_wrap: bool,
    /// Rows pushed into scrollback since the budget was last checked.
    ///
    /// The budget check walks every row, so running it per scroll would make
    /// `cat largefile` quadratic in history depth. Counting rows and checking
    /// at a boundary makes it amortized: one walk per this many scrolls.
    rows_since_budget_check: usize,
    /// Monotonically increasing count of rows dropped from scrollback.
    ///
    /// Evicting a row destroys the only references its cells held, so this is
    /// the signal that per-cell garbage may now exist. Consumers that scan the
    /// grid to reclaim something — the hyperlink registry does — compare it
    /// against the value at their last scan to tell "nothing has changed since
    /// I last looked" from "the grid has moved on". Never decremented, so a
    /// missed bump costs eagerness, never correctness.
    scrollback_evicted: u64,
    /// Rows scrolled off the top of the full screen over this grid's lifetime; see
    /// [`Grid::lines_scrolled`].
    lines_scrolled: u64,
    /// The last alternate screen's final scroll count, so the next one starts past it; see
    /// [`Grid::lines_scrolled`].
    alt_scroll_floor: u64,
    /// Rows dropped only because retained bytes passed the grid's byte budget; see
    /// [`Grid::budget_trimmed_rows`].
    budget_trimmed_rows: u64,
    /// `budget_trimmed_rows` when scrollback was last cleared; see [`Grid::budget_trimmed_at_clear`].
    budget_trimmed_cleared: u64,
    /// Row-storage buffers the scroll path created or grew; see [`Grid::row_storage_allocs`].
    row_storage_allocs: u64,
    /// Emptied buffers for the next row the bottom of the screen needs.
    row_buffers: RowBuffers,
    /// Per-row dirty bitset. `true` means the row has been mutated since
    /// the last `clear_dirty()` and the renderer must re-shape it; `false`
    /// means the renderer may reuse its cached span data for that row.
    /// `Vec<bool>` is fine at terminal row counts (~40 typical, ~200 max)
    /// — a BitSet has worse cache behavior at this scale.
    dirty_rows: Vec<bool>,
    /// Advances on every write that sets a `dirty_rows` bit, even one already set; clearing never
    /// advances it. A renderer that presented a frame compares it to tell "the dirt I drew" from
    /// dirt written after the frame was assembled.
    dirty_generation: u64,
    /// Per row, the `dirty_generation` its dirty bit was last set at. A renderer that assembled at
    /// generation `g` may clear exactly the rows stamped at or before `g`; a row set after that
    /// carries a newer stamp and stays dirty.
    dirty_stamps: Vec<u64>,
    /// Prompt regions recorded from OSC 133. Oldest first.
    prompts: VecDeque<PromptRegion>,
    /// The next prompt region's `seq`. Lives on the outer grid and never moves with the
    /// alternate-screen swap, so identities keep growing across it.
    prompt_seq_next: u64,
    /// The one command run an agent is waiting on, kept apart from the evictable deque; see
    /// [`Grid::pin_run`]. Never moves with the alternate-screen swap.
    pinned_run: Option<PinnedRun>,
    /// This screen's semantic prompt state; moves with the alternate-screen swap.
    semantic: SemanticState,
    /// The last alternate screen's final semantic generation, so the next one starts past it.
    alt_semantic_floor: u64,
    autowrap: bool,
    /// IRM: a printed character moves the cells from the cursor on to the right.
    insert_mode: bool,
    tab_stops: grid_tabs::TabStops,
    pending_wrap: bool,
    /// With wrapping off, the last write filled the last column and left the cursor on it, so a
    /// combining mark belongs to that cell and not to the one before the cursor.
    wrote_last_column: bool,
}

impl Grid {
    /// Return this grid's incarnation independently of selection reuse. Zero cannot authorize reuse.
    #[must_use]
    pub fn identity(&self) -> u64 {
        self.identity
    }

    /// Key for repeated selection work on one grid, only while its counters can still advance.
    /// The caller must also validate the gesture's screen, dimensions and eviction baseline.
    #[doc(hidden)]
    #[must_use]
    pub fn selection_content_key(&self) -> Option<(u64, u64)> {
        (self.identity != 0
            && self.content_seq < MAX_LINE_CONTENT_SEQ
            && self.scrollback.stamp_ceiling() <= self.content_seq
            && self.screen_epoch != u64::MAX
            && self.size_generation != u64::MAX
            && self.scrollback_evicted != u64::MAX)
            .then_some((self.identity, self.content_seq))
    }

    /// Create a new grid with the given column/row count and default settings.
    pub fn new(cols: u16, rows: u16) -> Self {
        let (cols, rows) = bounded_grid_size(u64::from(cols), u64::from(rows));
        let scrollback_requested_limit = 1_000;
        let scrollback_limit = bounded_scrollback_rows(cols, rows, scrollback_requested_limit);
        let visible = (0..rows).map(|_| make_row(cols)).collect();
        Self {
            views: ViewRetention::default(),
            identity: issue_grid_identity(&NEXT_GRID_IDENTITY),
            cols,
            rows,
            visible,
            scrollback: History::default(),
            scrollback_requested_limit,
            scrollback_limit,
            cursor: Pos::default(),
            default: Cell::default(),
            alt_screen: None,
            revision: 0,
            content_seq: 0,
            screen_epoch: 0,
            size_generation: 0,
            row_content_seq: vec![0; rows as usize].into(),
            visible_may_wrap: false,
            scrollback_evicted: 0,
            lines_scrolled: 0,
            alt_scroll_floor: 0,
            budget_trimmed_rows: 0,
            budget_trimmed_cleared: 0,
            row_storage_allocs: 0,
            row_buffers: RowBuffers::default(),
            rows_since_budget_check: 0,
            // A freshly created grid is fully dirty: the renderer has
            // never seen it. Once it does its first walk and calls
            // clear_dirty(), the flags drop to all-false.
            dirty_rows: vec![true; rows as usize],
            dirty_generation: 0,
            dirty_stamps: vec![0; rows as usize],
            prompts: VecDeque::new(),
            prompt_seq_next: 0,
            pinned_run: None,
            semantic: SemanticState::default(),
            alt_semantic_floor: 0,
            autowrap: true,
            insert_mode: false,
            tab_stops: Default::default(),
            pending_wrap: false,
            wrote_last_column: false,
        }
    }

    /// Enable or disable automatic wrapping at the right grid edge.
    pub fn set_autowrap(&mut self, enabled: bool) {
        if self.autowrap == enabled {
            // When: `self.autowrap == enabled`, preserve pending-wrap state and revision.
            return;
        }
        self.autowrap = enabled;
        self.clear_pending_wrap();
        self.bump();
    }

    /// Return whether automatic wrapping at the right grid edge is enabled.
    pub fn autowrap(&self) -> bool {
        self.autowrap
    }

    /// Set or reset insert mode (IRM). Bulk writes ignore it, so a caller that sets it must print
    /// each character with [`Self::put_char_styled_in_region`].
    pub fn set_insert_mode(&mut self, enabled: bool) {
        self.insert_mode = enabled;
    }

    /// Return whether a printed character moves the rest of its row right.
    pub fn insert_mode(&self) -> bool {
        self.insert_mode
    }

    /// Return whether the next printable character must first wrap to a new row.
    pub fn pending_wrap(&self) -> bool {
        self.pending_wrap
    }

    /// The column of the cell the cursor is on. A row filled to its last column leaves
    /// `cursor.col` one past it until the next character wraps; reading this consumes nothing.
    #[inline]
    #[must_use]
    pub fn physical_cursor_col(&self) -> u16 {
        self.cursor.col.min(self.cols.saturating_sub(1))
    }

    /// Cancel a delayed wrap and rest the cursor on the cell it is on, so an edit or a move that
    /// follows starts there and the next character is written there.
    pub fn settle_cursor(&mut self) -> Pos {
        self.clear_pending_wrap();
        self.cursor.col = self.physical_cursor_col();
        self.cursor
    }

    fn clear_pending_wrap(&mut self) {
        self.pending_wrap = false;
        self.wrote_last_column = false;
    }

    /// Borrow a visible row.
    #[inline]
    pub fn row(&self, row: u16) -> &Row {
        self.visible[row as usize].read()
    }

    /// Mutably borrow a visible row.
    ///
    /// Returning `&mut Row` permits arbitrary cell changes, so conservatively
    /// record a content change and revoke both wrap boundaries before handing the borrow out.
    #[inline]
    pub fn row_mut(&mut self, row: u16) -> &mut Row {
        self.mark_row(row);
        self.content_changed_row(row);
        self.revoke_successor_wrap(row);
        self.bump();
        // The caller can put any row here, also one that was wrapped where it came from.
        self.visible_may_wrap = true;
        let line = self.visible[row as usize].edit();
        line.set_soft_wrapped_from_previous(false);
        line
    }

    /// Iterate visible rows.
    pub fn rows_iter(&self) -> impl Iterator<Item = &Row> {
        self.visible.iter().map(RowSlot::read)
    }

    /// Borrow a scrollback row by index (0 = oldest). Returns `None` if out
    /// of range.
    #[inline]
    pub fn scrollback_row(&self, index: usize) -> Option<&Row> {
        self.scrollback.get(index)
    }

    /// Iterate scrollback rows from oldest to newest.
    pub fn scrollback_iter(&self) -> impl Iterator<Item = &Row> {
        self.scrollback.iter()
    }

    /// Rows dropped from scrollback over this grid's lifetime.
    ///
    /// Monotone. Evicting a row destroys the only references its cells held,
    /// so a change in this value is the signal that per-cell garbage may now
    /// exist — which is what lets a reclaimer distinguish "I already scanned
    /// and found nothing" from "the grid has moved on since I looked".
    pub fn scrollback_evicted(&self) -> u64 {
        self.scrollback_evicted
    }

    /// Rows scrolled off the top of the full screen over this grid's lifetime.
    ///
    /// It counts every full-screen scroll whether the row entered scrollback or was dropped, so an
    /// inline image anchored at a viewport row moves up by the difference between this value and
    /// the one at its capture. A scroll of a proper sub-region (DECSTBM margins) does not count.
    /// Each screen keeps its own count: an alternate screen counts from at least
    /// `ALT_SCREEN_SCROLL_GAP` past the primary's and every earlier alternate screen's, and leaving
    /// it restores the primary's count. An image anchored on one screen is therefore far above the
    /// other screen's view, or, with a mark past the count, is not drawn there at all.
    pub fn lines_scrolled(&self) -> u64 {
        self.lines_scrolled
    }

    /// How far an alternate screen's scroll count starts past every count used before it, so an
    /// image anchored on one screen is never drawn on the other.
    const ALT_SCREEN_SCROLL_GAP: u64 = 1 << 40;

    /// Scroll the full screen up by `row_count` rows, as that many line feeds at the bottom would.
    /// Rows past what the screen and history can hold are counted without being stored, since
    /// storing them would only evict them again; every row that stays in history is stored, so
    /// [`Grid::lines_scrolled`] keeps matching it.
    pub fn scroll_up_counting(&mut self, row_count: u64, fill: Cell) {
        let held = u64::from(self.rows).saturating_add(self.scrollback_limit as u64);
        let mut stored = row_count.min(held);
        while stored > 0 {
            let step = u16::try_from(stored.min(u64::from(self.rows.max(1)))).unwrap_or(1);
            self.scroll_up_with(step, fill.clone());
            stored -= u64::from(step);
        }
        self.lines_scrolled = self.lines_scrolled.saturating_add(row_count - row_count.min(held));
    }

    /// Scrollback rows dropped because the grid's retained bytes passed its byte budget, over this
    /// grid's lifetime. Monotone. At-capacity scrolling, a clear, a resize and a lowered limit do
    /// not count, so a change means history was lost to memory, not to the row limit.
    pub fn budget_trimmed_rows(&self) -> u64 {
        self.budget_trimmed_rows
    }

    /// [`Grid::budget_trimmed_rows`] as it was when scrollback was last cleared (`CSI 3 J`): trims
    /// up to that count left no history to miss.
    pub fn budget_trimmed_at_clear(&self) -> u64 {
        self.budget_trimmed_cleared
    }

    /// Insert every hyperlink id any cell this grid owns still references.
    ///
    /// Cells carry a plain `Copy` [`HyperlinkId`] with no refcount and no
    /// back-pointer to the registry, so the only way to know whether an
    /// interned link is still reachable is to look at every cell. Scrolling a
    /// row out of scrollback drops its ids with no notification, which is why
    /// the registry cannot tell on its own what has become garbage.
    ///
    /// Reaches the saved primary screen as well as the live one: while the alt
    /// screen is active, `alt_screen` holds the *primary* the user will return
    /// to. Collecting only the visible grid and its scrollback would omit
    /// every link on the screen behind the alt buffer, and a sweep using that
    /// set would break links that reappear the moment a full-screen program
    /// exits.
    ///
    /// This is the caller's to schedule, not a per-frame cost: it is
    /// `O(visible + scrollback)` and runs under the pane lock. It does not
    /// force compressed scrollback rows back to their flat form.
    pub fn collect_live_hyperlinks(&self, live: &mut HashSet<HyperlinkId>) {
        let mut collect = |row: &Row| {
            for cell in row.iter() {
                if let Some(hid) = cell.hyperlink() {
                    live.insert(hid);
                }
            }
        };
        self.rows_iter().for_each(&mut collect);
        self.scrollback.iter().for_each(&mut collect);
        if let Some(primary) = self.alt_screen.as_deref() {
            primary.collect_live_hyperlinks(live);
        }
    }

    /// Borrow the row at scrollback-absolute index `abs`. Returns `None`
    /// if `abs` lies past the bottom of the visible region. Rows inside
    /// scrollback come from the saved backing store; rows ≥ `scrollback_len`
    /// come from the live visible buffer.
    ///
    /// Used by the renderer when the viewport is scrolled away from the
    /// live bottom (e.g. after `ScrollToPrevPrompt`) so the displayed
    /// rows come from history rather than the live shell output.
    #[inline]
    pub fn row_at_abs(&self, abs: u64) -> Option<&Row> {
        let scrollback_rows = self.scrollback.len() as u64;
        if abs < scrollback_rows {
            self.scrollback.get(abs as usize)
        } else {
            // When: `abs >= scrollback_rows`, resolve the absolute row against the visible buffer.
            let visible_row = (abs - scrollback_rows) as usize;
            self.visible.get(visible_row).map(RowSlot::read)
        }
    }

    /// Share exactly one scrollback-absolute row without changing its content or dirty stamps.
    fn freeze_row(&mut self, abs: u64) -> Option<Arc<SharedLine>> {
        #[cfg(test)]
        FROZEN_ROW_VISITS.with(|visits| visits.set(visits.get() + 1));
        let index = usize::try_from(abs).ok()?;
        let history = self.scrollback.len();
        if index < history {
            self.scrollback.freeze(index, &self.views)
        } else {
            // When: index is past history, only a visible slot can supply the requested line.
            self.visible.get_mut(index - history).map(|slot| slot.freeze(&self.views))
        }
    }

    /// Absolute row of the cursor (= `scrollback_len() + cursor.row`). Used
    /// by OSC 133 marker recording so prompt regions survive scrolling.
    #[inline]
    pub fn cursor_absolute_row(&self) -> u64 {
        self.scrollback.len() as u64 + self.cursor.row as u64
    }
}

fn compact_scrollback_capacity(scrollback: &mut History) {
    scrollback.compact_spine();
}

fn make_row(cols: u16) -> RowSlot {
    RowSlot::Owned(Line::flat_filled(cols as usize, Cell::default()))
}

#[cfg(test)]
thread_local! {
    /// Count capture visits on this thread independently of other grid tests.
    static FROZEN_ROW_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    // Count inner row-mask decisions, including those that yield no row, on this thread only.
    static ROW_MASK_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[path = "grid_view.rs"]
mod grid_view;
pub use grid_view::{GridView, SearchDocument, SearchRows, SmallSearch, ViewRetention};

#[path = "grid_dirty.rs"]
mod grid_dirty;

#[path = "grid_screens.rs"]
mod grid_screens;

#[path = "grid_graphemes.rs"]
mod grid_graphemes;
#[path = "grid_rewrap.rs"]
mod grid_rewrap;
pub use grid_rewrap::{CellAnchor, ResizeHost};

#[path = "grid_write.rs"]
mod grid_write;
pub(crate) use grid_write::append_mark;
pub use grid_write::printable_ascii_len;

#[path = "grid_tabs.rs"]
mod grid_tabs;

#[path = "grid_scroll.rs"]
mod grid_scroll;

#[path = "grid_erase.rs"]
mod grid_erase;

#[path = "grid_history.rs"]
mod grid_history;

#[path = "grid_retention.rs"]
mod grid_retention;

#[path = "grid_prompts.rs"]
mod grid_prompts;
pub use grid_prompts::{CommandRegion, CommandSpan, ExitSource, PinnedRun, RowToken};

#[path = "grid_semantic.rs"]
mod grid_semantic;
pub use grid_semantic::{
    ClickEvents, ClickLine, CmdlineText, PromptClick, PromptKind, PromptOptions, PromptRedraw,
    SemanticMode, SemanticState, MAX_CMDLINE_BYTES,
};

#[cfg(test)]
#[path = "grid_test_support.rs"]
mod grid_test_support;

#[cfg(test)]
#[path = "grid_differential_tests.rs"]
mod grid_differential_tests;

#[cfg(test)]
#[path = "grid_tests.rs"]
mod grid_tests;
