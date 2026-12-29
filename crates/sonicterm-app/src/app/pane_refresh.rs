//! Pane geometry refresh: rectangles, resizing, dirty marking, selection invalidation,
//! IME cursor placement, and parser theme colors.

use super::*;

/// Seed a freshly-created parser with the active theme's query-reply colours:
/// default fg/bg/cursor (OSC 10/11/12 `?`) AND the full 16-colour ANSI palette
/// (OSC 4 `?`). Every pane-spawn site calls this one function, so the OSC 4
/// palette wiring cannot be added to one path and forgotten on another. Every colour
/// is seeded as the renderer draws it, through the one shared theme parse.
pub fn seed_parser_theme_colors(parser: &mut sonicterm_vt::vt::Parser, theme: &Theme) {
    // The creation seed records the pane's starting theme; it never reports a change.
    let _ = reseed_parser_theme_colors(parser, theme);
}

/// Seed `parser` with `theme` as [`seed_parser_theme_colors`] does, and return the color-scheme
/// report the program asked for with DEC mode 2031 when a readable color or the scheme changed
/// since the last seed. The caller writes it to the pane after releasing the parser lock.
#[must_use]
pub(super) fn reseed_parser_theme_colors(
    parser: &mut sonicterm_vt::vt::Parser,
    theme: &Theme,
) -> Option<Vec<u8>> {
    parser.set_theme_color_scheme(match theme.appearance {
        sonicterm_cfg::theme::Appearance::Dark => sonicterm_types::ColorScheme::Dark,
        sonicterm_cfg::theme::Appearance::Light => sonicterm_types::ColorScheme::Light,
    });
    // Every slot is seeded with the color the renderer draws for it, read by the renderer's own
    // parse: a pair that is not hex reads 0 and a value that does not parse reads black. The
    // parser's default then equals the drawn color, which its override generation compares
    // against, and a reply or the mode 2031 fingerprint never keeps the previous theme's color.
    let drawn = |hex: &sonicterm_cfg::theme::Hex| sonicterm_types::theme_hex_rgb(&hex.0);
    let (red, green, blue) = drawn(&theme.colors.foreground);
    parser.set_theme_fg(red, green, blue);
    let (red, green, blue) = drawn(&theme.colors.background);
    parser.set_theme_bg(red, green, blue);
    let (red, green, blue) = drawn(&theme.colors.cursor);
    parser.set_theme_cursor(red, green, blue);
    // OSC 17, OSC 19 and the OSC 21 `cursor_text` key answer these while a program set none.
    let (red, green, blue) = drawn(&theme.colors.selection_bg);
    parser.set_theme_selection_bg(red, green, blue);
    let (red, green, blue) = drawn(&theme.colors.selection_fg);
    parser.set_theme_selection_fg(red, green, blue);
    let (red, green, blue) = drawn(&theme.colors.cursor_text);
    parser.set_theme_cursor_text(red, green, blue);
    // OSC 4 palette: indices 0..=7 from `ansi.*`, 8..=15 from `bright.*`,
    // in the standard xterm slot order.
    let normal = [
        &theme.colors.ansi.black,
        &theme.colors.ansi.red,
        &theme.colors.ansi.green,
        &theme.colors.ansi.yellow,
        &theme.colors.ansi.blue,
        &theme.colors.ansi.magenta,
        &theme.colors.ansi.cyan,
        &theme.colors.ansi.white,
    ];
    let bright = [
        &theme.colors.bright.black,
        &theme.colors.bright.red,
        &theme.colors.bright.green,
        &theme.colors.bright.yellow,
        &theme.colors.bright.blue,
        &theme.colors.bright.magenta,
        &theme.colors.bright.cyan,
        &theme.colors.bright.white,
    ];
    for (palette_index, hex) in normal.iter().chain(bright.iter()).enumerate() {
        let (red, green, blue) = drawn(hex);
        parser.set_theme_palette_color(palette_index as u8, red, green, blue);
    }
    parser.finish_theme_update()
}

