//! Hosted macOS launch checkpoint. Only guarded native redraws can credit a banner or an echo.

use super::*;
use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSView, NSWindow};
use parking_lot::Mutex;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::Serialize;
use serde_json::{json, Value};
use sonicterm_vt::vt::Parser;

const KINDS: [&str; 4] = ["cold", "tab", "warm", "window"];

/// Resolve the actual AppKit object for adoption checks and its WindowServer number for visibility.
fn native_window(window: &Window) -> Option<Retained<NSWindow>> {
    MainThreadMarker::new()?;
    let handle = window.window_handle().ok()?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else { return None };
    let view =
        // SAFETY: appkit.ns_view is winit's live NSView for this window, borrowed here on the main thread.
        unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
    view.window()
}

fn unix_ns() -> Option<u64> {
    SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_nanos().try_into().ok()
}

#[derive(Serialize)]
struct Case {
    kind: &'static str,
    role: usize,
    pane: u64,
    window: u32,
    start_ns: u64,
    visible_ns: u64,
    content_ns: Option<u64>,
    content_seq: Option<u64>,
    content_stamp: Option<u64>,
    shell_ns: Option<u64>,
    inject_ns: Option<u64>,
    echo_ns: Option<u64>,
    echo_seq: Option<u64>,
    echo_stamp: Option<u64>,
}

/// Keep the parser alive across the two reads so a recreated owner cannot alias its address.
struct Owner {
    #[cfg(not(test))]
    window: Arc<Window>,
    #[cfg(test)]
    window: probe_startup_tests::OwnerWindow,
    #[cfg(test)]
    renderer: probe_startup_tests::DrawReadings,
    parser: Arc<Mutex<Parser>>,
    banner: String,
    prompt: String,
    case: Case,
    input: Option<(RowIdentity, EchoTarget, u64)>,
    retained_inject_ns: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Marker {
    identity: RowIdentity,
    revision: u64,
    stamp: u64,
    row: u16,
    col: u16,
    size: (u16, u16),
}

pub(super) struct Frame {
    seq: u64,
    device: u64,
    marker: Option<Marker>,
}

impl Owner {
    fn current(&self, app: &App) -> bool {
        let id = self.window.id();
        let state = if app.main_window().is_some_and(|window| window.id() == id) {
            app.main()
        } else {
            // Child checkpoints never borrow a pane from a different frontmost window.
            app.frontmost()
        };
        let Some(state) = state else { return false };
        let Some(pane) = state.panes.get(&self.case.pane) else { return false };
        let Some(tab) = state.tab_states.get(state.tabs.active_index()) else { return false };
        // Only the native facts need stand-ins: the App still owns the tab, parser and redraw target.
        if state.hidden {
            return false;
        }
        #[cfg(test)]
        let (visible, attached) = self.window.facts(state.window.as_ref(), pane.pty.is_some());
        #[cfg(not(test))]
        let (visible, attached) = (
            self.window.is_visible() == Some(true)
                && state.window.as_ref().is_some_and(|window| Arc::ptr_eq(window, &self.window)),
            pane.pty.is_some(),
        );
        visible
            && tab.active_pane == self.case.pane
            && tab.tree.contains_pane(self.case.pane)
            && tab.tree.zoomed_pane_id().is_none()
            && pane.viewport_top_abs.is_none()
            && attached
            && Arc::ptr_eq(&pane.parser, &self.parser)
            && pane.redraw_target.try_lock().is_some_and(|owner| *owner == Some(id))
    }

