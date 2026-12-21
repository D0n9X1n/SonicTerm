//! UI-owned screenshot requests. The renderer owns the pixel state; only a reply sender,
//! authority and stable target survive across turns here. No parser or worker lock is needed.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use sonicterm_gpu::core::CaptureError;

use super::screenshot::Target;
use super::{LoopCall, LoopReply, LoopRequest, McpShared};
use crate::app::redraw::RedrawCause;
use crate::app::{App, WindowId};

pub(in crate::app) struct Capture {
    owner: WindowId,
    request: LoopRequest,
    shared: Arc<McpShared>,
}

fn refused(code: &'static str) -> LoopReply {
    let message = match code {
        "busy" => "a capture is pending for this window",
        "out_of_scope" => "the target includes a pane outside the read scope",
        "not_visible" => "the pane is not in the visible layout",
        "revoked" => "the connection or its permissions changed",
        "pane_gone" => "no such terminal pane",
        "window_gone" => "no such terminal window",
        _ => "no fresh frame available",
    };
    LoopReply::Refused(code, message.into())
}

fn capture_error(error: CaptureError) -> LoopReply {
    refused(match error {
        CaptureError::Busy => "busy",
        CaptureError::NotVisible => "not_visible",
        CaptureError::Unavailable => "unavailable",
    })
}

impl App {
    // Ordering: closed and generation Acquire observe disconnects and permission changes.
    fn capture_target(
        &self,
        shared: &McpShared,
        request: &LoopRequest,
    ) -> Result<(WindowId, Option<u64>), LoopReply> {
        if request.closed.load(Ordering::Acquire)
            || shared.is_stopped()
            || shared.generation.load(Ordering::Acquire) != request.generation
        {
            // When: the request is revoked, do not look up its target or hand out pixels.
            return Err(refused("revoked"));
        }
        if Instant::now() >= request.deadline {
            // When: the deadline passed, a late frame is not an answer to this call.
            return Err(refused("unavailable"));
        }
        let access = shared.access(request.session);
        let read = shared.read();
        let LoopCall::Screenshot { target } = request.call else {
            // When: a different call reaches this handler, it cannot reserve a screenshot.
            return Err(refused("unavailable"));
        };
        match target {
            Target::Pane(pane_id) => {
                // When: the target is a Pane, authorize it before revealing whether it is visible.
                let slot =
                    self.registry.locate_pane(pane_id).ok_or_else(|| refused("pane_gone"))?;
                let window = &self.registry.windows[&slot.window_id];
                if window.role.is_report() {
                    // When: window.role is a report, it is not a terminal target.
                    return Err(refused("pane_gone"));
                }
                let pane = window.panes.get(&pane_id).ok_or_else(|| refused("pane_gone"))?;
                if !access.reads(read, pane.creator) {
                    // When: access excludes the creator, do not disclose visibility.
                    return Err(refused("out_of_scope"));
                }
                if window.tabs.active_index() != slot.tab_index
                    || window.tab_states[slot.tab_index]
                        .tree
                        .zoomed_pane_id()
                        .is_some_and(|zoom| zoom != pane_id)
                {
                    // When: the selected tab or zoom hides pane_id, never change selection for a read.
                    return Err(refused("not_visible"));
                }
                Ok((slot.window_id, Some(pane_id)))
            }
            Target::Window(index) => {
                // When: the target is a Window, preserve the window index order used in the pane list.
                let owner =
                    *self.mcp_window_order().get(index).ok_or_else(|| refused("window_gone"))?;
                let window = &self.registry.windows[&owner];
                if window.role.is_report() {
                    // When: window.role is a report, do not renumber later terminal windows.
                    return Err(refused("window_gone"));
                }
                // Check every leaf, including background tabs and zoom-hidden siblings. A detached
                // pane during transfer cannot be silently omitted from the authorization set.
                let mut allowed = !window.tab_states.is_empty();
                for tab in &window.tab_states {
                    tab.tree.for_each_leaf(&mut |pane_id| {
                        allowed &= window
                            .panes
                            .get(&pane_id)
                            .is_some_and(|pane| access.reads(read, pane.creator));
                    });
                }
                if !allowed {
                    // When: allowed is false for even one leaf, a full window shot is out of scope.
                    return Err(refused("out_of_scope"));
                }
                Ok((owner, None))
            }
        }
    }

