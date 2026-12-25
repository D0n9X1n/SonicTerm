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

/// A single contiguous match, in **absolute** row + visible column
/// coordinates. It covers several rows where a line wrapped inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MatchRange {
    /// Absolute row the match starts on: scrollback rows are
    /// `0..scrollback_len`, visible rows are
    /// `scrollback_len..scrollback_len+rows`.
    pub row: u32,
    pub col_start: u16,
    /// Absolute row holding the last char of the match.
    pub end_row: u32,
    /// Exclusive end column on `end_row` (one past the last char of the match).
    pub col_end: u16,
}

impl MatchRange {
    /// A match inside one row.
    #[must_use]
    pub fn on_row(row: u32, col_start: u16, col_end: u16) -> Self {
        Self { row, col_start, end_row: row, col_end }
    }

    /// Columns the match covers on `row`, end exclusive, on a grid `cols` wide. Every row but the
    /// first is covered from column 0, and every row but the last to its right edge.
    #[must_use]
    pub fn columns_on(&self, row: u32, cols: u16) -> (u16, u16) {
        let start = if row == self.row { self.col_start } else { 0 };
        let end = if row == self.end_row { self.col_end } else { cols };
        (start, end)
    }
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
    /// The first row of each searched unit with a literal hit, sorted and bounded by the grid's retained row count.
    /// Public matches are editable and cannot prove that an omitted row is impossible.
    candidate_rows: Arc<Vec<u32>>,
    /// Which scanned rows continued the row above, so a refresh finds the line of a changed row.
    wraps: Arc<Wraps>,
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

    /// Select the first match that ends in or after this viewport, or the last preceding match, without scrolling.
    pub fn anchor_to_viewport(&mut self, view_top: u64) {
        let index = self.matches.partition_point(|hit| u64::from(hit.end_row) < view_top);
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
    /// `matches` is built scrollback-rows-then-visible-rows, both ascending, and its
    /// ranges never overlap, so it is sorted ascending by both `row` and `end_row`;
    /// these are binary-search bounds. The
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
        let start = self.matches.partition_point(|hit| u64::from(hit.end_row) < top);
        let end = self.matches.partition_point(|hit| u64::from(hit.row) < bottom);
        (start, end)
    }

    /// Each match's index, one absolute row it covers in the viewport, and its columns there.
    pub fn visible_spans(
        &self,
        view_top_abs: u64,
        rows: u16,
        cols: u16,
    ) -> impl Iterator<Item = (usize, u64, (u16, u16))> + '_ {
        let (start, end) = self.visible_match_range(view_top_abs, rows);
        let bottom = view_top_abs.saturating_add(u64::from(rows));
        // `get` keeps a hand-edited, unsorted match list from panicking on crossed bounds.
        let visible = self.matches.get(start..end).unwrap_or_default();
        (start..).zip(visible).flat_map(move |(index, hit)| {
            let first = u64::from(hit.row).max(view_top_abs);
            let last = (u64::from(hit.end_row) + 1).min(bottom);
            (first..last).map(move |row| (index, row, hit.columns_on(row as u32, cols)))
        })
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
    /// On the same screen, pane, and settings the rescan revisits only the wrapped
    /// lines of rows whose content changed or that are new, and rebases rows past eviction;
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

    /// The focus a refresh keeps. One picked from a pending viewport is only for display: earlier
    /// matches are not known yet, so the complete result chooses again.
    fn settled_focus(&self) -> Option<MatchRange> {
        self.pending_focus.or_else(|| self.current_match().filter(|_| !self.pending))
    }

    fn focus_after_eviction(&self, same_screen: bool, removed: u64) -> Option<MatchRange> {
        let mut hit = self.settled_focus().filter(|_| same_screen && !self.needs_rescan)?;
        let removed = u32::try_from(removed).ok()?;
        hit.row = hit.row.checked_sub(removed)?;
        hit.end_row -= removed;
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
        self.wraps = Arc::clone(&prepared.wraps);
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
                let nearest_row = row.clamp(hit.row, hit.end_row.max(hit.row));
                let row_dist = nearest_row.abs_diff(row);
                let col_dist = if row_dist == 0 {
                    let (start, end) = hit.columns_on(row, u16::MAX);
                    col.clamp(start, end.saturating_sub(1).max(start)).abs_diff(col)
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

/// Search both scrollback and visible rows of `grid` for literal `query`.
/// Returns matches with absolute row coordinates (see module docs). Rows joined by an automatic
/// wrap are read as one line; a real line break ends it.
///
/// Each lead cell contributes its character followed by its zero-width
/// extras. The query and each cell's cluster are compared in NFC form, then
/// lowercased unless `case_sensitive`, so canonically equivalent text matches.
pub fn find_in_grid(grid: &Grid, query: &str, case_sensitive: bool) -> Vec<MatchRange> {
    let matcher = PreparedMatcher::new(query, SearchMode::Substring, case_sensitive);
    matcher.scan_grid(grid, &mut SearchWork::default(), None).0
}

/// Regex variant. Returns `Err(msg)` with the compile error if `pattern`
/// isn't a valid regex (the caller stores this and shows it in the UI).
///
/// The haystack is a wrapped line's text, whose start and end `^` and `$` match: each lead cell's character followed by its zero-width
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
    Ok(matcher.scan_grid(grid, &mut SearchWork::default(), None).0)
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

#[cfg(test)]
#[path = "search_wrapped_tests.rs"]
mod search_wrapped_tests;

#[path = "search_segments.rs"]
mod search_segments;
pub use search_segments::HistorySearch;

#[path = "search_matcher.rs"]
mod search_matcher;
use search_matcher::{PreparedMatcher, RowText};

#[path = "search_rescan.rs"]
mod search_rescan;

#[path = "search_wraps.rs"]
mod search_wraps;
use search_wraps::Wraps;
