//! One resumable search of a frozen viewport and revision-checked offscreen segments.

use super::*;
use sonicterm_grid::grid::{GridView, SearchRows};

impl SearchState {
    /// Route edits through the pane producer instead of running a synchronous history scan.
    pub fn defer_history(&mut self, defer: bool) {
        self.defer = defer;
    }

    /// A provisional field may paint its viewport but cannot certify a complete count or edit.
    #[must_use]
    pub fn history_pending(&self) -> bool {
        self.pending
    }

    /// Large documents, regex compilation and long literal needles stay off the event loop.
    pub fn immediate_search(&self, grid: &Grid) -> bool {
        grid.small_search() && self.mode == SearchMode::Substring && self.query.len() <= 256
    }

    /// Test the immutable search identity without inspecting or recompiling a matcher.
    pub fn current_document(&self, grid: &Grid) -> bool {
        !self.pending
            && !self.needs_rescan
            && self.last_revision == grid.revision()
            && self.screen_epoch == grid.screen_epoch()
            && self.scrollback_evicted == grid.scrollback_evicted()
            && self.scanned.is_some_and(|stamp| {
                stamp.grid_id != 0
                    && stamp.grid_id == grid.identity()
                    && stamp.size_generation == grid.size_generation()
                    && stamp.content_seq == grid.content_seq()
            })
    }

    /// Complete an admitted small edit or refresh after releasing its parser. The complete
    /// offscreen input is bounded by the grid's immediate loan budget.
    pub fn complete_small(&mut self, input: &sonicterm_grid::grid::SmallSearch) {
        let (view, segments) = input.parts();
        let mut scan = HistorySearch::new(self, view);
        let top = view.view_top_abs();
        scan.visible(view, || false).expect("same frozen viewport");
        for segment in segments {
            for index in 0..segment.len() {
                let row = segment.first() + index;
                scan.advance_to(row);
                if !matches!(scan.plan, Plan::Empty) {
                    scan.visit(row, segment.row(index), segment.stamp(index));
                }
                scan.next += 1;
            }
        }
        let finished = scan.finish();
        let same =
            self.scanned.zip(finished.scanned).is_some_and(|(old, new)| old.grid_id == new.grid_id)
                && self.screen_epoch == finished.screen_epoch;
        let anchor = self.focus_after_eviction(
            same,
            finished.scrollback_evicted.saturating_sub(self.scrollback_evicted),
        );
        *self = finished;
        self.restore_focus(anchor);
        if self.current.is_none() {
            self.anchor_to_viewport(top);
        }
    }

    /// Keep the newest navigation direction while a global result is unavailable.
    pub fn postpone_navigation(&mut self, backwards: bool) {
        self.navigation = Some(backwards);
    }

    /// Whether an input must be replayed on the next completed publication.
    pub fn navigation_waiting(&self) -> bool {
        self.navigation.is_some()
    }

    /// Consume a waiting navigation only after an authoritative ordering is available.
    pub fn take_navigation(&mut self) -> Option<bool> {
        if self.pending {
            None
        } else {
            // When: pending is clear, the complete match list can wrap across the viewport.
            self.navigation.take()
        }
    }

    /// Give an already edited query the refreshed prefix's complete proof and cumulative work.
    pub fn use_refreshed_prefix(&mut self, previous: &Self) {
        if self.pending && !previous.pending && self.pane_id == previous.pane_id {
            self.matcher.clone_from(&previous.matcher);
            self.candidate_rows = Arc::clone(&previous.candidate_rows);
            self.scanned = previous.scanned;
            self.needs_rescan = previous.needs_rescan;
            self.screen_epoch = previous.screen_epoch;
            self.scrollback_evicted = previous.scrollback_evicted;
            self.work = previous.work;
            self.stamp_checks = previous.stamp_checks;
        }
    }