/// Reseed every pane parser in `panes` with `theme`, and return each pane's mode 2031 report
/// paired with its id, for the host to send once every parser lock has ended.
pub(super) fn propagate_theme_to_pane_parsers(
    panes: &HashMap<u64, PaneState>,
    theme: &Theme,
) -> Vec<(u64, Vec<u8>)> {
    let mut reports = Vec::new();
    for (pane_id, pane) in panes {
        // Config live-reload runs on the app thread, not the render hot path, so lock() is
        // intentional here. Dropping this update would leave OSC 10/11/12 + OSC 4 palette replies
        // stale for shells already attached to the pane.
        let report = {
            let mut parser = crate::app::frame_counters::lock_parser(&pane.parser);
            reseed_parser_theme_colors(&mut parser, theme)
        };
        if let Some(report) = report {
            reports.push((*pane_id, report));
        }
    }
    reports.sort_by_key(|(pane_id, _)| *pane_id);
    reports
}

/// The cell size `parser` was last told, as the PTY takes it: whole pixels, zero while unknown.
pub(super) fn cell_px(parser: &sonicterm_vt::vt::Parser) -> (u16, u16) {
    let axis = |size_px: u32| u16::try_from(size_px).unwrap_or(u16::MAX);
    parser.cell_pixel_size().map_or((0, 0), |(width, height)| (axis(width), axis(height)))
}

/// Resize every pane in `panes` to `(cols, rows)`: both the parser's
/// grid and (if the pane owns one) the PTY child. Used by the window
/// resize handler and by the font live-reload path, where changing
/// cell metrics shifts how many cells fit inside the current window.
///
/// `pub` + `#[doc(hidden)]` so integration tests can exercise the
/// invariant on a synthetic pane map without needing a live wgpu
/// surface or a real shell.
#[doc(hidden)]
pub fn resize_all_panes(panes: &HashMap<u64, PaneState>, cols: u16, rows: u16) {
    for (pane_id, pane) in panes {
        let (resized, cell_px) = {
            let mut parser = crate::app::frame_counters::lock_parser(&pane.parser);
            let size_before = parser.grid().size_generation();
            parser.resize(cols, rows);
            (parser.grid().size_generation() != size_before, cell_px(&parser))
        };
        if resized {
            pane.display_resized();
        }
        pane.resize_pty(*pane_id, cols, rows, cell_px);
    }
}

