//! The first pane, started before the event loop builds the window it will appear in.
//!
//! AppKit, the window and the renderer take most of a launch, and a shell needs none of them: its
//! parser answers queries, its output queues, and its size is the configured grid. The pane waits
//! here until the first tab asks for the same launch, and is retired if no tab does.

use super::pane_launch::PaneLaunch;
use super::*;
use sonicterm_types::LaunchRequest;

/// A running pane no window holds yet.
pub(in crate::app) struct PrestartedPane {
    id: u64,
    launch: PaneLaunch,
    state: PaneState,
}

/// The launch the first tab will ask for, given what the platform queued before the event loop.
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
    /// Start the first tab's program now. The control server starts first, so that its shell gets
    /// `SONICTERM_CONTROL` like every later one.
    pub(crate) fn prestart_first_pane(&mut self) {
        let Some(launch) = first_launch(&crate::launch_queue::queued()) else {
            // When: first_launch is None, the first tab starts its own pane.
            return;
        };
        self.reconcile_mcp();
        let id = next_pane_id();
        let size = window_setup::configured_grid(&self.config);
        let state = self.spawn_pane_sized(id, &launch, Some(size));
        self.services.prestarted = Some(PrestartedPane { id, launch, state });
    }

    /// Take the waiting pane for a main-window tab that asks for `launch`, and point its output at
    /// that window. Another launch leaves it waiting.
    pub(in crate::app) fn adopt_prestarted(
        &mut self,
        launch: &PaneLaunch,
    ) -> Option<(u64, PaneState)> {
        let window_id = self.registry.main_window_id?;
        let pane = self.services.prestarted.take_if(|pane| pane.launch == *launch)?;
        *pane.state.redraw_target.lock() = Some(window_id);
        if let Some(proxy) = &self.event_loop_proxy {
            // When: a `proxy` exists, output parsed earlier had no window to wake, so wake this one.
            let _ = proxy.send_event(UserEvent::PaneOutput { window_id, pane_id: pane.id });
        }
        Some((pane.id, pane.state))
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
