//! Local selection gestures bound to the pane that received the press.
//!
//! A local left-button drag records a [`SelectionAnchor`] at press time: the
//! press pane and tab, the tab bar's activation count, the screen, eviction, and
//! size identity, and the absolute cell, all read from one parser snapshot.
//! Motion resolves against that pane's rendered cell grid, so a pointer over
//! another pane, a gap, or outside every pane clamps into the press pane instead
//! of reusing a foreign row or column. A press whose snapshot is contended, or
//! whose cell the held grid no longer has, installs no gesture. Ownership is
//! checked before any layout lookup, so a closed pane or a tab switch cancels
//! the drag even when no frame has drawn since, and any real resize of the press
//! pane's grid cancels it at the next move.

use sonicterm_gpu::core::{build_snapped_cell_x, pixel_to_local_col, PaneLayoutSnapshot};
use sonicterm_grid::grid::Grid;
use sonicterm_ui::{
    selection::{SelectMode, Selection},
    tabs::TabId,
};
use sonicterm_vt::vt::MouseTracking;
use std::time::Instant;

use super::prompt_click::PromptPress;
use super::{selection_gesture, WindowState, MULTI_CLICK_MS};

/// One successfully applied motion. The grid key includes both incarnation and content
/// sequence because edits outside a word can change its boundaries without moving the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DragMemo {
    key: (u64, u64),
    view_top: u64,
    cursor: (u64, u16),
    mode: SelectMode,
    selection: Selection,
}

/// Press-time identity of a local selection gesture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SelectionAnchor {
    last_drag: Option<DragMemo>,
    /// Pane that received the press.
    pane_id: u64,
    /// Tab that owned the press pane.
    tab_id: TabId,
    /// The tab bar's activation count at the press; any later tab switch changes it.
    tab_activation: u64,
    /// Whether the press landed on the alternate screen.
    on_alt_screen: bool,
    /// The grid's screen epoch at the press.
    screen_epoch: u64,
    /// The grid's size generation at the press; any real resize changes it.
    size_generation: u64,
    /// Rows evicted from history when `cell` was last measured.
    evicted: u64,
    /// Absolute scrollback row and column of the pressed cell.
    cell: (u64, u16),
}

impl SelectionAnchor {
    /// The pane that received the press.
    pub(super) fn pane_id(self) -> u64 {
        self.pane_id
    }

    /// The pressed cell's absolute row and column.
    pub(super) fn cell(self) -> (u64, u16) {
        self.cell
    }

    /// Whether the pressed cell is still at its press address in `grid`: the same screen, epoch,
    /// size and eviction count, with its row still retained.
    pub(super) fn unmoved(self, grid: &Grid) -> bool {
        self.rebase(grid) == Some(self)
    }

    /// Re-measure the anchored cell against `grid`, or `None` when its content is gone.
    ///
    /// A changed screen, screen epoch, or size generation, a backwards eviction
    /// count, and an evicted anchor row all cancel the gesture rather than guess
    /// a new cell. A resize can leave the pressed address valid while it names
    /// other output, so the size generation decides; addressability is a second guard.
    fn rebase(self, grid: &Grid) -> Option<Self> {
        if grid.is_alt() != self.on_alt_screen || grid.screen_epoch() != self.screen_epoch {
            // When: `is_alt` or `screen_epoch` changed, the anchored screen was replaced.
            return None;
        }
        if grid.size_generation() != self.size_generation {
            // When: `size_generation` moved, a resize remapped the pressed address.
            return None;
        }
        let evicted = grid.scrollback_evicted();
        // The alternate screen keeps no history, so its rows never shift.
        let delta = evicted.checked_sub(self.evicted)? * u64::from(!self.on_alt_screen);
        let row = self.cell.0.checked_sub(delta)?;
        if grid.row_at_abs(row).is_none() || self.cell.1 >= grid.cols {
            // When: `row_at_abs` finds no row or `cols` excludes the column, the cell is gone.
            return None;
        }
        Some(Self { evicted, cell: (row, self.cell.1), ..self })
    }
}

