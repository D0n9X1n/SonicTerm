//! Outer dispatch forwarding and event-loop control-flow merge.

use super::*;

/// The content size, in pixels, both builds of a pair give their window: room for `grid` cells of
/// `cell_px` with its chrome, within the usable part of `monitor_px`. Builds may open the
/// configured grid at different sizes, and a pair is compared only on one grid. When a window of
/// `tallest_rows` would not fit, this one gets the same share of its rows as that one would.
pub(super) fn common_inner_size(
    grid: (usize, usize),
    tallest_rows: usize,
    cell_px: (f32, f32),
    monitor_px: Option<(u32, u32)>,
) -> (u32, u32) {
    // The tab bar, status line, titlebar band and padding take less than this at any scale.
    const CHROME_ROWS: f32 = 6.0;
    const CHROME_COLS: f32 = 4.0;
    let width = ((grid.0 as f32 + CHROME_COLS) * cell_px.0).ceil() as u32;
    let height_for = |rows: f32| ((rows + CHROME_ROWS) * cell_px.1).ceil() as u32;
    let height = height_for(grid.1 as f32);
    let Some((monitor_width, monitor_height)) = monitor_px else {
        // When: monitor_px is None, winit reports no display to stay within.
        return (width, height);
    };
    // The system titlebar, menu bar and taskbar need the rest of the display.
    let usable_height = monitor_height / 20 * 17;
    let usable_rows = (usable_height as f32 / cell_px.1 - CHROME_ROWS).max(1.0);
    let share = (usable_rows / tallest_rows as f32).min(1.0);
    (
        width.min(monitor_width / 20 * 19),
        height.min(height_for(grid.1 as f32 * share)).min(usable_height),
    )
}

/// The probe callback bodies, each run inside its outer-callback record.
impl Probe {
    /// An `ApplicationHandler` callback of `kind` starts: it becomes the running outer callback, and an
    /// open sample's armed timeline records its entry. An unarmed timeline reads no clock.
    pub(super) fn outer_enter(&mut self, kind: OuterKind) {
        self.running_outer = Some(kind);
        if let Some(sample) = self.open_sample.as_mut() {
            // When: a sample is open, its timeline records the callback's entry if it is armed.
            sample.timeline.enter_outer(kind);
        }
    }
}

impl Probe {
    /// The running callback returns: an open sample's armed timeline records its return.
    pub(super) fn outer_exit(&mut self) {
        if let Some(sample) = self.open_sample.as_mut() {
            // When: a sample is open, its timeline records the callback's return if it is armed.
            sample.timeline.exit_outer();
        }
        self.running_outer = None;
    }
}

impl Probe {
    /// The body of the `resumed` callback.
    pub(super) fn resumed_turn(&mut self, event_loop: &ActiveEventLoop) {
        if self.stage != Stage::Startup || self.main_id.is_some() {
            // When: the main window already exists, a later resume must not build a second one.
            return;
        }
        self.forward(
            event_loop,
            Dispatch::Native,
            Invocation::of(InvocationKind::Resumed, None, false),
            |app, active| app.resumed(active),
        );
        let Some(window) = self.app.main_window().cloned() else {
            self.invalidate(event_loop, "the App opened no main window".to_owned());
            return;
        };
        if let Some(cell_px) = self.app.main_renderer().map(|renderer| renderer.cell_size()) {
            // Asked before the first frame, so the whole run is measured at the pair's one size.
            let monitor_px = window
                .current_monitor()
                .map(|monitor| (monitor.size().width, monitor.size().height));
            let grid = workload::configured_grid(&self.plan);
            let tallest_rows = scenarios::compared_rows(&self.plan, grid.1);
            let (width, height) = common_inner_size(grid, tallest_rows, cell_px, monitor_px);
            let _ = window.request_inner_size(winit::dpi::PhysicalSize::new(width, height));
        }
        // The floating level keeps this inactive app's window above other apps' normal windows
        // without activating it, so it renders while the user's application keeps focus.
        window.set_window_level(WindowLevel::AlwaysOnTop);
        self.main_id = Some(window.id());
        #[cfg(target_os = "macos")]
        if let Some(launch) = self.launch.as_mut() {
            if let Err(reason) = launch.open(&self.app, Arc::clone(&window), 0) {
                self.invalidate(event_loop, reason.into());
                return;
            }
        }
        // The first-present bound counts from here, so App construction is outside it.
        self.first_present_bound.window_opened(Instant::now());
        #[cfg(any(target_os = "linux", all(test, unix)))]
        if let Some(state) = self.linux.as_mut() {
            state.graphics_backend =
                self.app.main_renderer().map(|renderer| renderer.adapter_summary().1);
            if let Err(reason) = state.publish_window(&self.scratch, &window) {
                self.invalidate(event_loop, reason);
            }
        }
    }
}

