//! Native left-button routing needs an ActiveEventLoop and a renderer with a presented layout.

use super::mouse_tests::{button, queue};
use crate::app::mcp::input_tests::Fixture;
use crate::app::{App, UserEvent};
use sonicterm_gpu::core::{
    GlyphAtlasStart, GpuRenderer, PresentOutcome, RendererSettings, SurfaceAppearance,
};
use std::sync::Arc;
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, EventLoop},
    platform::windows::EventLoopBuilderExtWindows,
    window::{Window, WindowId},
};

fn attach(fixture: &mut Fixture, event_loop: &ActiveEventLoop) {
    let native = Arc::new(
        event_loop
            .create_window(
                Window::default_attributes()
                    .with_inner_size(PhysicalSize::new(800, 480))
                    .with_active(false),
            )
            .unwrap(),
    );
    let app = &mut fixture.app;
    let mut renderer = GpuRenderer::new(
        native.clone(),
        event_loop,
        &app.theme,
        RendererSettings {
            font_family: &app.config.font.family,
            font_dirs: &[],
            font_size: app.config.font.size,
            line_height_mult: app.config.font.line_height,
            font_weight_scale: app.config.font.effective_weight_scale(),
            subpixel_aa: app.config.font.subpixel_aa,
            padding: [0.0; 4],
            appearance: SurfaceAppearance {
                backdrop: app.config.appearance.backdrop,
                opacity: 1.0,
                scrollbar: sonicterm_cfg::config::ScrollbarMode::Never,
                panel_padding: 0.0,
                software_render_mode: sonicterm_cfg::config::SoftwareRenderMode::Force,
            },
            role: "pointer-test",
            glyph_atlas_start: GlyphAtlasStart::Normal,
        },
    )
    .unwrap();
    renderer.set_tab_bar_visible(false);
    app.tab_bar_visible = false;
    app.testing.test_viewport_override = None;
    app.registry.windows.get_mut(&fixture.owner).unwrap().test_pane_viewport = None;
    assert!(app.__test_attach_window_renderer(fixture.owner, native, renderer));
    app.__test_set_software_render_degrade(true);
    app.registry.windows.get_mut(&fixture.owner).unwrap().last_render =
        std::time::Instant::now() - std::time::Duration::from_secs(1);
    assert!(matches!(
        app.__test_draw_projected(fixture.owner, &mut Vec::new()).unwrap(),
        PresentOutcome::Presented
    ));
}

// Read fullscreen, maximization and the texture limit from an installed native window
// and renderer. The deliberately permissive JSON fields must not replace those values.
fn native_resize_refusals(fixture: &mut Fixture) {
    use crate::app::mcp::input_tests::refused;
    use sonicterm_mcp_server::test_support::resize;
    use winit::window::Fullscreen;
    let window = &fixture.app.registry.windows[&fixture.owner];
    let native = window.window.as_ref().unwrap().clone();
    let max_axis = window.renderer.as_ref().unwrap().surface_dimension_limit().unwrap();
    let mut args = serde_json::json!({"pane_id":fixture.pane,"width_px":max_axis+1,"height_px":400,"device_limit":u32::MAX});
    // Re-arm after pointer delivery. Fixture::call pumps the real MCP drain inside resumed.
    fixture.shared.wake_for_backlog();
    refused(&fixture.call(resize::call, args.clone()), "invalid_arguments");
    args["width_px"] = serde_json::json!(720);
    native.set_maximized(true);
    assert!(native.is_maximized());
    refused(&fixture.call(resize::call, args.clone()), "maximized");
    native.set_maximized(false);
    native.set_fullscreen(Some(Fullscreen::Borderless(None)));
    assert!(native.fullscreen().is_some());
    refused(&fixture.call(resize::call, args), "fullscreen");
    native.set_fullscreen(None);
}

// Use a real native user-event callback, not a second implementation of the left handler.
// Shift must select even when terminal tracking is on. The isolated child owns winit's loop.
#[test]
fn mcp_input_native_pointer_wake_routes_all_buttons_and_selects_on_both_window_roles() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    struct Probe(bool);
    impl ApplicationHandler for Probe {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            for child in [false, true] {
                for name in ["left", "middle", "right", "selection"] {
                    let mut fixture = Fixture::new(child);
                    fixture.feed(b"\x1b[?1000h\x1b[?1006h\x1b[2;1Habcdefghij");
                    attach(&mut fixture, event_loop);
                    let mut events = Vec::new();
                    if name == "selection" {
                        for (kind, col) in [("press", 1), ("drag", 5), ("release", 5)] {
                            let mut step = button(kind, "left", 1, col);
                            step["modifiers"] = serde_json::json!(["shift"]);
                            events.push(step);
                        }
                    } else {
                        events.push(button("press", name, 1, 2));
                        events.push(button("release", name, 1, 2));
                    }
                    let worker = queue(&mut fixture, serde_json::json!(events));
                    <App as ApplicationHandler<UserEvent>>::user_event(
                        &mut fixture.app,
                        event_loop,
                        UserEvent::McpPointer,
                    );
                    assert_eq!(fixture.finish(worker)["isError"], false);
                    let writes = fixture.app.__test_drain_pty_writes();
                    let window = &fixture.app.registry.windows[&fixture.owner];
                    assert!(
                        !window.mouse_down
                            && window.pointer_gesture.is_none()
                            && window.secondary_press.is_none()
                    );
                    if name == "selection" {
                        let selected = window.selection.as_ref().expect("a bound local drag");
                        assert_eq!(selected.pane_id, Some(fixture.pane));
                        assert_eq!(selected.normalized(), ((1, 1), (1, 5)));
                        assert!(writes.is_empty());
                    } else {
                        let code = match name {
                            "left" => 0,
                            "middle" => 1,
                            _ => 2,
                        };
                        assert_eq!(
                            writes,
                            [
                                (fixture.pane, format!("\x1b[<{code};3;2M").into_bytes()),
                                (fixture.pane, format!("\x1b[<{code};3;2m").into_bytes())
                            ]
                        );
                    }
                    if name == "selection" {
                        native_resize_refusals(&mut fixture);
                    }
                }
            }
            self.0 = true;
            event_loop.exit();
        }
        fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
    }
    let event_loop = EventLoop::builder().with_any_thread(true).build().unwrap();
    let mut probe = Probe(false);
    event_loop.run_app(&mut probe).unwrap();
    assert!(probe.0);
}