/// Anchor and initial selection for a press, from one parser snapshot.
///
/// `tab` is the owning tab and the tab bar's activation count at the press.
/// Returns `None` when `viewport_cell` is outside the held grid or resolves to
/// no retained row, as a layout drawn before a split resize can report.
fn capture_press(
    grid: &Grid,
    pane_id: u64,
    tab: (TabId, u64),
    view_top: u64,
    viewport_cell: (u16, u16),
    mode: SelectMode,
) -> Option<(SelectionAnchor, Selection)> {
    let (row, col) = viewport_cell;
    let abs_row = view_top + u64::from(row);
    if row >= grid.rows || col >= grid.cols || grid.row_at_abs(abs_row).is_none() {
        // When: `row`, `col`, or `abs_row` names a cell the held grid lacks, bind nothing.
        return None;
    }
    let anchor = SelectionAnchor {
        last_drag: None,
        pane_id,
        tab_id: tab.0,
        tab_activation: tab.1,
        on_alt_screen: grid.is_alt(),
        screen_epoch: grid.screen_epoch(),
        size_generation: grid.size_generation(),
        evicted: grid.scrollback_evicted(),
        cell: (abs_row, col),
    };
    let selection = match mode {
        SelectMode::Word => Selection::word_at(grid, abs_row, col),
        SelectMode::Line => Selection::line_at(grid, abs_row),
        SelectMode::Cell => Selection::new(abs_row, col),
    };
    let selection = selection.with_content_state(
        pane_id,
        grid.content_seq(),
        grid.is_alt(),
        grid.scrollback_evicted(),
    );
    Some((anchor, selection))
}

/// Selection from `anchor` to the absolute `cursor` cell at `mode` granularity.
///
/// Cell drags carry an exact content fingerprint; word and line drags recompute
/// their span from the grid, as the press-time helpers do.
fn drag_selection(
    grid: &Grid,
    anchor: SelectionAnchor,
    cursor: (u64, u16),
    mode: SelectMode,
) -> Selection {
    #[cfg(test)]
    selection_gesture_tests::REBUILDS.set(selection_gesture_tests::REBUILDS.get() + 1);
    let bind = |selection: Selection| {
        selection.with_content_state(
            anchor.pane_id,
            grid.content_seq(),
            grid.is_alt(),
            grid.scrollback_evicted(),
        )
    };
    match mode {
        SelectMode::Word => bind(Selection::word_drag(grid, anchor.cell, cursor)),
        SelectMode::Line => bind(Selection::line_drag(grid, anchor.cell.0, cursor.0)),
        SelectMode::Cell => bind(cell_span(anchor.cell, cursor)).with_content_fingerprint(grid),
    }
}

/// Cell-granularity span from `anchor` to `cursor`.
fn cell_span(anchor: (u64, u16), cursor: (u64, u16)) -> Selection {
    let mut selection = Selection::new(anchor.0, anchor.1);
    selection.extend(cursor.0, cursor.1);
    selection
}

/// Map a pointer to a text cell of the press pane, clamped to its addressable cells.
///
/// Columns use the renderer's own snapped edges and lookup, and rows the same
/// division the renderer uses, so a point inside the press pane resolves to the
/// cell the renderer draws there. A point over another pane, a gap, padding, or
/// outside every pane clamps to the pane's nearest text cell, so another pane's
/// row or column is never used.
fn press_pane_cell(layout: PaneLayoutSnapshot, pointer_x: f32, pointer_y: f32) -> (u16, u16) {
    let edges = build_snapped_cell_x(layout.origin_x_logical, layout.cell_w_logical, layout.cols);
    let left = edges.first().copied().unwrap_or(layout.origin_x_logical);
    let right = edges.last().copied().unwrap_or(left);
    let top = layout.origin_y_logical;
    let bottom = top + f32::from(layout.rows) * layout.cell_h_logical;
    // Half a raster pixel inside the far edges keeps the point in the last text cell.
    let pointer_x = pointer_x.max(left).min((right - 0.5).max(left));
    let pointer_y = pointer_y.max(top).min((bottom - 0.5).max(top));
    let last_col = layout.cols.saturating_sub(1);
    let col = pixel_to_local_col(pointer_x, &edges, layout.cols).unwrap_or(last_col).min(last_col);
    let row = ((pointer_y - top) / layout.cell_h_logical) as u16;
    (row.min(layout.rows.saturating_sub(1)), col)
}