/// Resize each pane of `window` to the cells that fit inside its own
/// `sonicterm_ui::pane::Rect` (window-pixel logical rect produced by
/// `PaneTree::layout`). `cell_w` / `cell_h` are the logical cell metrics
/// from the renderer (`Renderer::cell_size()`).
///
/// This is the per-pane sizing counterpart to [`resize_all_panes`]: the
/// older helper sized every pane to the same whole-window `(cols, rows)`,
/// which is wrong as soon as a tab has more than one pane (an inactive
/// pane's grid then thinks it has more columns than it actually shows,
/// so TUIs like vim/htop draw past their visible border and the wrap
/// column is wrong on resize).
///
/// What the window holds by row and column in a pane, such as its selection,
/// moves with its text (`resize_anchors.rs`).
///
/// CLAUDE.md §4: uses `parser.lock()` (NOT `try_lock`) — same as
/// `resize_all_panes`. Call sites are app-thread (WindowEvent::Resized
/// and config-live-reload), not the render hot path, so the lock is
/// safe and a dropped resize would leave the grid wrong-sized for the
/// next burst of pty output.
///
/// `rects` whose `id` is missing from the window are silently skipped
/// (covers the brief window during tab close where the layout list
/// includes a pane that was just removed).
pub fn resize_panes_to_rects(
    window: &mut WindowState,
    rects: &[(u64, sonicterm_ui::pane::Rect)],
    cell_w: f32,
    cell_h: f32,
    content_inset: [f32; 4],
) {
    let [left, right, top, bottom] = content_inset;
    let copy_mode_pane =
        window.tab_states.get(window.tabs.active_index()).map(|tab| tab.active_pane);
    for (id, rect) in rects {
        let Some(pane) = window.panes.get_mut(id) else {
            // When: `id` names a pane already removed from `panes` — the layout
            // list still carries it mid tab-close — so skip rather than resize it.
            continue;
        };
        let content_w = (rect.w - left - right).max(cell_w);
        let content_h = (rect.h - top - bottom).max(cell_h);
        let (cols, rows) = sonicterm_grid::grid::bounded_grid_size(
            (content_w / cell_w).floor() as u64,
            (content_h / cell_h).floor() as u64,
        );
        let mut elsewhere = None;
        let holders = super::resize_anchors::CellHolders {
            pane_id: *id,
            viewport: (&mut pane.viewport_anchor, &mut pane.viewport_top_abs),
            selection: &mut window.selection,
            select_anchor: &mut window.select_anchor,
            search: window
                .tab_states
                .iter_mut()
                .filter(|tab| tab.active_pane == *id)
                .find_map(|tab| tab.search.as_mut()),
            copy_mode: if copy_mode_pane == Some(*id) {
                &mut window.copy_mode
            } else {
                &mut elsewhere
            },
            images: &pane.inline_images,
            image_charge: &pane.inline_media_charge,
        };
        let mut parser = crate::app::frame_counters::lock_parser(&pane.parser);
        // The clock is read only while the counters are on, to time the resize's parser hold.
        let locked_at = pane.frame_counters.as_ref().map(|_| std::time::Instant::now());
        let size_before = parser.grid().size_generation();
        // The grid changes before the fallible PTY resize and is never rolled back.
        let selection_moved = holders.resize(&mut parser, cols, rows);
        let resized = parser.grid().size_generation() != size_before;
        // The cell size sizes a kitty image placed without `c` or `r`, and so its cursor move.
        parser.set_cell_pixel_size(cell_w, cell_h);
        let cell_px = cell_px(&parser);
        drop(parser);
        if let (Some(counters), Some(locked_at)) = (&pane.frame_counters, locked_at) {
            let held_us = u64::try_from(locked_at.elapsed().as_micros()).unwrap_or(u64::MAX);
            counters.vt.resize_hold.record_us(held_us);
        }
        if resized {
            // Most steps of a drag keep the cells, and the published view still fits them.
            pane.display_resized();
        }
        pane.resize_pty(*id, cols, rows, cell_px);
        if selection_moved {
            window.bump_selection_epoch();
        }
    }
}

pub(super) fn update_terminal_ime_cursor_area(
    throttle: &mut sonicterm_ui::ime::ImeCursorThrottle,
    pane: (u64, sonicterm_ui::pane::Rect),
    cursor: (u16, u16),
    cell_size: (f32, f32),
    padding: (f32, f32),
    publish: impl FnOnce(winit::dpi::PhysicalPosition<i32>, winit::dpi::PhysicalSize<u32>),
) {
    // Pane layout and metrics are physical already; scaling or adding the window top inset again would double the offset.
    let area = sonicterm_ui::ime::ImeCursorArea {
        pane_id: pane.0,
        position: (
            (pane.1.x + padding.0 + f32::from(cursor.1) * cell_size.0) as i32,
            (pane.1.y + padding.1 + f32::from(cursor.0) * cell_size.1) as i32,
        ),
        size: (cell_size.0.ceil() as u32, cell_size.1.ceil() as u32),
    };
    if throttle.should_update(area) {
        publish(area.position.into(), area.size.into());
    }
}

