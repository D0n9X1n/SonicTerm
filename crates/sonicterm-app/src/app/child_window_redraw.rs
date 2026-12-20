//! Child-window `RedrawRequested` handling: one coherent frame per request, the
//! OS IME candidate anchor, and the tab-bar snapshot for cross-window drags.

use std::collections::BTreeSet;
use std::time::Instant;

use winit::{event_loop::ActiveEventLoop, window::WindowId};

use super::{poll_command_events_for_child_window, App, RuntimeSmokeFailure};

impl App {
    /// Draw an admitted child using only this owner's installed text and live media snapshots.
    pub(super) fn handle_child_redraw_requested(
        &mut self,
        event_loop: &ActiveEventLoop,
        win_id: WindowId,
        process_privileged: bool,
        was_dirty: bool,
        pty_burst: bool,
        broadcast_participants: &BTreeSet<u64>,
    ) {
        // The bar holds its widths while a tab gesture runs in any window or this window's own
        // pointer rests on it.
        let tab_bar_band = self
            .registry
            .windows
            .get(&win_id)
            .and_then(|window| window.renderer.as_ref())
            .and_then(|renderer| renderer.tab_bar_band());
        let hold_tab_widths = self.tab_widths_held_in(win_id, tab_bar_band);
        // A burst or strip-only frame reads the cache only; other frames set demand, never probe.
        let status_only = self
            .registry
            .windows
            .get(&win_id)
            .is_some_and(|child| child.redraw.status_only_attempt());
        let fg_probes = super::redraw::sets_fg_demand(pty_burst, status_only)
            .then_some(self.services.fg_probes.as_ref());
        let Some(child) = self.registry.windows.get_mut(&win_id) else {
            // When: `windows` no longer holds `win_id`, so this child closed and
            // has no frame left to render.
            return;
        };
        let mut timing = crate::app::render_timing::RenderTiming::start("child");
        // Rendering this frame: drop any pending-deferral marker
        // so the frame-boundary wakeup loop stops re-requesting
        // redraws on this child (an idle re-request loop would be
        // the forbidden unconditional heartbeat redraw).
        self.pending_redraw_windows.remove(&win_id);
        child.tabs.clear_expired_command_badges(Instant::now());
        if self.services.commands_may_be_pending() {
            // When: commands_may_be_pending, drain markers before drawing even if no badge expired.
            let config = &self.config;
            let _ = poll_command_events_for_child_window(child, config);
        }
        crate::app::refresh_window_tab_privileges(
            &mut child.tabs,
            &child.tab_states,
            &mut child.panes,
            fg_probes,
            Instant::now(),
        );
        if let Some(timing) = timing.as_mut() {
            timing.lap("poll");
        }
        let mut posts = smallvec::SmallVec::<[(u64, u64); 8]>::new();
        let result = self.draw_projected(
            win_id,
            process_privileged,
            hold_tab_widths,
            broadcast_participants,
            &mut timing,
            |pane, ticket| {
                posts.push((pane, ticket));
                true
            },
        );
        self.post_local_clearances(posts);
        let Some(outcome) = self.native_draw_outcome(win_id, result, was_dirty) else {
            // When: no outcome exists, the child did not reach its renderer or smoke boundary.
            return;
        };
        let Some(child) = self.registry.windows.get_mut(&win_id) else {
            // When: win_id no longer exists, no sibling may inherit the completion.
            return;
        };
        let smoke_waiting_for_present = self
            .services
            .runtime_smoke
            .as_ref()
            .is_some_and(|smoke| smoke.is_waiting_for_adopted_present(win_id));
        let mut smoke_presented_count = None;
        if let Err(error) = outcome.into_render_result() {
            tracing::warn!(
                target: "sonicterm_app::app::child_window",
                "child render error: {error}"
            );
            if smoke_waiting_for_present {
                // Retain the presentation failure only while the adopted child proof is pending.
                smoke_presented_count = Some(Err(RuntimeSmokeFailure::Present));
            }
        } else if smoke_waiting_for_present {
            // When: rendering succeeded while `smoke_waiting_for_present` is true, retain its frame count.
            smoke_presented_count = Some(Ok(child.renderer().successful_frame_count()));
        }
        if let Some(smoke) = self.services.runtime_smoke.as_mut() {
            smoke.note_render_attempt();
        }
        if let Some(timing) = timing.as_mut() {
            timing.lap("render");
        }
        if let Some(presented) = smoke_presented_count {
            // When: `smoke_presented_count` contains `presented`, classify the adopted child frame.
            let count = match presented {
                Ok(count) => count,
                Err(failure) => {
                    // When: `presented` is `Err(failure)`, retain it and stop the smoke.
                    if let Some(smoke) = self.services.runtime_smoke.as_mut() {
                        smoke.fail(failure);
                    }
                    event_loop.exit();
                    return;
                }
            };
            let presented = self
                .services
                .runtime_smoke
                .as_mut()
                .is_some_and(|smoke| smoke.observe_adopted_present(win_id, count));
            if presented {
                // When: `presented` is true, release the adopted child after dropping every frame borrow.
                let _ = child;
                let released = self.close_child_window(win_id);
                self.registry.warm_window_pool.clear();
                let complete = self
                    .services
                    .runtime_smoke
                    .as_mut()
                    .is_some_and(|smoke| smoke.finish_warm_release(win_id, released));
                tracing::info!(
                    target: "sonicterm_app::app::child_window",
                    released,
                    "runtime smoke child presented and released"
                );
                if !complete {
                    tracing::error!(
                        target: "sonicterm_app::app::child_window",
                        "runtime smoke could not prove adopted child release"
                    );
                }
                if !complete
                    || self
                        .services
                        .runtime_smoke
                        .as_ref()
                        .is_some_and(|smoke| smoke.outcome().is_some())
                {
                    // A terminal outcome stops the smoke; otherwise a fresh-window phase still remains.
                    event_loop.exit();
                }
                return;
            }
        }
        let first_render_at = Instant::now();
        if let Some(tear) = child.pending_tear_out_timing.take() {
            tracing::warn!(
                target: "tear_out_timing",
                source = tear.source,
                create_window_ms = tear.create_window_ms,
                renderer_init_ms = tear.renderer_init_ms,
                resize_ms = tear.resize_ms,
                install_ms = tear.install_ms,
                first_render_total_ms = tear.total_until_first_render_ms(first_render_at),
                "tear-out latency breakdown"
            );
        }
        if child.role == super::WindowRole::Terminal {
            self.publish_child_window_tab_bar(win_id);
        }
        if let Some(timing) = timing {
            timing.finish();
        }
    }
}