impl WindowState {
    /// Admit one coherent local press before replacing its window's focus, selection, and gesture.
    pub(super) fn begin_local_selection(
        &mut self,
        pane_id: u64,
        viewport_cell: (u16, u16),
        click_count: u8,
    ) -> bool {
        let mode = match click_count {
            2 => SelectMode::Word,
            3 => SelectMode::Line,
            _ => SelectMode::Cell,
        };
        let Some((anchor, selection, prompt)) =
            self.capture_local_press(pane_id, viewport_cell, mode)
        else {
            // When: `capture_local_press` found no coherent in-grid press; bind no gesture.
            self.cancel_local_selection();
            return false;
        };
        // The admitted press replaces the prior pane's selection in one edit, without a separate clear.
        let focus_change = self.begin_pane_focus_change(pane_id);
        self.select_mode = mode;
        self.select_anchor = anchor.cell;
        self.set_selection(Some(selection));
        let (row, col) = viewport_cell;
        self.pointer_gesture = Some(PointerGesture {
            owner: PointerGestureOwner::Local,
            press_pane: pane_id,
            // A local gesture reports nothing, so its pixel is never read.
            last_cell: PointerCell { pane_id, row, col, pixel: (0, 0) },
            anchor: Some(anchor),
            prompt,
        });
        if let Some(change) = focus_change {
            self.finish_pointer_pane_focus_change(change);
        }
        true
    }

    /// Anchor, initial selection and, for a single click, the prompt under the press in
    /// `pane_id`, all from one snapshot.
    ///
    /// `None` when `pane_id` is not in the active tab, its parser is contended,
    /// or the pressed cell is outside its held grid.
    fn capture_local_press(
        &self,
        pane_id: u64,
        viewport_cell: (u16, u16),
        mode: SelectMode,
    ) -> Option<(SelectionAnchor, Selection, Option<PromptPress>)> {
        let tab = (self.tabs.active()?.id, self.tabs.activation());
        let tab_state = self.tab_states.get(self.tabs.active_index())?;
        if !tab_state.tree.contains_pane(pane_id)
            || tab_state.tree.zoomed_pane_id().is_some_and(|zoomed| zoomed != pane_id)
        {
            // When: pane_id is absent or zoom hides it, no visible press may change focus or selection.
            return None;
        }
        let pane = self.panes.get(&pane_id)?;
        let parser = pane.parser.try_lock()?;
        let grid = parser.grid();
        let view_top = pane.resolved_view_top(grid);
        let (anchor, selection) = capture_press(grid, pane_id, tab, view_top, viewport_cell, mode)?;
        // Only a single click can become a prompt click; word and line clicks select.
        let prompt = (mode == SelectMode::Cell)
            .then(|| PromptPress::latch(&parser, view_top, self.modifiers))
            .flatten();
        Some((anchor, selection, prompt))
    }

    /// Extend the local selection toward a pointer at physical pixels `pointer_x`, `pointer_y`.
    ///
    /// Ownership is checked before any layout lookup, so a gesture whose pane
    /// or tab has gone is cancelled even when no frame has drawn since. Motion
    /// then resolves against the press pane's rendered cell grid, clamping a
    /// pointer over another pane, a gap, or outside every pane into it.
    /// Returns whether the selection changed.
    pub(super) fn extend_local_selection(&mut self, pointer_x: f32, pointer_y: f32) -> bool {
        self.extend_local_selection_with(pointer_x, pointer_y, |window, pane_id| {
            window.renderer.as_ref()?.pane_layout(pane_id)
        })
    }