impl WindowState {
    /// Publish the IME anchor of this window's current presentation, never a newer live cursor.
    pub(super) fn update_projected_ime_cursor_area(
        &mut self,
        frame: &visible_frame::DisplayFrame,
        settlement: redraw::FrameSettlement,
        anchor: overlays::FieldImeAnchor,
        cell_size: (f32, f32),
        pane_grid_origin: impl FnOnce(&Self, u64) -> Option<[f32; 2]>,
        publish: impl FnOnce(winit::dpi::PhysicalPosition<i32>, winit::dpi::PhysicalSize<u32>),
    ) {
        use overlays::FieldImeAnchor;

        if settlement != redraw::FrameSettlement::Presented || !frame.is_current(self) {
            // When: settlement or frame cannot prove current pixels, preserve the last native anchor.
            return;
        }
        if anchor != FieldImeAnchor::Terminal {
            // When: a field owns the anchor, even a pending caret precludes terminal fallback.
            self.ime_cursor_throttle.reset();
            if let FieldImeAnchor::Field(caret) = anchor {
                let (position, size) = overlays::field_ime_area(caret);
                publish(position, size);
            }
            return;
        }
        let active = &frame.entries[frame.active_pos];
        let Some([origin_x, origin_y]) = pane_grid_origin(self, active.id) else {
            // When: pane_grid_origin is absent, no planned rectangle can replace the last one.
            return;
        };
        // Preedit follows the grid cell even when the cursor glyph is hidden or history is pinned.
        // The physical text origin already includes pane padding and alignment.
        let cursor = active.view.payload.grid.cursor();
        let rect = sonicterm_ui::pane::Rect::new(origin_x, origin_y, active.rect.w, active.rect.h);
        update_terminal_ime_cursor_area(
            &mut self.ime_cursor_throttle,
            (active.id, rect),
            (cursor.row, cursor.col),
            cell_size,
            (0.0, 0.0),
            publish,
        );
    }
}

/// Mark every pane's grid fully dirty. Used by triggers that change
/// the renderer's *presentation* invariant without mutating any cell
/// content (theme swap, font swap, focus transition, selection change).
/// This is the foundation hook the upcoming RowCache will use to know
/// when its cached row data is stale even though grid revision did not
/// bump.
///
/// `pub` + `#[doc(hidden)]` so integration tests can exercise the
/// invariant on a synthetic pane map.
#[doc(hidden)]
pub fn mark_all_panes_dirty(panes: &HashMap<u64, PaneState>) {
    for pane in panes.values() {
        crate::app::frame_counters::lock_parser(&pane.parser).grid_mut().mark_all_dirty();
    }
}

/// Revalidate the authoritative selection and rebase its active drag anchor.
///
/// Callers supply the authoritative grid without reacquiring its parser. Search and
/// copy-mode overlays own separate state and are deliberately untouched.
#[doc(hidden)]
pub fn invalidate_selection_for_content(
    selection: &mut Option<Selection>,
    select_anchor: &mut (u64, u16),
    pane_id: u64,
    grid: &Grid,
) -> bool {
    let mut validated = *selection;
    let should_clear = validated.as_mut().is_some_and(|selection| {
        sonicterm_ui::selection::revalidate_selection(selection, pane_id, grid)
    });
    apply_validated_selection(
        selection,
        select_anchor,
        if should_clear { None } else { validated },
    );
    should_clear
}

/// Apply the endpoints' eviction delta only to an anchor that belonged to this selection.
pub(super) fn apply_validated_selection(
    selection: &mut Option<Selection>,
    select_anchor: &mut (u64, u16),
    validated: Option<Selection>,
) {
    if let (Some(previous), Some(current)) = (*selection, validated) {
        if previous.contains(select_anchor.0, select_anchor.1) {
            let removed = current.scrollback_evicted.saturating_sub(previous.scrollback_evicted);
            select_anchor.0 = select_anchor.0.saturating_sub(removed);
        }
    }
    *selection = validated;
}

/// The pending timer and the edit that supplied the projected search results.
#[derive(Clone, Copy)]
pub(super) struct ProjectedSearchEdit {
    pending: (u64, Instant),
    query_epoch: u64,
}

impl App {
    /// Bind the timer before render: even identical field text can belong to a new edit.
    pub(super) fn projected_search_edit(
        &self,
        owner: WindowId,
        tab_index: usize,
    ) -> Option<ProjectedSearchEdit> {
        self.frame_counters.as_ref()?;
        let tab = self.registry.windows.get(&owner)?.tab_states.get(tab_index)?;
        Some(ProjectedSearchEdit {
            pending: tab.pending_search_edit?,
            query_epoch: tab
                .search
                .as_ref()
                .filter(|field| !field.history_pending())?
                .query_epoch(),
        })
    }