impl Probe {
    /// The body of the `window_event` callback.
    pub(super) fn window_event_turn(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if self.stage == Stage::Done
            || self.cover.as_ref().is_some_and(|cover| cover.id() == window_id)
        {
            // When: the run is over, or the event is for the harness's own cover, the App must not see it.
            return;
        }
        let is_main = self.main_id == Some(window_id);
        #[cfg(any(target_os = "linux", all(test, unix)))]
        if let Some(state) = self.linux.as_mut() {
            state.observe(Dispatch::Native, is_main, &event);
            if is_main && state.pointer_rest(&mut self.native_pointer, &event) {
                // When: X11 reports the startup pointer at rest, do not forward it as physical input.
                return;
            }
        }
        let arrival = match &event {
            WindowEvent::RedrawRequested => Arrival::Redraw,
            WindowEvent::Focused(_) if is_main => Arrival::Focus,
            WindowEvent::Occluded(occluded) if is_main => Arrival::Occlusion(*occluded),
            // Only native events reach this handler; the probe's synthetic moves go to the App directly.
            WindowEvent::CursorMoved { position, .. }
                if is_main
                    && self.native_pointer.arrive(
                        scenarios::BUILD_HOST,
                        (position.x, position.y),
                        self.go_at.is_some(),
                    ) =>
            {
                Arrival::PointerRest
            }
            WindowEvent::KeyboardInput { event: key, is_synthetic: false, .. }
                if is_main
                    && self.posted_key.is_some_and(|posted| {
                        posted.is_event((&key.logical_key, key.location), key.state, key.repeat)
                    }) =>
            {
                Arrival::PostedKey
            }
            other => Arrival::Routed(classify(other, is_main)),
        };
        match arrival {
            Arrival::Redraw => {
                if is_main && self.defer_search_redraw() {
                    // When: this redraw precedes the final marker, do not consume the revision before its edit.
                    return;
                }
                // An output event the worker suppressed still shows in the grid by the redraw that draws it.
                self.note_first_output();
                let kind = if is_main { Dispatch::Redraw } else { Dispatch::Native };
                let redraw = InvocationKind::WindowEvent { redraw: true };
                #[cfg(target_os = "macos")]
                let launch_frame =
                    self.launch.as_mut().and_then(|launch| launch.before(&mut self.app, window_id));
                self.forward(
                    event_loop,
                    kind,
                    Invocation::of(redraw, Some(window_id), false),
                    |app, active| app.window_event(active, window_id, event),
                );
                #[cfg(target_os = "macos")]
                if let (Some(launch), Some(frame)) = (&mut self.launch, launch_frame) {
                    if let Err(reason) = launch.after(&mut self.app, frame, Instant::now()) {
                        self.invalidate(event_loop, reason.into());
                    }
                }
            }
            Arrival::Focus => {
                // When: native focus arrives, it is recorded and dropped; the App takes focus only
                // from the harness's synthetic events, so the user's application keeps keyboard focus.
                self.native_focus_dropped += 1;
            }
            Arrival::PointerRest => {
                // When: the pointer rests where the window opened under it; it is counted, not input.
            }
            // The harness posted this key, so it reaches the App as its other injected input does.
            Arrival::PostedKey => {
                self.window_input(event_loop, event);
                self.posted_key_arrived(event_loop);
            }
            Arrival::Occlusion(occluded) => self.native_occlusion(event_loop, occluded),
            Arrival::Routed(Route::Forward) => {
                let native = InvocationKind::WindowEvent { redraw: false };
                let invocation = Invocation::of(native, Some(window_id), false);
                self.forward(event_loop, Dispatch::Native, invocation, |app, active| {
                    app.window_event(active, window_id, event)
                });
            }
            Arrival::Routed(Route::Drop) => {}
            Arrival::Routed(Route::Refuse(what)) => {
                self.invalidate(
                    event_loop,
                    format!("unexpected physical input reached the window: {what}"),
                );
            }
        }
    }
}