    /// Keep only results known to describe this exact live document and viewport.
    pub fn prepare_pending(&mut self, grid: &Grid, top: u64) {
        let stale = self.needs_rescan
            || self.last_revision != grid.revision()
            || self.screen_epoch != grid.screen_epoch()
            || self.scrollback_evicted != grid.scrollback_evicted()
            || !self.scanned.is_some_and(|stamp| {
                stamp.grid_id == grid.identity()
                    && stamp.size_generation == grid.size_generation()
                    && stamp.content_seq == grid.content_seq()
            })
            || self.pending && self.pending_top != Some(top);
        if stale && !self.query.is_empty() && (!self.pending || self.pending_top.is_some()) {
            self.pending_focus = self.pending_focus.or_else(|| self.current_match());
            self.begin_pending();
        }
    }

    fn prefix_hits(&self) -> u64 {
        if self.pending {
            self.prefix_count
        } else {
            // When: pending is false, every retained range still belongs to the complete prefix.
            self.matches.len() as u64
        }
    }

    pub(super) fn begin_pending(&mut self) {
        self.prefix_count = self.prefix_hits();
        if self.pending && self.pending_top.is_some() {
            // A partial index is never evidence that an offscreen candidate does not exist.
            // Retain the identity for focus rebasing but revoke the partial prefix proof.
            self.matcher = None;
            self.candidate_rows = Arc::default();
        }
        self.pending = true;
        self.pending_top = None;
        self.current = None;
        self.requested_scroll_row = None;
        self.results = Arc::default();
        self.regex_error = None;
    }
}

#[derive(Clone, Copy)]
enum Plan {
    Empty,
    All,
    Narrow,
    // An edit overtook output. Refresh the old literal only on changed or appended rows
    // before testing the extension, without allocating a second history-sized result.
    Extend { removed: usize, kept: usize, since: u64, clean_history: bool },
    Refresh { removed: usize, kept: usize, since: u64, clean_history: bool },
}

/// A single worker's continuation. No parser borrow or offscreen row survives a step.
pub struct HistorySearch {
    field: SearchState,
    prior: SearchState,
    matcher: Arc<PreparedMatcher>,
    plan: Plan,
    text: RowText,
    prefix_hits: Vec<MatchRange>,
    prefix_rows: usize,
    start: usize,
    end: usize,
    total: usize,
    next: usize,
    document: sonicterm_grid::grid::SearchDocument,
    hits: Vec<MatchRange>,
    candidates: Vec<u32>,
    visible_hits: Arc<SearchMatches>,
    visible_candidates: Arc<Vec<u32>>,
}

