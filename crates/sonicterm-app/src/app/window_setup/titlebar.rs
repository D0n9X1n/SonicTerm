//! The integrated titlebar's native side: the window attributes it is created with, the band
//! metrics read back from the platform, and the titlebar gestures SonicTerm performs itself.

use sonicterm_cfg::config::TitlebarMode;
use sonicterm_ui::window_band::WindowBand;
use winit::window::{Window, WindowAttributes};

#[cfg(target_os = "macos")]
#[path = "titlebar_macos.rs"]
mod macos;

// The snap layouts routing runs only in the Windows subclass; other hosts compile it for tests.
#[cfg(any(target_os = "windows", test))]
#[path = "snap_route.rs"]
mod snap_route;

#[cfg(target_os = "windows")]
#[path = "titlebar_windows.rs"]
mod windows_snap;

/// Keep `window`'s snap layouts hook in step with its `band`, `band_height` raster px tall at
/// `scale`: on Windows a band with caption buttons offers the flyout on its maximise button;
/// elsewhere this does nothing.
pub(crate) fn sync_snap_layouts(window: &Window, band: WindowBand, band_height: f32, scale: f32) {
    #[cfg(target_os = "windows")]
    windows_snap::sync(window, band, band_height, scale);
    #[cfg(not(target_os = "windows"))]
    let _ = (window, band, band_height, scale);
}

/// Whether a terminal window created with `mode` gets the integrated band on this platform.
pub(crate) fn integrated(mode: TitlebarMode) -> bool {
    mode == TitlebarMode::Integrated && cfg!(any(target_os = "macos", target_os = "windows"))
}

/// The edge this platform's window buttons sit on: the right for Windows' caption buttons, the
/// left for macOS's traffic lights and for Linux, which has no band.
pub(crate) const fn button_edge() -> sonicterm_ui::window_band::ButtonEdge {
    if cfg!(target_os = "windows") {
        // When: cfg target_os is windows, SonicTerm draws the caption buttons on the right.
        sonicterm_ui::window_band::ButtonEdge::Right
    } else {
        // When: cfg target_os is another platform, its buttons (if any) are on the left.
        sonicterm_ui::window_band::ButtonEdge::Left
    }
}

/// `attrs` for a terminal window with titlebar `mode`. Integrated on macOS: a transparent titlebar
/// over a full-size content view with its title text hidden (the title is still set). Integrated
/// on Windows: an undecorated window that keeps its drop shadow. Native, Linux and report windows
/// keep the system titlebar.
pub(crate) fn titlebar_attributes(attrs: WindowAttributes, mode: TitlebarMode) -> WindowAttributes {
    if !integrated(mode) {
        // When: integrated(mode) is false, the system titlebar stays and attrs are unchanged.
        return attrs;
    }
    #[cfg(target_os = "macos")]
    let attrs = {
        use winit::platform::macos::WindowAttributesExtMacOS;
        attrs
            .with_titlebar_transparent(true)
            .with_fullsize_content_view(true)
            .with_title_hidden(true)
    };
    #[cfg(target_os = "windows")]
    let attrs = {
        use winit::platform::windows::WindowAttributesExtWindows;
        attrs.with_decorations(false).with_undecorated_shadow(true)
    };
    attrs
}

/// The band window `window`, created with titlebar `mode`, has now, logical px: the traffic
/// lights' centre and right edge on macOS, the caption buttons on Windows, and no buttons in full
/// screen; a native window has none.
pub(crate) fn read_window_band(window: &Window, mode: TitlebarMode) -> WindowBand {
    if !integrated(mode) {
        // When: integrated(mode) is false, the system titlebar means no band.
        return WindowBand::default();
    }
    if window.fullscreen().is_some() {
        // When: full screen hides the window buttons, the band holds only the name.
        return WindowBand::buttonless();
    }
    #[cfg(target_os = "macos")]
    {
        macos::traffic_light_band(window).unwrap_or_else(WindowBand::buttonless)
    }
    #[cfg(not(target_os = "macos"))]
    {
        WindowBand::caption()
    }
}

/// Logical px the titlebar band adds above the strip at creation for titlebar `mode`, before the
/// window exists to measure: the system titlebar height on macOS, the caption height on Windows.
pub(crate) fn creation_band_estimate(mode: TitlebarMode) -> f32 {
    if !integrated(mode) {
        // When: integrated(mode) is false, the system titlebar adds nothing to the inner size.
        return 0.0;
    }
    #[cfg(target_os = "macos")]
    {
        macos::titlebar_height_estimate()
    }
    #[cfg(not(target_os = "macos"))]
    {
        sonicterm_ui::window_band::CAPTION_BUTTON_HEIGHT
    }
}

