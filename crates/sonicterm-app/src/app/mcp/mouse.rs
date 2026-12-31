//! Pane-relative pointer batches. The server's worker parses bounded input, the loop authorizes
//! it, and only a native user-event turn delivers it to the owning window.

use crate::app::App;
use sonicterm_mcp_server::mouse::{PointerButton, PointerKind, PointerStep};
use sonicterm_mcp_server::{LoopCall, LoopEvent, LoopReply, LoopRequest, McpShared, Refusal};
use std::{sync::Arc, time::Instant};
use winit::{
    dpi::PhysicalPosition,
    event::{DeviceId, ElementState, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent},
    window::WindowId,
};

pub(in crate::app) struct Batch {
    request: LoopRequest,
    shared: Arc<McpShared>,
    owner: WindowId,
}

struct GridHit {
    owner: WindowId,
    origin: (f32, f32),
    cell: (f32, f32),
    cols: u32,
    rows: u32,
}

fn hidden() -> LoopReply {
    LoopReply::Refused("not_visible", "the pane is not drawn".into())
}

/// Resolve and authorize the batch's pane now. Disconnects and policy changes between the two loop
/// turns are seen again here.
fn target(
    app: &App,
    shared: &McpShared,
    request: &LoopRequest,
    pane_id: u64,
) -> Result<GridHit, LoopReply> {
    if request.revoked(shared) || Instant::now() >= request.deadline {
        // When: the deadline or `revoked` invalidates the queued request, never deliver it later.
        return Err(LoopReply::Refused(
            "revoked",
            "the pointer request expired or was revoked".into(),
        ));
    }
    app.authorize_writable(shared.access(request.session), pane_id)
        .map_err(|reason| reason.reply())?;
    let slot = app.registry.locate_pane(pane_id).ok_or_else(|| Refusal::PaneGone.reply())?;
    let owner = slot.window_id;
    let window = &app.registry.windows[&owner];
    if window.role.is_report() {
        // When: role is a report, its grid is not a writable terminal.
        return Err(Refusal::PaneGone.reply());
    }
    if !window.frame_deadlines_allowed()
        || window.tabs.active_index() != slot.tab_index
        || window.tab_states[slot.tab_index]
            .tree
            .zoomed_pane_id()
            .is_some_and(|zoom| zoom != pane_id)
    {
        // When: frame_deadlines_allowed or the selected tab excludes the pane, stale layout cannot grant input.
        return Err(hidden());
    }
    if app.command_palette_owns_input(owner) || app.field_pointer_target(owner).is_some() {
        // When: a palette or field owns input on this owner, a click could select a command rather than a cell.
        return Err(LoopReply::Refused("overlay_open", "close the window overlay first".into()));
    }
    #[cfg(test)]
    if window.renderer.is_none() {
        // When: renderer is absent in headless tests, use the same viewport as the real pointer hit tests.
        let (outer, width, height) = if app.registry.main_window_id == Some(owner) {
            app.testing.test_viewport_override
        } else {
            window.test_pane_viewport
        }
        .ok_or_else(hidden)?;
        let rect =
            window.tab_states[slot.tab_index].tree.pane_rect(outer, pane_id).ok_or_else(hidden)?;
        return Ok(GridHit {
            owner,
            origin: (rect.x, rect.y),
            cell: (width, height),
            cols: (rect.w / width) as u32,
            rows: (rect.h / height) as u32,
        });
    }
    let layout = window
        .renderer
        .as_ref()
        .and_then(|renderer| renderer.pane_layout(pane_id))
        .ok_or_else(hidden)?;
    Ok(GridHit {
        owner,
        origin: (layout.origin_x_logical, layout.origin_y_logical),
        cell: (layout.cell_w_logical, layout.cell_h_logical),
        cols: u32::from(layout.cols),
        rows: u32::from(layout.rows),
    })
}

pub(super) fn queue(app: &mut App, shared: &Arc<McpShared>, request: LoopRequest, pane_id: u64) {
    match target(app, shared, &request, pane_id) {
        Err(reason) => {
            // When: target returns a refusal, no pointer wake is owed and the worker may already be gone.
            let _ = request.reply.try_send(reason);
        }
        Ok(hit) => {
            // When: hit identifies the authorized window, post the wake before retaining the request.
            // The UI owns this queue. A posted event cannot run until this drain returns.
            if !shared.post_event(LoopEvent::PointerDue) {
                // When: post_event fails, never retain a batch that another wake might dispatch.
                let _ = request.reply.try_send(Refusal::Unavailable.reply());
                return;
            }
            app.services.pointers.push_back(Batch {
                request,
                shared: shared.clone(),
                owner: hit.owner,
            });
        }
    }
}