    /// Accept only the recorded renderer return, never a later callback or settlement time.
    pub(super) fn projected_search_return(
        &self,
        _owner: WindowId,
        outcome: &sonicterm_gpu::core::PresentOutcome,
        recorded: Option<Instant>,
    ) -> Option<Instant> {
        if !matches!(outcome, sonicterm_gpu::core::PresentOutcome::Presented) {
            // When: matches! rejects Presented, skip the clock because no new search pixels appeared.
            return None;
        }
        #[cfg(all(test, any(windows, unix)))]
        if recorded.is_none() && self.registry.windows.get(&_owner)?.renderer.is_none() {
            // When: recorded and renderer are absent, only an enrolled headless owner supplies evidence.
            return pane_refresh_projected_ime_tests::search_present_tests::returned_at(_owner);
        }
        recorded
    }

    /// Share the presented field geometry between this owner's search timer and IME anchor.
    pub(super) fn publish_projected_ime(
        &mut self,
        owner: WindowId,
        frame: &visible_frame::DisplayFrame,
        settlement: redraw::FrameSettlement,
        timed: Option<(ProjectedSearchEdit, Instant)>,
    ) {
        if settlement != redraw::FrameSettlement::Presented {
            // When: settlement is not Presented, the renderer has no new caret to report.
            return;
        }
        let palette =
            self.command_palette_owns_input(owner).then_some(&self.interaction.command_palette);
        let Some(window) = self.registry.windows.get_mut(&owner) else {
            // When: owner is gone, never redirect its IME update to another window.
            return;
        };
        let search = window.tab_states.get(frame.tab_index).and_then(|tab| tab.search.as_ref());
        let (cell_size, anchor) = match (&window.renderer, &window.window) {
            (Some(renderer), Some(_)) => (
                renderer.cell_size(),
                overlays::field_ime_anchor(renderer, palette, search, window.ime.preedit()),
            ),
            #[cfg(test)]
            (None, None) => {
                // When: renderer and window are both None, use only the test viewport's cell metrics.
                let Some((_, width, height)) = window.test_pane_viewport else {
                    // When: test_pane_viewport is missing, no headless metrics can replace the last area.
                    return;
                };
                // A field without renderer evidence still owns IME; never use the grid instead.
                let anchor = if palette.is_some() || search.is_some() {
                    #[cfg(any(windows, unix))]
                    let caret =
                        pane_refresh_projected_ime_tests::search_present_tests::field_caret(owner);
                    #[cfg(not(any(windows, unix)))]
                    let caret = None;
                    caret.map_or(overlays::FieldImeAnchor::Pending, overlays::FieldImeAnchor::Field)
                } else {
                    // When: neither palette nor search owns input, anchor IME to the terminal cell.
                    overlays::FieldImeAnchor::Terminal
                };
                ((width, height), anchor)
            }
            _ => {
                // When: the native window or renderer is missing, keep the last published area.
                return;
            }
        };
        if let Some((edit, returned_at)) = timed.filter(|_| window.frame_deadlines_allowed()) {
            // A callback can replace the timer without changing the display lease. Let the
            // counter discard a wrong-pane token, but never consume a replacement timer.
            let tab = window
                .tab_states
                .get_mut(frame.tab_index)
                .filter(|tab| tab.pending_search_edit == Some(edit.pending));
            frame_counters::note_search_present(
                self.frame_counters.as_mut(),
                tab,
                frame.entries[frame.active_pos].id,
                true,
                Some(returned_at),
                |field| {
                    palette.is_none()
                        && matches!(anchor, overlays::FieldImeAnchor::Field(_))
                        && field.query_epoch() == edit.query_epoch
                },
            );
        }
        let mut area = None;
        window.update_projected_ime_cursor_area(
            frame,
            settlement,
            anchor,
            cell_size,
            |window, pane_id| {
                #[cfg(test)]
                if window.renderer.is_none() {
                    // When: no renderer planned the grid, align the frozen pane with zero padding.
                    let active = &frame.entries[frame.active_pos];
                    let grid = sonicterm_render_model::pane_content_geometry(
                        frame_projection::projected_rect_px(active.rect),
                        [0.0; 4],
                        cell_size.1,
                        active.view.payload.grid.rows(),
                    )
                    .grid;
                    return Some([grid.x, grid.y]);
                }
                window.renderer.as_ref()?.pane_grid_origin(pane_id)
            },
            |position, size| area = Some((position, size)),
        );
        if let (Some(native), Some((position, size))) = (&window.window, area) {
            native.set_ime_cursor_area(position, size);
        }
    }

