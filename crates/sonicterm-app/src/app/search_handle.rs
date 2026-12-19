//! Extracted from `app/mod.rs` from the monolithic app module.
//! `App`'s referenced fields are `pub(super)`; this submodule lives in
//! the same `app` module tree, so direct field access works.

#![allow(unused_imports)]

use std::collections::HashMap;
use std::sync::{atomic::Ordering, Arc};
use std::time::{Duration, Instant};

use anyhow::Context;
use parking_lot::Mutex;
use sonicterm_cfg::config::Config;
use sonicterm_cfg::keymap::{Action, Direction, Keymap, ScrollAction};
use sonicterm_cfg::theme::Theme;
use sonicterm_grid::grid::Grid;
use sonicterm_io::pty::PtyHandle;
use sonicterm_ui::pane::PaneTree;
use sonicterm_ui::search::SearchState;
use sonicterm_ui::selection::Selection;
use sonicterm_ui::tabbar_view::{TabBarLayout, TabHit};
use sonicterm_ui::tabs::{Tab, TabBar};
use sonicterm_vt::vt::{Parser, VtEvent};
use winit::{
    event::{ElementState, Ime, KeyEvent, MouseButton, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoopProxy},
    keyboard::{Key, ModifiersState, NamedKey},
    window::{CursorIcon, Window, WindowAttributes, WindowId},
};

use super::frame_counters::{search_lock_parser, SearchStage};
use super::{
    key_encoding::{encode_key, encode_logical, key_event_to_string, key_name},
    next_pane_id, pick_prompt_target, resize_all_panes, shell_quote_posix,
    viewport_anchor::ViewportBaseline,
    with_integrated_titlebar, wrap_paste, App, PaneState, TabState, UserEvent, WindowState,
};

impl WindowState {
    /// Stage the finished edit after releasing its guard. An idle local pane has no worker
    /// wake to service it; live producers keep sole custody of their pending replacement.
    pub(super) fn stage_search_overlay(&mut self, pane_id: u64, counts_selection: bool) {
        if self.hidden || self.redraw.native_occluded || self.redraw.backend_occluded {
            // When: a hidden window must not service a local capture before demand withdrawal.
            return;
        }
        self.request_active_overlay(self.redraw.selection_epoch, counts_selection);
        if let Some(pane) = self.panes.get_mut(&pane_id).filter(|pane| {
            // Only a changed overlay revokes the commit. A detached pane has no demand.
            !pane.view_producer.is_empty()
                && pane.display_view().is_none()
                && pane.publication.requested_view().is_some()
        }) {
            pane.adopt_display_view();
        }
    }
}

impl App {
    /// Apply committed text to the source window's search without changing its viewed rows.
    pub(super) fn search_handle_ime_commit(&mut self, win_id: WindowId, text: &str) -> bool {
        self.dispatch_search_edit(win_id, |search, grid, view_top| {
            search.input_str(text, grid);
            anchor_unfocused_search(search, view_top);
            (true, true, None)
        })
    }

    /// Apply a selection-only field command to the source window's search without rescanning.
    ///
    /// Select-all and Shift navigation change only the caret and anchor, so the
    /// focused match, requested scroll, and viewport stay as they were and no
    /// grid lock is taken; a missing active pane still consumes the command.
    pub(super) fn search_apply_selection_command(
        &mut self,
        win_id: WindowId,
        command: super::field_input::FieldCommand,
    ) -> bool {
        use super::field_input::FieldCommand;
        let Some(window) = self.registry.windows.get_mut(&win_id) else {
            // When: win_id is gone, search selection cannot select another window.
            return false;
        };
        let tab_index = window.tabs.active_index();
        let Some(search) = window.tab_states.get_mut(tab_index).and_then(|tab| tab.search.as_mut())
        else {
            // When: the active tab has no search, the command belongs to another input owner.
            return false;
        };
        match command {
            FieldCommand::SelectAll => search.select_all(),
            FieldCommand::Extend(edit) if edit.is_navigation() => {
                // Navigation never changes text, so a scratch copy yields the boundary without a rescan.
                let mut query = search.query.clone();
                let target =
                    sonicterm_ui::text_edit::apply_edit(&mut query, search.cursor(), edit).cursor;
                search.extend_to(target);
            }
            FieldCommand::Edit(_) | FieldCommand::Extend(_) => {
                // When: command can change text, the caller's normal edit path owns the rescan.
                return false;
            }
        }
        window.request_window_redraw();
        true
    }

    /// Apply a search keystroke only to the named window's active tab and viewport.
    pub(super) fn search_handle_key(
        &mut self,
        win_id: WindowId,
        event: &KeyEvent,
        mods: ModifiersState,
    ) -> bool {
        self.search_handle_key_parts(
            win_id,
            &event.logical_key,
            mods,
            super::text_edit::search_text_edit_for_event(event, mods),
            super::text_edit::printable_event_text(event, mods),
        )
    }