impl GridHit {
    fn position(&self, step: &PointerStep) -> PhysicalPosition<f64> {
        let center = |start: f32, pitch: f32, index: u32, count: u32| {
            f64::from(start + (index.min(count - 1) as f32 + 0.5) * pitch)
        };
        PhysicalPosition::new(
            center(self.origin.0, self.cell.0, step.col, self.cols),
            center(self.origin.1, self.cell.1, step.row, self.rows),
        )
    }
}

pub(in crate::app) fn dispatch_pointer(
    app: &mut App,
    mut route: impl FnMut(&mut App, WindowId, WindowEvent),
) {
    let Some(Batch { request, shared, owner }) = app.services.pointers.pop_front() else {
        // When: no pointers remain, a late wake has no authority to generate input.
        return;
    };
    let LoopCall::SendMouse { pane_id, ref events } = request.call else {
        unreachable!("only pointer batches are queued")
    };
    let result = target(app, &shared, &request, pane_id).and_then(|hit| {
        if hit.owner != owner || hit.cols == 0 || hit.rows == 0 {
            // When: the hit owner changed, never deliver a deferred click into a different window.
            return Err(hidden());
        }
        if let Some(renderer) = app.registry.windows[&owner].renderer.as_ref() {
            // When: renderer exists, every point must still hit the authorized pane before sending the first event.
            for step in events {
                let pos = hit.position(step);
                if renderer
                    .pixel_to_pane_cell(pos.x as f32, pos.y as f32)
                    .is_none_or(|cell| cell.0 != pane_id)
                {
                    // When: renderer hit testing no longer resolves pane_id, stale layout must not redirect a click.
                    return Err(hidden());
                }
            }
        }
        if !request.claim.start() {
            // When: `start` lost to the waiting connection, its client was told no event was sent.
            return Err(LoopReply::Refused("revoked", "the pointer request expired".into()));
        }
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let prior_owner = app.interaction.pointer_window;
        let os_drag = app.interaction.os_drag_handoff_started;
        let field = app.interaction.field_pointer_capture.take();
        let owed = std::mem::take(&mut app.interaction.field_owed_releases);
        let palette = app.interaction.palette_pointer_capture.take();
        let cursor = (
            window.cursor_pos,
            window.modifiers,
            std::mem::take(&mut window.native_cursor),
            window.caption,
            std::mem::take(&mut window.band_press_consumed),
        );
        let hover = (
            window.hovered_url.take(),
            std::mem::take(&mut window.hover_link),
            window.hover_unresolved,
            window.link_preview.take(),
            std::mem::take(&mut window.hover_detection),
            std::mem::take(&mut window.path_probe),
        );
        let gesture = (
            std::mem::take(&mut window.mouse_down),
            window.pointer_gesture.take(),
            window.secondary_press.take(),
            window.select_mode,
            window.select_anchor,
        );
        let clicks = (
            window.last_click_time.take(),
            window.last_click_cell,
            std::mem::take(&mut window.click_count),
        );
        // A native thumb drag owns a visibility target as well as the gesture. Suspend
        // and restore it through the normal transitions, keeping its pending binding.
        let scrollbar = app.config.appearance.scrollbar;
        let thumb = window.scrollbar_drag;
        let binding = window.thumb_binding.take();
        if thumb.is_some() {
            window.end_scrollbar_drag(scrollbar, Instant::now());
        }
        let drag = (
            window.pressed_tab.take(),
            window.pressed_close.take(),
            window.drag_session.take(),
            window.drag_target.take(),
            window.splitter_drag.take(),
            window.splitter_hover.take(),
        );
        let wheel = std::mem::take(&mut app.interaction.wheel);
        app.interaction.synthesizing_pointer = true;
        deliver(events, &hit, |event| route(app, owner, event));
        app.interaction.synthesizing_pointer = false;
        // The user's own gesture goes on as if the agent's notches never happened.
        app.interaction.wheel = wheel;
        app.interaction.pointer_window = prior_owner;
        app.interaction.os_drag_handoff_started = os_drag;
        app.interaction.field_pointer_capture = field;
        app.interaction.field_owed_releases = owed;
        app.interaction.palette_pointer_capture = palette;
        if let Some(window) = app.registry.windows.get_mut(&owner) {
            (
                window.cursor_pos,
                window.modifiers,
                window.native_cursor,
                window.caption,
                window.band_press_consumed,
            ) = cursor;
            (
                window.hovered_url,
                window.hover_link,
                window.hover_unresolved,
                window.link_preview,
                window.hover_detection,
                window.path_probe,
            ) = hover;
            (
                window.mouse_down,
                window.pointer_gesture,
                window.secondary_press,
                window.select_mode,
                window.select_anchor,
            ) = gesture;
            (window.last_click_time, window.last_click_cell, window.click_count) = clicks;
            (
                window.pressed_tab,
                window.pressed_close,
                window.drag_session,
                window.drag_target,
                window.splitter_drag,
                window.splitter_hover,
            ) = drag;
            if let Some(thumb) = thumb {
                window.begin_scrollbar_drag(thumb, scrollbar, Instant::now());
            }
            window.thumb_binding = binding;
            if let Some(renderer) = window.renderer.as_mut() {
                renderer.set_hover_cursor(
                    Some((window.cursor_pos.0 as f32, window.cursor_pos.1 as f32)),
                    &window.tabs,
                );
            }
        }
        // Restore edge hover using the actual pointer without erasing wheel activity.
        if Some(owner) == app.registry.main_window_id {
            app.refresh_scrollbar_hover_from_cursor();
        } else {
            // When: owner is a child, its own viewport must determine edge hover.
            app.refresh_scrollbar_hover_from_cursor_in_child(owner);
        }
        Ok(LoopReply::MouseSent)
    });
    // A client may have gone away during delivery. Never wait for its reply channel on the UI.
    let _ = request.reply.try_send(result.unwrap_or_else(|reason| reason));
}