    /// Same as `extend_local_selection`, with the press pane's layout from `layout_of`.
    fn extend_local_selection_with(
        &mut self,
        pointer_x: f32,
        pointer_y: f32,
        layout_of: impl Fn(&Self, u64) -> Option<PaneLayoutSnapshot>,
    ) -> bool {
        let Some(anchor) = self.local_selection_anchor() else {
            // When: no `anchor` is recorded, only a coherent local press may start a drag.
            return false;
        };
        if !self.anchor_topology_holds(anchor) {
            // When: `anchor_topology_holds` fails, the press pane or its tab is gone or inactive.
            self.cancel_local_selection();
            return false;
        }
        let Some(layout) = layout_of(self, anchor.pane_id) else {
            // When: the press pane has no `layout` yet, skip this move until a frame records one.
            return false;
        };
        self.extend_local_selection_to_cell(press_pane_cell(layout, pointer_x, pointer_y))
    }

    /// Extend the local selection to `viewport_cell` of the press pane.
    ///
    /// The cell is clamped to the held grid, whose size can differ from a layout
    /// drawn before a resize. Cancels the gesture, keeping the current selection,
    /// when the press pane or its tab was removed, another tab was activated
    /// since the press, the screen changed, the grid was resized, or the anchored
    /// cell was evicted. Never retargets the active pane.
    pub(super) fn extend_local_selection_to_cell(&mut self, viewport_cell: (u16, u16)) -> bool {
        let Some(anchor) = self.local_selection_anchor() else {
            // When: no `anchor` is recorded, there is no press pane to extend.
            return false;
        };
        if !self.anchor_topology_holds(anchor) {
            // When: `anchor_topology_holds` fails, the press pane or its tab is gone or inactive.
            self.cancel_local_selection();
            return false;
        }
        let Some(pane) = self.panes.get(&anchor.pane_id) else {
            // When: the press `pane` is missing, the topology check already cancelled.
            return false;
        };
        let Some(parser) = pane.parser.try_lock() else {
            // When: `try_lock` finds the parser busy, skip this move and keep the gesture.
            return false;
        };
        let grid = parser.grid();
        let Some(rebased) = anchor.rebase(grid) else {
            // When: `rebase` finds the anchored content gone, cancel rather than guess a cell.
            drop(parser);
            self.cancel_local_selection();
            return false;
        };
        let row = viewport_cell.0.min(grid.rows.saturating_sub(1));
        let col = viewport_cell.1.min(grid.cols.saturating_sub(1));
        let view_top = pane.resolved_view_top(grid);
        let cursor = (view_top + u64::from(row), col);
        // A pointer that left the pressed cell makes the gesture a drag, never a prompt click.
        if cursor != rebased.cell {
            if let Some(gesture) = self.pointer_gesture.as_mut() {
                gesture.prompt = None;
            }
        }
        let replaces = match (self.select_mode, self.selection.as_ref()) {
            (_, None) => false,
            (SelectMode::Cell, Some(current)) => !current.anchored,
            (SelectMode::Word | SelectMode::Line, Some(_)) => true,
        };
        if !replaces {
            // When: `replaces` is false, the selection was cleared or an anchored one holds.
            return false;
        }
        let key = grid.selection_content_key();
        if rebased == anchor
            && self.select_anchor == rebased.cell
            && anchor.last_drag.is_some_and(|last| {
                key == Some(last.key)
                    && last.view_top == view_top
                    && last.cursor == cursor
                    && last.mode == self.select_mode
                    && last.selection.pane_id == Some(anchor.pane_id)
                    && last.selection.content_seq == grid.content_seq()
                    && self.selection == Some(last.selection)
            })
        {
            // When: last_drag still matches the live grid and committed highlight, no repaint is owed.
            return false;
        }
        let replacement = drag_selection(grid, rebased, cursor, self.select_mode);
        drop(parser);
        let last_drag = key.map(|key| DragMemo {
            key,
            view_top,
            cursor,
            mode: self.select_mode,
            selection: replacement,
        });
        // Motion within one word or line can refresh the drag memo without editing the range.
        if self.selection != Some(replacement) {
            self.set_selection(Some(replacement));
        }
        self.select_anchor = rebased.cell;
        if let Some(gesture) = self.pointer_gesture.as_mut() {
            gesture.anchor = Some(SelectionAnchor { last_drag, ..rebased });
        }
        true
    }

