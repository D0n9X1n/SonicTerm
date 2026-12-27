//! A new window's opening size: the grid it must hold, and which windows ask for one.

use super::*;

/// The grid the renderer would report along one axis, computed as `GpuRenderer::cells` does.
fn cells_along(extent_px: u32, cell_px: f32, chrome_px: &[f32]) -> u16 {
    let inner_px = chrome_px.iter().fold(extent_px as f32, |left, part| left - part);
    (inner_px.max(cell_px) / cell_px).floor() as u16
}

/// Whatever the measured cell, chrome and scale, the size holds the configured count exactly: a
/// rounded request neither drops the last column nor leaves room for another.
#[test]
fn an_axis_holds_exactly_the_configured_count_at_every_scale() {
    for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 3.0] {
        for cell_px in [7.0_f32, 7.8, 7.826_172, 9.6, 15.6, 15.652_344, 16.0, 31.3] {
            for chrome_px in [&[0.0_f32, 0.0][..], &[8.0, 12.0], &[25.3, 30.7, 6.6]] {
                for count in [30_u16, 80, 100, 107, 120, 200, 333] {
                    let extent_px = whole_logical_px(axis_px(count, cell_px, chrome_px), scale);
                    assert_eq!(
                        cells_along(extent_px, cell_px, chrome_px),
                        count,
                        "{count} cells of {cell_px} px beside {chrome_px:?} at {scale}"
                    );
                }
            }
        }
    }
}

/// A window system that sizes windows in logical px gets a whole number of them, so its own
/// rounding cannot shrink the window.
#[test]
fn an_extent_grows_to_whole_logical_pixels() {
    assert_eq!(whole_logical_px(1251, 2.0), 1252);
    assert_eq!(whole_logical_px(1252, 2.0), 1252);
    assert_eq!(whole_logical_px(999, 1.0), 999);
    // 1001 px at 1.5 is 667.33 logical px; 668 of them are 1002 px.
    assert_eq!(whole_logical_px(1001, 1.5), 1002);
}

/// A window with no window to inherit from asks for the configured grid; one opened from another
/// keeps that window's size and asks for no grid, so its size is never corrected.
#[test]
fn only_a_configured_request_names_a_grid() {
    let mut config = Config::default();
    config.window.cols = 120;
    config.window.rows = 32;
    let request = configured_window_request(&config, true);
    assert_eq!(request.grid, Some((120, 32)));
    assert_eq!(request.inner_size, configured_window_size(&config, true));
    let app = App::new(Theme::default(), config, Keymap::default());
    assert_eq!(app.window_request(None).grid, Some((120, 32)));
    let inherits = include_str!("../misc_window_create.rs");
    assert!(inherits.contains("WindowRequest { inner_size, grid: None }"));
}

/// Every way to open a terminal window fits it before a shell can start in it: the size comes
/// after the renderer exists and before the pane does.
#[test]
fn every_terminal_window_is_fitted_before_its_first_shell() {
    let main = include_str!("../event_loop.rs");
    let resumed = main.split_once("fn do_resumed(").unwrap().1;
    let fitted = resumed.find("self.fit_opening_window(").unwrap();
    assert!(resumed.find("GpuRenderer::new(").unwrap() < fitted);
    assert!(fitted < resumed.find("self.seed_initial_tabs()").unwrap());
    let child = include_str!("../misc_window_create.rs");
    let created = child.split_once("fn create_new_terminal_window(").unwrap().1;
    let fitted = created.find("self.fit_opening_window(").unwrap();
    assert!(created.find("self.configure_child_renderer(").unwrap() < fitted);
    assert!(fitted < created.find("let (cols, rows) = renderer.cells();").unwrap());
    // A torn-out tab keeps its shell; both a pooled and a fresh destination are fitted.
    let tear_out = include_str!("../tear_out_destination.rs");
    assert_eq!(tear_out.matches("self.fit_opening_window(").count(), 2);
}