    /// Apply resolved search input without requiring a platform-owned native event object.
    pub(super) fn search_handle_key_parts(
        &mut self,
        win_id: WindowId,
        key: &Key,
        mods: ModifiersState,
        edit: Option<sonicterm_ui::text_edit::TextEdit>,
        text: Option<&str>,
    ) -> bool {
        self.dispatch_search_edit(win_id, |search, grid, view_top| {
            apply_search_key(search, grid, key, mods, edit, text, view_top)
        })
    }

    /// Prepare the old query, then apply input under the same guard; only navigation may move the viewport.
    fn dispatch_search_edit(
        &mut self,
        win_id: WindowId,
        apply: impl FnOnce(&mut SearchState, &Grid, u64) -> (bool, bool, Option<Option<u64>>),
    ) -> bool {
        let started = self.frame_clock_start();
        let counts_selection = self.counts_selection();
        let Some(window) = self.registry.windows.get_mut(&win_id) else {
            // When: win_id is gone, search input cannot select another window.
            return false;
        };
        let tab_index = window.tabs.active_index();
        let Some(tab) = window.tab_states.get_mut(tab_index) else {
            // When: tab_states has no active entry, there is no search owner.
            return false;
        };
        let Some(search) = tab.search.as_mut() else {
            // When: search is absent, the key belongs to another input owner.
            return false;
        };
        let pane_id = tab.active_pane;
        let Some(pane) = window.panes.get(&pane_id) else {
            // When: pane_id is missing, retain the open search rather than losing its query.
            return false;
        };
        let mut counters = self.frame_counters.as_mut().map(|app| &mut app.search);
        let mut lock_times = None;
        let guard = search_lock_parser(&pane.parser, counters.as_ref().map(|_| &mut lock_times));
        let grid = guard.grid();
        let view_top = pane.resolved_view_top(grid);
        let refreshed = prepare_measured(
            search,
            pane_id,
            grid,
            view_top,
            counters.as_deref_mut().map(|site| &mut site.edit_prepare),
        );
        // A refresh of the previous query is not an edit. Observe matcher identity only across
        // input application, even when instrumentation is off and SearchStage skips its snapshots.
        #[cfg(target_os = "macos")]
        let previous_builds = search.work().matcher_builds;
        // The measurement's `edited` flag is off without counters. Query identity also changes
        // on a same-text replacement, unlike matcher build counts.
        let previous_query = search.query_epoch();
        let ((handled, keep_search, requested_view_top), edited) = SearchStage::measure(
            counters.as_deref_mut().map(|site| &mut site.edit_apply),
            search,
            |search| apply(search, grid, view_top),
        );
        let viewport_change = requested_view_top.map(|target| (ViewportBaseline::of(grid), target));
        drop(guard);
        let released = started.map(|_| Instant::now());
        #[cfg(target_os = "macos")]
        {
            window.redraw.search_edit = (keep_search
                && previous_builds != search.work().matcher_builds
                && window.redraw.input_pending()
                && !self.software_render_degrade)
                .then(|| (pane_id, window.tabs.activation()));
        }
        let demand_changed = !keep_search || previous_query != search.query_epoch();
        if !keep_search {
            // Closing the field discards any unpresented edit.
            tab.search = None;
            if started.is_some() {
                tab.pending_search_edit = None;
            }
        } else if let Some(started) = started.filter(|_| edited) {
            // When: edited is true and started exists, only this latest query can reach the renderer.
            tab.pending_search_edit = Some((pane_id, started));
        }
        if let Some((at, view_top)) = viewport_change {
            if let Some(pane) = window.panes.get_mut(&pane_id) {
                pane.set_viewport_top_at(at, view_top);
            }
            // The search hash and viewport identity both invalidate an otherwise clean frame.
        }
        // Viewport-only navigation carries the existing overlay through set_viewport_top_at.
        // Caret motion must not consume a replacement awaiting its worker notification.
        if demand_changed {
            window.stage_search_overlay(pane_id, counts_selection);
        }
        window.request_window_redraw();
        if let (Some(site), Some(started), Some(lock_times), Some(released)) =
            (counters, started, lock_times, released)
        {
            site.finish_dispatch(started, lock_times, released, edited, refreshed);
        }
        handled
    }
}

/// Account only for work inside the already-acquired parser guard, including a zero-work cache check.
pub(super) fn prepare_measured(
    search: &mut SearchState,
    pane_id: u64,
    grid: &Grid,
    view_top: u64,
    mut stage: Option<&mut SearchStage>,
) -> bool {
    let (refreshed, _) = SearchStage::measure(stage.as_deref_mut(), search, |search| {
        prepare_search(search, pane_id, grid, view_top)
    });
    if let Some(stage) = stage {
        stage.refreshes += u64::from(refreshed);
    }
    refreshed
}

