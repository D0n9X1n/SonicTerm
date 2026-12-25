//! One resumable search of a frozen viewport and revision-checked offscreen segments.

use super::search_wraps::Context;
use super::*;
use sonicterm_grid::grid::{GridView, SearchRows};
use std::ops::Range;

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
        while scan.has_work() {
            if scan.merge_retained() {
                // When: merge_retained copied a certified interval, no row is needed for it.
                continue;
            }
            let (first, end) = scan.next_range().expect("unfinished work names its rows");
            let segment = segments
                .iter()
                .find(|rows| (rows.first()..rows.first() + rows.len()).contains(&first))
                .expect("a small search lends every row it needs");
            scan.read(segment, first, end, || false);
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
            self.wraps = Arc::clone(&previous.wraps);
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
            self.pending_focus = self.settled_focus();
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
    /// Text of the open unit's rows that an earlier loan supplied.
    text: RowText,
    /// Rows `open` already gathered into `text`.
    gathered: usize,
    /// First row of a unit whose last row has not been read yet.
    open: Option<usize>,
    /// Whether a row of the open unit changed since the prior scan.
    changed: bool,
    /// End of the last unit matched or merged on its own, not skipped as unchanged history.
    settled: usize,
    prefix_hits: Vec<MatchRange>,
    prefix_rows: usize,
    start: usize,
    end: usize,
    total: usize,
    next: usize,
    /// Displayed rows whose lines lie wholly in the viewport. Lines it cuts are read from loans.
    whole: Range<usize>,
    /// Rows from here on, and rows before `head`, must be read. The rest is unchanged history.
    clean_end: usize,
    /// End of a first unit that lost its earlier rows to eviction.
    head: usize,
    /// Continuation rows found so far, complete below `known`.
    wraps: Wraps,
    known: usize,
    /// Continuation rows of the viewport, whose first row counts as a line start.
    view_wraps: Wraps,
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
        let joined =
            |row: usize| view.row_at_abs(row as u64).is_some_and(Row::soft_wrapped_from_previous);
        let edges = matcher.looks_around();
        let mut view_wraps = Wraps::new(view.scrollback_evicted(), edges);
        for row in start..end {
            if let Some(line) = view.row_at_abs(row as u64) {
                view_wraps.read(row, line);
            }
        }
        view_wraps.start_at(start);
        let whole_start = if start != 0 && joined(start) {
            (start + 1..end).find(|&row| !joined(row)).unwrap_or(end)
        } else {
            // When: joined is false at start, no displayed line begins above the viewport.
            start
        };
        let whole_end = if view.continues_below() {
            (whole_start..end).rev().find(|&row| row == start || !joined(row)).unwrap_or(end)
        } else {
            // When: continues_below is false, every displayed line ends in the viewport.
            end
        };
        let whole = if whole_start < whole_end {
            whole_start..whole_end
        } else {
            // When: whole_start reaches whole_end, an empty range at row 0 splits no line that crosses the viewport.
            0..0
        };
        // Rows whose text and wraps the prior scan still describes, so they need no loan.
        let (removed, known) = match plan {
            Plan::Narrow => (0, total),
            Plan::Extend { removed, kept, clean_history: true, .. }
            | Plan::Refresh { removed, kept, clean_history: true, .. } => {
                (removed, kept.min(history))
            }
            _ => (0, 0),
        };
        let mut wraps = Wraps::new(view.scrollback_evicted(), edges);
        let (mut head, mut clean_end) = (0, known);
        if known != 0 {
            wraps = seed.wraps.rebased(removed, known);
            if removed != 0 && seed.wraps.joined(removed) {
                head = wraps.unit(0).end;
            }
            if known != total && seed.wraps.joined(known + removed) {
                // A line crosses out of the known rows, so read it from the start of its unit.
                clean_end = wraps.unit(known - 1).start;
            }
        }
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
            gathered: 0,
            open: None,
            changed: false,
            settled: 0,
            prefix_hits: Vec::new(),
            prefix_rows: 0,
            start,
            end,
            total,
            next: 0,
            whole,
            clean_end,
            head,
            wraps,
            known,
            view_wraps,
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
        // Parts of lines the viewport cuts are matched for display alone, above and below `whole`.
        let mut edges = [Vec::new(), Vec::new()];
        if !matches!(self.plan, Plan::Empty) {
            // When: matches! excludes Plan::Empty, the complete visible interval precedes every offscreen loan.
            let line = |row: usize| view.row_at_abs(row as u64).expect("a displayed row");
            let mut row = self.start;
            while row < self.end {
                let unit = self.view_wraps.unit(row);
                let whole = self.whole.contains(&unit.start);
                for index in unit.clone() {
                    if cancelled() {
                        // When: demand was cancelled, no partial viewport can be published.
                        return None;
                    }
                    if whole {
                        self.note(index, view.row_content_seq_at_abs(index as u64)?);
                    }
                }
                row = unit.end;
                if whole {
                    let context = self.view_wraps.context(&unit);
                    self.settle(unit, context, line);
                } else {
                    // When: whole is false, the line continues outside this view, so its hits are provisional.
                    let below = usize::from(unit.start >= self.whole.end);
                    let context = self.view_wraps.context(&unit);
                    unit.for_each(|index| {
                        self.matcher.gather(line(index), index as u32, &mut self.text)
                    });
                    let hits = &mut edges[below];
                    self.matcher.scan(&mut self.text, context, &mut self.field.work, hits);
                }
            }
        }
        self.visible_hits = Arc::new(SearchMatches { matches: std::mem::take(&mut self.hits) });
        self.visible_candidates = Arc::new(std::mem::take(&mut self.candidates));
        let mut visible = self.field.clone();
        visible.results = Arc::clone(&self.visible_hits);
        let [above, below] = edges;
        if !above.is_empty() || !below.is_empty() {
            let matches = [above.as_slice(), &self.visible_hits.matches, &below].concat();
            visible.results = Arc::new(SearchMatches { matches });
        }
        visible.candidate_rows = Arc::clone(&self.visible_candidates);
        visible.pending = self.has_work();
        visible.pending_top = visible.pending.then_some(self.start as u64);
        visible.anchor_to_viewport(self.start as u64);
        Some(visible)
    }

    // Account for one read row and remember whether its unit still has the prior scan's text.
    fn note(&mut self, row: usize, seq: u64) {
        let (Plan::Extend { kept, since, clean_history, .. }
        | Plan::Refresh { kept, since, clean_history, .. }) = self.plan
        else {
            // When: plan has no since stamp, nothing is compared with a prior row.
            return;
        };
        if !clean_history || row >= self.field.scrollback_len as usize {
            self.field.stamp_checks = self.field.stamp_checks.wrapping_add(1);
        }
        self.changed |= row >= kept || seq > since;
    }

    // Decide one complete unit: reuse what the prior scan proved about it, or match its text.
    fn settle<'rows>(
        &mut self,
        unit: Range<usize>,
        context: Context,
        line: impl Fn(usize) -> &'rows Row,
    ) {
        self.settled = unit.end;
        let changed = std::mem::take(&mut self.changed);
        let gathered = std::mem::take(&mut self.gathered);
        let prior_start = |removed: usize| {
            // Equal rows are not enough: an eviction or a moved line start can cut the unit elsewhere.
            let before = unit.start + removed..unit.end + removed;
            let same = !changed
                && self.prior.wraps.unit(before.start) == before
                && self.prior.wraps.context(&before) == context;
            same.then_some(before.start as u32)
        };
        let is_candidate = |row: u32| self.prior.candidate_rows.binary_search(&row).is_ok();
        let mut wanted = true;
        let mut untested = false;
        match self.plan {
            Plan::Narrow => wanted = is_candidate(unit.start as u32),
            Plan::Extend { removed, .. } => match prior_start(removed) {
                Some(row) => wanted = is_candidate(row),
                None => untested = true,
            },
            Plan::Refresh { removed, .. } if prior_start(removed).is_some() => {
                // When: Refresh finds the same unit unchanged, reuse its exact spans.
                self.text.clear();
                self.retain(unit.start, unit.end, removed);
                return;
            }
            _ => {
                // When: plan is All, or Refresh found a changed unit, match the unit's own text.
            }
        }
        if !wanted {
            // When: wanted is false, the longer normalized needle cannot start in this unit.
            self.text.clear();
            return;
        }
        for row in unit.start + gathered..unit.end {
            self.matcher.gather(line(row), row as u32, &mut self.text);
        }
        if untested {
            // When: untested, the unit is new or changed, so test the old prefix against its text first.
            self.prefix_hits.clear();
            let prefix = self.prior.matcher.as_ref().expect("literal extension");
            prefix.probe(&mut self.text, &mut self.field.work, &mut self.prefix_hits);
            if self.prefix_hits.is_empty() {
                // When: prefix_hits is empty, no extension of the prefix can match either.
                self.text.clear();
                return;
            }
        }
        if matches!(self.plan, Plan::Extend { .. }) {
            self.prefix_rows += unit.len();
            if self.prefix_rows == self.total {
                // Every row qualified, so the extension is a full scan even on the final turn.
                self.field.work.full_scans = self.field.work.full_scans.wrapping_add(1);
            }
        }
        let before = self.hits.len();
        self.matcher.scan(&mut self.text, context, &mut self.field.work, &mut self.hits);
        if self.field.mode == SearchMode::Substring && self.hits.len() > before {
            self.candidates.push(unit.start as u32);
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
            hit.end_row -= removed as u32;
            if self.field.mode == SearchMode::Substring {
                let row = hit.row as usize;
                // The viewport is matched before the rows above it, so its own wraps name its units.
                let displayed = self.next <= self.whole.start && self.whole.contains(&row);
                let wraps = if displayed { &self.view_wraps } else { &self.wraps };
                let start = wraps.unit(row).start as u32;
                if self.candidates.last() != Some(&start) {
                    self.candidates.push(start);
                }
            }
            self.hits.push(hit);
        }
    }

    /// Return the next interval to lend, excluding the viewport's whole lines and proven misses.
    pub fn next_range(&self) -> Option<(usize, usize)> {
        if matches!(self.plan, Plan::Empty) {
            // When: matches! selects Plan::Empty, no history loan is needed.
            return None;
        }
        let mut first = self.next;
        if self.open.is_none() && first >= self.head && first < self.clean_end {
            // Between units in proven history, only a prior literal hit there can match.
            first = match self.plan {
                Plan::Narrow => self.next_candidate(first, 0)?,
                Plan::Extend { removed, .. } => self
                    .next_candidate(first, removed)
                    .map_or(self.clean_end, |row| row.min(self.clean_end)),
                _ => self.clean_end,
            };
        }
        if self.whole.contains(&first) {
            first = self.whole.end;
        }
        let limit = if first < self.whole.start { self.whole.start } else { self.total };
        (first < limit).then_some((first, limit))
    }

    // The first prior candidate at or after `first` that the viewport has not already matched.
    fn next_candidate(&self, first: usize, removed: usize) -> Option<usize> {
        let rows = &self.prior.candidate_rows;
        let mut index = rows.partition_point(|&row| (row as usize) < first + removed);
        let whole = self.whole.start + removed..self.whole.end + removed;
        if rows.get(index).is_some_and(|&row| whole.contains(&(row as usize))) {
            index = rows.partition_point(|&row| (row as usize) < whole.end);
        }
        rows.get(index).map(|&row| row as usize - removed)
    }

    // Insert the viewport once when the ordered history walk crosses it.
    fn advance_to(&mut self, position: usize) {
        if self.next <= self.whole.start && position >= self.whole.end {
            if let Plan::Refresh { removed, .. } = self.plan {
                self.retain(self.next, self.whole.start, removed);
            }
            self.hits.extend_from_slice(&self.visible_hits.matches);
            self.candidates.extend_from_slice(&self.visible_candidates);
            for row in self.whole.start.max(self.known)..self.whole.end {
                self.wraps.copy_row(&self.view_wraps, row);
            }
            self.known = self.known.max(self.whole.end);
            self.next = self.whole.end;
        }
        if let Plan::Refresh { removed, .. } = self.plan {
            self.retain(self.next, position, removed);
        }
        self.next = position;
    }

    /// Match one immutable loan. A revoked job must be dropped rather than resumed.
    pub fn consume(&mut self, segment: &SearchRows, cancelled: impl FnMut() -> bool) -> bool {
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
        self.read(segment, first, end, cancelled)
    }

    // Take rows from `first` up to `end` out of one loan, settling every unit that ends there.
    fn read(
        &mut self,
        segment: &SearchRows,
        first: usize,
        end: usize,
        mut cancelled: impl FnMut() -> bool,
    ) -> bool {
        self.advance_to(first);
        let base = segment.first();
        let end = end.min(base + segment.len());
        for row in first..end {
            if cancelled() {
                // When: cancelled, stop before starting another matcher row.
                return false;
            }
            let line = segment.row(row - base);
            if row >= self.known {
                self.wraps.read(row, line);
                self.known = row + 1;
            }
            let start = self.wraps.unit(row).start;
            if start == row && self.skipped_unit_differs(row) {
                // When: skipped_unit_differs, this row changed what the unit above its cut can match.
                self.reread(row - 1);
                return true;
            }
            if start == row {
                self.close(row, segment);
                self.open = Some(row);
            } else if self.open.is_none() {
                // When: open is None but row continues unchanged history, read its unit from the start.
                self.reread(row);
                return true;
            }
            self.note(row, segment.stamp(row - base));
        }
        self.next = end;
        let ends_here = end == self.total
            || end == self.whole.start
            || end < self.known && self.wraps.unit(end).start == end;
        if ends_here {
            self.close(end, segment);
        } else if let Some(open) = self.open {
            // When: open may continue in the next loan, keep its text unless prior proof covers it.
            if self.needs_text(open) {
                for row in open + self.gathered..end {
                    self.matcher.gather(segment.row(row - base), row as u32, &mut self.text);
                }
                self.gathered = end - open;
            } else {
                // When: needs_text is false, the unit is merged or skipped whole on a later turn.
                self.rewind(open);
            }
        }
        true
    }

    // Settle the open unit, which ends before `end`. Its last rows are still in `segment`.
    fn close(&mut self, end: usize, segment: &SearchRows) {
        if let Some(open) = self.open.take() {
            let context = self.wraps.context(&(open..end));
            self.settle(open..end, context, |row| segment.row(row - segment.first()));
        }
    }

    // Whether the unit starting at `row` can match and its rows lie outside unchanged history.
    fn needs_text(&self, row: usize) -> bool {
        let removed = match self.plan {
            _ if row < self.head || row >= self.clean_end => {
                // When: row lies outside head..clean_end, prior scans prove nothing about its unit.
                return true;
            }
            Plan::Narrow => 0,
            Plan::Extend { removed, .. } => removed,
            _ => {
                // When: plan is Refresh, unchanged history keeps its exact spans without its text.
                return false;
            }
        };
        self.prior.candidate_rows.binary_search(&((row + removed) as u32)).is_ok()
    }

    // Whether the unit above `row`, a unit start, was skipped as unchanged history although the
    // character below its cut is not the one the prior scan saw there.
    fn skipped_unit_differs(&self, row: usize) -> bool {
        let Plan::Refresh { removed, .. } = self.plan else {
            // When: plan is not Refresh, its literal never reads the text beside a unit.
            return false;
        };
        if self.open.is_some() || self.settled == row || !self.wraps.joined(row) {
            // When: the unit above is `open` or `settled`, or row starts a line, nothing above can differ.
            return false;
        }
        let unit = self.wraps.unit(row - 1);
        let before = unit.start + removed..unit.end + removed;
        self.wraps.context(&unit).after != self.prior.wraps.context(&before).after
    }

    // Read the unit holding `row` from its start instead of keeping it as unchanged history.
    fn reread(&mut self, row: usize) {
        let start = self.wraps.unit(row).start;
        self.clean_end = self.clean_end.min(start);
        self.rewind(start);
    }

    // Return to `row`, a unit start, forgetting what was merged or gathered from there on.
    fn rewind(&mut self, row: usize) {
        self.text.clear();
        (self.open, self.gathered, self.changed) = (None, 0, false);
        self.hits.truncate(self.hits.partition_point(|hit| (hit.row as usize) < row));
        self.candidates.truncate(self.candidates.partition_point(|&start| (start as usize) < row));
        self.next = row;
    }

    // Jump across empty intervals using the already sorted ranges. A dense certified prefix
    // is still work: copy at most 64 rows of hits per turn, without acquiring their lines.
    fn retained_end(&self) -> Option<usize> {
        let Plan::Refresh { clean_history: true, removed, .. } = self.plan else {
            // When: clean_history is absent, the ordinary stamp pass handles these rows.
            return None;
        };
        let limit = self.clean_end;
        if self.next < self.head || self.next >= limit {
            // When: next is in a changed head or reaches the certified limit, no prefix can remain.
            return None;
        }
        let mut first = self.next;
        if first == self.whole.start {
            first = self.whole.end;
        }
        let index = self.prior.matches.partition_point(|hit| (hit.row as usize) < first + removed);
        let row = (self.prior.matches.get(index)?.row as usize).checked_sub(removed)?;
        let end = if first < self.whole.start {
            limit.min(self.whole.start)
        } else {
            // When: first follows the viewport, only the certified history limit remains.
            limit
        };
        if row >= end && first < self.whole.start && self.whole.end < limit {
            // When: end splits clean history at the viewport, cross it once before the suffix.
            return Some(self.whole.end);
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
        self.wraps.trim();
        self.field.wraps = Arc::new(self.wraps);
        self.field.pending = false;
        self.field.pending_top = None;
        self.field.anchor_to_viewport(self.start as u64);
        self.field
    }
}

#[cfg(test)]
#[path = "search_segments_tests.rs"]
mod search_segments_tests;
