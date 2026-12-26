//! Whole-window resize on the event loop: check the size, request it once and hand the applied
//! size to the connection that waits for it.

use crate::app::App;
use sonicterm_grid::grid::{MAX_GRID_AXIS, MAX_VISIBLE_GRID_CELLS};
use sonicterm_mcp_server::{
    agents::Access, resize::Size, screenshot::Target, LoopReply, PixelSize, Refusal,
};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::time::Instant;
use winit::{dpi::PhysicalSize, window::WindowId};

pub(in crate::app) struct Pending {
    owner: WindowId,
    deadline: Instant,
    sender: SyncSender<PixelSize>,
}

#[derive(Clone, Copy)]
struct Geometry {
    cell_px: (f32, f32),
    chrome_px: (f32, f32),
    device_limit: u32,
    fullscreen: bool,
    maximized: bool,
    split: bool,
}

fn preflight(size: Size, geometry: Geometry) -> Result<PhysicalSize<u32>, LoopReply> {
    let invalid = || {
        LoopReply::Refused(
            "invalid_arguments",
            "invalid grid or surface size; cell units require an unsplit active tab".into(),
        )
    };
    if geometry.fullscreen {
        // When: fullscreen owns the window size, do not request a new windowed extent.
        return Err(LoopReply::Refused("fullscreen", "leave fullscreen first".into()));
    }
    if geometry.maximized {
        // When: maximized, native sizing could silently restore the window.
        return Err(LoopReply::Refused("maximized", "restore the window first".into()));
    }
    let (cell_width, cell_height) = geometry.cell_px;
    let (horizontal, vertical) = geometry.chrome_px;
    if ![cell_width, cell_height].iter().all(|value| value.is_finite() && *value > 0.)
        || ![horizontal, vertical].iter().all(|value| value.is_finite() && *value >= 0.)
    {
        // When: cell_width or chrome metrics are invalid, neither conversion can be trusted.
        return Err(invalid());
    }
    let (width, height, cols, rows) = match size {
        Size::Pixels(width, height) => (
            width,
            height,
            ((width as f32 - horizontal) / cell_width).floor() as u32,
            ((height as f32 - vertical) / cell_height).floor() as u32,
        ),
        Size::Cells(cols, rows) if !geometry.split => (
            (cols as f32 * cell_width + horizontal).ceil() as u32,
            (rows as f32 * cell_height + vertical).ceil() as u32,
            cols,
            rows,
        ),
        Size::Cells(..) => {
            // When: Cells cannot describe a split tab, require explicit whole-window pixels instead.
            return Err(invalid());
        }
    };
    let axis = u32::from(MAX_GRID_AXIS);
    if width < 200
        || height < 100
        || !(20..=axis).contains(&cols)
        || !(5..=axis).contains(&rows)
        || cols.saturating_mul(rows) > MAX_VISIBLE_GRID_CELLS
        || !sonicterm_gpu::core::surface_size_supported(width, height, geometry.device_limit)
    {
        // When: width, height or grid bounds fail, no platform request may reach the renderer.
        return Err(invalid());
    }
    Ok(PhysicalSize::new(width, height))
}

fn geometry(app: &App, owner: WindowId) -> Option<Geometry> {
    let window = app.registry.windows.get(&owner)?;
    let split = window.tab_states.get(window.tabs.active_index())?.tree.leaves().len() > 1;
    #[cfg(test)]
    if window.window.is_none() {
        // When: a headless window has a test viewport, supply only the otherwise native measurements.
        let (_, width, height) = if Some(owner) == app.registry.main_window_id {
            app.testing.test_viewport_override?
        } else {
            // When: owner is a child, only its own test_pane_viewport supplies cell metrics.
            window.test_pane_viewport?
        };
        let (_, fullscreen, maximized, device_limit) = app
            .testing
            .mcp_native_size
            .filter(|state| state.0 == owner)
            .unwrap_or((owner, false, false, u32::MAX));
        return Some(Geometry {
            cell_px: (width, height),
            chrome_px: (0., 0.),
            device_limit,
            fullscreen,
            maximized,
            split,
        });
    }
    let native = window.window.as_ref()?;
    let renderer = window.renderer.as_ref()?;
    Some(Geometry {
        cell_px: renderer.cell_size(),
        chrome_px: (
            renderer.padding_left_px() + renderer.padding_right_px(),
            renderer.top_inset() + renderer.bottom_inset() + renderer.padding_bottom_px(),
        ),
        device_limit: renderer.surface_dimension_limit()?,
        fullscreen: native.fullscreen().is_some(),
        maximized: native.is_maximized(),
        split,
    })
}

