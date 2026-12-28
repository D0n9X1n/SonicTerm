//! Which scanned rows continue the row above them, and the units a search reads as one text.

use super::*;
use std::ops::Range;

/// Rows a unit spans before the next boundary may cut its line.
const UNIT_ROWS: u64 = 64;
/// Position within [`UNIT_ROWS`] of the row above a cut.
const LAST_ROW: u64 = UNIT_ROWS - 1;

#[cfg(test)]
thread_local! {
    /// Units looked up by this thread, so a test can bound the work of a scan without timing it.
    pub(super) static UNIT_LOOKUPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The continuation rows of one scan, so a later scan knows a retained row's line without its text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Wraps {
    /// Sorted absolute rows. Row 0 is never listed: nothing retained precedes it.
    rows: Vec<u32>,
    /// History rows evicted before this scan, so a row keeps its number across evictions.
    evicted: u64,
    /// The character next to each place a cut can fall: the last one of the row above it and the
    /// first one of the row below it, sorted by row. A matcher that never looks past a cut needs only
    /// the padded rows below one.
    edges: Vec<(u32, Edge)>,
    keeps_edges: bool,
}

/// The text of one row beside a cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Edge {
    beside: char,
    /// Above the cut, the character before `beside`, for a row whose last column is only padding.
    inner: Option<char>,
    /// Below the cut, whether the row above ends in such a column.
    padded: bool,
}

/// The characters beside a unit that a cut separated from its line; `None` at a line's real end.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Context {
    pub(super) before: Option<char>,
    pub(super) after: Option<char>,
    /// The unit's last column is only padding before a wide character below the cut.
    pub(super) padded_end: bool,
}

impl Wraps {
    pub(super) fn new(evicted: u64, keeps_edges: bool) -> Self {
        Self { rows: Vec::new(), evicted, edges: Vec::new(), keeps_edges }
    }

    /// The rows before `limit` of a scan `removed` rows ago, renumbered for this one.
    pub(super) fn rebased(&self, removed: usize, limit: usize) -> Self {
        let renumber = |row: u32| {
            (row as usize).checked_sub(removed).filter(|&kept| kept < limit).map(|kept| kept as u32)
        };
        let rows = self.rows.iter().filter_map(|&row| renumber(row)).filter(|&row| row != 0);
        let edges = self.edges.iter().filter_map(|&(row, edge)| Some((renumber(row)?, edge)));
        Self {
            rows: rows.collect(),
            evicted: self.evicted.saturating_add(removed as u64),
            edges: edges.collect(),
            keeps_edges: self.keeps_edges,
        }
    }