    pub(super) fn begin_capture(&mut self, shared: &Arc<McpShared>, request: LoopRequest) {
        let start = self.capture_target(shared, &request).and_then(|(owner, pane)| {
            if self.services.captures.iter().any(|capture| capture.owner == owner) {
                // When: captures already contains this owner, keep the first sender and deadline intact.
                return Err(refused("busy"));
            }
            let window =
                self.registry.windows.get_mut(&owner).ok_or_else(|| refused("window_gone"))?;
            if !window.frame_deadlines_allowed() {
                // When: the window is hidden or suppressed, it cannot produce a fresh frame.
                return Err(refused("unavailable"));
            }
            let renderer = window.renderer.as_mut().ok_or_else(|| refused("unavailable"))?;
            renderer.request_capture(pane, Instant::now()).map_err(capture_error)?;
            Ok(owner)
        });
        match start {
            Ok(owner) => {
                // The reply travels through the same bounded channel, but only after a later redraw.
                self.services.captures.push(Capture { owner, request, shared: Arc::clone(shared) });
                self.request_owner_redraw(owner, RedrawCause::Expose);
            }
            Err(reason) => {
                // When: start returns a reason for refusal, a disconnected worker no longer needs it.
                let _ = request.reply.try_send(reason);
            }
        }
    }

    // Recheck the actual frame's authority before lending its pixels. A tab transfer or a
    // newly opened private tab could otherwise race both admission and map completion.
    pub(in crate::app) fn check_capture_before_draw(&mut self, owner: WindowId) {
        let Some(index) = self.services.captures.iter().position(|capture| capture.owner == owner)
        else {
            // When: no capture is pending for this owner, the ordinary redraw needs no scope check.
            return;
        };
        let capture = &self.services.captures[index];
        let reason = match self.capture_target(&capture.shared, &capture.request) {
            Ok((current, _)) if current == owner => {
                // When: the current owner still matches the authorized window, allow its frame to proceed.
                return;
            }
            Ok(_) => refused("unavailable"),
            Err(reason) => reason,
        };
        if let Some(renderer) =
            self.registry.windows.get_mut(&owner).and_then(|window| window.renderer.as_mut())
        {
            renderer.cancel_capture();
        }
        let capture = self.services.captures.swap_remove(index);
        let _ = capture.request.reply.try_send(reason);
    }

    pub(in crate::app) fn capture_deadline(&self) -> Option<Instant> {
        self.services
            .captures
            .iter()
            .map(|capture| {
                let deadline = capture.request.deadline;
                self.registry
                    .windows
                    .get(&capture.owner)
                    .and_then(|window| window.renderer.as_ref())
                    .and_then(|renderer| renderer.capture_deadline())
                    .map_or(deadline, |wake| wake.min(deadline))
            })
            .min()
    }

    pub(in crate::app) fn service_captures(&mut self, now: Instant) {
        let mut captures = std::mem::take(&mut self.services.captures);
        captures.retain(|capture| {
            let active = self
                .registry
                .windows
                .get(&capture.owner)
                .and_then(|window| window.renderer.as_ref());
            let Some(renderer) = active else {
                // When: the renderer was lost, a replacement window must not answer this request.
                let _ = capture.request.reply.try_send(refused("unavailable"));
                return false;
            };
            let due = renderer.capture_deadline();
            if due.is_some_and(|wake| wake > now)
                && capture.request.deadline > now
                && renderer.device_accepts_gpu_work()
                && !capture.shared.is_stopped()
                && !capture.request.closed.load(Ordering::SeqCst)
                && capture.shared.generation.load(Ordering::SeqCst) == capture.request.generation
            {
                // When: no capture deadline is due, do not submit work on unrelated callbacks.
                return true;
            }
            let checked = self.capture_target(&capture.shared, &capture.request);
            let renderer = self
                .registry
                .windows
                .get_mut(&capture.owner)
                .and_then(|window| window.renderer.as_mut())
                .expect("live capture renderer");
            let reply = match checked {
                Ok((owner, _)) if owner == capture.owner && due.is_some() => {
                    // When: owner still matches and the renderer has a due capture, only this slot may complete.
                    match renderer.capture_tick(now) {
                        Some(Ok(pixels)) => LoopReply::Screenshot(pixels),
                        Some(Err(error)) => capture_error(error),
                        None => {
                            // When: capture_tick returns None, keep the sender for the next mapping wake.
                            return true;
                        }
                    }
                }
                Err(reason) => reason,
                _ => refused("unavailable"),
            };
            renderer.cancel_capture();
            let _ = capture.request.reply.try_send(reply);
            false
        });
        self.services.captures = captures;
    }
}
