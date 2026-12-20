//! Native result handling and deferred local receipt delivery for both roles.

use super::*;
use crate::app::{visible_frame::FrameUnavailable, UserEvent};
use sonicterm_gpu::core::PresentOutcome;

impl App {
    // Queue only accepted local receipts. No parser service or event delivery inside the lend.
    pub(in crate::app) fn post_local_clearances(&self, posts: smallvec::SmallVec<[(u64, u64); 8]>) {
        for (pane_id, ticket) in posts {
            let sent = self.event_loop_proxy.as_ref().is_some_and(|proxy| {
                proxy.send_event(UserEvent::LocalViewReleased { pane_id, ticket }).is_ok()
            });
            if !sent {
                if let Some(pane) = self.registry.pane(pane_id) {
                    pane.change_signal.return_local_ticket(ticket);
                }
            }
        }
    }

    // A busy store has already armed the owner's retry floor. Missing views await publication.
    pub(in crate::app) fn native_draw_outcome(
        &mut self,
        owner: WindowId,
        result: Result<Option<PresentOutcome>, FrameUnavailable>,
        was_dirty: bool,
    ) -> Option<PresentOutcome> {
        match result {
            Ok(outcome) => outcome,
            Err(FrameUnavailable::Contended { .. }) => None,
            Err(why) => {
                // A layout failure settles or parks this owner without a lock retry.
                let now = self.dispatch_now();
                self.visible_frame_unavailable(owner, why, was_dirty, now);
                None
            }
        }
    }
}

#[cfg(test)]
#[path = "window_event_redraw_tests.rs"]
mod window_event_redraw_tests;

impl App {
    /// Ask the key's window for a frame once the key is handled, unless a step of the key
    /// already asked during this dispatch.
    pub(in crate::app) fn finish_window_key(&mut self, win_id: WindowId) {
        self.request_redraw_once(win_id);
    }
}