/// The native button `button` names.
fn native_button(button: PointerButton) -> MouseButton {
    match button {
        PointerButton::Left => MouseButton::Left,
        PointerButton::Right => MouseButton::Right,
        PointerButton::Middle => MouseButton::Middle,
    }
}

fn deliver(events: &[PointerStep], hit: &GridHit, mut emit: impl FnMut(WindowEvent)) {
    let device_id = DeviceId::dummy();
    let mut held = Vec::new();
    let mut position = None;
    let mut modifiers = None;
    for step in events {
        if modifiers != Some(step.modifiers) {
            emit(WindowEvent::ModifiersChanged(
                super::keys::modifiers_state(step.modifiers).into(),
            ));
            modifiers = Some(step.modifiers);
        }
        let point = hit.position(step);
        if position != Some(point) || matches!(step.kind, PointerKind::Move | PointerKind::Drag(_))
        {
            emit(WindowEvent::CursorMoved { device_id, position: point });
            position = Some(point);
        }
        match step.kind {
            PointerKind::Press(button) => {
                let button = native_button(button);
                held.retain(|active| *active != button);
                held.push(button);
                emit(WindowEvent::MouseInput { device_id, button, state: ElementState::Pressed });
            }
            PointerKind::Release(button) => {
                let button = native_button(button);
                held.retain(|active| *active != button);
                emit(WindowEvent::MouseInput { device_id, button, state: ElementState::Released });
            }
            PointerKind::Wheel(delta) => emit(WindowEvent::MouseWheel {
                device_id,
                delta: MouseScrollDelta::LineDelta(0., f32::from(delta)),
                phase: TouchPhase::Moved,
            }),
            PointerKind::Drag(button) if !held.contains(&native_button(button)) => {
                // A standalone drag starts a hold here for subsequent motion.
                let button = native_button(button);
                emit(WindowEvent::MouseInput { device_id, button, state: ElementState::Pressed });
                held.push(button);
            }
            PointerKind::Move | PointerKind::Drag(_) => {
                // When: Move or held Drag already emitted CursorMoved, no button transition is due.
            }
        }
    }
    for button in held.into_iter().rev() {
        emit(WindowEvent::MouseInput { device_id, button, state: ElementState::Released });
    }
}

#[cfg(all(test, windows))]
#[path = "mouse_native_tests.rs"]
mod mouse_native_tests;
#[cfg(test)]
#[path = "mouse_tests.rs"]
mod mouse_tests;
