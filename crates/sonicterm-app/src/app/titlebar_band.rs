//! The integrated titlebar band at run time: each window's band metrics, its native title's
//! visibility, the caption buttons' state, and the presses SonicTerm handles in the band (window
//! drag, the titlebar double-click, caption buttons and the edges of a self-framed window).

use std::time::{Duration, Instant};

use sonicterm_ui::window_band::{
    caption_button_at, resize_edge_at, CaptionButton, CaptionState, ResizeEdge,
};
use winit::window::{CursorIcon, ResizeDirection, WindowId};

use sonicterm_cfg::status_line::StatusSegmentId;

use super::redraw::RedrawCause;
use super::window_setup::titlebar;
use super::{App, WindowState};

/// The double-click time and rectangle half-width and half-height (raster px) where the platform
/// gives no click count: the system's own settings on Windows, its defaults elsewhere.
fn double_click_limits() -> (Duration, (f32, f32)) {
    titlebar::system_double_click_limits()
}

/// How long a pass that follows no event may trust the last band read.
const BAND_RECHECK: Duration = Duration::from_millis(100);
/// How long the bands are read again after a window moved, resized or changed focus. A full-screen
/// transition ends after its last such event, and its end sends none.
const BAND_SETTLE: Duration = Duration::from_secs(1);

/// Whether a wait pass must ask the platform for each window's band again. Reading one asks the
/// native window for its zoom, focus and button frames, and the run loop also turns for timers
/// that belong to the system, so a pass that follows no event reuses the last read.
#[derive(Debug, Default)]
pub(in crate::app) struct BandCheck {
    read_at: Option<Instant>,
    settled_at: Option<Instant>,
    /// A window still shows another titlebar than it wants, so the bands are read until it changes.
    switching: bool,
}

impl BandCheck {
    /// An event may have changed a window's band, so the next pass reads it.
    pub(in crate::app) fn invalidate(&mut self) {
        self.read_at = None;
    }

    /// A window's frame or focus changed at `now` and may keep changing without another event.
    pub(in crate::app) fn settle(&mut self, now: Instant) {
        self.invalidate();
        self.settled_at = Some(now + BAND_SETTLE);
    }

    /// When the bands must be read again even if nothing else wakes the loop. The last read of a
    /// settling window is at `settled_at` itself, however late the reads before it ran.
    fn wake(&self) -> Option<Instant> {
        let read_at = self.read_at?;
        let next = read_at + BAND_RECHECK;
        match self.settled_at.filter(|&settled_at| read_at < settled_at) {
            Some(settled_at) => Some(next.min(settled_at)),
            None => self.switching.then_some(next),
        }
    }

    /// Whether the pass at `now` reads the bands, recording the read when it does.
    fn begin(&mut self, now: Instant) -> bool {
        let due = self.read_at.is_none_or(|read_at| {
            now.saturating_duration_since(read_at) >= BAND_RECHECK
                || self.wake().is_some_and(|wake| wake <= now)
        });
        if due {
            self.read_at = Some(now);
        }
        due
    }
}

/// What a left press in an integrated window's band does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BandPress {
    /// Not in the band, or the window has none: routing continues.
    Outside,
    /// On a caption button, which acts on release over the same button.
    Caption(CaptionButton),
    /// On a window edge of a self-framed window: resize from it.
    Edge(ResizeEdge),
    /// On a segment: the status line's own press routing handles it.
    Segment,
    /// On empty band space: drag the window, or run the double-click action.
    Empty,
}