    /// The role banner may already be visible while the shell is still starting. Only the
    /// interactive shell's own nonce prompt admits an input, never the banner or a READY line.
    fn observe(&mut self, app: &App, now_ns: u64) -> Option<Marker> {
        if !self.current(app) {
            // When: current ownership cannot be confirmed, neither a row nor its prompt can count.
            return None;
        }
        let parser = self.parser.try_lock()?;
        let grid = parser.grid();
        let identity = prompt_identity(grid);
        if self.case.shell_ns.is_none() && prompt_origin(grid, &self.prompt).is_some() {
            self.case.shell_ns = Some(now_ns);
        }
        let (absolute, col) = if let Some((armed, target, previous)) = self.input {
            if armed != identity
                || grid.row_content_seq_at_abs(target.abs_row)? <= previous
                || !matches!(snapshot_echo(grid, &target), EchoSnapshot::Read { present: true, .. })
            {
                // When: the target is stale, missing or on another screen, wait for a real echo.
                return None;
            }
            (target.abs_row, target.col)
        } else {
            // Check the whole unique line, including its final nonblank cell.
            let lifetime = crate::record::line_row_on_screen(grid, &self.banner)?;
            (
                lifetime.checked_sub(identity.scrollback_evicted)?,
                u16::try_from(self.banner.len() - 1).ok()?,
            )
        };
        let row = u16::try_from(absolute.checked_sub(grid.scrollback_len() as u64)?).ok()?;
        let stamp = grid.row_content_seq_at_abs(absolute)?;
        (row < grid.rows && col < grid.cols && stamp > 0 && stamp != u64::MAX).then_some(Marker {
            identity,
            revision: grid.revision(),
            stamp,
            row,
            col,
            size: (grid.cols, grid.rows),
        })
    }

    fn arm(&mut self, app: &App, retained: bool) -> Result<Option<char>, &'static str> {
        if !self.current(app) {
            // When: current fails, do not send the controlled character to a replacement pane.
            return Err("startup input lost its owner");
        }
        let Some(parser) = self.parser.try_lock() else { return Ok(None) };
        let grid = parser.grid();
        let Some(origin) = prompt_origin(grid, &self.prompt) else { return Ok(None) };
        let mut target = echo_target(origin, grid.cols, 0);
        if retained {
            target.character = crate::record::typed_character(1);
        }
        if target.abs_row != origin.0
            || matches!(snapshot_echo(grid, &target), EchoSnapshot::Read { present: true, .. })
        {
            // When: the target wrapped or already contains the echo, no fresh input can be attributed.
            return Err("startup echo target is not fresh");
        }
        let stamp = grid.row_content_seq_at_abs(target.abs_row).ok_or("startup prompt row lost")?;
        self.input = Some((prompt_identity(grid), target, stamp));
        Ok(Some(target.character))
    }
}

/// Inspect the same successful draw on both builds. An empty emission, cached reblit or a
/// damage rectangle missing the cell cannot prove content, even if the live parser has it.
fn drawn(
    #[cfg(not(test))] renderer: &mut GpuRenderer,
    #[cfg(test)] renderer: &mut probe_startup_tests::DrawReadings,
    pane: u64,
    marker: Marker,
) -> bool {
    let Some(layout) = renderer.pane_layout(pane) else { return false };
    let Some(presented) = renderer.__take_presented_damage() else { return false };
    let Some(ink) = renderer.__test_row_ink(pane, marker.row) else { return false };
    let center_x = layout.origin_x_logical + (f32::from(marker.col) + 0.5) * layout.cell_w_logical;
    let center_y = layout.origin_y_logical + (f32::from(marker.row) + 0.5) * layout.cell_h_logical;
    let (width, height) = renderer.surface_size();
    marker.size == (layout.cols, layout.rows)
        && (0.0..width as f32).contains(&center_x)
        && (0.0..height as f32).contains(&center_y)
        && renderer.pixel_to_pane_cell(center_x, center_y) == Some((pane, marker.row, marker.col))
        && (presented.damage.x as f32..presented.damage.right() as f32).contains(&center_x)
        && (presented.damage.y as f32..presented.damage.bottom() as f32).contains(&center_y)
        && !ink.is_empty()
        && ink.intersect(presented.damage).is_some()
        && renderer
            .__take_emitted_rows()
            .iter()
            .any(|(owner, rows)| *owner == pane && rows.contains(&marker.row))
}

pub(super) struct Launch {
    origin: Instant,
    origin_unix_ns: Option<u64>,
    pub(super) nonce: String,
    owners: Vec<Owner>,
    adopted_window: Option<u32>,
    retained: bool,
    existing: Option<Value>,
    #[cfg(test)]
    clocks: Option<(u64, u64)>,
}