    /// The recorded anchor of a local gesture, if any.
    fn local_selection_anchor(&self) -> Option<SelectionAnchor> {
        self.pointer_gesture
            .filter(|gesture| gesture.owner == PointerGestureOwner::Local)
            .and_then(|gesture| gesture.anchor)
    }

    /// Whether the press pane is still a leaf of its press tab, with no tab switch since.
    pub(super) fn anchor_topology_holds(&self, anchor: SelectionAnchor) -> bool {
        let active_tab = self.tabs.active().map(|tab| tab.id);
        let tab = self.tab_states.get(self.tabs.active_index());
        active_tab == Some(anchor.tab_id)
            && self.tabs.activation() == anchor.tab_activation
            && self.panes.contains_key(&anchor.pane_id)
            && tab.is_some_and(|tab| tab.tree.contains_pane(anchor.pane_id))
    }

    /// Drop a local gesture so later motion cannot extend; the selection is kept.
    fn cancel_local_selection(&mut self) {
        let local =
            self.pointer_gesture.is_some_and(|gesture| gesture.owner == PointerGestureOwner::Local);
        if local {
            self.pointer_gesture = None;
        }
    }
}

/// Multi-click counter. Returns the new click count (1, 2, 3, then wraps
/// back to 1 after a triple). A click counts as a continuation when it
/// lands on the same cell within the multi-click interval; otherwise the
/// streak restarts at 1. Pure so it is unit-testable without a real
/// pointer event sequence.
pub fn next_click_count(prev: u8, same_cell: bool, within_interval: bool) -> u8 {
    if same_cell && within_interval && (1..3).contains(&prev) {
        prev + 1
    } else {
        // When: the press landed elsewhere, arrived after the gap, or `prev` already
        // reached a triple, so it opens a fresh streak rather than extending one.
        1
    }
}

/// Pane-local cell resolved from one renderer layout snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PointerCell {
    pub(super) pane_id: u64,
    pub(super) row: u16,
    pub(super) col: u16,
    /// The pointer's physical pixel from the pane's cell-area origin, which 1016 reports.
    pub(super) pixel: (i32, i32),
}

/// Owner chosen once when a left-button grid gesture begins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PointerGestureOwner {
    /// SonicTerm selection owns the gesture until release.
    Local,
    /// The terminal owns the gesture with its press-time protocol profile: tracking, format and
    /// whether the alternate screen was showing, all from one read of the pane's published modes.
    Terminal { tracking: MouseTracking, format: sonicterm_vt::vt::MouseFormat, is_alt: bool },
}

/// Left-button gesture retained independently by each terminal window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PointerGesture {
    pub(super) owner: PointerGestureOwner,
    pub(super) press_pane: u64,
    pub(super) last_cell: PointerCell,
    /// Press anchor of a local selection gesture, bound from its press snapshot; `None` before
    /// that and for terminal-owned gestures.
    pub(super) anchor: Option<selection_gesture::SelectionAnchor>,
    /// The prompt a local single click landed on, from the anchor's snapshot; cleared by a drag.
    pub(super) prompt: Option<PromptPress>,
}

