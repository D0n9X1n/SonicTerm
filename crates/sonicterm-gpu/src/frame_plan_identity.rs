//! Frame identity comparison and exact changed-field classification.

use super::*;

impl ChangeClass {
    /// True when any narrow class, but not necessarily `full`, is set.
    pub(crate) fn any_class(self) -> bool {
        self.tab_band
            || self.status_band
            || self.cursor
            || self.preedit
            || self.focus
            || self.selection
            || self.scrollbar
            || self.scroll
    }
}

impl WindowIdentity {
    /// Classify every field that differs from `previous`.
    ///
    /// Both identities are destructured without a rest pattern, so a new field fails to compile
    /// here until it is given a class. `hovered_url_cells` has its own row path in the planner.
    pub(crate) fn classify(&self, previous: &Self) -> ChangeClass {
        let Self {
            selection,
            copy_mode,
            quick_select_hint_count,
            cursor_visible,
            tab,
            search_hash,
            palette_hash,
            ime_hash,
            notification_hash,
            width,
            height,
            tab_hash,
            status_hash,
            viewport_top_abs,
            cursor_shape,
            cursor_blink_off,
            window_focused,
            pane_focus_flash_bucket,
            hover_tab,
            close_icon,
            close_override,
            broadcast_participants_hash,
            inline_media_hash,
            pane_colors,
            hovered_url_cells: _,
            process_privileged,
            subpixel_aa,
            background,
            style_rev,
            device_generation,
            renderer_hash,
            overlay_active,
            preedit,
            cursor_cell,
            cursor_glide,
        } = self;
        let Self {
            selection: previous_selection,
            copy_mode: previous_copy_mode,
            quick_select_hint_count: previous_quick_select_hint_count,
            cursor_visible: previous_cursor_visible,
            tab: previous_tab,
            search_hash: previous_search_hash,
            palette_hash: previous_palette_hash,
            ime_hash: previous_ime_hash,
            notification_hash: previous_notification_hash,
            width: previous_width,
            height: previous_height,
            tab_hash: previous_tab_hash,
            status_hash: previous_status_hash,
            viewport_top_abs: previous_viewport_top_abs,
            cursor_shape: previous_cursor_shape,
            cursor_blink_off: previous_cursor_blink_off,
            window_focused: previous_window_focused,
            pane_focus_flash_bucket: previous_pane_focus_flash_bucket,
            hover_tab: previous_hover_tab,
            close_icon: previous_close_icon,
            close_override: previous_close_override,
            broadcast_participants_hash: previous_broadcast_participants_hash,
            inline_media_hash: previous_inline_media_hash,
            pane_colors: previous_pane_colors,
            hovered_url_cells: _,
            process_privileged: previous_process_privileged,
            subpixel_aa: previous_subpixel_aa,
            background: previous_background,
            style_rev: previous_style_rev,
            device_generation: previous_device_generation,
            renderer_hash: previous_renderer_hash,
            overlay_active: previous_overlay_active,
            preedit: previous_preedit,
            cursor_cell: previous_cursor_cell,
            cursor_glide: previous_cursor_glide,
        } = previous;
        let overlay_changed = ime_hash != previous_ime_hash
            || overlay_active != previous_overlay_active
            || preedit != previous_preedit;
        let only_preedit = (preedit.is_some() || previous_preedit.is_some())
            && *overlay_active == preedit.is_some()
            && *previous_overlay_active == previous_preedit.is_some();
        ChangeClass {
            full: (overlay_changed && !only_preedit)
                || copy_mode != previous_copy_mode
                || quick_select_hint_count != previous_quick_select_hint_count
                || tab != previous_tab
                || search_hash != previous_search_hash
                || palette_hash != previous_palette_hash
                || notification_hash != previous_notification_hash
                || width != previous_width
                || height != previous_height
                || viewport_top_abs != previous_viewport_top_abs
                || pane_focus_flash_bucket != previous_pane_focus_flash_bucket
                || broadcast_participants_hash != previous_broadcast_participants_hash
                || inline_media_hash != previous_inline_media_hash
                || pane_colors != previous_pane_colors
                || subpixel_aa != previous_subpixel_aa
                || background != previous_background
                || style_rev != previous_style_rev
                || device_generation != previous_device_generation
                || renderer_hash != previous_renderer_hash,
            tab_band: tab_hash != previous_tab_hash
                || hover_tab != previous_hover_tab
                || close_icon != previous_close_icon
                || close_override != previous_close_override
                || process_privileged != previous_process_privileged,
            status_band: status_hash != previous_status_hash,
            cursor: cursor_visible != previous_cursor_visible
                || cursor_shape != previous_cursor_shape
                || cursor_blink_off != previous_cursor_blink_off
                || cursor_cell != previous_cursor_cell
                || cursor_glide != previous_cursor_glide,
            preedit: overlay_changed && only_preedit,
            focus: window_focused != previous_window_focused,
            selection: selection != previous_selection,
            scrollbar: false,
            scroll: false,
        }
    }
}

