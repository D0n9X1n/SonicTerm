//! The palette's list: ranking and grouping, recent commands, the highlight and the scroll position.
//!
//! Headings are lines of the list but never items, so no index, arrow key, wheel step or click can
//! name one. Positions are whole logical pixels from the top of the list; the layout scales them.

use super::*;

/// Logical height of one row of the list.
pub const ROW_HEIGHT: usize = 32;

/// Logical height of one group heading.
pub const HEADING_HEIGHT: usize = 26;

/// How many recent commands the empty command list shows.
pub const MAX_RECENT_COMMANDS: usize = 5;

/// What one line of the list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListLineKind<'text> {
    /// A dim group heading; it belongs to the row below it.
    Heading(&'text str),
    /// The row of the filtered item at this index.
    Row(usize),
}

/// One line of the list and where it sits, in logical pixels from the top of the whole list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ListLine<'text> {
    pub(crate) kind: ListLineKind<'text>,
    pub(crate) top: usize,
    pub(crate) height: usize,
}

/// Trackpad travel not yet turned into a whole row, bound to the page it was made on.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct WheelTravel {
    session: u64,
    rows: f64,
}

/// The highlighted entry, and whether its Recent copy rather than its group's row holds the highlight.
pub(super) struct Highlight {
    entry: PaletteEntry,
    recent: bool,
}

impl CommandPalette {
    /// Remember a command run from the palette, newest first. A tab target is a place, not a
    /// command, so it is not remembered.
    pub fn note_run(&mut self, entry: &PaletteEntry) {
        if matches!(entry, PaletteEntry::Tab { .. }) {
            // When: `matches!` finds a Tab, its window or position may be gone before the next open.
            return;
        }
        self.recent.retain(|recent| !recent.same_identity(entry));
        self.recent.insert(0, entry.clone());
        self.recent.truncate(MAX_RECENT_COMMANDS);
    }

    /// Whether the row at `index` is a Recent copy of a command that its own group lists too.
    pub fn is_recent_row(&self, index: usize) -> bool {
        self.mode == CommandPaletteMode::Commands && index < self.recent_rows
    }

    /// The heading above the row at `index`, if that row opens a group.
    fn heading_before(&self, index: usize) -> Option<&str> {
        if self.mode != CommandPaletteMode::Commands || self.tabs_only || !self.query.is_empty() {
            // When: mode, tabs_only or query makes this one flat list, no row opens a group.
            return None;
        }
        if index < self.recent_rows {
            // When: index is a Recent row, only the first of them carries the group's heading.
            return (index == 0).then_some(self.text.recent.as_str());
        }
        let category = self.all[*self.items.get(index)?].category();
        let opens = index == self.recent_rows
            || self.all[self.items[index - 1]].category() as usize != category as usize;
        opens.then(|| self.text.categories[category as usize].as_str())
    }

    /// The checklist's own heading text when the item at `index` is one, which is drawn as a
    /// heading line instead of a row.
    fn heading_item(&self, index: usize) -> Option<&str> {
        if self.mode != CommandPaletteMode::StatusSegments {
            // When: mode is not StatusSegments, every item is a row.
            return None;
        }
        let row = self.status_rows.get(*self.items.get(index)?)?;
        (row.kind == StatusSegmentRowKind::Heading).then_some(row.label.as_str())
    }