pub(super) fn submit(
    app: &mut App,
    access: Access,
    target: Target,
    size: Size,
    deadline: Instant,
) -> LoopReply {
    if access.control == sonicterm_cfg::config::McpControl::Off {
        // When: control is off, refuse before resolving the target, so the answer never reveals
        // which pane ids or window indices exist.
        return Refusal::ControlOff.reply();
    }
    let gone = || LoopReply::Refused("window_gone", "no such terminal window".into());
    let owner = match target {
        Target::Pane(pane_id) => {
            // When: Pane identifies a window, not permission to resize only that one leaf.
            let Some(slot) = app
                .registry
                .locate_pane(pane_id)
                .filter(|slot| !app.registry.windows[&slot.window_id].role.is_report())
            else {
                // When: pane_id does not name a terminal leaf, do not fall back to the current window.
                return Refusal::PaneGone.reply();
            };
            slot.window_id
        }
        Target::Window(index) => {
            // When: Window uses the index from list_panes, preserving the existing main-first ordering.
            let Some(owner) = app.mcp_window_order().get(index).copied() else {
                // When: index is absent, a stale selector cannot select another owner by default.
                return gone();
            };
            owner
        }
    };
    let window = &app.registry.windows[&owner];
    if window.role.is_report() || window.tab_states.is_empty() {
        // When: the window is a report or has no tabs, no terminal scope can authorize it.
        return gone();
    }
    for tab in &window.tab_states {
        for pane_id in tab.tree.leaves() {
            if let Err(reason) = app.authorize_control(access, pane_id, false) {
                // When: authorize_control rejects even a hidden sibling, the entire window stays unchanged.
                return reason.reply();
            }
        }
    }
    let Some(metrics) = geometry(app, owner) else {
        // When: geometry is unavailable, never replace device limits with guessed dimensions.
        return Refusal::Unavailable.reply();
    };
    let size = match preflight(size, metrics) {
        Ok(size) => size,
        Err(reason) => {
            // When: preflight failed, preserve the reason without issuing a native request.
            return reason;
        }
    };
    let now = Instant::now();
    app.services.resizes.retain(|pending| {
        pending.deadline > now && app.registry.windows.contains_key(&pending.owner)
    });
    if app.services.resizes.iter().any(|pending| pending.owner == owner) {
        // When: this owner already has a resize in flight, its receipt must not settle a different request.
        return LoopReply::Refused("busy", "a resize is already pending".into());
    }
    let (sender, receiver) = sync_channel(1);
    let native = window.window.clone();
    app.services.resizes.push(Pending { owner, deadline, sender });
    #[cfg(test)]
    if native.is_none() {
        // Native windows are absent, expose the validated size without manufacturing a resize receipt.
        resize_tests::REQUESTS.with_borrow_mut(|requests| requests.push((owner, size)));
    }
    if let Some(native) = native {
        if let Some(actual) = native.request_inner_size(size) {
            // An immediate native extent does not guarantee a later resize event.
            applied(app, owner, actual);
        }
    }
    LoopReply::Resizing(receiver)
}

pub(in crate::app) fn applied(app: &mut App, owner: WindowId, size: PhysicalSize<u32>) {
    if let Some(index) = app.services.resizes.iter().position(|pending| pending.owner == owner) {
        // When: pending belongs to this owner, report the actual size even if the window manager clamped the request.
        let pending = app.services.resizes.swap_remove(index);
        // A disconnected worker has already returned or lost its connection.
        let _ = pending.sender.try_send(PixelSize { width: size.width, height: size.height });
    }
}

#[cfg(test)]
#[path = "resize_tests.rs"]
mod resize_tests;
