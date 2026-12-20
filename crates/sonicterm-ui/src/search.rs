//! In-page search (Cmd+F). Pure-data engine: a [`SearchState`] holds the
//! current query plus the precomputed list of [`MatchRange`]s, and exposes
//! cursor-style `next` / `prev` navigation. The renderer reads from this to
//! draw highlight quads and a status line; the app dispatches keystrokes
//! into [`SearchState::input_char`] / [`SearchState::backspace`] while
//! search is active instead of forwarding them to the pty.
//!
//! Coordinate system: [`MatchRange::row`] is an **absolute** row index that
//! treats scrollback as rows `0..scrollback_len` and the visible viewport
//! as rows `scrollback_len..scrollback_len+rows`. When there's no
//! scrollback the absolute coordinates collapse onto the visible grid, so
//! callers that don't care about scrollback can ignore the distinction.

use std::sync::Arc;

use sonicterm_grid::grid::{CellFlags, Grid, Row};

use crate::text_edit::{TextEdit, TextSelection};

/// A single contiguous match on one row, in **absolute** row + visible
/// column coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MatchRange {
    /// Absolute row: scrollback rows are `0..scrollback_len`, visible
    /// rows are `scrollback_len..scrollback_len+rows`.
    pub row: u32,
    pub col_start: u16,
    /// Exclusive end column (one past the last char of the match).
    pub col_end: u16,
}

/// Search mode — substring (literal) or regex.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum SearchMode {
    #[default]
    Substring,
    Regex,
}

/// Copy-on-write ranges shared by a search field and its published snapshots.
#[derive(Debug, Clone, Default)]
pub struct SearchMatches {
    /// Ordered highlights, accessible as `search.matches` even for callers editing the vector.
    pub matches: Vec<MatchRange>,
}

impl std::ops::Deref for SearchState {
    type Target = SearchMatches;

    fn deref(&self) -> &Self::Target {
        &self.results
    }
}

impl std::ops::DerefMut for SearchState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Arc::make_mut(&mut self.results)
    }
}

/// Live search state for a single tab.
#[derive(Debug, Clone, Default)]
pub struct SearchState {
    pub query: String,
    /// Caret and selection anchor over `query`, normalized against it on every use.
    selection: TextSelection,
    results: Arc<SearchMatches>,
    /// Index into `matches` of the "current" focused match, or `None`.
    pub current: Option<usize>,
    pub case_sensitive: bool,
    pub mode: SearchMode,
    /// Number of scrollback rows the grid had when matches were computed.
    /// Used to translate absolute `MatchRange::row` back into a visible
    /// row when rendering, and to detect when a match lives in scrollback.
    pub scrollback_len: u32,
    /// Visible rows captured at refresh time.
    pub visible_rows: u16,
    /// Last grid revision matches were computed against. Lets callers
    /// (the app loop) skip recomputation when the grid hasn't changed.
    pub last_revision: u64,
    /// When [`Self::current`] points to a match in scrollback (or off
    /// screen), this records the absolute row the viewport should center
    /// on. The app/renderer reads this to drive viewport scrolling.
    /// `None` means no scroll request is pending.
    pub requested_scroll_row: Option<u32>,
    /// Last regex compile error, if any (so the UI can show it).
    pub regex_error: Option<String>,
    /// A pane rebind forces a scan even if the grid and revision are unchanged.
    needs_rescan: bool,
    defer: bool,
    pending: bool,
    pending_top: Option<u64>,
    prefix_count: u64,
    // A viewport-only set cannot represent an offscreen focus during a refresh.
    pending_focus: Option<MatchRange>,
    navigation: Option<bool>,
    pane_id: Option<u64>,
    screen_epoch: u64,
    scrollback_evicted: u64,
    /// Matcher for the query, mode, and case setting it was built from.
    matcher: Option<Arc<PreparedMatcher>>,
    /// Shared by a field and its worker seed, never reused by a reopened or retyped query.
    query_epoch: u64,
    /// Grid shape and content stamp of the last scan, for incremental refresh.
    scanned: Option<ScanStamp>,
    /// One sorted index per literal hit row, bounded by the grid's retained row count.
    /// Public matches are editable and cannot prove that an omitted row is impossible.
    candidate_rows: Arc<Vec<u32>>,
    /// Cumulative scan work, for diagnostics and deterministic tests.
    work: SearchWork,
    stamp_checks: u64,
}