/// Classify a left press at raster-px `(pointer_x, pointer_y)` in `window`, caption buttons and edges first.
/// A segment counts only while `clickable` (`[status_line] clickable`) lets a mouse press run its
/// click; otherwise the press is empty band space, so it drags the window.
pub(crate) fn classify_band_press(
    window: &WindowState,
    pointer_x: f32,
    pointer_y: f32,
    clickable: bool,
) -> BandPress {
    let Some(renderer) = window.renderer.as_ref() else {
        // When: the window has no renderer, it draws no band.
        return BandPress::Outside;
    };
    let band = renderer.window_band();
    if !band.integrated {
        // When: the titlebar is native, the band is the system's.
        return BandPress::Outside;
    }
    let (width, height) = renderer.surface_size();
    let (width, height) = (width as f32, height as f32);
    let scale = renderer.scale_factor();
    let maximized = window.window.as_ref().is_some_and(|native| native.is_maximized());
    let band_height = renderer.band_height();
    // Buttons first: the Close button's top and right edges overlap the resize zones.
    if let Some(button) = caption_button_at(&band, width, band_height, scale, pointer_x, pointer_y)
    {
        // When: caption_button_at finds a self-drawn button under the pointer, it owns the press.
        return BandPress::Caption(button);
    }
    if let Some(edge) =
        resize_edge_at(&band, (width, height), scale, maximized, pointer_x, pointer_y)
    {
        // When: a self-framed window's edge is under the pointer, it resizes from there.
        return BandPress::Edge(edge);
    }
    if pointer_y < 0.0 || pointer_y >= band_height {
        // When: pointer_y is outside 0..band_height, the press is below the band and the panes'.
        return BandPress::Outside;
    }
    segment_or_empty(
        [window.status_strip.as_ref(), window.title_band.as_ref()],
        pointer_x,
        pointer_y,
        clickable,
    )
}

/// What a press inside the band, past the caption buttons and edges, is: `Segment` when a mouse
/// press runs a click under `(pointer_x, pointer_y)` in `strips`, else `Empty` titlebar space,
/// which drags the window. With `clickable` false every segment, the window name included, is
/// titlebar space.
pub(crate) fn segment_or_empty(
    strips: [Option<&sonicterm_gpu::status_strip::StripHit>; 2],
    pointer_x: f32,
    pointer_y: f32,
    clickable: bool,
) -> BandPress {
    let on_segment = strips.into_iter().flatten().any(|hit| {
        super::status_line::pointer_click(hit, pointer_x, pointer_y, clickable).is_some()
    });
    if on_segment {
        BandPress::Segment
    } else {
        // When: on_segment is false, no clickable segment is under the pointer: titlebar space.
        BandPress::Empty
    }
}

/// The winit resize direction of `edge`.
fn resize_direction(edge: ResizeEdge) -> ResizeDirection {
    match edge {
        ResizeEdge::North => ResizeDirection::North,
        ResizeEdge::South => ResizeDirection::South,
        ResizeEdge::East => ResizeDirection::East,
        ResizeEdge::West => ResizeDirection::West,
        ResizeEdge::NorthEast => ResizeDirection::NorthEast,
        ResizeEdge::NorthWest => ResizeDirection::NorthWest,
        ResizeEdge::SouthEast => ResizeDirection::SouthEast,
        ResizeEdge::SouthWest => ResizeDirection::SouthWest,
    }
}

/// The cursor a resize edge shows.
pub(crate) fn edge_cursor(edge: ResizeEdge) -> CursorIcon {
    match edge {
        ResizeEdge::North | ResizeEdge::South => CursorIcon::NsResize,
        ResizeEdge::East | ResizeEdge::West => CursorIcon::EwResize,
        ResizeEdge::NorthEast | ResizeEdge::SouthWest => CursorIcon::NeswResize,
        ResizeEdge::NorthWest | ResizeEdge::SouthEast => CursorIcon::NwseResize,
    }
}

/// A window's caption state for this pass: an overlay that opened, or a band that moved or
/// resized, cancels the press for good, so its release can no longer act even after the overlay
/// closes; hover clears with it.
pub(crate) fn settle_caption(
    state: CaptionState,
    modal_open: bool,
    band_changed: bool,
) -> CaptionState {
    if modal_open || band_changed {
        // When: modal_open or band_changed, the held button no longer owns a release.
        return CaptionState { pressed: None, hovered: None, ..state };
    }
    state
}

/// The caption button a left release runs: the one pressed, when the release is over that same
/// button and no overlay opened while it was held; `None` cancels the press.
pub(crate) fn release_action(
    pressed: Option<CaptionButton>,
    under: Option<CaptionButton>,
    modal: bool,
) -> Option<CaptionButton> {
    pressed.filter(|button| !modal && Some(*button) == under)
}

