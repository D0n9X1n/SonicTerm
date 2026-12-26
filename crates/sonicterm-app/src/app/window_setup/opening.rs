//! The size a new window opens at. The native window exists before its fonts are measured, so it
//! is created at an estimate and corrected once, while still hidden, before its first shell starts.

use super::*;

/// The configured grid, bounded as the renderer bounds every grid.
pub(in crate::app) fn configured_grid(config: &Config) -> (u16, u16) {
    sonicterm_grid::grid::bounded_grid_size(
        u64::from(config.window.cols),
        u64::from(config.window.rows),
    )
}

/// The request of a window no other window lends its size to: the configured grid, created at the
/// estimate [`configured_window_size`] makes.
pub(in crate::app) fn configured_window_request(
    config: &Config,
    tab_bar_visible: bool,
) -> WindowRequest {
    WindowRequest {
        inner_size: configured_window_size(config, tab_bar_visible),
        grid: Some(configured_grid(config)),
    }
}

/// The raster px along one axis that hold `count` cells of `cell_px` beside `chrome_px`.
///
/// The renderer subtracts the same parts in the same order and rounds down, so the sum is checked
/// that way: a rounding error must not cost the last column or row.
fn axis_px(count: u16, cell_px: f32, chrome_px: &[f32]) -> u32 {
    let chrome_total: f32 = chrome_px.iter().sum();
    let mut extent_px = (f32::from(count) * cell_px + chrome_total).ceil().max(1.0) as u32;
    let fits = |extent_px: u32| {
        let inner_px = chrome_px.iter().fold(extent_px as f32, |left, part| left - part);
        (inner_px / cell_px).floor() >= f32::from(count)
    };
    if !fits(extent_px) {
        extent_px += 1;
    }
    extent_px
}

/// `extent_px` grown to a whole number of logical px. macOS and Wayland size windows in those, and
/// a request rounded down there would drop a column or a row.
fn whole_logical_px(extent_px: u32, scale: f64) -> u32 {
    let logical = (f64::from(extent_px) / scale.max(0.1)).ceil();
    ((logical * scale.max(0.1)).ceil() as u32).max(extent_px)
}

/// The physical inner size whose content area holds exactly `grid` in `renderer`'s current
/// layout: its measured cell, padding, tab bar, status line and titlebar band.
fn grid_inner_size(
    grid: (u16, u16),
    renderer: &GpuRenderer,
    scale: f64,
) -> winit::dpi::PhysicalSize<u32> {
    let (cell_w, cell_h) = renderer.cell_size();
    let width_px =
        axis_px(grid.0, cell_w, &[renderer.padding_left_px(), renderer.padding_right_px()]);
    let height_px = axis_px(
        grid.1,
        cell_h,
        &[renderer.top_inset(), renderer.bottom_inset(), renderer.padding_bottom_px()],
    );
    winit::dpi::PhysicalSize::new(
        whole_logical_px(width_px, scale),
        whole_logical_px(height_px, scale),
    )
}

/// The physical inner size `request` asks of `window`: its grid when it names one, capped to what
/// the monitor has room for, else its logical size.
fn requested_inner_size(
    window: &Window,
    renderer: &GpuRenderer,
    request: WindowRequest,
) -> winit::dpi::PhysicalSize<u32> {
    let scale = window.scale_factor();
    let Some(grid) = request.grid else {
        // When: request.grid is None, the size was inherited from a window and is kept as it is.
        return request.inner_size.to_physical::<u32>(scale);
    };
    let wanted = grid_inner_size(grid, renderer, scale);
    let available = opening_available_inner_size(window);
    winit::dpi::PhysicalSize::new(
        wanted.width.min(available.width),
        wanted.height.min(available.height),
    )
}

/// Size `window` as `request` asks, never below the terminal minimum, and give its renderer the
/// size it has afterwards. Returns whether the renderer accepted that size.
///
/// A window system that answers later still reports the old size here; its `Resized` then refits
/// the panes like any other resize.
fn apply_window_request(
    window: &Window,
    renderer: &mut GpuRenderer,
    request: WindowRequest,
) -> bool {
    let minimum = refresh_dpi_minimum(window, renderer);
    let desired = requested_inner_size(window, renderer, request);
    let desired = winit::dpi::PhysicalSize::new(
        desired.width.max(minimum.width),
        desired.height.max(minimum.height),
    );
    // An asynchronous request leaves the current extent authoritative until Resized supplies the accepted dimensions.
    let actual = window.request_inner_size(desired).unwrap_or_else(|| window.inner_size());
    // A requested window presents its first frame, which no synchronized hold can keep back.
    renderer.try_resize_outcome(actual.width, actual.height)
        != sonicterm_gpu::core::ResizeOutcome::Rejected
}

impl App {
    /// Give a new, still hidden terminal window its opening size: first everything that takes
    /// space inside it, so nothing moves the grid later, then the size `request` asks for.
    /// Returns whether the renderer accepted the size. Every way to open a terminal window calls
    /// this before its first shell starts.
    pub(in crate::app) fn fit_opening_window(
        &mut self,
        window: &Window,
        renderer: &mut GpuRenderer,
        request: WindowRequest,
    ) -> bool {
        renderer.set_tab_bar_visible(self.tab_bar_visible);
        renderer.set_window_band(titlebar::read_window_band(window, self.config.window.titlebar));
        self.apply_strip_layout(renderer);
        apply_window_request(window, renderer, request)
    }
}

#[cfg(test)]
#[path = "opening_tests.rs"]
mod opening_tests;
