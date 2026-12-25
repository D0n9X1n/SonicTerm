//! Full and incremental scans of a grid the caller holds.

use super::search_wraps::Context;
use super::*;

impl SearchState {
    /// Recompute all results. A longer literal can exclude rows only on the same document.
    pub(super) fn scan_all(&mut self, grid: &Grid) {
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
            // candidate unit and keep only the units that still match, in document order.
            let mut matches = Vec::new();
            let mut text = RowText::default();
            for &start in self.candidate_rows.iter() {
                for row in self.wraps.unit(start as usize) {
                    let line = grid.row_at_abs(row as u64).expect("unchanged search row");
                    matcher.gather(line, row as u32, &mut text);
                }
                let before = matches.len();
                // Only a literal narrows, and it reads nothing beside its unit.
                matcher.scan(&mut text, Context::default(), &mut self.work, &mut matches);
                if matches.len() != before {
                    candidates.push(start);
                }
            }
            matches
        } else {
            // When: extends is false, identity changed or every row is possible, scan in sequence.
            let rows = (self.mode == SearchMode::Substring).then_some(&mut candidates);
            let (matches, mut wraps) = matcher.scan_grid(grid, &mut self.work, rows);
            wraps.trim();
            self.wraps = Arc::new(wraps);
            matches
        };
        self.results = Arc::new(SearchMatches { matches });
        self.candidate_rows = Arc::new(candidates);
        self.matcher = Some(matcher);
    }

    /// Record the grid identity and shape the current matches describe.
    pub(super) fn record_scan(&mut self, grid: &Grid) {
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
    pub(super) fn rescan_changed_rows(&mut self, grid: &Grid, removed: u64) -> bool {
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
        let removed = usize::try_from(removed).unwrap_or(usize::MAX);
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
                    hit.end_row -= shift;
                    true
                }
                None => false,
            });
        }
        let seq = stamp.content_seq;
        let history_checks = grid.scrollback_rows_changed_since_counted(seq).1;
        // The merge exhausts both iterators. Count every live stamp but only history inputs read.
        let checks = history_checks + usize::from(grid.rows);
        self.stamp_checks = self.stamp_checks.wrapping_add(checks as u64);
        // Visible rows follow history, and the cutoff keeps both stamp streams disjoint
        // from the appended rows, even after eviction.
        let changed = || {
            grid.scrollback_rows_changed_since(seq)
                .filter_map(|row| usize::try_from(row).ok())
                .chain(grid.visible_rows_changed_since(seq).map(|row| history + row))
                .filter(|&row| row < kept)
                .chain(kept..total)
        };
        // A line whose first rows were evicted reads differently although no kept row changed.
        let headless = removed != 0 && kept != 0 && self.wraps.joined(removed);
        let prior = Arc::clone(&self.wraps);
        // A part's end depends on the rows below it, so every wrap is known before matching starts.
        let wraps = prior.with_changes(removed, changed(), |row| grid.row_at_abs(row as u64));
        let mut dirty = headless.then_some(0).into_iter().chain(changed()).peekable();
        if dirty.peek().is_none() {
            // When: dirty yields no row, the rebased matches already describe the grid.
            if removed != 0 {
                self.wraps = Arc::new(wraps);
            }
            self.matcher = Some(matcher);
            return true;
        }
        // Detach only when a row actually changed. A cursor-only revision shares both buffers.
        let matches = &mut Arc::make_mut(&mut self.results).matches;
        let rows = Arc::make_mut(&mut self.candidate_rows);
        // Merge only the affected suffix once. Inserting or removing each changed unit in
        // place would shift the same tail repeatedly during a large rewrite.
        let mut tails = None;
        let mut text = RowText::default();
        let mut rescan = |unit: std::ops::Range<usize>| {
            let (old, candidates) = tails.get_or_insert_with(|| {
                let split = matches.partition_point(|hit| (hit.row as usize) < unit.start);
                let start = rows.partition_point(|&row| (row as usize) < unit.start);
                (
                    matches.split_off(split).into_iter().peekable(),
                    rows.split_off(start).into_iter().peekable(),
                )
            });
            while let Some(retained) = candidates.next_if(|&row| (row as usize) < unit.start) {
                rows.push(retained);
            }
            while candidates.next_if(|&row| (row as usize) < unit.end).is_some() {}
            while let Some(hit) = old.next_if(|hit| (hit.row as usize) < unit.start) {
                matches.push(hit);
            }
            // Matches recorded in a changed unit are stale; its rescan replaces them.
            while old.next_if(|hit| (hit.row as usize) < unit.end).is_some() {}
            for row in unit.clone() {
                if let Some(line) = grid.row_at_abs(row as u64) {
                    matcher.gather(line, row as u32, &mut text);
                }
            }
            let before = matches.len();
            matcher.scan(&mut text, wraps.context(&unit), &mut self.work, matches);
            if self.mode == SearchMode::Substring && matches.len() != before {
                rows.push(unit.start as u32);
            }
        };
        // Rows before `settled` are decided, and no cut moved at `settled` itself, so each unit is
        // visited once however many of its rows changed.
        let mut settled = 0;
        for row in dirty {
            // A wrap made or broken at this row changes the text above it, and a regex above a cut
            // sees this row's first character. A last character needs no such step below it: an
            // edit there also ends the wrap, which changes the next row.
            let above = row != 0 && (wraps.joined(row) || prior.joined(row + removed));
            let mut next = (row - usize::from(above)).max(settled);
            while next <= row {
                let mut unit = wraps.unit(next);
                loop {
                    next = unit.end;
                    rescan(unit);
                    if !wraps.joined(next) {
                        // When: joined is false at next, the line ends, so no later cut can move.
                        break;
                    }
                    // Moving a line's start can also move the cuts below it.
                    unit = wraps.unit(next);
                    if prior.unit(next + removed) == (unit.start + removed..unit.end + removed) {
                        // When: prior cut the same unit here, the rest of the line keeps its results.
                        break;
                    }
                }
                settled = next;
            }
        }
        if let Some((old, candidates)) = tails {
            rows.extend(candidates);
            matches.extend(old);
        }
        if wraps != *prior {
            self.wraps = Arc::new(wraps);
        }
        self.matcher = Some(matcher);
        true
    }
}

#[cfg(test)]
#[path = "search_rescan_tests.rs"]
mod search_rescan_tests;