/// Whether an empty-band press at `at`, `position`, follows `last` closely enough in time and
/// place to complete a double-click; `click_count` is the platform's own count when it has one.
pub(crate) fn is_double_click(
    click_count: Option<u32>,
    last: Option<(Instant, (f32, f32))>,
    at: Instant,
    position: (f32, f32),
    limits: (Duration, (f32, f32)),
) -> bool {
    if let Some(count) = click_count {
        // When: the platform counted the clicks itself, its count decides.
        return count >= 2;
    }
    let (time, (half_width, half_height)) = limits;
    last.is_some_and(|(then, (last_x, last_y))| {
        at.saturating_duration_since(then) <= time
            && (position.0 - last_x).abs() <= half_width
            && (position.1 - last_y).abs() <= half_height
    })
}

impl WindowState {
    /// Update the button glyphs' state and report whether their appearance changed.
    fn set_renderer_caption(&mut self) -> bool {
        let state = self.caption;
        #[cfg(test)]
        if self.renderer.is_none() {
            // When: renderer is absent, only an opted-in headless band records button changes.
            return self
                .test_strip_settings
                .as_mut()
                .and_then(|strip| strip.caption.as_mut())
                .is_some_and(|caption| std::mem::replace(caption, state) != state);
        }
        self.renderer.as_mut().is_some_and(|renderer| renderer.set_caption_state(state))
    }
}

impl App {
    /// The window the open command palette (or checklist, rename editor) belongs to; `None` while
    /// none is open.
    pub(in crate::app) fn palette_window(&self) -> Option<WindowId> {
        self.interaction
            .command_palette
            .is_open()
            .then(|| self.interaction.palette_attached_window.or(self.registry.main_window_id))
            .flatten()
    }

    /// Cancel `window_id`'s held caption button when its own palette is open. Runs before every
    /// window event, so a palette that opens and closes between a press and its release cancels
    /// the press before the release arrives; another window's palette never does.
    pub(in crate::app) fn cancel_caption_under_palette(&mut self, window_id: WindowId) {
        if self.palette_window() != Some(window_id) {
            // When: palette_window is not window_id, no overlay of this window took the pointer.
            return;
        }
        let pressed = self
            .registry
            .windows
            .get(&window_id)
            .is_some_and(|window| window.caption.pressed.is_some());
        if pressed {
            // The held button no longer owns a release.
            self.cancel_window_band(window_id);
        }
    }
    /// `toggle_integrated_titlebar`: switch every terminal window to the opposite of the titlebar
    /// the frontmost terminal window has, for this session, on a platform whose titlebar can
    /// switch; report windows keep the system titlebar. Each window's native titlebar follows on the next band refresh,
    /// after it leaves full screen if it is in it, and the panes refit to the new band. Prewarmed
    /// tear-out windows were built with the old titlebar, so the pool is emptied and refills.
    /// A config reload sets the titlebar of windows opened afterwards again.
    pub(in crate::app) fn toggle_integrated_titlebar(&mut self) {
        use sonicterm_cfg::config::TitlebarMode;
        if !titlebar::titlebar_switchable() {
            // When: titlebar_switchable is false, this platform keeps the titlebar it has.
            return;
        }
        // The window the toggle came from decides; a reload may have left the config default
        // different from what open windows show.
        let current = self
            .frontmost()
            .filter(|window| !window.role.is_report())
            .map_or(self.config.window.titlebar, |window| window.titlebar);
        let mode = titlebar::other_mode(current);
        self.config.window.titlebar = mode;
        self.registry.warm_window_pool.clear();
        let mut changed = Vec::new();
        for (window_id, window) in &mut self.registry.windows {
            if window.role.is_report() {
                // When: role.is_report(), the report window keeps the system titlebar.
                continue;
            }
            window.titlebar = mode;
            // A covered window still switches mode; its visibility frame draws the new band.
            if window.frame_deadlines_allowed() {
                changed.push(*window_id);
            }
        }
        self.refresh_window_bands();
        for window_id in changed {
            self.request_redraw_once(window_id);
        }
        tracing::info!("integrated titlebar -> {}", mode == TitlebarMode::Integrated);
    }

    /// Bring the bands up to date in the wait pass at `now`, unless nothing since the last read
    /// could have changed them. Returns when a window that is still changing needs another pass.
    pub(in crate::app) fn refresh_window_bands_if_stale(
        &mut self,
        now: Instant,
    ) -> Option<Instant> {
        if self.band_check.begin(now) {
            self.refresh_window_bands();
        }
        self.band_check.wake()
    }