    /// Window-pixel rects for every pane in the active tab.
    ///
    /// Derived from the main renderer's logical size, insets, and padding, so
    /// resize and config-reload sites share one geometry source. Empty before a
    /// renderer exists or when no tab is active.
    pub(crate) fn compute_active_pane_rects(&self) -> Vec<(u64, sonicterm_ui::pane::Rect)> {
        let Some(main) = self.main() else {
            // When: `main` has no window yet, so no surface exists to derive a
            // layout from and there is nothing to size panes against.
            return Vec::new();
        };
        let viewport = self.testing.test_viewport_override.map(|(outer, _, _)| outer);
        Self::compute_tab_pane_rects(main, main.tabs.active_index(), viewport, self.main_renderer())
    }

    /// Same as [`Self::compute_active_pane_rects`] but for a torn-out
    /// child window (its own renderer + tab_states).
    pub(crate) fn compute_pane_rects_for(
        child: &WindowState,
    ) -> Vec<(u64, sonicterm_ui::pane::Rect)> {
        let viewport = child.test_pane_viewport.map(|(outer, _, _)| outer);
        Self::compute_tab_pane_rects(
            child,
            child.tabs.active_index(),
            viewport,
            child.renderer.as_ref(),
        )
    }

    /// Window-pixel rects for every pane of tab `tab_index` in `window`, visible or not, laid
    /// out in the window's current surface. `viewport` is the headless test seam, used instead of
    /// `renderer`; empty when neither exists or the tab does not.
    pub(crate) fn compute_tab_pane_rects(
        window: &WindowState,
        tab_index: usize,
        viewport: Option<sonicterm_ui::pane::Rect>,
        renderer: Option<&GpuRenderer>,
    ) -> Vec<(u64, sonicterm_ui::pane::Rect)> {
        let Some(tab_state) = window.tab_states.get(tab_index) else {
            // When: `tab_index` names no entry in `tab_states`, so no pane tree exists to lay out.
            return Vec::new();
        };
        if let Some(outer) = viewport {
            // When: `viewport` supplies the outer rect, layout runs without a live renderer.
            return tab_state.tree.layout(outer);
        }
        let Some(renderer) = renderer else {
            // When: `renderer` is absent, logical size and insets are unavailable.
            return Vec::new();
        };
        tab_state.tree.layout(Self::pane_area(renderer))
    }

    /// The window-pixel area a tab's panes tile: the surface less the tab bar and title band.
    pub(super) fn pane_area(renderer: &GpuRenderer) -> sonicterm_ui::pane::Rect {
        let (width_px, height_px) = renderer.logical_size();
        let top = (renderer.top_inset() - renderer.padding_top_px()).max(0.0);
        let bottom = renderer.bottom_inset();
        sonicterm_ui::pane::Rect::new(
            0.0,
            top,
            width_px.max(0.0),
            (height_px - top - bottom).max(0.0),
        )
    }

    /// The rect [`Self::compute_pane_rects_for`] gives `pane_id` in `child`'s active tab, laying out
    /// only the splits that contain it; `None` when it is not visible there.
    pub(crate) fn pane_rect_for(
        child: &WindowState,
        pane_id: u64,
    ) -> Option<sonicterm_ui::pane::Rect> {
        let tab_state = child.tab_states.get(child.tabs.active_index())?;
        let outer = match child.test_pane_viewport.map(|(outer, _, _)| outer) {
            Some(outer) => outer,
            None => Self::pane_area(child.renderer.as_ref()?),
        };
        tab_state.tree.pane_rect(outer, pane_id)
    }
}

#[cfg(test)]
#[path = "pane_refresh_tests.rs"]
mod pane_refresh_tests;

#[cfg(all(test, any(windows, unix)))]
#[path = "pane_refresh_projected_ime_tests.rs"]
mod pane_refresh_projected_ime_tests;

#[cfg(test)]
#[path = "pane_refresh_theme_tests.rs"]
mod pane_refresh_theme_tests;