/// Cumulative search work since a [`SearchState`] was created, so tests and
/// diagnostics can bound rescan cost without timing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SearchWork {
    /// Whole-history passes that visited rows; empty queries and invalid regexes do not count.
    pub full_scans: u64,
    /// Rows scanned by full and incremental scans together.
    pub rows_scanned: u64,
    /// Literal scalar comparisons.
    pub comparisons: u64,
    /// Matcher compilations; a rescan with unchanged settings reuses the matcher.
    pub matcher_builds: u64,
    /// Row-buffer growths; buffers are reused, so this follows row width, not cell count.
    pub scratch_growths: u64,
    /// Retained matches walked to shift their rows past evicted history; zero without evictions.
    pub rebased_matches: u64,
    /// Reads of the maps from matched scalars and regex bytes to their lead cells.
    pub lookup_probes: u64,
}

/// Grid shape and content stamp a scan ran against, so a later refresh can
/// rescan only the rows whose content changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ScanStamp {
    grid_id: u64,
    size_generation: u64,
    content_seq: u64,
    cols: u16,
    rows: u16,
    history: usize,
}

impl SearchState {
    /// Create an idle search state: empty query, no matches, substring mode,
    /// case-insensitive, and no pending scroll request.
    pub fn new() -> Self {
        Self::default()
    }

    /// Bind revisions to a pane identity before querying or refreshing its grid.
    pub fn bind_pane(&mut self, pane_id: u64) {
        if self.pane_id != Some(pane_id) {
            // Equal revision numbers cannot preserve matches across pane identity changes.
            self.pane_id = Some(pane_id);
            self.invalidate_for_new_grid();
        }
    }

    /// Select the first match in or after this viewport, or the last preceding match, without scrolling.
    pub fn anchor_to_viewport(&mut self, view_top: u64) {
        let index = self.matches.partition_point(|hit| u64::from(hit.row) < view_top);
        self.current = if index < self.matches.len() {
            Some(index)
        } else {
            // When: index reaches matches.len(), only earlier results exist, so focus the last one without wrapping.
            self.matches.len().checked_sub(1)
        };
        self.requested_scroll_row = None;
    }

    /// Drop focus and force a scan when a search moves to another pane, before its grid is read.
    pub fn invalidate_for_new_grid(&mut self) {
        self.needs_rescan = true;
        self.navigation = None;
        self.pending_focus = None;
        self.current = None;
        self.requested_scroll_row = None;
    }

    /// Index window `[start, end)` into [`SearchMatches::matches`] whose rows intersect
    /// the viewport `[view_top_abs, view_top_abs + rows)`.
    ///
    /// `matches` is built scrollback-rows-then-visible-rows, both ascending,
    /// so it is sorted ascending by `row`; this is a binary-search bound. The
    /// renderer iterates only this window instead of all matches every frame,
    /// keeping per-frame highlight cost O(visible matches) rather than
    /// O(total matches) — the latter scales with scrollback depth for a
    /// common query and stutters on deep history. Returned
    /// indices stay valid against the full `matches` slice, so the caller can
    /// still compare each against `self.current`.
    #[must_use]
    pub fn visible_match_range(&self, view_top_abs: u64, rows: u16) -> (usize, usize) {
        let top = view_top_abs;
        let bottom = view_top_abs.saturating_add(u64::from(rows));
        let start = self.matches.partition_point(|hit| u64::from(hit.row) < top);
        let end = self.matches.partition_point(|hit| u64::from(hit.row) < bottom);
        (start, end)
    }

    /// Digest of everything the search overlay draws for the viewport rows
    /// `[view_top_abs, view_top_abs + rows)`, for the renderer's frame identity.
    ///
    /// Covers the visible match slice and its offset, the focused index and
    /// range, the mode, case sensitivity, query, caret, and match count, so a
    /// toggle that moves highlights without changing the count still repaints.
    /// It is computed from the public fields on every call rather than cached,
    /// so in-place edits and replacement states are always reflected, and its
    /// cost is bounded by the visible matches, not by retained history.
    #[must_use]
    pub fn presentation_hash(&self, view_top_abs: u64, rows: u16) -> u64 {
        use std::hash::{Hash, Hasher};
        let (start, end) = self.visible_match_range(view_top_abs, rows);
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        self.query.hash(&mut hash);
        self.cursor().hash(&mut hash);
        // A different anchor at the same caret changes the painted selection highlight.
        self.selection.anchor(&self.query).hash(&mut hash);
        self.pending.hash(&mut hash);
        self.matches.len().hash(&mut hash);
        self.current.hash(&mut hash);
        self.current_match().hash(&mut hash);
        self.mode.hash(&mut hash);
        self.case_sensitive.hash(&mut hash);
        start.hash(&mut hash);
        // `get` keeps a hand-edited, unsorted match list from panicking on crossed bounds.
        self.matches.get(start..end).hash(&mut hash);
        hash.finish()
    }

    /// Caret position within [`Self::query`] as a UTF-8 byte offset, clamped
    /// into range and moved back onto a character boundary before it is used.
    #[must_use]
    pub fn cursor(&self) -> usize {
        self.selection.caret(&self.query)
    }