fn prepare_search(
    search: &mut sonicterm_ui::search::SearchState,
    pane_id: u64,
    grid: &Grid,
    view_top: u64,
) -> bool {
    search.bind_pane(pane_id);
    let refreshed = search.maybe_refresh_for_revision(grid);
    anchor_unfocused_search(search, view_top);
    refreshed
}

fn anchor_unfocused_search(search: &mut sonicterm_ui::search::SearchState, view_top: u64) {
    if search.current.is_none() {
        // Query edits and identity changes refocus from the viewed rows without moving them.
        search.anchor_to_viewport(view_top);
    }
}

fn search_row_visible(row: u32, view_top: u64, rows: u16) -> bool {
    (view_top..view_top.saturating_add(u64::from(rows))).contains(&u64::from(row))
}

fn navigate_search(
    search: &mut sonicterm_ui::search::SearchState,
    view_top: u64,
    rows: u16,
    backwards: bool,
) {
    anchor_unfocused_search(search, view_top);
    if let Some(current) = search.current_match() {
        // When: current exists, first check visibility to avoid skipping an unseen query result.
        if !search_row_visible(current.row, view_top, rows) {
            // When: current is offscreen, reveal it before advancing so the initial result cannot be skipped.
            search.requested_scroll_row = Some(current.row);
            return;
        }
    }
    if backwards {
        search.prev();
    } else {
        // When: backwards is false, follow document order and let next wrap at the end.
        search.next();
    }
}

fn take_search_scroll(
    search: &mut sonicterm_ui::search::SearchState,
    grid: &Grid,
    view_top: u64,
) -> Option<Option<u64>> {
    let row = search.requested_scroll_row.take()?;
    (!search_row_visible(row, view_top, grid.rows)).then(|| centered_search_view_top(grid, row))
}

fn centered_search_view_top(grid: &Grid, row: u32) -> Option<u64> {
    let live_top = grid.scrollback_len() as u64;
    let half = u64::from(grid.rows) / 2;
    let desired = u64::from(row).saturating_sub(half).min(live_top);
    (desired < live_top).then_some(desired)
}

/// Return (handled, keep_search, viewport update); an inner None restores live output.
fn apply_search_key(
    search: &mut sonicterm_ui::search::SearchState,
    grid: &Grid,
    key: &Key,
    mods: ModifiersState,
    edit: Option<sonicterm_ui::text_edit::TextEdit>,
    text: Option<&str>,
    view_top: u64,
) -> (bool, bool, Option<Option<u64>>) {
    let (handled, keep_search) = if let Some(edit) = edit {
        search.apply_text_edit(edit, grid);
        (true, true)
    } else {
        // When: edit is None, interpret logical_key as search navigation or text input.
        match key {
            Key::Named(NamedKey::Escape) => (true, false),
            Key::Named(NamedKey::Enter) => {
                navigate_search(search, view_top, grid.rows, mods.shift_key());
                (true, true)
            }
            Key::Named(NamedKey::ArrowDown) => {
                navigate_search(search, view_top, grid.rows, false);
                (true, true)
            }
            Key::Named(NamedKey::ArrowUp) => {
                navigate_search(search, view_top, grid.rows, true);
                (true, true)
            }
            Key::Named(NamedKey::Backspace)
                if !mods.intersects(
                    ModifiersState::CONTROL | ModifiersState::ALT | ModifiersState::SUPER,
                ) =>
            {
                search.backspace(grid);
                (true, true)
            }
            Key::Named(NamedKey::Space) => {
                if let Some(text) = text {
                    search.input_key_text(text, grid);
                }
                (true, true)
            }
            Key::Character(character) => {
                let mut consumed = false;
                if mods.super_key() {
                    match character.as_ref() {
                        "i" | "I" => {
                            search.toggle_case_sensitive(grid);
                            consumed = true;
                        }
                        "r" | "R" => {
                            search.toggle_regex(grid);
                            consumed = true;
                        }
                        "g" | "G" => {
                            navigate_search(search, view_top, grid.rows, mods.shift_key());
                            consumed = true;
                        }
                        _ => {
                            // When: character is not i, r, or g, leave the command modifier key unconsumed.
                        }
                    }
                }
                if !consumed {
                    search.input_key_text(text.unwrap_or_default(), grid);
                }
                (true, true)
            }
            _ =>
            // Unmatched logical keys remain available to another input route.
            {
                (false, true)
            }
        }
    };
    anchor_unfocused_search(search, view_top);
    let requested_view_top = if handled && keep_search {
        take_search_scroll(search, grid, view_top)
    } else {
        // When: handled or keep_search is false, request no search-driven viewport change.
        None
    };
    (handled, keep_search, requested_view_top)
}

#[cfg(test)]
#[path = "search_handle_tests.rs"]
mod search_handle_tests;

#[cfg(test)]
#[path = "search_handle_scratch_tests.rs"]
mod search_handle_scratch_tests;