impl WindowState {
    /// Record a left-press at grid cell `(row, col)` and return the
    /// resulting click count (1 = single, 2 = double, 3 = triple, then
    /// wraps back to 1). A press counts as a continuation of the previous
    /// streak when it lands on the *same* cell within
    /// [`MULTI_CLICK_MS`] of the previous press. Updates the
    /// `last_click_time` / `last_click_cell` / `click_count` fields in
    /// place. Pure counting logic lives in [`next_click_count`] so it can
    /// be unit-tested without a `WindowState`.
    pub fn register_click(&mut self, row: u16, col: u16) -> u8 {
        let now = Instant::now();
        let within_interval = self
            .last_click_time
            .map(|last_click| now.duration_since(last_click).as_millis() <= MULTI_CLICK_MS)
            .unwrap_or(false);
        let same_cell = self.last_click_cell == (row, col);
        let count = next_click_count(self.click_count, same_cell, within_interval);
        self.last_click_time = Some(now);
        self.last_click_cell = (row, col);
        self.click_count = count;
        count
    }

    /// Compute the selection for a multi-click `count` (1 = point, 2 =
    /// word, 3 = line) at grid `(row, col)` using THIS window's active
    /// pane grid. Locks that pane's parser only long enough to read the
    /// grid and build the (Copy) `Selection`, then drops it — so the
    /// caller never holds a grid lock across the selection assignment /
    /// redraw (CLAUDE.md §4). Falls back to a point selection when there
    /// is no active pane or the parser is busy. A local press binds through
    /// `begin_local_selection` instead, which fails closed on a busy parser.
    /// Convert a VIEWPORT row (0 = top visible row, from `pixel_to_cell`) to
    /// a scrollback-ABSOLUTE row for THIS window's active pane, so a
    /// `Selection` tracks the same TEXT as the viewport scrolls. Same
    /// `try_lock`-then-drop discipline as [`Self::multi_click_selection`]
    /// (CLAUDE.md §4). Returns `None` when the pane is missing or the parser
    /// is busy; a caller must then bind nothing rather than treat the
    /// viewport row as absolute.
    pub fn viewport_row_selection_state(
        &self,
        viewport_row: u16,
    ) -> Option<(u64, u64, u64, bool, u64)> {
        let pane_id =
            self.tab_states.get(self.tabs.active_index()).map(|tab_state| tab_state.active_pane)?;
        let pane = self.panes.get(&pane_id)?;
        let guard = pane.parser.try_lock()?;
        let grid = guard.grid();
        let view_top = pane.resolved_view_top(grid);
        let state = (
            view_top + viewport_row as u64,
            pane_id,
            grid.content_seq(),
            grid.is_alt(),
            grid.scrollback_evicted(),
        );
        drop(guard);
        Some(state)
    }

    /// Absolute scrollback row under a viewport row of the active pane.
    ///
    /// Selections are anchored in absolute coordinates so they survive the
    /// viewport scrolling underneath them. `None` once the pane or its grid is
    /// unavailable.
    pub fn viewport_row_to_abs(&self, viewport_row: u16) -> Option<u64> {
        self.viewport_row_selection_state(viewport_row).map(|state| state.0)
    }

    /// Selection produced by a click streak: word at two, line at three.
    ///
    /// The result carries the grid's content state, so a later paste can tell
    /// whether the text it covers still stands. Any pane or lock failure
    /// degrades to a bare caret selection rather than a stale range.
    pub fn multi_click_selection(&self, count: u8, abs_row: u64, col: u16) -> Selection {
        let Some(pane_id) =
            self.tab_states.get(self.tabs.active_index()).map(|tab_state| tab_state.active_pane)
        else {
            // When: no `tab_states` entry backs the active index, so there is no
            // pane whose grid could widen the click into a word or line.
            return Selection::new(abs_row, col);
        };
        let Some(pane) = self.panes.get(&pane_id) else {
            // When: `pane_id` no longer resolves in `panes`, so the grid it named
            // is gone and only the caret position stays meaningful.
            return Selection::new(abs_row, col);
        };
        let Some(guard) = pane.parser.try_lock() else {
            // When: `try_lock` finds the parser busy with PTY output; yield rather
            // than block the input path, keeping the click a plain caret.
            return Selection::new(abs_row, col);
        };
        let grid = guard.grid();
        let sel = match count {
            2 => Selection::word_at(grid, abs_row, col),
            3 => Selection::line_at(grid, abs_row),
            _ => Selection::new(abs_row, col),
        }
        .with_content_state(
            pane_id,
            grid.content_seq(),
            grid.is_alt(),
            grid.scrollback_evicted(),
        );
        drop(guard);
        sel
    }