    /// Nonempty selected byte range of [`Self::query`] in ascending order, normalized to scalars.
    #[must_use]
    pub fn selected_range(&self) -> Option<std::ops::Range<usize>> {
        self.selection.range(&self.query)
    }

    /// Selected query text for copy, or `None` when nothing is selected.
    #[must_use]
    pub fn selected_text(&self) -> Option<&str> {
        self.selection.selected_text(&self.query)
    }

    /// Select the whole query without rescanning or moving the focused match.
    pub fn select_all(&mut self) {
        self.selection.select_all(&self.query);
    }

    /// Move the caret to a byte offset, clearing the selection, without rescanning.
    pub fn set_cursor(&mut self, caret: usize) {
        self.selection.set_cursor(&self.query, caret);
    }

    /// Extend the selection to a byte offset from its anchor, without rescanning.
    pub fn extend_to(&mut self, caret: usize) {
        self.selection.extend_to(&self.query, caret);
    }

    /// Replace the whole query, park the caret at its end, and rescan `grid`.
    ///
    /// Focus resets: the rescan goes through [`Self::refresh`], so no match is
    /// current afterwards and no scroll is requested. The selection is cleared.
    pub fn set_query(&mut self, query: impl Into<String>, grid: &Grid) {
        self.query = query.into();
        self.selection = TextSelection::collapsed(self.query.len());
        self.refresh(grid);
    }

    /// Replace the selection, or insert at the caret, with one typed character and rescan `grid`.
    ///
    /// The search field is single-line, so newline input is dropped rather
    /// than stored; the caret, selection, and query are left untouched in that case.
    pub fn input_char(&mut self, character: char, grid: &Grid) {
        if matches!(character, '\r' | '\n') {
            // When: character matches a line break, which a single-line search field
            // cannot hold; drop the keystroke instead of inserting it.
            return;
        }
        self.replace_selection(character.encode_utf8(&mut [0; 4]), grid);
    }

    /// Replace the selection, or insert at the caret, with committed text and rescan
    /// `grid`; the app feeds this from IME commit text and paste.
    ///
    /// Controls are stripped from single-line input; text containing only
    /// controls leaves the query, caret, and selection unchanged.
    pub fn input_str(&mut self, text: &str, grid: &Grid) {
        let committed: String = text.chars().filter(|character| !character.is_control()).collect();
        if committed.is_empty() {
            // When: committed is empty after control filtering, preserve the query and selection.
            return;
        }
        self.replace_selection(&committed, grid);
    }

    /// Replace the selection with multi-character key text as one edit and rescan
    /// `grid` once, rather than once per character.
    ///
    /// Line breaks are dropped as [`Self::input_char`] drops them; text holding
    /// only line breaks leaves the query, selection, and matches untouched.
    pub fn input_key_text(&mut self, text: &str, grid: &Grid) {
        let accepted: String =
            text.chars().filter(|character| !matches!(character, '\r' | '\n')).collect();
        if accepted.is_empty() {
            // When: accepted is empty once line breaks are dropped, so there is no edit to apply.
            return;
        }
        self.replace_selection(&accepted, grid);
    }

    /// Replace the selected range once with already-accepted text, then rescan.
    fn replace_selection(&mut self, text: &str, grid: &Grid) {
        if self.selection.replace(&mut self.query, text).changed {
            self.refresh(grid);
        }
    }

    /// Apply one plain caret movement or deletion to the query, rescanning
    /// `grid` only when the edit actually changed the text.
    ///
    /// Moves collapse and clear a selection and deletions remove it first (see
    /// [`TextSelection::apply`]). Pure caret moves keep the existing matches, so
    /// navigation through the query does not disturb the highlight set.
    pub fn apply_text_edit(&mut self, edit: TextEdit, grid: &Grid) {
        if self.selection.apply(&mut self.query, edit).changed {
            self.refresh(grid);
        }
    }

    /// Apply a selection-extending edit: navigation moves the caret around a kept
    /// anchor without rescanning; deletions behave as [`Self::apply_text_edit`].
    pub fn apply_text_edit_extending(&mut self, edit: TextEdit, grid: &Grid) {
        if self.selection.apply_extending(&mut self.query, edit).changed {
            self.refresh(grid);
        }
    }

    /// Delete the character before the caret, rescanning `grid` only when that
    /// removed something.
    pub fn backspace(&mut self, grid: &Grid) {
        self.apply_text_edit(TextEdit::DeleteBackward, grid);
    }

    /// Toggle case sensitivity (Cmd+I) and recompute.
    pub fn toggle_case_sensitive(&mut self, grid: &Grid) {
        self.case_sensitive = !self.case_sensitive;
        self.refresh(grid);
    }