impl HistorySearch {
    /// Bind a scan to the same immutable viewport used for presentation. Compile off the guard.
    pub fn new(seed: &SearchState, view: &GridView) -> Self {
        let mut field = seed.clone();
        let prior = seed.clone();
        let existing = seed
            .matcher
            .as_ref()
            .filter(|old| old.is_for(&seed.query, seed.mode, seed.case_sensitive));
        let matcher = existing.cloned().unwrap_or_else(|| {
            field.work.matcher_builds = field.work.matcher_builds.wrapping_add(1);
            Arc::new(PreparedMatcher::new(&seed.query, seed.mode, seed.case_sensitive))
        });
        let history = view.scrollback_len();
        let total = history + usize::from(view.rows());
        let start = view.view_top_abs() as usize;
        let end = start + usize::from(view.rows());
        let stamp = ScanStamp {
            grid_id: view.identity(),
            size_generation: view.size_generation(),
            content_seq: view.content_seq(),
            cols: view.cols(),
            rows: view.rows(),
            history,
        };
        let reusable = seed.scanned.filter(|old| {
            !seed.needs_rescan
                && view.reusable_stamps()
                && old.grid_id == stamp.grid_id
                && old.size_generation == stamp.size_generation
                && old.rows == stamp.rows
                && old.cols == stamp.cols
                && seed.screen_epoch == view.screen_epoch()
                && seed.scrollback_evicted <= view.scrollback_evicted()
                && seed.pending_top.is_none()
        });
        let removed =
            usize::try_from(view.scrollback_evicted().saturating_sub(seed.scrollback_evicted))
                .unwrap_or(usize::MAX);
        let kept =
            reusable.map_or(0, |old| (old.history + usize::from(old.rows)).saturating_sub(removed));
        let extends = seed.matcher.as_ref().is_some_and(|old| matcher.extends_literal(old));
        let can_rebase = kept <= total && (removed == 0 || !view.is_alt());
        let plan = if !matcher.can_match() {
            Plan::Empty
        } else if reusable == Some(stamp)
            && removed == 0
            && seed.candidate_rows.len() < total
            && extends
        {
            // When: reusable and extends_literal prove the same document prefix, only candidate rows can match.
            Plan::Narrow
        } else if let Some(old) =
            reusable.filter(|old| extends && can_rebase && (*old != stamp || removed != 0))
        {
            // When: extends is valid across output, only changed rows need a fresh prefix check.
            if removed != 0 {
                field.work.rebased_matches =
                    field.work.rebased_matches.wrapping_add(seed.prefix_hits());
            }
            Plan::Extend {
                removed,
                kept,
                since: old.content_seq,
                clean_history: view.history_stamp_ceiling() <= old.content_seq,
            }
        } else if let Some(old) =
            reusable.filter(|_| existing.is_some() && !seed.pending && can_rebase)
        {
            // When: existing is still valid, reuse ranges only where their row stamps survived.
            if removed != 0 {
                field.work.rebased_matches =
                    field.work.rebased_matches.wrapping_add(seed.matches.len() as u64);
            }
            Plan::Refresh {
                removed,
                kept,
                since: old.content_seq,
                clean_history: view.history_stamp_ceiling() <= old.content_seq,
            }
        } else {
            // When: the matcher or document changed without reusable proof, every row is a candidate.
            field.work.full_scans = field.work.full_scans.wrapping_add(1);
            Plan::All
        };
        field.regex_error = matcher.error().map(str::to_owned);
        field.matcher = Some(Arc::clone(&matcher));
        field.scanned = Some(stamp);
        field.needs_rescan = false;
        field.screen_epoch = view.screen_epoch();
        field.scrollback_evicted = view.scrollback_evicted();
        field.scrollback_len = history as u32;
        field.visible_rows = view.rows();
        field.last_revision = view.revision();
        field.requested_scroll_row = None;
        field.current = None;
        field.pending_focus = None;
        Self {
            field,
            prior,
            matcher,
            plan,
            text: RowText::default(),
            prefix_hits: Vec::new(),
            prefix_rows: 0,
            start,
            end,
            total,
            next: 0,
            document: view.search_document(),
            hits: Vec::new(),
            candidates: Vec::new(),
            visible_hits: Arc::default(),
            visible_candidates: Arc::default(),
        }
    }

    /// Scan the displayed rows first, independently of any retained history depth.
    pub fn visible(
        &mut self,
        view: &GridView,
        mut cancelled: impl FnMut() -> bool,
    ) -> Option<SearchState> {
        if self.document != view.search_document() || view.view_top_abs() != self.start as u64 {
            // When: view differs from the seed, even its visible rows cannot contribute.
            return None;
        }
        if !matches!(self.plan, Plan::Empty) {
            // When: matches! excludes Plan::Empty, the complete visible interval precedes every offscreen loan.
            for index in self.start..self.end {
                if cancelled() {
                    // When: demand was cancelled, no partial viewport can be published.
                    return None;
                }
                let row = index as u64;
                self.visit(index, view.row_at_abs(row)?, view.row_content_seq_at_abs(row)?);
            }
        }
        self.visible_hits = Arc::new(SearchMatches { matches: std::mem::take(&mut self.hits) });
        self.visible_candidates = Arc::new(std::mem::take(&mut self.candidates));
        let mut visible = self.field.clone();
        visible.results = Arc::clone(&self.visible_hits);
        visible.candidate_rows = Arc::clone(&self.visible_candidates);
        visible.pending = self.has_work();
        visible.pending_top = visible.pending.then_some(self.start as u64);
        visible.anchor_to_viewport(self.start as u64);
        Some(visible)
    }