    /// Bring every terminal window's band up to date with its platform metrics, hide its native
    /// title text while the band shows the name, and refit its panes when the band moved them.
    pub(in crate::app) fn refresh_window_bands(&mut self) {
        let mut refits = Vec::new();
        let mut switching = false;
        let palette_window = self.palette_window();
        for (window_id, window) in &mut self.registry.windows {
            let caption = if let Some(native) = window.window.as_ref() {
                // When: a native window exists, read its actual band after sync so a deferred
                // titlebar switch keeps the band that is still shown.
                let synced = titlebar::sync_titlebar(native, window.titlebar);
                switching |= !synced && native.fullscreen().is_none();
                let shown = titlebar::shown_mode(window.titlebar, synced);
                let band = titlebar::read_window_band(native, shown);
                titlebar::sync_fullscreen_shadow(native, window.titlebar);
                let focused = native.has_focus();
                let maximized = native.is_maximized();
                let Some(renderer) = window.renderer.as_mut() else {
                    // When: a test-seeded window has no renderer, it draws no band.
                    continue;
                };
                let caption = settle_caption(
                    CaptionState { maximized, focused, ..window.caption },
                    palette_window == Some(*window_id),
                    band != renderer.window_band(),
                );
                if renderer.set_window_band(band) {
                    // The band's height or insets changed: the panes refit to the new top inset.
                    refits.push(*window_id);
                }
                // The snap layouts hook follows the band drawn now: buttons, height and scale.
                titlebar::sync_snap_layouts(
                    native,
                    band,
                    renderer.band_height(),
                    renderer.scale_factor(),
                );
                caption
            } else {
                // When: the native window is absent, only a headless caption fixture can supply focus.
                #[cfg(not(test))]
                continue;
                #[cfg(test)]
                {
                    let Some(focused) = window
                        .test_strip_settings
                        .as_ref()
                        .and_then(|strip| strip.caption)
                        .and(window.test_renderer_focus_marker)
                    else {
                        // When: focused is absent, this window has no headless caption observation.
                        continue;
                    };
                    settle_caption(
                        CaptionState { focused, ..window.caption },
                        palette_window == Some(*window_id),
                        false,
                    )
                }
            };
            if caption != window.caption {
                window.caption = caption;
            }
            if window.set_renderer_caption() {
                window.mark_redraw(RedrawCause::StatusLine);
                if window.frame_deadlines_allowed() {
                    self.dispatch_redraws.request(*window_id, window);
                }
            }
        }
        self.band_check.switching = switching;
        for window_id in refits {
            self.refit_window_panes(window_id);
        }
    }

    /// Refit `window_id`'s panes to its renderer's current insets and draw them.
    fn refit_window_panes(&mut self, window_id: WindowId) {
        let Some(window) = self.registry.windows.get_mut(&window_id) else {
            // When: window_id has no entry in windows, it closed and has no panes to refit.
            return;
        };
        let rects = App::compute_pane_rects_for(window);
        let metrics = window.renderer.as_ref().map(|renderer| {
            (
                renderer.cell_size(),
                [
                    renderer.padding_left_px(),
                    renderer.padding_right_px(),
                    renderer.padding_top_px(),
                    renderer.padding_bottom_px(),
                ],
            )
        });
        // A headless viewport already describes the available content area.
        #[cfg(test)]
        let metrics = metrics.or_else(|| {
            window.test_pane_viewport.map(|(_, width, height)| ((width, height), [0.0; 4]))
        });
        let Some(((cell_width, cell_height), inset)) = metrics else {
            // When: metrics are absent, there are no cell dimensions to refit against.
            return;
        };
        super::resize_panes_to_rects(&window.panes, &rects, cell_width, cell_height, inset);
        window.adopt_display_changes();
        window.mark_redraw(RedrawCause::Topology);
        if window.frame_deadlines_allowed() {
            self.dispatch_redraws.request(window_id, window);
        }
        self.refresh_all_window_minimums();
    }

