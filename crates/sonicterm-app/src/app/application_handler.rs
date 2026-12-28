//! Native ApplicationHandler callbacks and dispatch-scoped forwarding.

use winit::event_loop::ControlFlow;

use super::*;

/// Whether the wait armed at the end of the last turn still holds at `now`: this turn brought no event,
/// and no deadline passed. The system wakes an application for its own reasons too, as macOS does while it
/// measures a launch, and such a turn has nothing to read, draw or arm again.
pub(in crate::app) fn wait_stands(had_event: bool, armed: ControlFlow, now: Instant) -> bool {
    !had_event
        && match armed {
            ControlFlow::Wait => true,
            ControlFlow::WaitUntil(deadline) => now < deadline,
            ControlFlow::Poll => false,
        }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.turn_had_event = true;
        let _dispatch = self.frame_dispatch_scope();
        self.do_resumed(event_loop);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        self.turn_had_event = true;
        let _dispatch = self.frame_dispatch_scope();
        self.note_frame_user_wake();
        let started = self.frame_clock_start();
        let event_loop = Some(event_loop);
        if !matches!(event, UserEvent::PaneOutput { .. } | UserEvent::DisplayLinkTick { .. }) {
            // Every event but output and a display tick can reach a window's titlebar.
            self.band_check.invalidate();
        }
        self.do_user_event(event_loop, event);
        self.after_dispatch();
        self.note_frame_dispatch(frame_counters::DispatchKind::UserEvent, started);
        self.emit_frame_lines(None);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, win_id: WindowId, event: WindowEvent) {
        // Cover the entire native dispatch, including denied attempts and post-draw bookkeeping.
        #[cfg(any(test, feature = "test-support"))]
        let _projection =
            matches!(event, WindowEvent::RedrawRequested).then(invariants::projecting);
        let _dispatch = self.frame_dispatch_scope();
        let started = self.frame_clock_start();
        self.turn_had_event = true;
        let drawing = matches!(event, WindowEvent::RedrawRequested);
        let redraw = started.is_some() && drawing;
        if redraw {
            // the gate is on, a watched window's dispatch entry is recorded first.
            self.note_dispatch_entry(win_id);
        }
        // The dispatch may close the window, so whether it counts is read before it runs.
        let counted = started.is_some() && self.begin_window_handler(win_id);
        if redraw {
            // the gate is on, a redraw is counted and takes its panes' pending flushes.
            self.note_redraw_requested(win_id);
        }
        if !drawing {
            // A window's focus, size, zoom or titlebar mode can change only in one of these events.
            match event {
                WindowEvent::Resized(_)
                | WindowEvent::Moved(_)
                | WindowEvent::Focused(_)
                | WindowEvent::Occluded(_)
                | WindowEvent::ScaleFactorChanged { .. } => self.band_check.settle(Instant::now()),
                _ => self.band_check.invalidate(),
            }
        }
        let event_loop = Some(event_loop);
        self.do_window_event(event_loop, win_id, event);
        if !drawing {
            // Focus and overlay edits belong to the event that changed them, never a presentation.
            self.after_dispatch();
        }
        if let Some(started) = started {
            // the gate is on, the window's handler time is recorded.
            self.note_window_handler(win_id, started, counted);
            self.emit_frame_lines(Some((win_id, redraw)));
            if redraw {
                // A watched dispatch's return is recorded after its bookkeeping.
                self.note_dispatch_return(win_id);
            }
        }
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: winit::event::StartCause) {
        let _dispatch = self.frame_dispatch_scope();
        self.note_frame_wake(&cause);
        let started = self.frame_clock_start();
        self.do_new_events(event_loop, cause);
        self.note_frame_dispatch(frame_counters::DispatchKind::NewEvents, started);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let had_event = std::mem::take(&mut self.turn_had_event)
            || self.pending_exit
            || !self.pending_caption_close.is_empty();
        if wait_stands(had_event, event_loop.control_flow(), self.dispatch_now()) {
            // When: wait_stands is true, nothing changed since the wait was armed.
            return;
        }
        let _dispatch = self.frame_dispatch_scope();
        let started = self.frame_clock_start();
        for window_id in std::mem::take(&mut self.pending_caption_close) {
            // A reader's Close closes the window as the system close button would.
            self.window_event(event_loop, window_id, WindowEvent::CloseRequested);
        }
        // A picker page the palette left by another route gives back its original value first.
        self.settle_abandoned_pickers();
        self.do_about_to_wait(event_loop);
        // OSC 52 reads run after the loop's own wait is armed, waking it no later than they need.
        self.service_clipboard_reads(event_loop);
        // Every turn's input, output and owner changes are in, so each window's cursor is
        // decided once and written only when it changed.
        self.sync_window_cursors();
        self.after_dispatch();
        // An event this turn sent to itself was handled in it.
        self.turn_had_event = false;
        self.note_frame_dispatch(frame_counters::DispatchKind::AboutToWait, started);
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        let _dispatch = self.frame_dispatch_scope();
        // Forward to sonicterm-logging so every Cmd+Q / WM_CLOSE /
        // last-window exit lands in sonicterm.log. See
        // `crates/sonicterm-logging/src/exit_trace.rs`.
        self.finish_frame_lines();
        // Quitting leaves no progress on any platform surface.
        self.shutdown_taskbar_progress();
        sonicterm_logging::record_loop_exiting();
    }
}

#[cfg(test)]
#[path = "application_handler_tests.rs"]
mod application_handler_tests;