    /// Cell-mode drag for this window's active pane with an exact content fingerprint.
    pub fn cell_drag_selection(
        &self,
        anchor: (u64, u16),
        cursor_viewport_row: u16,
        col: u16,
    ) -> Option<Selection> {
        let pane_id =
            self.tab_states.get(self.tabs.active_index()).map(|tab_state| tab_state.active_pane)?;
        let pane = self.panes.get(&pane_id)?;
        let guard = pane.parser.try_lock()?;
        let grid = guard.grid();
        let view_top = pane.resolved_view_top(grid);
        let cursor_abs = view_top + u64::from(cursor_viewport_row);
        let mut selection = Selection::new(anchor.0, anchor.1);
        selection.extend(cursor_abs, col);
        let selection = selection
            .with_content_state(
                pane_id,
                grid.content_seq(),
                grid.is_alt(),
                grid.scrollback_evicted(),
            )
            .with_content_fingerprint(grid);
        drop(guard);
        Some(selection)
    }

    /// Word-mode drag for THIS window's active pane: union of the word at the
    /// scrollback-ABSOLUTE `anchor` cell and the word at the cursor cell.
    /// `cursor_viewport_row` is converted to an absolute row inside the same
    /// lock. Returns `None` when there is no active pane or the parser is
    /// busy, so the child-window mouse path SKIPS the move rather than
    /// shrinking an anchored word/line selection. Same `try_lock`-then-drop
    /// discipline as [`Self::multi_click_selection`] (CLAUDE.md §4).
    pub fn word_drag_selection(
        &self,
        anchor: (u64, u16),
        cursor_viewport_row: u16,
        col: u16,
    ) -> Option<Selection> {
        let pane_id =
            self.tab_states.get(self.tabs.active_index()).map(|tab_state| tab_state.active_pane)?;
        let pane = self.panes.get(&pane_id)?;
        let guard = pane.parser.try_lock()?;
        let grid = guard.grid();
        let view_top = pane.resolved_view_top(grid);
        let cursor_abs = view_top + cursor_viewport_row as u64;
        let sel = Selection::word_drag(grid, anchor, (cursor_abs, col)).with_content_state(
            pane_id,
            grid.content_seq(),
            grid.is_alt(),
            grid.scrollback_evicted(),
        );
        drop(guard);
        Some(sel)
    }

    /// Line-mode drag for THIS window's active pane: whole rows from the
    /// scrollback-ABSOLUTE `anchor_row` to the cursor row inclusive.
    /// `cursor_viewport_row` is converted to an absolute row inside the lock.
    /// Returns `None` when the pane is missing or the parser is busy (see
    /// [`Self::word_drag_selection`]).
    pub fn line_drag_selection(
        &self,
        anchor_row: u64,
        cursor_viewport_row: u16,
    ) -> Option<Selection> {
        let pane_id =
            self.tab_states.get(self.tabs.active_index()).map(|tab_state| tab_state.active_pane)?;
        let pane = self.panes.get(&pane_id)?;
        let guard = pane.parser.try_lock()?;
        let grid = guard.grid();
        let view_top = pane.resolved_view_top(grid);
        let cursor_abs = view_top + cursor_viewport_row as u64;
        let sel = Selection::line_drag(grid, anchor_row, cursor_abs).with_content_state(
            pane_id,
            grid.content_seq(),
            grid.is_alt(),
            grid.scrollback_evicted(),
        );
        drop(guard);
        Some(sel)
    }
}

#[cfg(test)]
#[path = "selection_gesture_tests.rs"]
mod selection_gesture_tests;

#[cfg(test)]
#[path = "selection_gesture_click_count_tests.rs"]
mod click_count_tests;