impl Probe {
    /// The body of the `user_event` callback.
    pub(super) fn user_event_turn(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        if self.stage == Stage::Done {
            return;
        }
        let pane_output = matches!(event, UserEvent::PaneOutput { .. });
        let search_output = matches!(&event, UserEvent::PaneOutput { pane_id, .. }
            if self.role_panes.first() == Some(pane_id) && self.search_trial.is_some());
        if pane_output {
            // A batch was published; a role's first one after GO is the phase's output diagnostic.
            self.note_first_output();
        }
        let unexpected = match &event {
            UserEvent::MenuAction => Some("a menu action"),
            UserEvent::OpenScripts => Some("a launch request"),
            UserEvent::OsDrag | UserEvent::DragMoved | UserEvent::DragEnded => {
                Some("an OS drag event")
            }
            _ => None,
        };
        if let Some(what) = unexpected {
            // When: no bridge is installed, such an event came from outside the harness and could
            // reach settings paths outside the scratch directory.
            self.invalidate(event_loop, format!("unexpected user event before dispatch: {what}"));
            return;
        }
        if let UserEvent::PaneProcessExited { pane_id, was_clean, .. } = &event {
            #[cfg(target_os = "macos")]
            if self.launch.is_some() {
                // When: any launch shell exits, neither a stale prompt nor another pane can finish its sample.
                self.invalidate(event_loop, "startup shell exited".into());
                return;
            }
            if scenarios::BUILD_HOST == Host::Windows && self.outcome.is_none() {
                // When: on Windows each exit is kept, so a pane that becomes a role pane later is still judged.
                self.exited_panes.push((*pane_id, *was_clean));
                // The first role pane is recorded as startup ends, so an empty list means startup is running.
                let startup_ended = !self.role_panes.is_empty();
                let reason = waits::role_exit_reason(
                    *pane_id,
                    *was_clean,
                    &self.role_panes,
                    startup_ended,
                    false,
                );
                if let Some(reason) = reason {
                    // When: a role's program exited mid-run; the App keeps the pane, so a Hold phase would pass.
                    self.invalidate(event_loop, reason);
                }
            }
        }
        let invocation = Invocation::of(InvocationKind::UserEvent, None, false);
        self.forward(event_loop, Dispatch::Native, invocation, |app, active| {
            app.user_event(active, event)
        });
        if search_output {
            // When: search_output was acknowledged, every coalesced flush is visible; a later flush posts a new event.
            self.wait_for_search_pulse(event_loop);
        }
    }
}

impl Probe {
    /// The body of the `new_events` callback.
    pub(super) fn new_events_turn(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        self.new_events_service(
            event_loop,
            ActiveEventLoop::exiting,
            Instant::now,
            |app, active| app.new_events(active, cause),
            |probe, active| probe.inject_typing(active),
        );
    }

    /// Forward `new_events` through `dispatch`, then type S13's due character through `inject` before the
    /// turn's redraw, as native input precedes it. Generic over the loop, with `exiting`, `clock` and
    /// `inject` passed in, so tests drive this same body headless.
    pub(super) fn new_events_service<EventLoopRef: ?Sized>(
        &mut self,
        event_loop: &EventLoopRef,
        exiting: impl FnOnce(&EventLoopRef) -> bool,
        clock: impl FnOnce() -> Instant,
        dispatch: impl FnOnce(&mut App, &EventLoopRef),
        inject: impl FnOnce(&mut Self, &EventLoopRef),
    ) {
        if self.stage == Stage::Done {
            return;
        }
        // Only `new_events` starts an outer turn, so only it returns S13's one character for the turn.
        self.s13_turn_spent = false;
        // Read before the forward: a prompt its scan finds, or a sample open at entry, is not typed early.
        let ready = self.s13_ready();
        let invocation = Invocation::of(InvocationKind::NewEvents, None, false);
        self.forward(event_loop, Dispatch::Harness, invocation, dispatch);
        let Some(ready) = ready else {
            // When: nothing was ready at entry; `about_to_wait` types as before.
            return;
        };
        // Read after the App's turn, so a deadline that turn reached counts and a later one does not.
        let now = clock();
        if self.early_typing_admits(ready, now, exiting(event_loop)) {
            inject(self, event_loop);
        }
    }
}