    /// Toggle between substring and regex matching (Cmd+R) and recompute.
    pub fn toggle_regex(&mut self, grid: &Grid) {
        self.mode = match self.mode {
            SearchMode::Substring => SearchMode::Regex,
            SearchMode::Regex => SearchMode::Substring,
        };
        self.refresh(grid);
    }

    /// Refresh when the grid identity, revision, screen or history changes.
    /// Preserves the user's "current" match across rescans: tries to
    /// re-find the same (row, col_start) entry; if it's gone, snaps to the
    /// nearest preceding match (or the first one when nothing precedes).
    /// Returns `true` if a rescan happened.
    ///
    /// On the same screen, pane, and settings the rescan revisits only rows
    /// whose content changed or that are new, and rebases rows past eviction;
    /// identity changes, resizes, and setting changes rescan every row.
    pub fn maybe_refresh_for_revision(&mut self, grid: &Grid) -> bool {
        let same_screen = self.screen_epoch == grid.screen_epoch()
            && self
                .scanned
                .is_some_and(|stamp| stamp.grid_id != 0 && stamp.grid_id == grid.identity());
        if !self.pending
            && !self.needs_rescan
            && same_screen
            && grid.revision() == self.last_revision
            && grid.scrollback_evicted() == self.scrollback_evicted
        {
            // When: revision, screen and eviction identity still match, cached matches remain valid without rescanning.
            return false;
        }
        let removed = grid.scrollback_evicted().saturating_sub(self.scrollback_evicted);
        let anchor = self.focus_after_eviction(same_screen, removed);
        let incremental = same_screen
            && !self.pending
            && !self.needs_rescan
            && grid.scrollback_evicted() >= self.scrollback_evicted
            && self.rescan_changed_rows(grid, removed);
        if !incremental {
            // Identity, shape, or setting changes cannot reuse row matches, so rescan every row.
            self.scan_all(grid);
        }
        self.record_scan(grid);
        self.restore_focus(anchor);
        self.requested_scroll_row = None;
        true
    }

    fn focus_after_eviction(&self, same_screen: bool, removed: u64) -> Option<MatchRange> {
        let mut hit = self
            .pending_focus
            .or_else(|| self.current_match())
            .filter(|_| same_screen && !self.needs_rescan)?;
        hit.row = u32::try_from(u64::from(hit.row).checked_sub(removed)?).ok()?;
        Some(hit)
    }

    fn restore_focus(&mut self, anchor: Option<MatchRange>) {
        self.current = if self.matches.is_empty() {
            None
        } else if let Some(previous) = anchor {
            // When: anchor recorded the focused match from before the rescan;
            // keep the user on that same entry where it survived.
            let key = (previous.row, previous.col_start);
            let index = self.matches.partition_point(|hit| (hit.row, hit.col_start) < key);
            if self.matches.get(index).is_some_and(|hit| (hit.row, hit.col_start) == key) {
                Some(index)
            } else {
                // When: the anchored row and col_start no longer appear in
                // matches, so fall back to the nearest preceding entry.
                Some(index.saturating_sub(1))
            }
        } else {
            // When: matches exist but anchor was empty, so nothing was focused
            // before the rescan and nothing becomes focused now.
            None
        };
    }

    /// Whether this scan can seed incremental work on the same grid incarnation.
    #[must_use]
    pub fn scanned_grid(&self, grid: &Grid) -> bool {
        grid.selection_content_key().is_some_and(|(identity, _)| {
            self.scanned.is_some_and(|stamp| stamp.grid_id == identity)
        })
    }

    /// Identity of the immediate edit scan, unchanged by navigation and output refreshes.
    #[must_use]
    pub fn query_epoch(&self) -> u64 {
        self.query_epoch
    }

