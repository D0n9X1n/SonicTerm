//! Drive the native main and child handlers with an attached renderer and local panes.

use sonicterm_app::app::App;
use std::time::{Duration, Instant};
use winit::{
    application::ApplicationHandler, dpi::PhysicalSize, event::WindowEvent,
    event_loop::ActiveEventLoop, window::WindowId,
};

// The synthetic owner and attached native window have different IDs. App requests
// land in the unregistered bucket; renderer requests belong to the owner record.
pub(super) fn requests(app: &App, owner: WindowId) -> u64 {
    let counts = app.frame_counters_snapshot().expect("counting dispatch");
    let (_, record) = counts.windows.iter().find(|(id, _)| *id == owner).expect("owner");
    counts.app.count("native_request_redraw_unregistered").unwrap()
        + record.count("native_request_redraw").unwrap()
}

// Cover must silence both resize and hover invalidation. Discard the first reveal
// ask without dispatching it: minimization must replace it, not await a lost event.
pub(super) fn check(app: &mut App, events: &ActiveEventLoop, owner: WindowId, pane: u64) {
    let dispatch =
        |app: &mut App, event| ApplicationHandler::window_event(app, events, owner, event);
    let grid = |app: &App| app.__test_child_pane_grid_size(owner, pane).expect("pane grid");
    let surface = |app: &mut App| app.__test_window_renderer_mut(owner).unwrap().surface_size();
    let original = surface(app);
    let covered = (800, 480);
    assert_ne!(original, covered);
    app.__test_set_frontmost_window(Some(owner));
    app.frontmost_mut().unwrap().hover_link = true;
    let before = requests(app, owner);
    dispatch(app, WindowEvent::Occluded(true));
    dispatch(app, WindowEvent::Resized(PhysicalSize::new(covered.0, covered.1)));
    assert_eq!(surface(app), covered);
    assert!(!app.frontmost().unwrap().hover_link);
    let covered_grid = grid(app);
    assert!(covered_grid.0 > 1 && covered_grid.1 > 1);
    let covered_asks = requests(app, owner) - before;
    dispatch(app, WindowEvent::Occluded(false));
    let revealed = requests(app, owner);
    assert_eq!(revealed - before - covered_asks, 1, "{owner:?}: covered reveal");

    dispatch(app, WindowEvent::Resized(PhysicalSize::new(0, 0)));
    let minimized = (surface(app), grid(app), requests(app, owner) - revealed);
    assert_eq!((covered_asks, minimized), (0, (covered, covered_grid, 0)), "{owner:?}");
    dispatch(app, WindowEvent::Resized(PhysicalSize::new(original.0, original.1)));
    assert_eq!(surface(app), original);
    assert_ne!(grid(app), covered_grid);
    assert_eq!(requests(app, owner) - revealed, 1, "{owner:?}: lost resize wake");
    let frames = app.__test_window_successful_frames(owner).unwrap();
    assert!(app.__test_set_window_last_render(owner, Instant::now() - Duration::from_secs(1)));
    dispatch(app, WindowEvent::RedrawRequested);
    assert_eq!(app.__test_window_successful_frames(owner), Some(frames + 1), "{owner:?}: restore");
}
