//! The first pane, whose program starts before the window it will appear in is built.
//!
//! The window, the renderer and its fonts take most of a launch, and a shell's startup needs none of
//! them. The program runs at the configured grid and its output queues. Nothing parses it yet: an
//! image, for one, moves the cursor by cells whose pixel size only the renderer knows. The pane
//! waits here until the first tab asks for the same launch, and is retired if no tab does.

use super::pane_launch::PaneLaunch;
use super::*;
use sonicterm_types::LaunchRequest;

/// A running pane no window holds yet.
pub(in crate::app) struct PrestartedPane {
    id: u64,
    launch: PaneLaunch,
    state: PaneState,
}

/// The launch the first tab will ask for, given what the platform queued before the first window.
/// `None` waits for the window: a script draft is typed once its tab exists.
fn first_launch(queued: &[LaunchRequest]) -> Option<PaneLaunch> {
    let launches = |request: &&LaunchRequest| !matches!(request, LaunchRequest::Notice(_));
    match queued.iter().find(launches) {
        None => Some(PaneLaunch::default()),
        Some(LaunchRequest::Terminal(launch)) => Some(PaneLaunch::for_terminal(launch.clone())),
        Some(_) => None,
    }
}

/// Whether a window opens at exactly the configured grid when its content can take up to `area`. The
/// early program is told that grid before the window exists, so when the window may open at another
/// size, the program must wait for the true one. `measure` reads the font's cell, its line height not
/// applied. No size can stand in for it: some fonts are much taller than their size says.
fn configured_grid_fits(
    config: &Config,
    area: Option<winit::dpi::LogicalSize<f64>>,
    measure: impl FnOnce() -> Option<(f32, f32)>,
) -> bool {
    let Some(area) = area else {
        // When: area is None, a window manager may tile the window at a size of its own.
        return false;
    };
    let (cols, rows) = window_setup::configured_grid(config);
    if cols < MIN_WINDOW_COLS || rows < MIN_WINDOW_ROWS {
        // When: cols or rows is below the window's minimum grid, the window opens larger.
        return false;
    }
    let (window, font) = (&config.window, &config.font);
    let fits = |(cell_w, cell_h): (f32, f32)| {
        let width = f32::from(cols) * cell_w + window.padding_left + window.padding_right;
        let height = f32::from(rows) * cell_h * font.line_height
            + window.padding_top
            + window.padding_bottom
            + sonicterm_ui::tabbar_view::TAB_BAR_HEIGHT
            + window_setup::top_chrome_height(config);
        f64::from(width) <= area.width && f64::from(height) <= area.height
    };
    measure().is_some_and(fits)
}

/// The configured font's cell in logical pixels at `scale`, rounded up to whole device pixels. The
/// renderer built next takes the font loaded here, so this moves that work rather than adds it.
fn measured_cell(
    config: &Config,
    font_dirs: &[std::path::PathBuf],
    scale: f64,
) -> Option<(f32, f32)> {
    let font = &config.font;
    let (cell_w, cell_h) = sonicterm_gpu::core::measure_font_cell(
        crate::app::live_font::font_choice(font),
        font.size,
        scale as f32,
        font.effective_weight_scale(),
        font_dirs,
    )?;
    Some((cell_w.ceil() / scale as f32, cell_h.ceil() / scale as f32))
}

impl App {
    /// Start a main-window pane at `size` cells, or the main renderer's whole-window size when `size`
    /// is `None`, and parse its output; an agent's helper starts at the size its split will give it.
    pub(in crate::app) fn spawn_pane_sized(
        &self,
        pane_id: u64,
        launch: &PaneLaunch,
        size: Option<(u16, u16)>,
    ) -> PaneState {
        let state = self.start_pane_program(pane_id, launch, size);
        self.start_pane_workers(pane_id, &state);
        state
    }

    /// The main window's cell in pixels, once its renderer measured one.
    pub(in crate::app) fn main_cell_size(&self) -> Option<(f32, f32)> {
        let test_cell =
            self.testing.test_viewport_override.map(|(_, cell_w, cell_h)| (cell_w, cell_h));
        test_cell.or_else(|| self.main_renderer().map(|renderer| renderer.cell_size()))
    }

    /// Parse the output of a pane whose program runs.
    fn start_pane_workers(&self, pane_id: u64, state: &PaneState) {
        if state.pty.is_some() {
            let proxy = self.event_loop_proxy.clone();
            spawn_pane::spawn_pane_workers(pane_id, state, proxy, "sonicterm-vt-loop");
        }
    }

    /// Start the first tab's program now. The caller started the control server, so its shell gets
    /// `SONICTERM_CONTROL` like every later one. By now the platform delivered what this launch
    /// should open, so a document gets one shell, not a default one as well. When `area`, the most a
    /// window's content can take, may not hold the configured grid, nothing starts early, so a program
    /// never reads a wrong size.
    pub(in crate::app) fn prestart_first_pane(
        &mut self,
        area: Option<winit::dpi::LogicalSize<f64>>,
        scale: f64,
    ) {
        if !configured_grid_fits(&self.config, area, || {
            measured_cell(&self.config, &self.fonts.font_dirs, scale)
        }) {
            // When: configured_grid_fits is false, the first tab starts its pane at the real size.
            return;
        }
        let Some(launch) = first_launch(&crate::launch_queue::queued()) else {
            // When: first_launch is None, the first tab starts its own pane.
            return;
        };
        let started = Instant::now();
        let id = next_pane_id();
        let size = window_setup::configured_grid(&self.config);
        let state = self.start_pane_program(id, &launch, Some(size));
        // The program's launch is timed here, where it happens; the tab that takes the pane adds
        // only its own work.
        self.note_pane_create(started);
        self.note_startup(started, |spans| &mut spans.pane_spawn_ns);
        self.services.prestarted = Some(PrestartedPane { id, launch, state });
    }

    /// Take the waiting pane for a main-window tab that asks for `launch`, and point its output at
    /// that window. Another launch leaves it waiting. Once the tab has sized the pane, the caller
    /// starts its workers with [`Self::start_adopted_workers`].
    pub(in crate::app) fn adopt_prestarted(
        &mut self,
        launch: &PaneLaunch,
    ) -> Option<(u64, PaneState)> {
        let window_id = self.registry.main_window_id?;
        let pane = self.services.prestarted.take_if(|pane| pane.launch == *launch)?;
        *pane.state.redraw_target.lock() = Some(window_id);
        Some((pane.id, pane.state))
    }

    /// Parse an adopted pane's output, now that it has its window's cells.
    pub(in crate::app) fn start_adopted_workers(&self, pane_id: u64) {
        if let Some(pane) = self.pane_by_id(pane_id) {
            self.start_pane_workers(pane_id, pane);
        }
    }

    /// End a waiting pane that no tab took.
    pub(in crate::app) fn retire_prestarted(&mut self) {
        if let Some(pane) = self.services.prestarted.take() {
            tracing::debug!(pane = pane.id, "the first pane was not used");
            self.retire_pane(DetachedPane::unattached(pane.id, pane.state));
        }
    }
}

#[cfg(test)]
#[path = "prestart_tests.rs"]
mod prestart_tests;