/// Keep an integrated Windows window's drop shadow only outside full screen: winit draws the
/// undecorated shadow by moving the client area one pixel, which full screen must not have.
pub(crate) fn sync_fullscreen_shadow(window: &Window, mode: TitlebarMode) {
    #[cfg(target_os = "windows")]
    if integrated(mode) {
        // The shadow follows full screen; setting the same value again is a no-op inside winit.
        use winit::platform::windows::WindowExtWindows;
        window.set_undecorated_shadow(window.fullscreen().is_none());
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (window, mode);
}

/// The most a window's content can take on the main screen before any window exists, logical px.
#[cfg(target_os = "macos")]
pub(super) fn main_screen_content() -> Option<winit::dpi::LogicalSize<f64>> {
    macos::main_screen_content()
}

/// The content size a window like `window` has when it fills the free part of its screen, logical
/// px; `None` when AppKit cannot be asked.
#[cfg(target_os = "macos")]
pub(super) fn visible_screen_content(window: &Window) -> Option<winit::dpi::LogicalSize<f64>> {
    macos::visible_screen_content(window)
}

/// Put `window` back in the middle of its screen after its opening size changed. winit centres a
/// new macOS window at the size it was created with; elsewhere the window system places it.
pub(crate) fn recenter_window(window: &Window) {
    #[cfg(target_os = "macos")]
    macos::recenter(window);
    #[cfg(not(target_os = "macos"))]
    let _ = window;
}

/// Whether this platform can switch a live window between the integrated and system titlebars:
/// macOS only, since Windows always uses the integrated one and Linux always uses its own.
pub(crate) const fn titlebar_switchable() -> bool {
    cfg!(target_os = "macos")
}

/// The titlebar mode a window switching away from `mode` still has.
pub(crate) const fn other_mode(mode: TitlebarMode) -> TitlebarMode {
    match mode {
        TitlebarMode::Integrated => TitlebarMode::Native,
        TitlebarMode::Native => TitlebarMode::Integrated,
    }
}

/// The titlebar a window asked for `mode` shows now: `mode` once its native titlebar has followed
/// (`synced`), else still the other one, while a switch waits for full screen to end.
pub(crate) const fn shown_mode(mode: TitlebarMode, synced: bool) -> TitlebarMode {
    if synced {
        // When: synced, the native titlebar already has `mode`.
        return mode;
    }
    other_mode(mode)
}

/// Bring the live `window`'s native titlebar to `mode` where [`titlebar_switchable`], once it is
/// out of full screen: AppKit owns the titlebar while a window is full screen or entering or
/// leaving it, which its full-screen style-mask bit shows until the exit animation ends, so a
/// switch then waits for the next call. Returns whether `window` now has `mode`.
pub(crate) fn sync_titlebar(window: &Window, mode: TitlebarMode) -> bool {
    #[cfg(target_os = "macos")]
    {
        let want = integrated(mode);
        if macos::has_full_size_content(window) == Some(want) {
            // When: has_full_size_content already matches, the window has this titlebar.
            return true;
        }
        let full_screen = macos::in_full_screen(window).unwrap_or(true);
        if full_screen || window.fullscreen().is_some() {
            // When: AppKit or winit has the window in full screen, or animating out of it, the
            // switch waits until the transition ends.
            return false;
        }
        macos::apply_titlebar(window, want)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, mode);
        true
    }
}

/// What a double-click on empty titlebar space does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DoubleClickAction {
    /// Zoom (macOS) or maximise/restore (Windows).
    Maximize,
    /// Minimise the window.
    Minimize,
    /// Nothing.
    None,
}

/// The macOS `AppleActionOnDoubleClick` value `setting` as an action; an absent or unknown value
/// is the system default, zoom.
pub(crate) fn double_click_action(setting: Option<&str>) -> DoubleClickAction {
    match setting {
        Some("Minimize") => DoubleClickAction::Minimize,
        Some("None") => DoubleClickAction::None,
        _ => DoubleClickAction::Maximize,
    }
}

/// The system's titlebar double-click action: the user's macOS preference; maximise on Windows.
pub(crate) fn system_double_click_action() -> DoubleClickAction {
    #[cfg(target_os = "macos")]
    {
        double_click_action(macos::double_click_setting().as_deref())
    }
    #[cfg(not(target_os = "macos"))]
    {
        // No platform setting is read here, so the action is the macOS rule's default.
        double_click_action(None)
    }
}

/// The system's double-click time and the half-width and half-height of its double-click rectangle
/// in raster px: `GetDoubleClickTime` and `SM_CXDOUBLECLK`/`SM_CYDOUBLECLK` on Windows; the Windows
/// defaults (500 ms, a 4 × 4 rectangle) where no setting is read.
pub(crate) fn system_double_click_limits() -> (std::time::Duration, (f32, f32)) {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_CXDOUBLECLK, SM_CYDOUBLECLK,
        };
        let (millis, width, height) =
            // SAFETY: GetDoubleClickTime and GetSystemMetrics take no pointers and only read settings.
            unsafe {
                (
                    GetDoubleClickTime(),
                    GetSystemMetrics(SM_CXDOUBLECLK),
                    GetSystemMetrics(SM_CYDOUBLECLK),
                )
            };
        let half = |side: i32| (side.max(1) as f32) / 2.0;
        (std::time::Duration::from_millis(u64::from(millis.max(1))), (half(width), half(height)))
    }
    #[cfg(not(target_os = "windows"))]
    {
        (std::time::Duration::from_millis(500), (2.0, 2.0))
    }
}

/// Run `action` on `window`.
pub(crate) fn run_double_click(window: &Window, action: DoubleClickAction) {
    match action {
        DoubleClickAction::Maximize => window.set_maximized(!window.is_maximized()),
        DoubleClickAction::Minimize => window.set_minimized(true),
        DoubleClickAction::None => {
            // When: DoubleClickAction::None, the user turned the titlebar double-click off.
        }
    }
}

/// The click count of the native event being handled, on macOS; `None` elsewhere, where the App
/// counts clicks itself with the system's double-click time.
pub(crate) fn native_click_count() -> Option<u32> {
    #[cfg(target_os = "macos")]
    {
        macos::current_click_count()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[cfg(test)]
#[path = "titlebar_tests.rs"]
mod titlebar_tests;
