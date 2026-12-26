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

    /// Parse the output of a pane whose program runs.
    fn start_pane_workers(&self, pane_id: u64, state: &PaneState) {
        if state.pty.is_some() {
            let proxy = self.event_loop_proxy.clone();
            spawn_pane::spawn_pane_workers(pane_id, state, proxy, "sonicterm-vt-loop");
        }
    }

    /// Start the first tab's program now. The caller started the control server, so its shell gets
    /// `SONICTERM_CONTROL` like every later one. By now the platform delivered what this launch
    /// should open, so a document gets one shell, not a default one as well.
    pub(in crate::app) fn prestart_first_pane(&mut self) {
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