    /// Adopt a scan for this exact edit, preserving the field's caret, selection and navigation.
    /// The caller must first validate the pane owner and frozen grid identity.
    #[must_use]
    pub fn adopt_prepared(&mut self, prepared: &Self, view_top: u64) -> bool {
        if self.query_epoch == 0
            || self.query_epoch != prepared.query_epoch
            || self.query != prepared.query
            || self.mode != prepared.mode
            || self.case_sensitive != prepared.case_sensitive
            || self.pane_id != prepared.pane_id
            || prepared.needs_rescan
            || prepared.pending && prepared.pending_top != Some(view_top)
        {
            // When: prepared is stale, the edited field and its immediate results remain authoritative.
            return false;
        }
        // A pane rebind or parser replacement may start with arbitrarily smaller counters.
        let same_grid = self
            .scanned
            .zip(prepared.scanned)
            .is_some_and(|(old, new)| old.grid_id != 0 && old.grid_id == new.grid_id);
        if same_grid
            && (prepared.last_revision < self.last_revision
                || prepared.scrollback_evicted < self.scrollback_evicted
                || (!self.pending
                    && !self.needs_rescan
                    && prepared.pending
                    && prepared.last_revision == self.last_revision
                    && self.scanned == prepared.scanned))
        {
            // When: same_grid makes the counters comparable, a late publication cannot regress them.
            return false;
        }
        let anchor = if same_grid && self.screen_epoch == prepared.screen_epoch {
            self.focus_after_eviction(true, prepared.scrollback_evicted - self.scrollback_evicted)
        } else {
            // When: same_grid or screen identity changed, choose focus from the new viewport.
            None
        };
        if !same_grid
            || self.last_revision != prepared.last_revision
            || self.scrollback_evicted != prepared.scrollback_evicted
        {
            // A request in the previous row coordinates cannot scroll the refreshed field.
            self.requested_scroll_row = None;
        }
        self.needs_rescan = false;
        self.pending_focus = anchor.filter(|_| prepared.pending);
        self.prefix_count = 0;
        self.pending = prepared.pending;
        self.pending_top = prepared.pending_top;
        self.regex_error.clone_from(&prepared.regex_error);
        // The next edit must narrow the worker's exact row set, not the field's earlier seed.
        self.results = Arc::clone(&prepared.results);
        self.candidate_rows = Arc::clone(&prepared.candidate_rows);
        self.matcher.clone_from(&prepared.matcher);
        self.last_revision = prepared.last_revision;
        self.screen_epoch = prepared.screen_epoch;
        self.scrollback_evicted = prepared.scrollback_evicted;
        self.scrollback_len = prepared.scrollback_len;
        self.visible_rows = prepared.visible_rows;
        self.scanned = prepared.scanned;
        self.work = prepared.work;
        self.stamp_checks = prepared.stamp_checks;
        self.restore_focus(anchor);
        if self.current.is_none() {
            // Without a surviving anchor, start at the live field's viewport, not the worker's.
            self.anchor_to_viewport(view_top);
        }
        true
    }

    /// Recompute every match against `grid` unconditionally and drop the focus.
    ///
    /// Records the scrollback depth, visible height, and revision the scan ran
    /// against, and clears any earlier regex error. Unlike
    /// [`Self::maybe_refresh_for_revision`] it does not preserve the focused
    /// match: `current` and the pending scroll request are both reset.
    pub fn refresh(&mut self, grid: &Grid) {
        use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
        static NEXT_QUERY: AtomicU64 = AtomicU64::new(1);
        // Reopening or retyping the same query must not restore an earlier worker's authority.
        self.query_epoch = NEXT_QUERY.fetch_add(1, SeqCst);
        assert_ne!(self.query_epoch, 0, "search edit identities exhausted");
        self.current = None;
        self.pending_focus = None;
        self.navigation = None;
        self.requested_scroll_row = None;
        if self.defer && !self.query.is_empty() {
            // When: defer delegates matching, preserve only the last complete candidate proof.
            self.begin_pending();
            return;
        }
        self.scan_all(grid);
        self.record_scan(grid);
    }

    /// Cumulative scan work since this state was created.
    #[must_use]
    pub fn work(&self) -> SearchWork {
        self.work
    }

    /// Row stamps inspected by incremental scans, including rows the matcher skipped.
    #[doc(hidden)]
    #[must_use]
    pub fn stamp_checks(&self) -> u64 {
        self.stamp_checks
    }

    /// Recompute all results. A longer literal can exclude rows only on the same document.
    fn scan_all(&mut self, grid: &Grid) {
        let (matcher, extends) = match self.matcher.take() {
            Some(matcher) if matcher.is_for(&self.query, self.mode, self.case_sensitive) => {
                (matcher, false)
            }
            previous => {
                self.work.matcher_builds = self.work.matcher_builds.wrapping_add(1);
                let next =
                    Arc::new(PreparedMatcher::new(&self.query, self.mode, self.case_sensitive));
                let extends = previous.is_some_and(|prior| next.extends_literal(&prior));
                (next, extends)
            }
        };
        self.regex_error = matcher.error().map(str::to_owned);
        if self.query.is_empty() && self.matches.is_empty() && self.candidate_rows.is_empty() {
            // When: the query is empty, reuse both stores only if each is empty. Public
            // edits to matches need not agree with the private candidate_rows.
            self.matcher = Some(matcher);
            return;
        }
        // Build replacements from scratch: detaching shared buffers just to clear them
        // would copy every old hit and candidate while a published seed is still held.
        let mut candidates = Vec::new();
        let matches = if extends
            && !self.pending
            && !self.needs_rescan
            && self.screen_epoch == grid.screen_epoch()
            && self.scrollback_evicted == grid.scrollback_evicted()
            && self.candidate_rows.len() < grid.scrollback_len() + usize::from(grid.rows)
            && self.scanned.is_some_and(|stamp| {
                grid.selection_content_key() == Some((stamp.grid_id, stamp.content_seq))
                    && stamp.size_generation == grid.size_generation()
                    && stamp.cols == grid.cols
                    && stamp.rows == grid.rows
                    && stamp.history == grid.scrollback_len()
            }) {
            // A non-overlapping prefix hit may hide a later start. Rescan each whole
            // candidate row and keep only the rows that still match, in document order.
            let mut matches = Vec::new();
            let mut text = RowText::default();
            for &row in self.candidate_rows.iter() {
                let line = grid.row_at_abs(u64::from(row)).expect("unchanged search row");
                let before = matches.len();
                matcher.scan_row(line, row, &mut text, &mut self.work, &mut matches);
                if matches.len() != before {
                    candidates.push(row);
                }
            }
            matches
        } else {
            // When: extends is false, identity changed or every row is possible, scan in sequence.
            let rows = (self.mode == SearchMode::Substring).then_some(&mut candidates);
            matcher.scan_grid(grid, &mut self.work, rows)
        };
        self.results = Arc::new(SearchMatches { matches });
        self.candidate_rows = Arc::new(candidates);
        self.matcher = Some(matcher);
    }

