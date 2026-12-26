//! `App::do_window_event`: the `WindowEvent` dispatcher, the main-window redraw
//! handler, and the pointer, wheel, key-repeat and quit-chord helpers both window
//! roles share. Keyboard, IME and focus routing live in `window_keyboard`,
//! main-window pointer handlers in `window_pointer`, and pane-divider input in
//! `splitter_input`.

use std::time::Instant;

use sonicterm_cfg::{config::ScrollbarMode, keymap::Action};
use sonicterm_ui::copy_mode::CopyModeState;
#[cfg(test)]
use sonicterm_ui::selection::Selection;
use sonicterm_vt::vt::{MouseFormat, MouseTracking};
use winit::{
    event::{ElementState, MouseButton, WindowEvent},
    event_loop::ActiveEventLoop,
    keyboard::{ModifiersState, PhysicalKey},
    window::WindowId,
};

use super::{
    App, PointerCell, PointerGesture, PointerGestureOwner, RuntimeSmokeFailure, WindowState,
};

/// Pointer event encoded for a terminal mouse protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PointerReportKind {
    LeftPress,
    LeftRelease,
    HeldLeftMotion,
    NoButtonMotion,
}

/// Pure terminal pointer route produced after ownership and cell resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PointerMotionRoute {
    Local,
    None,
    Report {
        pane_id: u64,
        format: MouseFormat,
        row: u16,
        col: u16,
        pixel: (i32, i32),
        modifiers: ModifiersState,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WheelRoute {
    MouseReport,
    CursorKeys,
    LocalScrollback,
}

/// Decide whether a key chord should trigger the quit confirmation guard.
///
/// `key_str` is the normalized chord (e.g. `"super+q"`) and `bound` is the
/// action the active keymap maps it to, if any. Cmd+Q is a macOS system
/// chord, so on macOS an *unbound* `super+q` still quits — a user's edited or
/// symlinked keymap frequently omits it, and falling through to the PTY (which
/// types a literal `q`) is never what the user wants. An explicit `quit_app`
/// binding is honored on every platform. If the user deliberately rebound
/// `super+q` to some other action, we stand down and let that action run.
pub(super) fn is_quit_chord(key_str: &str, bound: Option<&Action>) -> bool {
    if matches!(bound, Some(Action::QuitApp)) {
        // When: matches finds bound is Some(Action::QuitApp), trigger the quit guard.
        return true;
    }
    cfg!(target_os = "macos") && key_str == "super+q" && bound.is_none()
}

/// What an input event owes once its handler ran.
#[derive(Clone, Copy, Debug)]
struct PendingInput {
    /// The window's frame asks before the handler ran.
    asks: u64,
    /// The last frame drew the blink's hidden phase, which this input ended.
    cursor_was_hidden: bool,
    /// A handler that asks for no frame leaves this input owing none.
    quiet: bool,
}

impl App {
    pub(super) fn do_window_event(
        &mut self,
        event_loop: Option<&ActiveEventLoop>,
        win_id: WindowId,
        event: WindowEvent,
    ) {
        // accesskit needs every window event before the App handles it, a warm spare's included.
        self.forward_accessibility_event(win_id, &event);
        if self.is_warm_window_id(win_id) {
            // When: win_id is an unpromoted warm window, it owns no input scheduling state.
            return;
        }
        if !self.registry.windows.contains_key(&win_id) {
            // When: win_id is stale, no sibling can inherit its input cause.
            return;
        }
        // Record the window's own pointer before an overlay, a modal or a handler can consume
        // the move or leave, so the tab-width hold never reads a stale position.
        self.record_window_pointer(win_id, &event);
        self.track_pointer_owner(win_id, &event);
        if let WindowEvent::Occluded(occluded) = &event {
            // When: `Occluded` arrives for a live owner, apply visibility before either role can collect a frame.
            self.handle_window_occlusion(win_id, *occluded);
            return;
        }
        // Main and child windows share one refresh, before the child dispatch below.
        self.refresh_monitor_for_event(win_id, &event);
        let mut pending_input = None;
        if let Some(window) = self.registry.windows.get_mut(&win_id) {
            // A key, modifier or IME event may change nothing on screen and ask for no frame.
            let may_be_quiet = matches!(
                event,
                WindowEvent::KeyboardInput { .. }
                    | WindowEvent::ModifiersChanged(_)
                    | WindowEvent::Ime(_)
            );
            let owed = window.redraw.input_owed();
            // Input marks its source window's redraw and may restart its blink.
            if matches!(
                event,
                WindowEvent::KeyboardInput { .. }
                    | WindowEvent::MouseInput { .. }
                    | WindowEvent::MouseWheel { .. }
                    | WindowEvent::CursorMoved { .. }
                    | WindowEvent::CursorEntered { .. }
                    | WindowEvent::CursorLeft { .. }
                    | WindowEvent::ModifiersChanged(_)
                    | WindowEvent::Ime(_)
                    | WindowEvent::Resized(_)
                    | WindowEvent::ScaleFactorChanged { .. }
                    | WindowEvent::Focused(_)
            ) {
                window.mark_redraw(super::redraw::RedrawCause::Input);
            }
            // A key, IME or focus-in event restarts the blink with the cursor shown.
            let cursor_was_hidden = matches!(
                event,
                WindowEvent::KeyboardInput { .. }
                    | WindowEvent::Ime(_)
                    | WindowEvent::Focused(true)
            ) && window.cursor_blink.activity(Instant::now());
            if may_be_quiet || cursor_was_hidden {
                pending_input = Some(PendingInput {
                    asks: window.redraw.asks.get(),
                    cursor_was_hidden,
                    quiet: may_be_quiet && !owed,
                });
            }
        }
        self.route_window_event(event_loop, win_id, event);
        if let Some(input) = pending_input {
            self.settle_window_input(win_id, input);
        }
    }

    /// Finish an input event once its handler ran. A handler that asked for a frame draws whatever
    /// the event owes. Otherwise a cursor the last frame hid asks for its own frame, since a program
    /// may not echo the input, and input that shows nothing is noted as owing none.
    fn settle_window_input(&mut self, win_id: WindowId, input: PendingInput) {
        let Some(window) = self.registry.windows.get_mut(&win_id) else {
            // When: the handler closed win_id, no frame of it remains to ask for.
            return;
        };
        if window.redraw.asks.get() != input.asks {
            // When: asks advanced, the handler's own frame shows the cursor and settles the input.
            return;
        }
        if input.cursor_was_hidden {
            self.request_redraw_once(win_id);
        } else if input.quiet {
            // When: quiet input left the cursor as shown, nothing on screen waits for it.
            window.redraw.note_quiet_input();
        }
    }

    /// Route one window event to the overlay, pointer, keyboard or window handler that owns it.
    fn route_window_event(
        &mut self,
        event_loop: Option<&ActiveEventLoop>,
        win_id: WindowId,
        event: WindowEvent,
    ) {
        if matches!(
            &event,
            WindowEvent::MouseWheel { .. }
                | WindowEvent::Ime(_)
                | WindowEvent::Resized(_)
                | WindowEvent::ScaleFactorChanged { .. }
                | WindowEvent::Focused(false)
        ) {
            if let Some(window) = self.registry.windows.get_mut(&win_id) {
                window.invalidate_path_hover();
            }
        }
        self.track_window_band(win_id, &event);
        if event_loop.is_some_and(|event_loop| self.take_band_release(event_loop, win_id, &event)) {
            // When: take_band_release ended a press the band took, no overlay or pane sees it.
            return;
        }
        if let Some(drain) = self.route_shared_pointer(win_id, &event) {
            // When: `route_shared_pointer` consumed the event, neither window handler receives it.
            if let Some(event_loop) = event_loop.filter(|_| drain) {
                self.drain_pending_window_creates(event_loop);
            }
            return;
        }
        match event {
            WindowEvent::DroppedFile(path) => {
                // When: DroppedFile arrives, retain its native path for a single window-local paste at the turn boundary.
                self.collect_winit_file_drop(win_id, path);
                return;
            }
            WindowEvent::Ime(ime_event) => {
                // When: Ime arrives, one source-window owner handles composition before child dispatch.
                self.handle_window_ime(win_id, ime_event);
                return;
            }
            WindowEvent::KeyboardInput { event, is_synthetic, .. } => {
                // When: KeyboardInput arrives, source ownership precedes deferred creation and source redraw.
                let needs_frame = self.handle_window_keyboard(win_id, &event, is_synthetic);
                if let Some(event_loop) = event_loop {
                    self.drain_pending_window_creates(event_loop);
                }
                if needs_frame {
                    self.finish_window_key(win_id);
                }
                return;
            }
            WindowEvent::Focused(focused) => {
                // When: Focused arrives, shared cleanup preserves held-input and native caret ownership.
                self.handle_window_focus_changed(win_id, focused);
                return;
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                // When: ModifiersChanged arrives, update only its source window and existing hover state.
                self.handle_window_modifiers_changed(win_id, modifiers.state());
                return;
            }
            _ => {
                // When: event is not shared native input, retain the existing presentation and pointer routing.
            }
        }
        // Tear-out child windows: route to the dedicated handler so
        // each child renders/handles input on its own surface.
        // the main window also lives in `self.registry.windows`
        // now (shadow entry, `Some(main_window_id)`), but its events
        // must continue to flow through the legacy `App.*` paths
        // below. Skip the main window's id explicitly.
        if self.registry.windows.contains_key(&win_id)
            && Some(win_id) != self.registry.main_window_id
        {
            // When: windows contains win_id and main_window_id differs, delegate to child state.
            self.handle_child_window_event(event_loop, win_id, event);
            return;
        }
        match event {
            WindowEvent::CloseRequested => {
                // If child windows still own tabs, hide the main
                // window instead of exiting the app — the children
                // are independent live terminals and must keep
                // running. When no child remains, closing the main
                // leaves no active terminal window, so quit.
                if self.child_window_count() == 0 {
                    self.hide_main_window();
                    event_loop.expect("native close event").exit();
                } else {
                    // When: child_window_count remains nonzero, hide main while child terminals stay live.
                    self.hide_main_window();
                }
            }

            WindowEvent::RedrawRequested => {
                self.handle_main_redraw_requested(event_loop.expect("native redraw"), win_id)
            }

            WindowEvent::Resized(size) => {
                // When: WindowEvent::Resized supplies size, update geometry before scheduling.

                if size.width == 0 || size.height == 0 {
                    // When: size is empty, keep the last surface and PTY sizes instead of clamping to one pixel.
                    return;
                }
                let outcome = self
                    .main_renderer_mut()
                    .map(|renderer| renderer.try_resize_outcome(size.width, size.height));
                if outcome == Some(sonicterm_gpu::core::ResizeOutcome::Rejected) {
                    // When: `outcome` is `Rejected` for `size`, retain the previous surface.
                    tracing::warn!(
                        width = size.width,
                        height = size.height,
                        "main window resize ignored after renderer safety rejection"
                    );
                    return;
                }
                if let (Some(outcome), Some(window)) = (outcome, self.main_mut()) {
                    // A changed surface size owes a frame that a synchronized hold cannot keep back.
                    window.redraw.note_resize(outcome);
                }
                // Per-pane sizing: each pane's grid + PTY is resized to
                // its own PaneRect within the new window content area,
                // never to the whole window's dimensions.
                let rects = self.compute_active_pane_rects();
                let metrics = self.main_renderer().map(|renderer| {
                    (
                        renderer.cell_size(),
                        [
                            renderer.padding_left_px(),
                            renderer.padding_right_px(),
                            renderer.padding_top_px(),
                            renderer.padding_bottom_px(),
                        ],
                    )
                });
                if let (Some(((cell_w, cell_h), inset)), Some(panes)) = (metrics, self.main_panes())
                {
                    crate::app::resize_panes_to_rects(panes, &rects, cell_w, cell_h, inset);
                }
                super::mcp::resize::applied(self, win_id, size);
                // Cell geometry changed — force the next render to
                // re-publish the IME cursor area even if (row, col) is
                // unchanged, otherwise the OS candidate window stays
                // pinned to the pre-resize pixel location.
                if let Some(window) = self.main_mut() {
                    // When: window still exists, commit the refit even if reveal owns the redraw.
                    window.ime_cursor_throttle.reset();
                    window.adopt_display_changes();
                    if !window.frame_deadlines_allowed() || window.redraw.request_in_flight {
                        // When: frame_deadlines_allowed is false or a request_in_flight exists, no extra ask is due.
                        return;
                    }
                }
                if let Some(main_window) = self.main_window() {
                    crate::app::frame_counters::request_native_redraw(main_window);
                }
            }

            WindowEvent::ScaleFactorChanged { scale_factor: dpi_scale, mut inner_size_writer } => {
                // When: ScaleFactorChanged arrives, synchronously bind native and renderer geometry to one physical target.
                if let Some(id) = self.registry.main_window_id {
                    // When: main_window_id identifies the live main window, update exactly that state.
                    if let Some(window) = self.registry.windows.get_mut(&id) {
                        // When: windows still contains id, apply the shared transition before winit commits WM_DPICHANGED.
                        let _ = crate::app::apply_window_dpi_transition(
                            window,
                            dpi_scale,
                            &mut inner_size_writer,
                        );
                    }
                }
            }

            // -- Mouse --
            WindowEvent::CursorLeft { .. } => self.handle_main_cursor_left(),
            WindowEvent::CursorMoved { position, .. } => self.handle_main_cursor_moved(position),

            WindowEvent::MouseWheel { delta, phase, .. } => {
                self.handle_main_mouse_wheel(delta, phase);
            }

            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => {
                self.handle_main_left_mouse_input(event_loop, win_id, state);
                if state == ElementState::Released {
                    // A release ends any press or drag that held every bar, so a bar whose
                    // held tab widths can apply now is redrawn without waiting for more input.
                    self.redraw_held_tab_widths();
                }
            }

            _ => {
                // When: event matches no handled WindowEvent variant, leave application state unchanged.
            }
        }
    }
}

#[cfg(test)]
#[path = "window_event_tests.rs"]
mod window_event_tests;

#[path = "window_event_pointer.rs"]
mod pointer;
pub(super) use pointer::{
    cancel_pointer_gesture, no_button_motion_report, pane_scrollbar_owns_pointer,
    pointer_route_bytes, route_pressed_pointer_motion, take_focus_loss_pointer_release,
    take_pointer_release, terminal_repeat_targets, wheel_report_bytes, wheel_route,
    ScrollbarMetrics,
};
#[path = "window_event_redraw.rs"]
mod redraw;

#[cfg(test)]
pub(super) use pointer::headless_pane_cell;

#[cfg(test)]
pub(super) use pointer::begin_pointer_gesture;

impl App {
    // Use the very same validated entries as the lend, never another layout walk.
    pub(super) fn projected_scrollbars(
        &mut self,
        owner: WindowId,
        frame: &super::visible_frame::DisplayFrame,
        timing: &mut Option<super::render_timing::RenderTiming>,
    ) -> std::collections::HashMap<u64, f32> {
        let window = self.registry.windows.get_mut(&owner).expect("admitted scrollbar owner");
        let motion = super::scrollbar_visibility::window_scrollbar_motion(
            Some(window.renderer().is_software_render_degraded()),
            self.software_render_degrade,
        );
        let drag = window.scrollbar_drag.as_ref().map(|drag| drag.pane_id);
        let alpha = super::scrollbar_visibility::update_and_collect_iter(
            &mut window.scrollbar_vis,
            frame.entries.iter().map(|entry| {
                let rect = entry.rect;
                (entry.id, rect.x, rect.y, rect.w, rect.h)
            }),
            (window.cursor_pos.0 as f32, window.cursor_pos.1 as f32),
            frame.entries[frame.active_pos].id,
            drag,
            self.config.appearance.scrollbar,
            motion,
            Instant::now(),
            std::mem::take(&mut window.redraw.scrollbar_alpha),
        );
        if let Some(timer) = timing.as_mut() {
            timer.lap("scrollbar");
        }
        if self.registry.main_window_id == Some(owner) && self.scrollbar_animating(owner) {
            self.registry.windows[&owner].request_window_redraw();
        }
        alpha
    }

    /// Admit the main owner before preparing chrome or borrowing its installed display.
    fn handle_main_redraw_requested(&mut self, event_loop: &ActiveEventLoop, win_id: WindowId) {
        let process_privileged = self.process_privilege.is_privileged();
        // The bar holds its widths while a tab gesture runs in any window or this window's own
        // pointer rests on it.
        let tab_bar_band = self
            .registry
            .windows
            .get(&win_id)
            .and_then(|window| window.renderer.as_ref())
            .and_then(|renderer| renderer.tab_bar_band());
        let hold_tab_widths = self.tab_widths_held_in(win_id, tab_bar_band);
        if !self.admit_installed_redraw(win_id) {
            // When: `admit_installed_redraw` refuses this owner, no display or image collection follows.
            return;
        }
        let was_dirty = self.main().is_some_and(|window| window.redraw.input_pending());
        let pty_burst = self.main().is_some_and(WindowState::visible_output_advanced);
        let mut timing = crate::app::render_timing::RenderTiming::start("main");
        self.pending_redraw = false;
        if let Some(window) = self.registry.windows.get_mut(&win_id) {
            window.tabs.clear_expired_command_badges(Instant::now());
        }
        self.poll_command_events_for_all_tabs();
        // A burst or strip-only frame reads the cache only; other frames set demand, never probe.
        let status_only = self.main().is_some_and(|window| window.redraw.status_only_attempt());
        let fg_probes = super::redraw::sets_fg_demand(pty_burst, status_only)
            .then_some(self.services.fg_probes.as_ref());
        if let Some(window) = self.registry.windows.get_mut(&win_id) {
            crate::app::refresh_window_tab_privileges(
                &mut window.tabs,
                &window.tab_states,
                &mut window.panes,
                fg_probes,
                Instant::now(),
            );
        }
        if let Some(timer) = timing.as_mut() {
            timer.lap("poll");
        }
        let broadcast = self.broadcast_participants();
        let mut posts = smallvec::SmallVec::<[(u64, u64); 8]>::new();
        let result = self.draw_projected(
            win_id,
            process_privileged,
            hold_tab_widths,
            &broadcast,
            &mut timing,
            |pane, ticket| {
                posts.push((pane, ticket));
                true
            },
        );
        self.post_local_clearances(posts);
        let Some(outcome) = self.native_draw_outcome(win_id, result, was_dirty) else {
            // When: no outcome exists, the renderer never ran; leave presentation evidence untouched.
            return;
        };
        let smoke_waiting_for_present = self
            .services
            .runtime_smoke
            .as_ref()
            .is_some_and(|smoke| smoke.is_waiting_for_present());
        let mut smoke_presented_count = None;
        if let Err(error) = outcome.into_render_result() {
            tracing::warn!("render error: {error}");
            if smoke_waiting_for_present {
                smoke_presented_count = Some(Err(RuntimeSmokeFailure::Present));
            }
        } else if smoke_waiting_for_present {
            // When: smoke_waiting_for_present, only actual progress past the marker baseline counts.
            smoke_presented_count =
                self.main_renderer().map(|renderer| Ok(renderer.successful_frame_count()));
        }
        if let Some(smoke) = self.services.runtime_smoke.as_mut() {
            smoke.note_render_attempt();
        }
        if let Some(timer) = timing.as_mut() {
            timer.lap("render");
        }
        if let Some(presented) = smoke_presented_count {
            // When: `smoke_presented_count` contains `presented`, classify the marker-bearing frame.
            match presented {
                Ok(count) => {
                    // Compare the successful presentation count with the frozen baseline.
                    let advanced = self
                        .services
                        .runtime_smoke
                        .as_mut()
                        .is_some_and(|smoke| smoke.observe_presented_frame(count));
                    if advanced {
                        // The marker-bearing main frame has now reached native presentation.
                        tracing::info!("runtime smoke main presentation exercised");
                    }
                }
                Err(failure) => {
                    // When: `presented` is `Err(failure)`, retain presentation as the failed boundary.
                    if let Some(smoke) = self.services.runtime_smoke.as_mut() {
                        smoke.fail(failure);
                    }
                    event_loop.exit();
                    return;
                }
            }
        }
        // Publish the current tab layout after the renderer borrow ends. Without a registered
        // bar, cross-window drag hit-tests resolve every destination to `DroppedOnEmpty`.
        self.publish_main_window_tab_bar();
        if let Some(timer) = timing {
            timer.finish();
        }
    }
}