impl Probe {
    /// The body of the `about_to_wait` callback.
    pub(super) fn about_to_wait_turn(&mut self, event_loop: &ActiveEventLoop) {
        if self.stage == Stage::Done {
            return;
        }
        let now = Instant::now();
        if now >= self.run_deadline {
            let reason = format!(
                "the {} s harness deadline expired in {:?}",
                self.plan.timeout_s, self.stage
            );
            self.finish(event_loop, Status::Timeout, Some(reason));
            return;
        }
        if self.stage == Stage::Startup && self.first_present_bound.expired(now, self.first_present)
        {
            // When: no frame presented within the bound, the run cannot be exercised; it ends now
            // as a suspected occlusion, which the comparison retries, not at the run's deadline.
            let redraws = self.meter.as_ref().map_or(0, |meter| meter.redraw_requested);
            let reason = waits::first_present_missing_reason(
                FIRST_PRESENT_WAIT,
                redraws,
                self.occlusion.delivered,
                scenarios::BUILD_HOST,
            );
            self.invalidate(event_loop, reason);
            return;
        }
        self.deliver_overdue_occlusion(event_loop, now);
        self.service_trim(false);
        if matches!(self.stage, Stage::Steps(_)) {
            self.maybe_scan(Instant::now(), ScanTrigger::Harness);
        }
        self.advance(event_loop);
        if self.stage == Stage::Done {
            return;
        }
        let invocation = Invocation::of(InvocationKind::AboutToWait, None, false);
        self.forward(event_loop, Dispatch::Harness, invocation, |app, active| {
            app.about_to_wait(active)
        });
        if self.stage != Stage::Done && event_loop.exiting() {
            // When: the App asked to exit, for example after a last-window close, the run cannot complete.
            self.invalidate(event_loop, "the App requested exit".to_owned());
            return;
        }
        if self.current_phase().and_then(|phase| self.history_observation(phase)).is_some() {
            // The strip can consume the frame's trim facts in this turn. Check once after sync
            // rather than waiting for a redraw that an already settled window might never send.
            self.advance(event_loop);
            if self.stage == Stage::Done {
                return;
            }
        }
        if self.stage == Stage::Startup && self.first_present {
            // The end of the first about_to_wait after a present is the warm-pool barrier; its instant
            // is latched before the startup meter finishes and the progress file is written.
            self.startup_endpoint.get_or_insert(Instant::now());
            self.end_startup(event_loop);
        }
        let flow =
            merge_control_flow(event_loop.control_flow(), self.next_deadline(Instant::now()));
        event_loop.set_control_flow(flow);
    }
}

/// How an ordinary native window event is routed. Physical input could reach settings paths
/// outside the scratch directory, so it voids the run before the App sees it.
pub(super) fn classify(event: &WindowEvent, is_main: bool) -> Route {
    match event {
        WindowEvent::KeyboardInput { .. } => Route::Refuse("keyboard input"),
        // Nothing held means no input; anything held is a physical key.
        WindowEvent::ModifiersChanged(modifiers) if modifiers.state().is_empty() => Route::Drop,
        WindowEvent::ModifiersChanged(_) => Route::Refuse("a modifier key"),
        // IME enable and disable follow the App's own `set_ime_allowed`, not the user.
        WindowEvent::Ime(Ime::Enabled | Ime::Disabled) => Route::Forward,
        // An empty preedit is an IME reset, not typed text.
        WindowEvent::Ime(Ime::Preedit(text, _)) if text.is_empty() => Route::Drop,
        WindowEvent::Ime(_) => Route::Refuse("IME text"),
        WindowEvent::CursorMoved { .. } => Route::Refuse("pointer motion"),
        // Crossing the window edge carries no position or button the App needs.
        WindowEvent::CursorEntered { .. } | WindowEvent::CursorLeft { .. } => Route::Drop,
        WindowEvent::MouseWheel { .. } => Route::Refuse("a wheel scroll"),
        WindowEvent::MouseInput { .. } => Route::Refuse("a mouse button"),
        WindowEvent::Touch(_)
        | WindowEvent::TouchpadPressure { .. }
        | WindowEvent::AxisMotion { .. }
        | WindowEvent::PinchGesture { .. }
        | WindowEvent::PanGesture { .. }
        | WindowEvent::DoubleTapGesture { .. }
        | WindowEvent::RotationGesture { .. } => Route::Refuse("a touch or gesture"),
        WindowEvent::DroppedFile(_)
        | WindowEvent::HoveredFile(_)
        | WindowEvent::HoveredFileCancelled => Route::Refuse("a file drag"),
        WindowEvent::CloseRequested => Route::Refuse("a close request"),
        WindowEvent::Destroyed if is_main => Route::Refuse("the measurement window's destruction"),
        _ => Route::Forward,
    }
}

#[cfg(test)]
#[path = "probe_callbacks_tests.rs"]
mod probe_callbacks_tests;

/// The App's `ControlFlow`, shortened to the probe's next wake so neither starves the other.
pub(super) fn merge_control_flow(app_flow: ControlFlow, probe: Option<Instant>) -> ControlFlow {
    match (app_flow, probe) {
        (ControlFlow::Poll, _) => ControlFlow::Poll,
        (flow, None) => flow,
        (ControlFlow::Wait, Some(at)) => ControlFlow::WaitUntil(at),
        (ControlFlow::WaitUntil(app_at), Some(at)) => ControlFlow::WaitUntil(app_at.min(at)),
    }
}