    /// Route a left press at raster-px `(pointer_x, pointer_y)` in `window_id`'s band. Returns
    /// `true` when the band consumed it; its release is then consumed too.
    pub(in crate::app) fn press_window_band(
        &mut self,
        window_id: WindowId,
        pointer_x: f32,
        pointer_y: f32,
    ) -> bool {
        let clickable = self.status_clickable();
        let Some(window) = self.registry.windows.get_mut(&window_id) else {
            // When: window_id has no entry in windows, it closed and nothing consumes the press.
            return false;
        };
        let press = classify_band_press(window, pointer_x, pointer_y, clickable);
        match press {
            BandPress::Outside => {
                // When: Outside, the panes take the press.
                return false;
            }
            BandPress::Segment => {
                // When: Segment, the strip's own routing runs the click; the band still owns the
                // release, so it never reaches a pane or the tab bar.
                window.band_press_consumed = true;
                return false;
            }
            BandPress::Caption(button) => {
                // Caption, the button is pressed now and acts on release over itself.
                window.caption.pressed = Some(button);
                window.caption.hovered = Some(button);
            }
            BandPress::Edge(edge) => {
                // When: Edge, the system resizes the window from that edge until release.
                window.caption = CaptionState { pressed: None, hovered: None, ..window.caption };
                if let Some(native) = window.window.as_ref() {
                    // When: the native window exists; a failed start leaves it where it is.
                    let _ = native.drag_resize_window(resize_direction(edge));
                }
            }
            BandPress::Empty => {
                // When: Empty band space, a press drags the window and a double-click runs the
                // titlebar action.
                let now = Instant::now();
                let double = is_double_click(
                    titlebar::native_click_count(),
                    window.band_last_press,
                    now,
                    (pointer_x, pointer_y),
                    double_click_limits(),
                );
                window.caption = CaptionState { pressed: None, ..window.caption };
                if double {
                    // double completes a double-click, the system titlebar action runs.
                    window.band_last_press = None;
                    if let Some(native) = window.window.as_ref() {
                        // the native window exists, zoom, minimise or nothing, as set.
                        titlebar::run_double_click(native, titlebar::system_double_click_action());
                    }
                } else {
                    // When: double is false, a single press drags the window until release.
                    window.band_last_press = Some((now, (pointer_x, pointer_y)));
                    if let Some(native) = window.window.as_ref() {
                        // When: the native window exists; a failed start leaves it in place.
                        let _ = native.drag_window();
                    }
                }
            }
        }
        window.band_press_consumed = true;
        self.sync_caption_state(window_id);
        true
    }

    /// Route a left release in `window_id`. Returns whether it ends a press the band consumed (a
    /// caption button acts if the release is over the button it pressed) and whether that button
    /// was Close, which the caller replays as the window's close request.
    pub(in crate::app) fn release_window_band(
        &mut self,
        window_id: WindowId,
        pointer_x: f32,
        pointer_y: f32,
    ) -> (bool, bool) {
        let Some(window) = self.registry.windows.get_mut(&window_id) else {
            // When: window_id has no entry in windows, it closed and owns no release.
            return (false, false);
        };
        if !std::mem::take(&mut window.band_press_consumed) {
            // When: band_press_consumed was false, the release belongs to the usual routing.
            return (false, false);
        }
        let pressed = window.caption.pressed.take();
        // A release reads only caption buttons, which the segment setting never changes.
        let under = match classify_band_press(window, pointer_x, pointer_y, false) {
            BandPress::Caption(button) => Some(button),
            _ => None,
        };
        // This window's overlay, open at release, takes the pointer: the press is cancelled.
        let modal = self.palette_window() == Some(window_id);
        let action = release_action(pressed, under, modal);
        self.sync_caption_state(window_id);
        let close = action.is_some_and(|button| self.run_caption_button(window_id, button));
        (true, close)
    }

    /// Track the pointer at raster-px `(pointer_x, pointer_y)` over `window_id`'s band: hover a
    /// caption button, show a resize cursor on an edge. A pointer that leaves its pressed button
    /// cancels the press, since capture loss is not reported. Returns the cursor an edge wants.
    pub(in crate::app) fn hover_window_band(
        &mut self,
        window_id: WindowId,
        pointer_x: f32,
        pointer_y: f32,
    ) -> Option<CursorIcon> {
        let window = self.registry.windows.get_mut(&window_id)?;
        // Hover reads only caption buttons and edges, so it skips the per-move config check.
        let press = classify_band_press(window, pointer_x, pointer_y, false);
        let hovered = match press {
            BandPress::Caption(button) => Some(button),
            _ => None,
        };
        // A pointer that left its pressed button cancels the press: its release can no longer act.
        if window.caption.pressed.is_some() && window.caption.pressed != hovered {
            window.caption.pressed = None;
        }
        window.caption.hovered = hovered;
        self.sync_caption_state(window_id);
        match press {
            BandPress::Edge(edge) => Some(edge_cursor(edge)),
            _ => None,
        }
    }