impl PaneIdentity {
    /// Classify every field that differs from `previous`. Revision and dirty generation are dirt,
    /// damaged through the plan's dirty slots, so they set no class. History that only advanced
    /// under a view following live output is `scroll`; any other move of the history or view is
    /// `full`.
    pub(crate) fn classify(&self, previous: &Self) -> ChangeClass {
        let Self {
            id,
            grid_identity,
            screen_epoch,
            size_generation,
            scrollback_evicted,
            revision: _,
            dirty_generation: _,
            rect,
            cols,
            rows,
            scrollback_len,
            viewport_top_abs,
            view_top_abs,
            is_active,
            is_alt,
            scrollbar_bucket,
        } = self;
        let Self {
            id: previous_id,
            grid_identity: previous_grid_identity,
            screen_epoch: previous_screen_epoch,
            size_generation: previous_size_generation,
            scrollback_evicted: previous_scrollback_evicted,
            revision: _,
            dirty_generation: _,
            rect: previous_rect,
            cols: previous_cols,
            rows: previous_rows,
            scrollback_len: previous_scrollback_len,
            viewport_top_abs: previous_viewport_top_abs,
            view_top_abs: previous_view_top_abs,
            is_active: previous_is_active,
            is_alt: previous_is_alt,
            scrollbar_bucket: previous_scrollbar_bucket,
        } = previous;
        let moved = scrollback_evicted != previous_scrollback_evicted
            || scrollback_len != previous_scrollback_len
            || view_top_abs != previous_view_top_abs;
        let live = |view: &Option<u64>, top: &u64, len: &u64| view.is_none() && top == len;
        // Lines ever scrolled into history. A trim or a clear moves rows from `len` to `evicted` and
        // keeps the sum, which repainting the pane alone covers; a rebuilt history can lower it.
        let advanced = !is_alt
            && scrollback_evicted >= previous_scrollback_evicted
            && scrollback_evicted.saturating_add(*scrollback_len)
                >= previous_scrollback_evicted.saturating_add(*previous_scrollback_len);
        let scroll = moved
            && advanced
            && live(viewport_top_abs, view_top_abs, scrollback_len)
            && live(previous_viewport_top_abs, previous_view_top_abs, previous_scrollback_len);
        ChangeClass {
            full: (moved && !scroll)
                || id != previous_id
                || grid_identity != previous_grid_identity
                || screen_epoch != previous_screen_epoch
                || size_generation != previous_size_generation
                || rect != previous_rect
                || cols != previous_cols
                || rows != previous_rows
                || viewport_top_abs != previous_viewport_top_abs
                || is_active != previous_is_active
                || is_alt != previous_is_alt,
            scrollbar: scrollbar_bucket != previous_scrollbar_bucket,
            scroll,
            tab_band: false,
            status_band: false,
            cursor: false,
            preedit: false,
            focus: false,
            selection: false,
        }
    }
}

/// Classify a changed key against the previous one: window fields, frame-wide policy and every
/// pane pair. While an overlay without known bounds is active on either side, any change to the key
/// is `full`: overlays draw over everything in batch order, so even a revision, dirty-generation or
/// hover change can move overlay pixels.
pub(super) fn classify_frame(previous: &FrameKey, key: &FrameKey) -> ChangeClass {
    let mut change = key.window.classify(&previous.window);
    if previous.metrics != key.metrics
        || previous.padding != key.padding
        || previous.degraded != key.degraded
        || previous.scrollbar_mode != key.scrollbar_mode
        || previous.panes.len() != key.panes.len()
    {
        change.full = true;
    }
    for (before, after) in previous.panes.iter().zip(&key.panes) {
        let pane_change = after.classify(before);
        change.full |= pane_change.full;
        change.scrollbar |= pane_change.scrollbar;
        change.scroll |= pane_change.scroll;
    }
    if previous != key && (previous.overlay_unbounded() || key.overlay_unbounded()) {
        // Where either key's overlay draws is unknown, so the whole surface repaints.
        change.full = true;
    }
    change
}

impl FrameKey {
    /// Whether an overlay is drawn whose pixels the planner cannot bound. The degraded path keeps
    /// where composed text drew; every other overlay, and any on the hardware path, is unbounded.
    pub(crate) fn overlay_unbounded(&self) -> bool {
        self.window.overlay_active && !(self.degraded && self.window.preedit.is_some())
    }

    /// The key without its dirt fields, each pane's revision and dirty generation, which only say
    /// that rows changed. The completeness certificate compares scenes with it: a partial frame of the
    /// same scene adds its missing characters, and any other field change is a new scene.
    pub(crate) fn scene(&self) -> FrameScene {
        let Self { window, panes, metrics, padding, scrollbar_mode, degraded } = self;
        FrameScene {
            window: window.clone(),
            panes: panes
                .iter()
                .map(|pane| PaneIdentity { revision: 0, dirty_generation: 0, ..*pane })
                .collect(),
            metrics: *metrics,
            padding: *padding,
            scrollbar_mode: *scrollbar_mode,
            degraded: *degraded,
        }
    }
}

#[cfg(test)]
#[path = "frame_plan_identity_tests.rs"]
mod frame_plan_identity_tests;