impl Launch {
    pub(super) fn new(origin: Instant) -> Box<Self> {
        Box::new(Self {
            origin,
            origin_unix_ns: unix_ns(),
            nonce: String::new(),
            owners: Vec::new(),
            adopted_window: None,
            retained: false,
            existing: None,
            #[cfg(test)]
            clocks: None,
        })
    }

    fn now_ns(&self) -> u64 {
        #[cfg(test)]
        if let Some((elapsed, _)) = self.clocks {
            return elapsed;
        }
        self.origin.elapsed().as_nanos() as u64
    }

    pub(super) fn open(
        &mut self,
        app: &App,
        window: Arc<Window>,
        start_ns: u64,
    ) -> Result<(), &'static str> {
        let role = self.owners.len();
        let kind = *KINDS.get(role).ok_or("extra startup role")?;
        let id = window.id();
        // Winit centers each window. Keep the original and the two children in different
        // corners on this monitor so a later launch cannot cover the retained echo.
        if role != 1 {
            let monitor = window.current_monitor().ok_or("startup has no monitor")?;
            let mut position = monitor.position();
            let screen = monitor.size();
            let outer = window.outer_size();
            if outer.width > screen.width / 2 || outer.height > screen.height / 2 {
                // When: the screen cannot fit the launch windows, no unobscured comparison is possible.
                return Err("startup windows exceed the available display");
            }
            if role == 2 {
                position.x += (screen.width - outer.width) as i32;
            }
            if role == 3 {
                position.y += (screen.height - outer.height) as i32;
            }
            window.set_outer_position(position);
        }
        let native = native_window(&window)
            .and_then(|native| u32::try_from(native.windowNumber()).ok())
            .filter(|value| *value != 0)
            .ok_or("no startup window number")?;
        let state = if role < 2 { app.main() } else { app.frontmost() }
            .filter(|state| state.window.as_ref().is_some_and(|native| native.id() == id))
            .ok_or("startup window owner changed")?;
        let pane = state
            .tab_states
            .get(state.tabs.active_index())
            .ok_or("startup window has no active tab")?
            .active_pane;
        let parser =
            Arc::clone(&state.panes.get(&pane).ok_or("startup window has no pane")?.parser);
        if window.is_visible() != Some(true)
            || self.owners.iter().any(|owner| {
                owner.case.pane == pane
                    || Arc::ptr_eq(&parser, &owner.parser)
                    || (role != 1 && owner.case.window == native)
            })
            || (role == 1 && native != self.owners[0].case.window)
        {
            // When: the window is not visible or the pane is not fresh, do not credit a sibling.
            return Err("wrong startup window or pane");
        }
        let case = Case {
            kind,
            role,
            pane,
            window: native,
            start_ns,
            visible_ns: self.now_ns(),
            content_ns: None,
            content_seq: None,
            content_stamp: None,
            shell_ns: None,
            inject_ns: None,
            echo_ns: None,
            echo_seq: None,
            echo_stamp: None,
        };
        self.owners.push(Owner {
            case,
            #[cfg(not(test))]
            window,
            #[cfg(test)]
            window: probe_startup_tests::OwnerWindow::Native(window),
            #[cfg(test)]
            renderer: Default::default(),
            parser,
            input: None,
            retained_inject_ns: None,
            banner: workload::sentinel_line(role, &self.nonce),
            prompt: format!("perf-{role}-{}> ", self.nonce),
        });
        Ok(())
    }

    fn active(&mut self) -> Option<&mut Owner> {
        if self.retained {
            self.owners.first_mut()
        } else {
            self.owners.last_mut()
        }
    }

    pub(super) fn before(&mut self, app: &mut App, id: WindowId) -> Option<Frame> {
        let now = self.now_ns();
        if self.existing.is_some() {
            return None;
        }
        let owner = self.active()?;
        if owner.window.id() != id {
            return None;
        }
        let marker = owner.observe(app, now);
        #[cfg(not(test))]
        let renderer = app.__test_window_renderer_mut(id)?;
        #[cfg(test)]
        let renderer = &mut owner.renderer;
        renderer.__enable_emitted_rows();
        renderer.__enable_presented_damage();
        let _ = renderer.__take_presented_damage();
        Some(Frame {
            seq: renderer.successful_frame_count(),
            device: renderer.device_generation(),
            marker,
        })
    }

    pub(super) fn after(
        &mut self,
        app: &mut App,
        frame: Frame,
        end: Instant,
    ) -> Result<(), &'static str> {
        let stamp_ns = end.duration_since(self.origin).as_nanos() as u64;
        let retained = self.retained;
        let owner = self.active().ok_or("missing startup owner")?;
        #[cfg(not(test))]
        let id = owner.window.id();
        let observed = owner.observe(app, stamp_ns);
        #[cfg(not(test))]
        let renderer = app.__test_window_renderer_mut(id).ok_or("startup renderer disappeared")?;
        #[cfg(test)]
        let renderer = &mut owner.renderer;
        let seq = renderer.successful_frame_count();
        if seq == frame.seq || (owner.input.is_none() && owner.case.content_ns.is_some()) {
            // When: the dispatch did not present, or the banner already counted, it adds no endpoint.
            return Ok(());
        }
        let Some(marker) = observed else { return Ok(()) };
        if frame.marker != observed
            || frame.device != renderer.device_generation()
            || frame.seq.checked_add(1) != Some(seq)
            || !drawn(renderer, owner.case.pane, marker)
        {
            // When: the marker raced a successful frame, a later repaint cannot recover its first presentation.
            return Err("unattributable startup presentation");
        }
        if owner.input.is_none() {
            owner.case.content_ns = Some(stamp_ns);
            owner.case.content_seq = Some(seq);
            owner.case.content_stamp = Some(marker.stamp);
        } else if retained {
            self.existing = Some(json!({"window":owner.case.window, "pane":owner.case.pane,
                "inject_ns":owner.retained_inject_ns, "echo_ns":stamp_ns, "echo_seq":seq, "echo_stamp":marker.stamp}));
        } else {
            owner.case.echo_ns = Some(stamp_ns);
            owner.case.echo_seq = Some(seq);
            owner.case.echo_stamp = Some(marker.stamp);
            owner.input = None;
        }
        Ok(())
    }

    pub(super) fn complete(&self) -> bool {
        #[cfg(test)]
        let unix_ns = || self.clocks.map(|(_, wall)| wall).or_else(unix_ns);
        self.owners.len() == KINDS.len()
            && self.owners.iter().all(|owner| owner.case.echo_ns.is_some())
            && self.adopted_window.is_some()
            && self.existing.is_some()
            && unix_ns().zip(self.origin_unix_ns).is_some_and(|(end, start)| {
                end.checked_sub(start)
                    .is_some_and(|elapsed| elapsed.abs_diff(self.now_ns()) <= 1_000_000)
            })
    }

    pub(super) fn document(&self) -> Value {
        let cases: Vec<_> = self.owners.iter().map(|owner| &owner.case).collect();
        json!({"origin_unix_ns":self.origin_unix_ns, "cases":cases,
            "adopted_window":self.adopted_window, "existing":self.existing})
    }
}

