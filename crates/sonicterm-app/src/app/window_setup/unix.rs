//! Window setup shared by macOS and Linux, compiled for every target except
//! Windows: the theme background request has no window class to retarget,
//! and a DPI transition's target size gets no monitor work-area cap. An opening window is still
//! kept within its screen.

use super::*;

#[cfg(not(target_os = "windows"))]
#[doc(hidden)]
/// Accept the theme background request on platforms with no window class to
/// retarget, so window-creation sites stay identical across platforms.
pub fn install_native_window_background(_window: &Window, _bg_hex: &str) {}

#[cfg(not(target_os = "windows"))]
pub(super) fn destination_available_inner_size(
    _window: &Window,
    _old_scale: f64,
    _new_scale: f64,
    _minimum: winit::dpi::PhysicalSize<u32>,
) -> winit::dpi::PhysicalSize<u32> {
    winit::dpi::PhysicalSize::new(u32::MAX, u32::MAX)
}

/// The most a window's content can take before any window exists, logical px. On Linux a window
/// manager may tile the window, so no size is certain.
pub(in crate::app) fn opening_area(
    _monitor: &winit::monitor::MonitorHandle,
) -> Option<winit::dpi::LogicalSize<f64>> {
    #[cfg(target_os = "macos")]
    return titlebar::main_screen_content();
    #[cfg(not(target_os = "macos"))]
    None
}

/// The largest inner size `window` can open at: the part of its screen free of the menu bar and
/// the Dock, less the window's own frame.
#[cfg(target_os = "macos")]
pub(super) fn opening_available_inner_size(window: &Window) -> winit::dpi::PhysicalSize<u32> {
    titlebar::visible_screen_content(window)
        .map_or(winit::dpi::PhysicalSize::new(u32::MAX, u32::MAX), |content| {
            content.to_physical(window.scale_factor())
        })
}

/// The largest inner size `window` can open at: its monitor's, when the display server names one.
/// The window manager still makes room for its own panels and decorations.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(super) fn opening_available_inner_size(window: &Window) -> winit::dpi::PhysicalSize<u32> {
    window
        .current_monitor()
        .or_else(|| window.primary_monitor())
        .map(|monitor| monitor.size())
        .filter(|size| size.width > 0 && size.height > 0)
        .unwrap_or(winit::dpi::PhysicalSize::new(u32::MAX, u32::MAX))
}