    /// Every line of the list, top to bottom.
    pub(crate) fn lines(&self) -> impl Iterator<Item = ListLine<'_>> {
        let mut top = 0;
        (0..self.items.len())
            .flat_map(|index| {
                let own = self
                    .heading_item(index)
                    .map_or(ListLineKind::Row(index), ListLineKind::Heading);
                [self.heading_before(index).map(ListLineKind::Heading), Some(own)]
            })
            .flatten()
            .map(move |kind| {
                let height = match kind {
                    ListLineKind::Heading(_) => HEADING_HEIGHT,
                    ListLineKind::Row(_) => ROW_HEIGHT,
                };
                let line = ListLine { kind, top, height };
                top += height;
                line
            })
    }

    /// Logical height of the whole list, headings included.
    pub(crate) fn content_height(&self) -> usize {
        self.lines().last().map_or(0, |line| line.top + line.height)
    }

    /// Logical pixels of the list above the visible part.
    pub fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    /// Logical height of the visible part of the list, set by the layout once it knows the panel's
    /// height (see [`crate::overlays::PaletteLayout`]). Zero means "unconstrained" and disables
    /// scrolling. Only a changed height moves the list, so a layout pass between a press and its
    /// release leaves every row where it was pressed.
    pub fn set_list_height(&mut self, height: usize) {
        if self.list_height == height {
            // When: list_height is unchanged, the list keeps its place.
            return;
        }
        self.list_height = height;
        self.ensure_selected_in_view();
    }

    /// Logical height of the visible part of the list, as the layout last set it.
    pub fn list_height(&self) -> usize {
        self.list_height
    }

    /// Run `select` without moving the list, so a press on a partly visible row leaves that row
    /// under the pointer for the release.
    pub fn select_in_place(&mut self, select: impl FnOnce(&mut Self) -> bool) -> bool {
        let scroll = self.scroll_offset;
        let selected = select(self);
        self.scroll_offset = scroll;
        selected
    }

    /// Scroll by the least that shows the highlighted row whole. A row that opens a group brings
    /// its heading with it. Nothing moves while the visible height is unknown.
    pub(super) fn ensure_selected_in_view(&mut self) {
        if self.list_height == 0 {
            // When: `list_height` is zero, no visible part constrains the list yet.
            return;
        }
        let mut total = 0;
        let mut row_span = None;
        let mut heading_top = None;
        for line in self.lines() {
            total = line.top + line.height;
            match line.kind {
                ListLineKind::Heading(_) => heading_top = Some(line.top),
                ListLineKind::Row(index) => {
                    if index == self.selected {
                        // The heading directly above, if any, is still pending here.
                        row_span = Some((heading_top.unwrap_or(line.top), line.top, total));
                    }
                    heading_top = None;
                }
            }
        }
        let mut scroll = self.scroll_offset;
        if let Some((group_top, row_top, bottom)) = row_span {
            // A visible part too short for the heading and the row shows the row.
            let top = if bottom - group_top <= self.list_height { group_top } else { row_top };
            scroll = scroll.max(bottom.saturating_sub(self.list_height)).min(top);
        }
        // A shorter list never leaves an empty strip below its last row.
        self.scroll_offset = scroll.min(total.saturating_sub(self.list_height));
    }

    /// Highlight the next row, wrapping to the top past the last one.
    pub fn move_selection_down(&mut self) {
        self.move_selection(true);
    }

    /// Highlight the previous row, wrapping to the bottom past the first one.
    pub fn move_selection_up(&mut self) {
        self.move_selection(false);
    }

    /// Move the highlight one row, wrapping at the ends and skipping rows that cannot hold it.
    fn move_selection(&mut self, down: bool) {
        if self.mode == CommandPaletteMode::Confirm {
            // When: `mode` is `Confirm`, only the page's Apply, Cancel and choice rows can be chosen.
            self.step_confirm_selection(down);
            return;
        }
        if self.has_unselectable_rows() {
            // When: `has_unselectable_rows` holds (checklist or Agents page), headings and info rows are skipped.
            self.step_status_selection(down);
            return;
        }
        let count = self.items.len();
        if count == 0 {
            // When: count is zero, there is no row to highlight, so the view resets to the top.
            self.selected = 0;
            self.scroll_offset = 0;
            return;
        }
        self.selected = match (self.selected, down) {
            (NO_SELECTION, true) => 0,
            (0 | NO_SELECTION, false) => count - 1,
            (selected, true) => (selected + 1) % count,
            (selected, false) => selected - 1,
        };
        self.ensure_selected_in_view();
    }

    /// Move the highlight `rows` rows down, or up when negative, stopping at the ends. With nothing
    /// highlighted, down starts at the first row and up at the last. Returns whether there is a row.
    pub fn step_selection(&mut self, rows: isize) -> bool {
        if self.mode != CommandPaletteMode::Commands || self.items.is_empty() || rows == 0 {
            // When: mode has its own stepping, items is empty or rows is zero, nothing moves.
            return false;
        }
        let last = self.items.len() - 1;
        self.selected = match self.selected {
            // The highlighted tab closed: enter the list at the end the step comes from.
            NO_SELECTION if rows > 0 => 0,
            NO_SELECTION => last,
            selected => selected.saturating_add_signed(rows).min(last),
        };
        self.ensure_selected_in_view();
        true
    }

    /// Move the highlight by the whole rows the visible part holds: Page Down, or Page Up.
    pub fn step_page(&mut self, down: bool) -> bool {
        let rows = (self.list_height / ROW_HEIGHT).max(1) as isize;
        let direction = if down { 1 } else { -1 };
        self.step_selection(rows * direction)
    }

    /// Add trackpad travel, in rows and positive toward the first row, and return the whole rows it
    /// has now earned, positive down the list. The rest is kept for the next event; it is dropped
    /// when the page changes or the fingers reverse. One event moves at most the list's length.
    pub fn wheel_travel(&mut self, rows: f64) -> isize {
        if !rows.is_finite() {
            // When: rows is not finite, the event carries no usable distance.
            return 0;
        }
        let limit = self.items.len() as f64;
        let rows = (-rows).clamp(-limit, limit);
        if self.wheel.session != self.session || self.wheel.rows * rows < 0.0 {
            self.wheel = WheelTravel { session: self.session, rows: 0.0 };
        }
        self.wheel.rows += rows;
        let whole = self.wheel.rows.trunc();
        self.wheel.rows -= whole;
        whole as isize
    }

    /// Drop trackpad travel that has not made a whole row: a gesture ended, or a notch replaced it.
    pub fn end_wheel_travel(&mut self) {
        self.wheel.rows = 0.0;
    }

    /// The highlighted command entry and which of its rows holds the highlight.
    pub(super) fn highlight(&self) -> Option<Highlight> {
        let entry = self.highlighted()?.clone();
        Some(Highlight { entry, recent: self.is_recent_row(self.selected) })
    }

    /// Rebuild the command list and put the highlight back on the same entry, in Recent if it was
    /// there and still is.
    pub(super) fn refilter_preserving(&mut self, highlight: Option<Highlight>) {
        if self.mode != CommandPaletteMode::Commands {
            // When: `mode` uses title or color state, refresh text but preserve its separate `items` indices.
            return;
        }
        let scroll = self.scroll_offset;
        let keep_absence = self.selected == NO_SELECTION
            || matches!(highlight, Some(Highlight { entry: PaletteEntry::Tab { .. }, .. }));
        self.refilter();
        self.selected = highlight
            .and_then(|Highlight { entry, recent }| {
                let skipped = if recent { 0 } else { self.recent_rows };
                self.items[skipped..]
                    .iter()
                    .position(|&index| self.all[index].same_identity(&entry))
                    .map(|position| position + skipped)
            })
            .unwrap_or(if keep_absence { NO_SELECTION } else { 0 });
        self.scroll_offset = scroll;
        self.ensure_selected_in_view();
    }

    /// Rank query matches with canonical ties. An empty query lists the recent commands this window
    /// can run, then every entry by category.
    pub(super) fn refilter(&mut self) {
        self.recent_rows = 0;
        if self.query.is_empty() {
            self.items.clear();
            if !self.tabs_only {
                // The group repeats commands on purpose; one that is unavailable here is left out.
                self.items.extend(self.recent.iter().filter_map(|recent| {
                    let runs = recent.disabled_reason(&self.context).is_none();
                    let listed = || self.all.iter().position(|entry| entry.same_identity(recent));
                    runs.then(listed).flatten()
                }));
                self.recent_rows = self.items.len();
            }
            let all = &self.all;
            self.items.extend((0..all.len()).filter(|&index| {
                !self.tabs_only || matches!(all[index], PaletteEntry::Tab { .. })
            }));
            self.items[self.recent_rows..].sort_by_key(|&index| all[index].category());
        } else {
            // When: `query` is non-empty, every candidate is scored and ranked instead of listed.
            let mut matcher = Matcher::new(Config::DEFAULT);
            let pattern = Pattern::parse(&self.query, CaseMatching::Ignore, Normalization::Smart);
            let mut scratch: Vec<char> = Vec::new();
            let mut scored: Vec<(usize, u32)> = self
                .all
                .iter()
                .enumerate()
                .filter(|(_, entry)| !self.tabs_only || matches!(entry, PaletteEntry::Tab { .. }))
                .filter_map(|(entry_index, _)| {
                    scratch.clear();
                    let haystack =
                        Utf32Str::new(&self.presentation[entry_index].search, &mut scratch);
                    pattern.score(haystack, &mut matcher).map(|score| (entry_index, score))
                })
                .collect();
            scored.sort_by(|left, right| right.1.cmp(&left.1).then(left.0.cmp(&right.0)));
            self.items = scored.into_iter().map(|(entry_index, _)| entry_index).collect();
        }
        if self.selected != NO_SELECTION && self.selected >= self.items.len() {
            self.selected = 0;
        }
        self.ensure_selected_in_view();
    }
}

#[cfg(test)]
#[path = "command_palette_list_tests.rs"]
mod command_palette_list_tests;