    /// Record the grid identity and shape the current matches describe.
    fn record_scan(&mut self, grid: &Grid) {
        // A narrower query or history eviction can remove most hits without replacing
        // either vector. Don't keep a dense prefix's storage for a handful of matches.
        if self.matches.capacity() > self.matches.len().saturating_mul(2) {
            self.matches.shrink_to_fit();
        }
        if self.candidate_rows.capacity() > self.candidate_rows.len().saturating_mul(2) {
            Arc::make_mut(&mut self.candidate_rows).shrink_to_fit();
        }
        self.pending_focus = None;
        self.pending = false;
        self.pending_top = None;
        self.needs_rescan = false;
        self.screen_epoch = grid.screen_epoch();
        self.scrollback_evicted = grid.scrollback_evicted();
        self.scrollback_len = grid.scrollback_len() as u32;
        self.visible_rows = grid.rows;
        self.last_revision = grid.revision();
        self.scanned = Some(ScanStamp {
            grid_id: grid.identity(),
            size_generation: grid.size_generation(),
            content_seq: grid.content_seq(),
            cols: grid.cols,
            rows: grid.rows,
            history: grid.scrollback_len(),
        });
    }

    /// Update matches by rescanning only rows whose content changed since the
    /// last scan, plus new rows, after dropping and rebasing evicted history.
    ///
    /// Returns `false`, leaving matches untouched, when the last scan cannot be
    /// reused: none recorded, other settings, a resized grid, history that
    /// shrank without an eviction record, or evictions on an alternate screen,
    /// which trim the saved primary's history and move no displayed row. Row
    /// stamps follow content into history, so an unchanged row keeps its
    /// matches at its rebased row.
    fn rescan_changed_rows(&mut self, grid: &Grid, removed: u64) -> bool {
        let Some(stamp) = self.scanned else {
            // When: scanned holds no stamp yet, so there are no row matches to reuse.
            return false;
        };
        let history = grid.scrollback_len();
        let total = history + usize::from(grid.rows);
        let old_total = stamp.history + usize::from(stamp.rows);
        let kept = old_total.saturating_sub(usize::try_from(removed).unwrap_or(usize::MAX));
        // Alternate-screen evictions trim the saved primary's history; no displayed row moved.
        let rebasable = removed == 0 || !grid.is_alt();
        let shape_matches = rebasable
            && stamp.size_generation == grid.size_generation()
            && stamp.cols == grid.cols
            && stamp.rows == grid.rows
            && kept <= total;
        let (query, mode, case_sensitive) = (&self.query, self.mode, self.case_sensitive);
        let Some(matcher) = self.matcher.take_if(|matcher| {
            shape_matches && matcher.can_match() && matcher.is_for(query, mode, case_sensitive)
        }) else {
            // When: take_if finds no reusable matcher or shape_matches is false, so the caller rescans every row.
            return false;
        };
        // A reusable matcher compiled cleanly, so no regex error stands.
        self.regex_error = None;
        if removed != 0 {
            // Shift both public ranges and private row identities past eviction.
            self.work.rebased_matches =
                self.work.rebased_matches.wrapping_add(self.matches.len() as u64);
            let shift = u32::try_from(removed).unwrap_or(u32::MAX);
            Arc::make_mut(&mut self.candidate_rows).retain_mut(|row| {
                match row.checked_sub(shift) {
                    Some(retained) => {
                        *row = retained;
                        true
                    }
                    None => false,
                }
            });
            self.matches.retain_mut(|hit| match hit.row.checked_sub(shift) {
                Some(row) => {
                    hit.row = row;
                    true
                }
                None => false,
            });
        }
        let seq = stamp.content_seq;
        let (changed_history, history_checks) = grid.scrollback_rows_changed_since_counted(seq);
        // The merge exhausts both iterators. Count every live stamp but only history inputs read.
        let checks = history_checks + usize::from(grid.rows);
        self.stamp_checks = self.stamp_checks.wrapping_add(checks as u64);
        // Visible rows follow history, and the cutoff keeps both stamp streams disjoint
        // from the appended rows, even after eviction.
        let mut changed = changed_history
            .filter_map(|row| usize::try_from(row).ok())
            .chain(grid.visible_rows_changed_since(seq).map(|row| history + row))
            .filter(|&row| row < kept)
            .chain(kept..total)
            .peekable();
        let Some(&first) = changed.peek() else {
            // When: changed yields no row, the rebased matches already describe the grid.
            self.matcher = Some(matcher);
            return true;
        };
        // Detach only when a row actually changed. A cursor-only revision shares both buffers.
        let matches = &mut Arc::make_mut(&mut self.results).matches;
        let rows = Arc::make_mut(&mut self.candidate_rows);
        let split = matches.partition_point(|hit| (hit.row as usize) < first);
        let mut old = matches.split_off(split).into_iter().peekable();
        // Merge only the affected suffix once. Inserting or removing each changed row in
        // place would shift the same tail repeatedly during a large rewrite.
        let start = rows.partition_point(|&row| (row as usize) < first);
        let mut candidates = rows.split_off(start).into_iter().peekable();
        let mut text = RowText::default();
        for row in changed {
            while let Some(retained) = candidates.next_if(|&prior| (prior as usize) < row) {
                rows.push(retained);
            }
            candidates.next_if(|&prior| prior as usize == row);
            while let Some(hit) = old.next_if(|hit| (hit.row as usize) < row) {
                matches.push(hit);
            }
            // Matches recorded for a changed row are stale; its rescan replaces them.
            while old.next_if(|hit| hit.row as usize == row).is_some() {}
            if let Some(line) = grid.row_at_abs(row as u64) {
                let before = matches.len();
                let row = row as u32;
                matcher.scan_row(line, row, &mut text, &mut self.work, matches);
                if self.mode == SearchMode::Substring && matches.len() != before {
                    rows.push(row);
                }
            }
        }
        rows.extend(candidates);
        matches.extend(old);
        self.matcher = Some(matcher);
        true
    }