impl Probe {
    /// The usual warm-pool barrier still ends the startup phase. Setup then drives one shell at
    /// a time: complete the presented echo before opening a new role or writing another input.
    pub(super) fn advance_launch(
        &mut self,
        event_loop: &ActiveEventLoop,
    ) -> Result<(), &'static str> {
        let launch = self.launch.as_mut().ok_or("missing startup observer")?;
        if self.scratch.join("roles/4").exists() {
            return Err("extra startup role");
        }
        if launch.existing.is_some() {
            self.stage = Stage::Steps(0);
            return Ok(());
        }
        let origin = launch.origin;
        let now = launch.now_ns();
        let retained = launch.retained;
        let owner = launch.active().ok_or("no startup pane")?;
        if owner.case.echo_ns.is_none() || retained {
            let _ = owner.observe(&self.app, now);
            if owner.input.is_some()
                || owner.case.content_ns.is_none()
                || owner.case.shell_ns.is_none()
                || !self.scratch.join(format!("acks/{}", owner.case.role)).is_file()
            {
                // When: content, prompt or custody is missing, wait under the run deadline without typing.
                return Ok(());
            }
            let Some(character) = owner.arm(&self.app, retained)? else { return Ok(()) };
            let id = owner.window.id();
            let invocation =
                Invocation::of(InvocationKind::WindowEvent { redraw: false }, Some(id), true);
            let injected = Some(origin.elapsed().as_nanos() as u64);
            if retained {
                owner.retained_inject_ns = injected;
            } else {
                owner.case.inject_ns = injected;
            }
            self.forward(event_loop, Dispatch::Harness, invocation, |app, active| {
                app.window_event(active, id, WindowEvent::Ime(Ime::Commit(character.to_string())))
            });
            return Ok(());
        }
        let main = self.app.main_window().cloned().ok_or("startup main window closed")?;
        let role = launch.owners.len();
        if role == 4 {
            // Restore the original shell, whose prompt now includes the first controlled echo.
            if !self.app.__test_invoke_activate_main_tab(0) {
                return Err("lost retained startup tab");
            }
            launch.retained = true;
            launch.owners[0].prompt.push(crate::record::typed_character(0));
            return Ok(());
        }
        // Pool maintenance runs in about_to_wait. Retain hidden AppKit objects across the action:
        // a fresh fallback cannot reuse their addresses, even if a window number is recycled.
        let hidden = if role == 2 {
            let marker = MainThreadMarker::new().ok_or("startup requires the main thread")?;
            let windows = NSApplication::sharedApplication(marker).windows();
            (0..windows.count())
                .map(|index| windows.objectAtIndex(index))
                .filter(|window| !window.isVisible())
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let start = launch.now_ns();
        let action = if role == 3 { Action::NewWindow } else { Action::NewTab };
        if !self.run_action(event_loop, &action) {
            return Err("startup action refused");
        }
        let transferred = if role == 2 {
            let pane = self.active_pane().ok_or("startup tab has no pane")?;
            let parser = self
                .app
                .__test_child_pane_parser(main.id(), pane)
                .ok_or("startup tab has no parser")?;
            if self.role_panes.contains(&pane)
                || !self.run_action(event_loop, &Action::MoveTabToNewWindow)
            {
                // When: NewTab did not create a fresh pane, never move a measured control instead.
                return Err("startup tab transfer refused");
            }
            Some((pane, parser))
        } else {
            None
        };
        if role >= 2 {
            // Both window actions queue creation. Use the production user-event drain for both.
            let invocation = Invocation::of(InvocationKind::UserEvent, None, true);
            self.forward(event_loop, Dispatch::Harness, invocation, |app, active| {
                app.user_event(active, UserEvent::RequestRedraw(main.id()));
            });
        }
        let window = if role == 1 {
            main
        } else {
            let child = self
                .app
                .frontmost()
                .and_then(|state| state.window.clone())
                .ok_or("startup child not installed")?;
            child.set_window_level(WindowLevel::AlwaysOnTop);
            child
        };
        let launch = self.launch.as_mut().ok_or("missing startup observer")?;
        launch.open(&self.app, window, start)?;
        let owner = &launch.owners[role];
        if let Some((pane, parser)) = transferred {
            let native = native_window(&owner.window).ok_or("startup destination disappeared")?;
            if owner.case.pane != pane
                || !Arc::ptr_eq(&owner.parser, &parser)
                || !hidden.iter().any(|spare| std::ptr::eq(&**spare, &*native))
            {
                // When: the pane, parser or hidden window differs, the tear-out did not prove warm reuse.
                return Err("startup warm adoption failed");
            }
            launch.adopted_window = Some(owner.case.window);
        }
        self.role_panes.push(owner.case.pane);
        Ok(())
    }
}

#[cfg(test)]
#[path = "probe_startup_tests.rs"]
mod probe_startup_tests;