    fn visit(&mut self, row: usize, line: &Row, seq: u64) {
        let before = self.hits.len();
        if let Plan::Extend { removed, kept, since, clean_history } = self.plan {
            // When: Extend follows output, use the old candidate only for a row whose content survived.
            if !clean_history || row >= self.field.scrollback_len as usize {
                self.field.stamp_checks = self.field.stamp_checks.wrapping_add(1);
            }
            let candidate = if row < kept && seq <= since {
                self.prior.candidate_rows.binary_search(&((row + removed) as u32)).is_ok()
            } else {
                // When: row is new or newer than since, test its old prefix against this loan.
                self.prefix_hits.clear();
                self.prior.matcher.as_ref().expect("literal extension").scan_row(
                    line,
                    row as u32,
                    &mut self.text,
                    &mut self.field.work,
                    &mut self.prefix_hits,
                );
                !self.prefix_hits.is_empty()
            };
            if !candidate {
                // When: candidate is false, the longer normalized needle cannot start on this row.
                return;
            }
            self.prefix_rows += 1;
            if self.prefix_rows == self.total {
                // Every row qualified, so the extension is a full scan even on the final turn.
                self.field.work.full_scans = self.field.work.full_scans.wrapping_add(1);
            }
        }
        if let Plan::Refresh { removed, kept, since, clean_history } = self.plan {
            // When: plan refreshes an existing scan, account separately for stamps and matcher calls.
            let history = row < self.field.scrollback_len as usize;
            if !history || !clean_history {
                self.field.stamp_checks = self.field.stamp_checks.wrapping_add(1);
            }
            if row < kept && seq <= since {
                // When: row survived eviction and its stamp is unchanged, reuse its exact spans.
                self.retain(row, row + 1, removed);
                return;
            }
        }
        if matches!(self.plan, Plan::Narrow)
            && self.prior.candidate_rows.binary_search(&(row as u32)).is_err()
        {
            // When: Narrow excludes this row, the complete prefix scan found no possible start.
            return;
        }
        self.matcher.scan_row(
            line,
            row as u32,
            &mut self.text,
            &mut self.field.work,
            &mut self.hits,
        );
        if self.field.mode == SearchMode::Substring && self.hits.len() > before {
            self.candidates.push(row as u32);
        }
    }

    // A certified unchanged interval can be merged without borrowing or scanning its rows.
    fn retain(&mut self, start: usize, end: usize, removed: usize) {
        if start >= end
            || removed >= self.prior.scrollback_len as usize + usize::from(self.prior.visible_rows)
        {
            // When: removed covers the old document or start is past the interval, no hits survive.
            return;
        }
        let first = self.prior.matches.partition_point(|hit| (hit.row as usize) < start + removed);
        let last = self.prior.matches.partition_point(|hit| (hit.row as usize) < end + removed);
        for mut hit in self.prior.matches[first..last].iter().copied() {
            hit.row -= removed as u32;
            if self.field.mode == SearchMode::Substring && self.candidates.last() != Some(&hit.row)
            {
                self.candidates.push(hit.row);
            }
            self.hits.push(hit);
        }
    }

    /// Return the next offscreen interval, excluding the viewport and proven misses.
    pub fn next_range(&self) -> Option<(usize, usize)> {
        if matches!(self.plan, Plan::Empty) {
            // When: matches! selects Plan::Empty, no history loan is needed.
            return None;
        }
        let mut first = self.next;
        if let Plan::Refresh { clean_history: true, kept, .. } = self.plan {
            first = first.max(kept.min(self.field.scrollback_len as usize));
        }
        if let Plan::Extend { clean_history: true, kept, removed, .. } = self.plan {
            let clean_end = kept.min(self.field.scrollback_len as usize);
            if first < clean_end {
                let rows = &self.prior.candidate_rows;
                let mut index = rows.partition_point(|&row| (row as usize) < first + removed);
                if rows.get(index).is_some_and(|&row| {
                    (self.start + removed..self.end + removed).contains(&(row as usize))
                }) {
                    index = rows.partition_point(|&row| (row as usize) < self.end + removed);
                }
                first = rows
                    .get(index)
                    .map_or(clean_end, |row| (*row as usize - removed).min(clean_end));
            }
        }
        if let Plan::Narrow = self.plan {
            let rows = &self.prior.candidate_rows;
            let mut index = rows.partition_point(|&row| (row as usize) < first);
            if rows.get(index).is_some_and(|&row| (self.start..self.end).contains(&(row as usize)))
            {
                index = rows.partition_point(|&row| (row as usize) < self.end);
            }
            first = *rows.get(index)? as usize;
        }
        if (self.start..self.end).contains(&first) {
            first = self.end;
        }
        let limit = if first < self.start { self.start } else { self.total };
        (first < limit).then_some((first, limit))
    }