    /// Focus the next match, wrapping past the last one back to the first, and
    /// request a scroll to the row it lands on.
    ///
    /// Starts at the first match when nothing is focused yet.
    pub fn next(&mut self) {
        if self.matches.is_empty() {
            // When: matches holds nothing to step onto, so clear the focus and
            // withdraw any pending scroll request.
            self.current = None;
            self.requested_scroll_row = None;
            return;
        }
        self.current = Some(match self.current {
            Some(index) => (index + 1) % self.matches.len(),
            None => 0,
        });
        self.update_scroll_request();
    }

    /// Focus the previous match, wrapping past the first one back to the last,
    /// and request a scroll to the row it lands on.
    ///
    /// Starts at the last match when nothing is focused yet.
    pub fn prev(&mut self) {
        if self.matches.is_empty() {
            // When: matches offers no earlier entry to step back onto; drop the
            // focus and the pending scroll request together.
            self.current = None;
            self.requested_scroll_row = None;
            return;
        }
        self.current = Some(match self.current {
            Some(0) | None => self.matches.len() - 1,
            Some(index) => index - 1,
        });
        self.update_scroll_request();
    }

    /// Focus the match closest to cell (`row`, `col`) and request a scroll to
    /// it.
    ///
    /// Row distance dominates; column distance breaks ties only among matches
    /// already on `row`, measured to the nearest column inside the match.
    pub fn select_nearest(&mut self, row: u32, col: u16) {
        if self.matches.is_empty() {
            // When: matches has no entry to compare against the given cell, so
            // leave the focus and scroll request cleared.
            self.current = None;
            self.requested_scroll_row = None;
            return;
        }
        self.current = self
            .matches
            .iter()
            .enumerate()
            .min_by_key(|(_, hit)| {
                let row_dist = hit.row.abs_diff(row);
                let col_dist = if row_dist == 0 {
                    nearest_col_in_match(hit, col).abs_diff(col)
                } else {
                    // When: row_dist is nonzero, so the row gap alone ranks this
                    // match and the column distance is left at 0 unmeasured.
                    0
                };
                (row_dist, col_dist)
            })
            .map(|(index, _)| index);
        self.update_scroll_request();
    }