    /// [`Self::rebased`] with the sorted `changed` rows read again through `line`. Allocates
    /// only when some row is listed.
    pub(super) fn with_changes<'rows>(
        &self,
        removed: usize,
        changed: impl Iterator<Item = usize>,
        line: impl Fn(usize) -> Option<&'rows Row>,
    ) -> Self {
        let old = self.rebased(removed, usize::MAX);
        let mut kept = old.rows.iter().map(|&row| row as usize).peekable();
        let mut edges = old.edges.iter().copied().peekable();
        let mut next = Self::new(old.evicted, old.keeps_edges);
        for row in changed {
            while let Some(retained) = kept.next_if(|&listed| listed < row) {
                next.push(retained, true);
            }
            kept.next_if_eq(&row);
            while let Some(retained) = edges.next_if(|&(listed, _)| (listed as usize) < row) {
                next.push_edge(Some(retained));
            }
            edges.next_if(|&(listed, _)| listed as usize == row);
            if let Some(line) = line(row) {
                next.read(row, line);
            }
        }
        kept.for_each(|retained| next.push(retained, true));
        edges.for_each(|retained| next.push_edge(Some(retained)));
        next.trim();
        next
    }

    /// Append one row of the document: whether it continues the row above, and its cut edge.
    pub(super) fn read(&mut self, row: usize, line: &Row) {
        self.push(row, line.soft_wrapped_from_previous());
        let at = (self.evicted + row as u64) % UNIT_ROWS;
        if !self.keeps_edges && !(at == 0 && line.wrap_padded()) {
            // When: keeps_edges is false, no matcher reads the text beside a cut, and `row` pads none.
            return;
        }
        let mut leads = line.iter().filter(|cell| !cell.flags.contains(CellFlags::WIDE_CONT));
        let last = |cell: &sonicterm_grid::grid::Cell| {
            cell.extras().and_then(|extras| extras.chars().last()).unwrap_or(cell.ch)
        };
        let edge = match at {
            0 => leads.next().map(|cell| Edge {
                beside: cell.ch,
                inner: None,
                padded: line.wrap_padded(),
            }),
            LAST_ROW => leads.next_back().map(|cell| Edge {
                beside: last(cell),
                inner: leads.next_back().map(last),
                padded: false,
            }),
            _ => None,
        };
        self.push_edge(edge.map(|edge| (row as u32, edge)));
    }

    /// Treat `row` as a line start, when the rows above it are not available.
    pub(super) fn start_at(&mut self, row: usize) {
        self.rows.retain(|&listed| listed as usize != row);
    }

    /// Append what `other` holds about `row`, for a row this scan read elsewhere.
    pub(super) fn copy_row(&mut self, other: &Self, row: usize) {
        self.push(row, other.joined(row));
        self.push_edge(other.edge(row).map(|edge| (row as u32, edge)));
    }

    fn push_edge(&mut self, edge: Option<(u32, Edge)>) {
        self.edges.extend(edge);
    }

    fn edge(&self, row: usize) -> Option<Edge> {
        let index = self.edges.binary_search_by_key(&(row as u32), |&(listed, _)| listed).ok()?;
        Some(self.edges[index].1)
    }

    /// What a matcher may look at beside `unit`, whose neighbouring rows were already read.
    pub(super) fn context(&self, unit: &Range<usize>) -> Context {
        let below = Some(unit.end).filter(|&row| self.joined(row)).and_then(|row| self.edge(row));
        let padded_end = below.is_some_and(|edge| edge.padded);
        if !self.keeps_edges {
            // When: `keeps_edges` is false, no matcher reads the text beside a cut.
            return Context { padded_end, ..Context::default() };
        }
        let above = unit.start.checked_sub(1).filter(|_| self.joined(unit.start));
        let padded = self.edge(unit.start).is_some_and(|edge| edge.padded);
        Context {
            // The blank column before a wide character that wrapped is not beside it.
            before: above.and_then(|row| self.edge(row)).and_then(|edge| match padded {
                true => edge.inner,
                false => Some(edge.beside),
            }),
            after: below.map(|edge| edge.beside),
            padded_end,
        }
    }

    /// Append `row`, which must follow every listed one, when its line `continues` the row above.
    pub(super) fn push(&mut self, row: usize, continues: bool) {
        if continues && row != 0 {
            self.rows.push(row as u32);
        }
    }

    /// Return spare storage once most of it is unused.
    pub(super) fn trim(&mut self) {
        if self.rows.capacity() > self.rows.len().saturating_mul(2) {
            self.rows.shrink_to_fit();
        }
        if self.edges.capacity() > self.edges.len().saturating_mul(2) {
            self.edges.shrink_to_fit();
        }
    }

    /// Whether `row` continues the row above it.
    pub(super) fn joined(&self, row: usize) -> bool {
        self.rows.binary_search(&(row as u32)).is_ok()
    }

    /// The rows of the wrapped line holding `row`, found by bisecting its run of consecutive rows.
    fn line(&self, row: usize) -> Range<usize> {
        let next = self.rows.partition_point(|&listed| listed as usize <= row);
        // Consecutive rows keep one difference to their index, and no difference ever shrinks.
        let run = |from: usize, to: usize, key: i64| {
            let (mut low, mut high) = (from, to);
            while low < high {
                let middle = low + (high - low) / 2;
                if i64::from(self.rows[middle]) - (middle as i64) < key {
                    low = middle + 1;
                } else {
                    // When: the row at `middle` reaches `key`, the first such row is not after it.
                    high = middle;
                }
            }
            low
        };
        let start = if next > 0 && self.rows[next - 1] as usize == row {
            let first = run(0, next, row as i64 - (next as i64 - 1));
            self.rows[first] as usize - 1
        } else {
            // When: `row` is not listed, it starts its own line.
            row
        };
        let last = run(next, self.rows.len(), row as i64 + 1 - next as i64 + 1);
        let end = if self.rows.get(next).is_some_and(|&listed| listed as usize == row + 1) {
            self.rows[last - 1] as usize + 1
        } else {
            // When: the row below `row` is not listed, the line ends here.
            row + 1
        };
        start..end
    }

    /// The rows searched as one text with `row`: its wrapped line, cut into bounded parts.
    ///
    /// Cuts fall on document rows that are multiples of [`UNIT_ROWS`] and at least that far into
    /// the line. New output or an eviction therefore moves only the cuts next to it.
    pub(super) fn unit(&self, row: usize) -> Range<usize> {
        #[cfg(test)]
        UNIT_LOOKUPS.set(UNIT_LOOKUPS.get() + 1);
        if self.rows.is_empty() {
            // When: `rows` is empty, every row is a line of its own.
            return row..row + 1;
        }
        let line = self.line(row);
        let after_cut = |at: usize| ((self.evicted + at as u64) % UNIT_ROWS) as usize;
        let earliest = line.start + UNIT_ROWS as usize;
        let first_cut = earliest + (UNIT_ROWS as usize - after_cut(earliest)) % UNIT_ROWS as usize;
        if row < first_cut {
            // When: `row` precedes `first_cut`, its unit starts with the line.
            return line.start..first_cut.min(line.end);
        }
        let start = row - after_cut(row);
        start..(start + UNIT_ROWS as usize).min(line.end)
    }
}

#[cfg(test)]
#[path = "search_wraps_tests.rs"]
mod search_wraps_tests;