    // Insert the viewport once when the ordered history walk crosses it.
    fn advance_to(&mut self, position: usize) {
        if self.next <= self.start && position >= self.end {
            if let Plan::Refresh { removed, .. } = self.plan {
                self.retain(self.next, self.start, removed);
            }
            self.hits.extend_from_slice(&self.visible_hits.matches);
            self.candidates.extend_from_slice(&self.visible_candidates);
            self.next = self.end;
        }
        if let Plan::Refresh { removed, .. } = self.plan {
            self.retain(self.next, position, removed);
        }
        self.next = position;
    }

    /// Match one immutable loan. A revoked job must be dropped rather than resumed.
    pub fn consume(&mut self, segment: &SearchRows, mut cancelled: impl FnMut() -> bool) -> bool {
        let Some((first, end)) = self.next_range() else {
            // When: next_range is empty, reject an extra loan instead of duplicating matches.
            return false;
        };
        if self.document != segment.document()
            || first != segment.first()
            || segment.len() > end - first
        {
            // When: first or the length disagrees, never merge an out-of-order range.
            return false;
        }
        self.advance_to(first);
        for index in 0..segment.len() {
            if cancelled() {
                // When: cancelled, stop before starting another matcher row.
                return false;
            }
            self.visit(first + index, segment.row(index), segment.stamp(index));
        }
        self.next += segment.len();
        true
    }

    // Jump across empty intervals using the already sorted ranges. A dense certified prefix
    // is still work: copy at most 64 rows of hits per turn, without acquiring their lines.
    fn retained_end(&self) -> Option<usize> {
        let Plan::Refresh { clean_history: true, kept, removed, .. } = self.plan else {
            // When: clean_history is absent, the ordinary stamp pass handles these rows.
            return None;
        };
        let limit = kept.min(self.field.scrollback_len as usize);
        if self.next >= limit {
            // When: next reaches the certified limit, no prefix can remain.
            return None;
        }
        let mut first = self.next;
        if first == self.start {
            first = self.end;
        }
        let index = self.prior.matches.partition_point(|hit| (hit.row as usize) < first + removed);
        let row = (self.prior.matches.get(index)?.row as usize).checked_sub(removed)?;
        let end = if first < self.start {
            limit.min(self.start)
        } else {
            // When: first follows the viewport, only the certified history limit remains.
            limit
        };
        if row >= end && first < self.start && self.end < limit {
            // When: end splits clean history at the viewport, cross it once before the suffix.
            return Some(self.end);
        }
        (row < end).then_some(end.min(row + 64))
    }

    /// Whether a worker needs a further turn, including merges with no line loans.
    pub fn has_work(&self) -> bool {
        self.next_range().is_some() || self.retained_end().is_some()
    }

    /// Consume one bounded clean interval without asking the parser for any history rows.
    pub fn merge_retained(&mut self) -> bool {
        let Some(end) = self.retained_end() else {
            // When: retained_end has no hits, skip directly to the next borrowed interval.
            return false;
        };
        self.advance_to(end);
        true
    }

    /// Expose cumulative work independently of how many partial frames the UI accepted.
    pub fn state(&self) -> &SearchState {
        &self.field
    }

    /// Finish the ordered result after consuming all required segments and clean merges.
    ///
    /// # Panics
    /// Panics if a required row loan or a retained-range merge remains outstanding.
    pub fn finish(mut self) -> SearchState {
        assert!(!self.has_work());
        self.advance_to(self.total);
        if self.hits.capacity() > self.hits.len().saturating_mul(2) {
            self.hits.shrink_to_fit();
        }
        if self.candidates.capacity() > self.candidates.len().saturating_mul(2) {
            self.candidates.shrink_to_fit();
        }
        self.field.prefix_count = 0;
        self.field.results = Arc::new(SearchMatches { matches: self.hits });
        self.field.candidate_rows = Arc::new(self.candidates);
        self.field.pending = false;
        self.field.pending_top = None;
        self.field.anchor_to_viewport(self.start as u64);
        self.field
    }
}

#[cfg(test)]
#[path = "search_segments_tests.rs"]
mod search_segments_tests;