    /// Focus the first match that starts strictly after cell (`row`, `col`),
    /// wrapping to the first match when none does, and request a scroll to it.
    pub fn next_from(&mut self, row: u32, col: u16) {
        if self.matches.is_empty() {
            // When: matches contains no entry after the given cell or anywhere
            // else, so clear the focus and the scroll request.
            self.current = None;
            self.requested_scroll_row = None;
            return;
        }
        self.current =
            self.matches.iter().position(|hit| (hit.row, hit.col_start) > (row, col)).or(Some(0));
        self.update_scroll_request();
    }

    /// Focus the last match that starts strictly before cell (`row`, `col`),
    /// wrapping to the final match when none does, and request a scroll to it.
    pub fn prev_from(&mut self, row: u32, col: u16) {
        if self.matches.is_empty() {
            // When: matches contains no entry before the given cell, and none
            // to wrap onto either; clear the focus and scroll request.
            self.current = None;
            self.requested_scroll_row = None;
            return;
        }
        self.current = self
            .matches
            .iter()
            .rposition(|hit| (hit.row, hit.col_start) < (row, col))
            .or_else(|| self.matches.len().checked_sub(1));
        self.update_scroll_request();
    }

    /// The currently focused match, or `None` when nothing is focused or the
    /// stored index no longer addresses an entry in `matches`.
    pub fn current_match(&self) -> Option<MatchRange> {
        self.current.and_then(|index| self.matches.get(index).copied())
    }

    /// "N of M" indicator label. `0 of 0` when there are no matches.
    pub fn count_label(&self) -> String {
        if self.pending {
            // When: pending, a viewport count cannot describe all retained rows.
            return "…".into();
        }
        let total = self.matches.len();
        let cur = self.current.map(|index| index + 1).unwrap_or(0);
        format!("{cur} of {total}")
    }

    /// True if the given match lives in scrollback (above the viewport).
    pub fn is_in_scrollback(&self, hit: &MatchRange) -> bool {
        hit.row < self.scrollback_len
    }

    /// Translate an absolute match row into a visible-row index, or `None`
    /// when the match is in scrollback (off the viewport).
    pub fn match_visible_row(&self, hit: &MatchRange) -> Option<u16> {
        let visible_start = self.scrollback_len;
        if hit.row < visible_start {
            // When: hit sits above visible_start in scrollback history, so it has
            // no on-screen row to report.
            return None;
        }
        let visible_row = hit.row - visible_start;
        if visible_row < self.visible_rows as u32 {
            Some(visible_row as u16)
        } else {
            // When: visible_row lands past visible_rows, below the viewport captured at
            // the last refresh, so there is no visible index for it.
            None
        }
    }

    fn update_scroll_request(&mut self) {
        self.requested_scroll_row = self.current_match().map(|hit| hit.row);
    }
}

fn nearest_col_in_match(hit: &MatchRange, col: u16) -> u16 {
    col.clamp(hit.col_start, hit.col_end.saturating_sub(1))
}

/// Search both scrollback and visible rows of `grid` for literal `query`.
/// Returns matches with absolute row coordinates (see module docs).
///
/// Each lead cell contributes its character followed by its zero-width
/// extras. The query and each cell's cluster are compared in NFC form, then
/// lowercased unless `case_sensitive`, so canonically equivalent text matches.
pub fn find_in_grid(grid: &Grid, query: &str, case_sensitive: bool) -> Vec<MatchRange> {
    let matcher = PreparedMatcher::new(query, SearchMode::Substring, case_sensitive);
    matcher.scan_grid(grid, &mut SearchWork::default(), None)
}

/// Regex variant. Returns `Err(msg)` with the compile error if `pattern`
/// isn't a valid regex (the caller stores this and shows it in the UI).
///
/// The haystack is each lead cell's character followed by its zero-width
/// extras, unnormalized; a match inside a cell's cluster highlights the whole
/// cell, and matches that start in the same cell share one range.
pub fn find_regex_in_grid(
    grid: &Grid,
    pattern: &str,
    case_sensitive: bool,
) -> Result<Vec<MatchRange>, String> {
    let matcher = PreparedMatcher::new(pattern, SearchMode::Regex, case_sensitive);
    if let Some(error) = matcher.error() {
        // When: matcher.error() reports a compile failure, return it for the UI instead of matches.
        return Err(error.to_owned());
    }
    Ok(matcher.scan_grid(grid, &mut SearchWork::default(), None))
}

#[cfg(test)]
#[path = "search_tests.rs"]
mod search_tests;

#[cfg(test)]
#[path = "search_history_tests.rs"]
mod search_history_tests;

#[cfg(test)]
#[path = "search_extension_tests.rs"]
mod search_extension_tests;

#[path = "search_segments.rs"]
mod search_segments;
pub use search_segments::HistorySearch;

#[path = "search_matcher.rs"]
mod search_matcher;
use search_matcher::{PreparedMatcher, RowText};
