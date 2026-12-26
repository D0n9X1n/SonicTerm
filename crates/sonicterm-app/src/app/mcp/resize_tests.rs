use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sonicterm_cfg::config::{McpControl, McpCreateAnchor, McpIsolation};
use sonicterm_grid::grid::{MAX_GRID_AXIS, MAX_VISIBLE_GRID_CELLS};
use sonicterm_mcp_server::test_support::resize::{call, schema};
use sonicterm_mcp_server::test_support::{parse_size, ScopeInternals, SharedInternals};
use winit::dpi::PhysicalSize;
use winit::window::WindowId;

use super::*;
use crate::app::mcp::agents::PaneOwner;
use crate::app::mcp::input_tests::{invalid_arguments, refused, Fixture};

// Observe only requests that have passed authorization and sizing, at the native boundary.
// The fixture supplies no native window, so application requires a separate resize notice.
thread_local! {
    pub(super) static REQUESTS: std::cell::RefCell<Vec<(WindowId, PhysicalSize<u32>)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The checked size `args` asks for, as the worker's parse and the loop's preflight decide it.
fn plan(args: &Value, geometry: Geometry) -> Option<PhysicalSize<u32>> {
    preflight(parse_size(args)?, geometry).ok()
}

fn requests() -> Vec<(WindowId, PhysicalSize<u32>)> {
    REQUESTS.take()
}

fn pixels(pane: u64) -> Value {
    json!({"pane_id":pane.to_string(),"width_px":640,"height_px":360})
}

fn cells(pane: u64) -> Value {
    json!({"pane_id":pane,"cols":64,"rows":18})
}

// Native window state and geometry are inputs to the same preflight for both sizing modes.
fn metrics() -> Geometry {
    Geometry {
        cell_px: (10.0, 20.0),
        chrome_px: (0.0, 0.0),
        device_limit: u32::MAX,
        fullscreen: false,
        maximized: false,
        split: false,
    }
}

// Reject ambiguous selectors, incomplete or mixed units, and invalid numeric values before
// a loop request can observe the focused window or mutate a surface.
#[test]
fn mcp_input_resize_schema_and_exclusive_pairs() {
    let tool = schema();
    assert_eq!(tool["name"], "resize");
    for field in ["pane_id", "window_index", "width_px", "height_px", "cols", "rows"] {
        assert!(tool["inputSchema"]["properties"][field].is_object(), "{field}");
    }
    assert_eq!(tool["outputSchema"]["properties"]["pending"]["type"], "boolean");
    let fixture = Fixture::new(false);
    for args in [
        json!({"width_px":640,"height_px":360}),
        json!({"pane_id":1,"window_index":0,"cols":64,"rows":18}),
        json!({"pane_id":1}),
        json!({"pane_id":1,"width_px":640}),
        json!({"window_index":0,"height_px":360}),
        json!({"pane_id":1,"cols":64}),
        json!({"window_index":0,"rows":18}),
        json!({"pane_id":1,"rows":18,"width_px":640}),
        json!({"pane_id":1,"cols":64,"rows":18,"width_px":640,"height_px":360}),
        json!({"pane_id":1,"cols":64,"rows":18,"height_px":360}),
        json!({"window_index":-1,"cols":64,"rows":18}),
        json!({"pane_id":"bad","cols":64,"rows":18}),
        json!({"pane_id":1,"cols":-1,"rows":18}),
        json!({"pane_id":1,"cols":64.5,"rows":18}),
        json!({"pane_id":1,"width_px":u64::MAX,"height_px":360}),
    ] {
        let reply = call(&fixture.shared, &args, &fixture.scope);
        invalid_arguments(&reply);
        assert!(fixture.shared.queued() == 0, "{args}");
    }
}

// Round fractional physical extents up once, adding both horizontal and vertical chrome.
// The lower bounds are inclusive; a valid cell count may still produce too small a surface.
#[test]
fn mcp_input_resize_converts_cells_and_checks_both_minimums() {
    let mut geometry = metrics();
    assert_eq!(plan(&json!({"cols":20,"rows":5}), geometry), Some(PhysicalSize::new(200, 100)));
    assert_eq!(
        plan(&json!({"width_px":200,"height_px":100}), geometry),
        Some(PhysicalSize::new(200, 100))
    );
    for args in [
        json!({"cols":19,"rows":24}),
        json!({"cols":80,"rows":4}),
        json!({"width_px":199,"height_px":480}),
        json!({"width_px":800,"height_px":99}),
    ] {
        assert_eq!(plan(&args, geometry), None, "{args}");
    }
    geometry.chrome_px = (11.0, 37.0);
    geometry.cell_px = (10.25, 20.5);
    assert_eq!(plan(&json!({"cols":81,"rows":25}), geometry), Some(PhysicalSize::new(842, 550)));
    assert_eq!(
        plan(&json!({"width_px":842,"height_px":550}), geometry),
        Some(PhysicalSize::new(842, 550))
    );
    geometry.cell_px = (16.0, 32.0);
    assert!(plan(&json!({"width_px":320,"height_px":197}), geometry).is_none());
    assert!(plan(&json!({"width_px":331,"height_px":196}), geometry).is_none());
    geometry.cell_px = (5.0, 10.0);
    assert_eq!(plan(&json!({"cols":20,"rows":5}), geometry), None);
}

// Grid and surface bounds are independent. Use small cells to reach grid ceilings and
// large cells to reach the surface byte ceiling without tripping the grid checks first.
#[test]
fn mcp_input_resize_rejects_grid_product_axis_surface_device_and_arithmetic_overflow() {
    let mut geometry = metrics();
    geometry.cell_px = (2.0, 2.0);
    let axis = u32::from(MAX_GRID_AXIS);
    let rows = MAX_VISIBLE_GRID_CELLS / axis;
    assert!(plan(&json!({"cols":axis,"rows":rows}), geometry).is_some());
    assert!(plan(&json!({"cols":rows,"rows":axis}), geometry).is_some());
    for args in [
        json!({"cols":axis+1,"rows":rows-1}),
        json!({"cols":rows-1,"rows":axis+1}),
        json!({"cols":axis,"rows":rows+1}),
        json!({"width_px":2*axis+2,"height_px":200}),
        json!({"width_px":2*axis,"height_px":2*(rows+1)}),
        json!({"cols":u64::MAX,"rows":u64::MAX}),
    ] {
        assert!(plan(&args, geometry).is_none(), "{args}");
    }
    geometry.cell_px = (16.0, 16.0);
    for args in [
        json!({"width_px":16385,"height_px":512}),
        json!({"width_px":512,"height_px":16385}),
        json!({"width_px":8192,"height_px":8192}),
        json!({"cols":512,"rows":512}),
    ] {
        assert!(plan(&args, geometry).is_none(), "{args}");
    }
    geometry.device_limit = 2048;
    assert!(plan(&json!({"width_px":2048,"height_px":2048}), geometry).is_some());
    assert!(plan(&json!({"width_px":2049,"height_px":512}), geometry).is_none());
    assert!(plan(&json!({"cols":128,"rows":129}), geometry).is_none());
    for invalid in [0.0, -1.0, f32::NAN, f32::INFINITY, f32::MAX] {
        geometry.cell_px.0 = invalid;
        assert!(plan(&cells(1), geometry).is_none());
    }
}

// Neither size form changes a maximized or fullscreen window. Only cell units are
// ambiguous for a split; the pixel request remains a whole-window operation.
#[test]
fn mcp_input_resize_window_state_and_split_policy() {
    for (fullscreen, maximized) in [(true, false), (false, true), (true, true)] {
        let geometry = Geometry { fullscreen, maximized, ..metrics() };
        assert!(plan(&cells(1), geometry).is_none());
        assert!(plan(&pixels(1), geometry).is_none());
    }
    let geometry = Geometry { split: true, ..metrics() };
    assert!(plan(&cells(1), geometry).is_none());
    assert_eq!(plan(&pixels(1), geometry), Some(PhysicalSize::new(640, 360)));
}

// Both selectors authorize the whole window, including other tabs and zoom-hidden siblings.
#[test]
fn mcp_input_resize_checks_every_owner_before_requesting_native_work() {
    for split in [true, false] {
        for creator in [PaneOwner::User, PaneOwner::agent_if(true)] {
            let mut fixture = Fixture::new(false);
            if split {
                fixture.split(creator);
                assert!(fixture.app.main_mut().unwrap().tab_states[0]
                    .tree
                    .toggle_zoom(fixture.pane));
            } else {
                let hidden = fixture.app.__test_seed_tab("other");
                fixture.app.registry.pane_mut(hidden).unwrap().creator = creator;
                fixture.app.__test_invoke_activate_main_tab(0);
            }
            for args in
                [pixels(fixture.pane), json!({"window_index":0,"width_px":640,"height_px":360})]
            {
                refused(&fixture.call(call, args), "out_of_scope");
                assert!(requests().is_empty());
            }
        }
    }
}

// Receipt of a resize for an unrelated owner must not settle the request. A matching
// applied size is authoritative only after the loop processed it, not at submission.
#[test]
fn mcp_input_resize_targets_the_requested_window_and_completes_on_applied_geometry() {
    for child in [false, true] {
        for by_index in [false, true] {
            let mut fixture = Fixture::new(child);
            let other = if child {
                fixture.app.registry.main_window_id.unwrap()
            } else {
                fixture.app.__test_seed_child_window(&["other"])
            };
            let args = if by_index {
                json!({"window_index":usize::from(child),"cols":64,"rows":18})
            } else {
                pixels(fixture.pane)
            };
            let worker = fixture.start(call, args);
            fixture.queued(&worker, 1);
            fixture.app.drain_mcp_requests();
            let size = PhysicalSize::new(640, 360);
            assert_eq!(requests(), [(fixture.owner, size)]);
            applied(&mut fixture.app, other, size);
            assert!(!worker.is_finished());
            applied(&mut fixture.app, fixture.owner, size);
            let reply = fixture.finish(worker);
            assert_eq!(reply["isError"], false, "{reply}");
            assert_eq!(reply["structuredContent"]["pending"], false);
        }
    }
}

// An OS that has not answered within two seconds leaves the request pending, without
// blocking the drain or fabricating a terminal size. A sibling split is legal in pixels.
#[test]
fn mcp_input_resize_waits_only_on_the_connection_and_reports_pending() {
    let mut fixture = Fixture::new(false);
    fixture.split(PaneOwner::Agent(fixture.scope.session()));
    let pane = fixture.pane;
    let refusal = fixture.call(call, cells(pane));
    refused(&refusal, "invalid_arguments");
    assert!(requests().is_empty());
    let started = Instant::now();
    let worker = fixture.start(call, pixels(pane));
    fixture.queued(&worker, 1);
    fixture.app.drain_mcp_requests();
    assert_eq!(requests(), [(fixture.owner, PhysicalSize::new(640, 360))]);
    assert!(!worker.is_finished());
    let reply = fixture.finish(worker);
    assert_eq!(reply["isError"], false);
    assert_eq!(reply["structuredContent"]["pending"], true);
    assert!(started.elapsed() >= Duration::from_secs(2));
    assert!(started.elapsed() < Duration::from_secs(4));
}

// Permission relaxation is a generation change too. A late native notice cannot
// convert the revoked wait into success, nor can an invalid selector target main.
#[test]
fn mcp_input_resize_rechecks_waiter_scope_and_refuses_absent_targets() {
    let mut fixture = Fixture::new(false);
    for args in [pixels(u64::MAX), json!({"window_index":999,"width_px":640,"height_px":360})] {
        let code = if args.get("window_index").is_some() { "window_gone" } else { "pane_gone" };
        refused(&fixture.call(call, args), code);
        assert!(requests().is_empty());
    }
    let worker = fixture.start(call, pixels(fixture.pane));
    fixture.queued(&worker, 1);
    fixture.app.drain_mcp_requests();
    assert_eq!(requests().len(), 1);
    fixture.shared.set_control(McpControl::Any);
    applied(&mut fixture.app, fixture.owner, PhysicalSize::new(640, 360));
    refused(&fixture.finish(worker), "revoked");
}

// Shared isolation admits a window shared only with another agent; control=any can
// resize a mixed window containing a user pane.
#[test]
fn mcp_input_resize_authorizes_shared_agent_and_unrestricted_mixed_windows() {
    for (control, owner) in
        [(McpControl::Agent, PaneOwner::agent_if(true)), (McpControl::Any, PaneOwner::User)]
    {
        let mut fixture = Fixture::new(false);
        fixture.split(owner);
        fixture.shared.set_control(control);
        fixture.shared.set_agent_scope(McpIsolation::Shared, McpCreateAnchor::Any);
        fixture.scope = fixture.scope.readmit(&fixture.shared);
        let worker = fixture.start(call, pixels(fixture.pane));
        fixture.queued(&worker, 1);
        fixture.app.drain_mcp_requests();
        let size = PhysicalSize::new(640, 360);
        assert_eq!(requests(), [(fixture.owner, size)]);
        applied(&mut fixture.app, fixture.owner, size);
        assert_eq!(fixture.finish(worker)["structuredContent"]["pending"], false);
    }
}

// Exercise the resolved window, not just arithmetic. Native flags and the texture cap
// come from the UI boundary; a caller cannot supply more permissive values in JSON.
#[test]
fn mcp_input_resize_loop_enforces_live_geometry_and_native_state_for_both_selectors() {
    for child in [false, true] {
        let mut fixture = Fixture::new(child);
        let owner = fixture.owner;
        for (fullscreen, maximized, limit, width, height, code) in [
            (true, false, 8192, 800, 480, "fullscreen"),
            (false, true, 8192, 800, 480, "maximized"),
            (false, false, 600, 640, 360, "invalid_arguments"),
            (false, false, 8192, 199, 480, "invalid_arguments"),
            (false, false, 8192, 800, 99, "invalid_arguments"),
            (false, false, 32768, 16385, 500, "invalid_arguments"),
            (false, false, 32768, 8192, 8192, "invalid_arguments"),
        ] {
            fixture.app.testing.mcp_native_size = Some((owner, fullscreen, maximized, limit));
            for selector in
                [json!({"window_index":usize::from(child)}), json!({"pane_id":fixture.pane})]
            {
                let mut args = selector.clone();
                args["width_px"] = json!(width);
                args["height_px"] = json!(height);
                args["device_limit"] = json!(u32::MAX);
                args["fullscreen"] = json!(false);
                args["maximized"] = json!(false);
                let worker = fixture.start(call, args);
                fixture.queued(&worker, 1);
                fixture.app.drain_mcp_requests();
                refused(&fixture.finish(worker), code);
                assert!(requests().is_empty());
            }
        }
        fixture.app.testing.mcp_native_size = Some((owner, false, false, 32768));
        let rect = sonicterm_ui::pane::Rect::new(0., 0., 800., 480.);
        if child {
            fixture.app.__test_set_child_pane_viewport(owner, rect, 2., 2.);
        } else {
            fixture.app.__test_set_main_pane_viewport(rect, 2., 2.);
        }
        for (cols, rows) in [(4097, 100), (100, 4097), (4096, 129), (19, 120), (200, 4)] {
            let result =
                fixture.call(call, json!({"pane_id":fixture.pane,"cols":cols,"rows":rows}));
            refused(&result, "invalid_arguments");
            assert!(requests().is_empty());
        }
    }
}

// Naming an index must never bypass the control or READONLY checks on the owning window.
#[test]
fn mcp_input_resize_by_index_obeys_control_off_and_readonly() {
    for (control, code) in [(McpControl::Off, "control_off"), (McpControl::Any, "readonly")] {
        let mut fixture = Fixture::new(true);
        fixture.shared.set_control(control);
        fixture.scope = fixture.scope.readmit(&fixture.shared);
        if control == McpControl::Any {
            fixture.app.registry.windows.get_mut(&fixture.owner).unwrap().copy_mode =
                Some(sonicterm_ui::copy_mode::CopyModeState::read_only_at((0, 0)));
        }
        refused(&fixture.call(call, json!({"window_index":1,"cols":80,"rows":24})), code);
        assert!(requests().is_empty());
    }
}

// With control off, an absent or report target answers the same `control_off` as a real one,
// so the refusal never reveals which pane ids or window indices exist.
#[test]
fn mcp_input_resize_with_control_off_never_reveals_targets() {
    for arguments in [
        json!({"window_index":99,"width_px":800,"height_px":480}),
        json!({"pane_id":u32::MAX,"width_px":800,"height_px":480}),
    ] {
        let mut fixture = Fixture::new(true);
        fixture.shared.set_control(McpControl::Off);
        fixture.scope = fixture.scope.readmit(&fixture.shared);
        refused(&fixture.call(call, arguments), "control_off");
        assert!(requests().is_empty());
    }
}

// Window managers may apply a different inner size. The first accepted resize of
// this owner, not a guessed echo of the request, is the authoritative receipt.
#[test]
fn mcp_input_resize_reports_the_applied_size_when_the_platform_clamps_it() {
    let mut fixture = Fixture::new(false);
    let worker = fixture.start(call, pixels(fixture.pane));
    fixture.queued(&worker, 1);
    fixture.app.drain_mcp_requests();
    assert_eq!(requests(), [(fixture.owner, PhysicalSize::new(640, 360))]);
    fixture.app.do_window_event(
        None,
        fixture.owner,
        winit::event::WindowEvent::Resized(PhysicalSize::new(680, 400)),
    );
    let result = fixture.finish(worker);
    assert_eq!(result["structuredContent"]["pending"], false, "{result}");
    assert_eq!(result["structuredContent"]["width_px"], 680);
    assert_eq!(result["structuredContent"]["height_px"], 400);
}