    /// Clear `window_id`'s caption hover and press: the pointer left, focus moved, the window
    /// resized or went full screen, or a modal opened.
    pub(in crate::app) fn cancel_window_band(&mut self, window_id: WindowId) {
        let Some(window) = self.registry.windows.get_mut(&window_id) else {
            // When: window_id has no entry in windows, it closed with no caption state left.
            return;
        };
        window.caption.hovered = None;
        window.caption.pressed = None;
        self.sync_caption_state(window_id);
    }

    /// Follow `event` for `window_id`'s band before the usual routing: this window's open palette,
    /// leaving, focus loss, a resize or a scale change cancels a caption press, and the pointer
    /// hovers caption buttons and edges.
    pub(in crate::app) fn track_window_band(
        &mut self,
        window_id: WindowId,
        event: &winit::event::WindowEvent,
    ) {
        use winit::event::WindowEvent;
        // Before anything else: this window's own palette, open now, cancels a held button.
        self.cancel_caption_under_palette(window_id);
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                let cursor =
                    self.hover_window_band(window_id, position.x as f32, position.y as f32);
                if let Some(window) = self.registry.windows.get_mut(&window_id) {
                    // The window is live: the turn's cursor sync shows the edge's resize cursor.
                    window.native_cursor.band_edge = cursor;
                }
            }
            WindowEvent::CursorLeft { .. } => {
                // The pointer left the window, so it is on no edge and no caption press can end.
                if let Some(window) = self.registry.windows.get_mut(&window_id) {
                    window.native_cursor.band_edge = None;
                }
                self.cancel_window_band(window_id);
            }
            WindowEvent::Focused(false)
            | WindowEvent::Resized(_)
            | WindowEvent::ScaleFactorChanged { .. } => {
                // CursorLeft, Focused(false), Resized or ScaleFactorChanged, a caption press
                // can no longer complete, so hover and press clear, and the edge under the
                // pointer is reclassified against the new geometry at the turn's cursor sync.
                self.cancel_window_band(window_id);
                self.mark_cursor_stale(window_id);
            }
            _ => {
                // When: any other event, the band's state stays.
            }
        }
    }

    /// Hand `window_id`'s caption state to its renderer, redrawing when it changed.
    fn sync_caption_state(&mut self, window_id: WindowId) {
        let Some(window) = self.registry.windows.get_mut(&window_id) else {
            // When: window_id has no entry in windows, there is no renderer to tell.
            return;
        };
        if window.set_renderer_caption() {
            window.mark_redraw(RedrawCause::StatusLine);
            if window.frame_deadlines_allowed() {
                self.dispatch_redraws.request(window_id, window);
            }
        }
    }

    /// Run minimise or maximise for `window_id`. Close is returned to the caller instead, which
    /// replays it as the window's own `CloseRequested`, so it takes the same lifecycle.
    fn run_caption_button(&mut self, window_id: WindowId, button: CaptionButton) -> bool {
        let Some(native) =
            self.registry.windows.get(&window_id).and_then(|window| window.window.clone())
        else {
            // When: window_id has no native window, there is nothing to minimise or close.
            return false;
        };
        match button {
            CaptionButton::Minimize => native.set_minimized(true),
            CaptionButton::Maximize => native.set_maximized(!native.is_maximized()),
            CaptionButton::Close => {
                // When: Close, the caller replays CloseRequested so the window closes normally.
                return true;
            }
        }
        false
    }

    /// Take the left release of a press the band consumed, before any overlay or pane routing,
    /// so a palette opened while a caption button was held can neither eat it nor leave the band
    /// waiting for a later release. Returns whether it was taken.
    pub(in crate::app) fn take_band_release(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        window_id: WindowId,
        event: &winit::event::WindowEvent,
    ) -> bool {
        use winit::event::{ElementState, MouseButton, WindowEvent};
        let release = matches!(
            event,
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            }
        );
        let owned =
            self.registry.windows.get(&window_id).is_some_and(|window| window.band_press_consumed);
        if !(release && owned) {
            // When: not a left release, or the band took no press, routing continues as usual.
            return false;
        }
        self.route_band_left_input(event_loop, window_id, ElementState::Released)
    }

    /// Run caption `button` of `window_id` for an assistive technology's click: minimise and
    /// maximise at once, Close as the window's own close request on the next dispatch.
    pub(in crate::app) fn click_caption_button(
        &mut self,
        window_id: WindowId,
        button: CaptionButton,
    ) {
        if self.run_caption_button(window_id, button) {
            // Close closes the window as the system button would, through its own close request.
            self.pending_caption_close.push(window_id);
        }
    }

    /// The separate name band `window_id` presented, as assistive technology reads it: "Window"
    /// and the band's own spoken text (already redacted under `hide_sensitive`), with raster-px
    /// bounds and whether its click does something; `None` without a separate name band.
    pub(in crate::app) fn accessible_name_band(
        &self,
        window_id: WindowId,
    ) -> Option<(String, accesskit::Rect, bool)> {
        let window = self.registry.windows.get(&window_id)?;
        let band = window.title_band.as_ref()?;
        let placed = band.segments.iter().find(|segment| segment.id == StatusSegmentId::Window)?;
        let renderer = window.renderer.as_ref()?;
        let spoken = renderer
            .band_view()
            .segments
            .iter()
            .find(|segment| segment.id == StatusSegmentId::Window)?
            .spoken
            .clone();
        let bounds = accesskit::Rect {
            x0: f64::from(placed.x),
            y0: f64::from(band.top),
            x1: f64::from(placed.x + placed.width),
            y1: f64::from(band.top + band.height),
        };
        Some((format!("{}: {}", spoken.name, spoken.value), bounds, placed.click.is_some()))
    }

    /// The caption buttons `window_id` exposes to assistive technology, with localized names and
    /// raster-px bounds; empty without self-drawn buttons.
    pub(in crate::app) fn accessible_caption(
        &self,
        window_id: WindowId,
    ) -> Vec<(CaptionButton, String, accesskit::Rect)> {
        let Some(window) = self.registry.windows.get(&window_id) else {
            // When: window_id has no entry in windows, it exposes no buttons.
            return Vec::new();
        };
        let Some(renderer) = window.renderer.as_ref() else {
            // When: the window has no renderer, there is no band to read.
            return Vec::new();
        };
        let band = renderer.window_band();
        let (width, _) = renderer.surface_size();
        let maximized = window.window.as_ref().is_some_and(|native| native.is_maximized());
        sonicterm_ui::window_band::caption_buttons(
            &band,
            width as f32,
            renderer.band_height(),
            renderer.scale_factor(),
        )
        .into_iter()
        .map(|(button, rect)| {
            let key = match button {
                CaptionButton::Minimize => "caption-minimize",
                CaptionButton::Maximize if maximized => "caption-restore",
                CaptionButton::Maximize => "caption-maximize",
                CaptionButton::Close => "caption-close",
            };
            let bounds = accesskit::Rect {
                x0: f64::from(rect.left),
                y0: f64::from(rect.top),
                x1: f64::from(rect.left + rect.width),
                y1: f64::from(rect.top + rect.height),
            };
            (button, self.i18n.translate(key), bounds)
        })
        .collect()
    }

    /// Route a left button `state` change in `window_id` through the titlebar band first. Returns
    /// whether the band consumed it; a released Close button replays `CloseRequested`.
    pub(in crate::app) fn route_band_left_input(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        window_id: WindowId,
        state: winit::event::ElementState,
    ) -> bool {
        let Some((cursor_x, cursor_y)) = self
            .registry
            .windows
            .get(&window_id)
            .map(|window| (window.cursor_pos.0 as f32, window.cursor_pos.1 as f32))
        else {
            // When: window_id has no entry in windows, the band has nothing to route.
            return false;
        };
        match state {
            winit::event::ElementState::Pressed => {
                self.press_window_band(window_id, cursor_x, cursor_y)
            }
            winit::event::ElementState::Released => {
                let (consumed, close) = self.release_window_band(window_id, cursor_x, cursor_y);
                if close {
                    // close, the Close button ends the window as the system button would.
                    winit::application::ApplicationHandler::window_event(
                        self,
                        event_loop,
                        window_id,
                        winit::event::WindowEvent::CloseRequested,
                    );
                }
                consumed
            }
        }
    }
}

#[cfg(test)]
#[path = "titlebar_band_tests.rs"]
mod titlebar_band_tests;
