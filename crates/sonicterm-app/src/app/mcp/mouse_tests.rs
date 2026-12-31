use std::sync::atomic::Ordering;
use std::sync::mpsc::sync_channel;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sonicterm_mcp_server::test_support::mouse::{call, schema};
use sonicterm_mcp_server::test_support::{ScopeInternals, SharedInternals};
use sonicterm_render_model::inputs::HoveredUrlCells;
use sonicterm_ui::command_palette::PickerKind;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::keyboard::ModifiersState;

use super::*;
use crate::app::hovered_url::HoveredUrl;
use crate::app::mcp::agents::PaneOwner;
use crate::app::mcp::input_tests::{bounded, invalid_arguments, refused, Fixture};
use crate::app::mcp::lifecycle::sink_to;
use crate::app::UserEvent;

fn args(pane: u64, events: Value) -> Value {
    json!({"pane_id":pane.to_string(),"events":events})
}

pub(super) fn button(kind: &str, name: &str, row: u32, col: u32) -> Value {
    json!({"kind":kind,"button":name,"row":row,"col":col})
}

fn wheel(delta: i64) -> Value {
    json!({"kind":"wheel","row":1,"col":2,"delta":delta})
}

// Observe the handoff, not a synthetic success: neither the drain nor the worker may
// deliver pointer events, and the worker must still be waiting when the wake arrives.
pub(super) fn queue(fixture: &mut Fixture, events: Value) -> JoinHandle<Value> {
    let (send, receive) = sync_channel(4);
    fixture.shared.set_event_sink(sink_to(send));
    let worker = fixture.start(call, args(fixture.pane, events));
    fixture.queued(&worker, 1);
    assert_eq!(receive.recv_timeout(Duration::from_secs(1)).unwrap(), UserEvent::McpRequest);
    fixture.app.drain_mcp_requests();
    assert!(fixture.app.__test_pty_write_log().is_empty());
    assert_eq!(receive.recv_timeout(Duration::from_secs(1)).unwrap(), UserEvent::McpPointer);
    assert!(receive.try_recv().is_err());
    fixture.pointer_events = Some(receive);
    assert!(!worker.is_finished(), "the reply belongs to pointer delivery");
    worker
}

fn send(fixture: &mut Fixture, events: Value) -> Vec<(u64, Vec<u8>)> {
    let worker = queue(fixture, events);
    fixture.app.do_user_event(None, UserEvent::McpPointer);
    let reply = fixture.finish(worker);
    assert_eq!(reply["isError"], false, "{reply}");
    fixture.app.__test_drain_pty_writes()
}

// An invalid tail must not enqueue a valid prefix. The total uses absolute notches, not
// the net direction, and must not overflow on the most negative JSON integer.
#[test]
fn mcp_input_mouse_validates_event_types_and_wheel_limits_before_queueing() {
    let fixture = Fixture::new(false);
    let valid = button("press", "right", 0, 0);
    let mut over = vec![wheel(10); 6];
    over.push(wheel(-5));
    for events in [
        json!([]),
        json!([null]),
        json!([{"kind":"tap","row":1,"col":2}]),
        json!([{"kind":"press","row":0,"col":0}]),
        json!([button("press", "back", 1, 2)]),
        json!([{"kind":"release","row":0,"col":0}]),
        json!([{"kind":"drag","row":0,"col":0}]),
        json!([{"kind":"move","row":-1,"col":0}]),
        json!([{"kind":"move","row":0,"col":-1}]),
        json!([{"kind":"move","row":4294967296_u64,"col":0}]),
        json!([{"kind":"move","row":0,"col":4294967296_u64}]),
        json!([{"kind":"wheel","row":0,"col":0,"delta":1.5}]),
        json!([{"kind":"move","row":0,"col":0,"modifiers":[1]}]),
        json!([{"kind":"move","col":1}]),
        json!([{"kind":"move","row":0}]),
        json!([{"kind":"move","row":1.5,"col":0}]),
        json!([{"kind":"move","row":1,"col":0,"modifiers":"ctrl"}]),
        json!([{"kind":"move","row":1,"col":0,"modifiers":["hyper"]}]),
        json!([{"kind":"wheel","row":1,"col":2}]),
        json!(vec![valid.clone(); 65]),
    ] {
        let result = call(&fixture.shared, &args(fixture.pane, events), &fixture.scope);
        invalid_arguments(&result);
        assert!(fixture.shared.queued() == 0);
    }
    for events in [
        json!([wheel(11)]),
        json!([wheel(-11)]),
        json!([wheel(i64::MIN)]),
        json!(over),
        json!([valid, wheel(11)]),
    ] {
        let result = call(&fixture.shared, &args(fixture.pane, events), &fixture.scope);
        refused(&result, "invalid_arguments");
        assert!(fixture.shared.queued() == 0);
    }
    for invalid in
        [json!({"events":[wheel(1)]}), json!({"pane_id":1}), json!({"pane_id":1,"events":{}})]
    {
        invalid_arguments(&call(&fixture.shared, &invalid, &fixture.scope));
        assert!(fixture.shared.queued() == 0);
    }
}

// Bound the schema and the actual worker independently; a full batch is not a truncation.
#[test]
fn mcp_input_mouse_accepts_exactly_the_event_and_notch_boundaries() {
    let mut fixture = Fixture::new(false);
    fixture.feed(b"\x1b[?1000h\x1b[?1006h");
    let mut events = vec![wheel(10); 6];
    events.push(wheel(-4));
    events.resize(64, json!({"kind":"move","row":1,"col":2}));
    let writes = send(&mut fixture, json!(events));
    assert_eq!(writes.len(), 7);
    assert_eq!(writes[0], (fixture.pane, b"\x1b[<64;3;2M".repeat(30)));
    assert_eq!(writes[6], (fixture.pane, b"\x1b[<65;3;2M".repeat(12)));
}

// Clients can discover the same bounds and event vocabulary the worker enforces.
#[test]
fn mcp_input_mouse_schema_declares_the_bounded_event_array() {
    let tool = schema();
    assert_eq!(tool["name"], "send_mouse");
    let input = &tool["inputSchema"];
    for key in ["pane_id", "events"] {
        assert!(input["required"].as_array().unwrap().contains(&json!(key)));
    }
    let events = &input["properties"]["events"];
    assert_eq!(events["maxItems"], 64);
    let fields = &events["items"]["properties"];
    for name in ["press", "release", "move", "drag", "wheel"] {
        assert!(fields["kind"]["enum"].as_array().unwrap().contains(&json!(name)));
    }
    for name in ["left", "right", "middle"] {
        assert!(fields["button"]["enum"].as_array().unwrap().contains(&json!(name)));
    }
    for field in ["row", "col"] {
        assert_eq!(fields[field]["type"], "integer");
    }
    assert_eq!(fields["modifiers"]["type"], "array");
    let mut names: Vec<String> =
        serde_json::from_value(fields["modifiers"]["items"]["enum"].clone()).unwrap();
    names.sort();
    assert_eq!(names, ["alt", "ctrl", "shift", "super"]);
    assert_eq!(fields["delta"]["minimum"], -10);
    assert_eq!(fields["delta"]["maximum"], 10);
}

// Active agent runs exclude mouse writes just as they exclude send_text. Hidden tabs,
// hidden windows and panes outside a zoom must never be retargeted to visible content.
#[test]
fn mcp_input_mouse_checks_writability_and_drawn_membership() {
    for reason in ["busy", "tab", "hidden", "zoom", "covered"] {
        let mut fixture = Fixture::new(false);
        let pane = fixture.pane;
        match reason {
            "busy" => {
                fixture.app.registry.pane(pane).unwrap().agent_run.store(true, Ordering::Release)
            }
            "tab" => {
                fixture.app.__test_seed_tab("other");
            }
            "hidden" => fixture.app.__test_set_main_hidden(true),
            "covered" => fixture.app.handle_window_occlusion(fixture.owner, true),
            _ => {
                let sibling = fixture.split(PaneOwner::User);
                let tab = &mut fixture.app.main_mut().unwrap().tab_states[0];
                tab.active_pane = sibling;
                assert!(tab.tree.toggle_zoom(sibling));
            }
        }
        refused(
            &fixture.call(call, args(pane, json!([wheel(1)]))),
            if reason == "busy" { "busy" } else { "not_visible" },
        );
        assert!(fixture.app.__test_pty_write_log().is_empty());
    }
}

// A click may not select a command, preview a picker row or accept a confirmation.
#[test]
fn mcp_input_mouse_refuses_the_target_windows_palette_picker_and_confirmation() {
    for child in [false, true] {
        for page in ["commands", "picker", "confirm"] {
            let mut fixture = Fixture::new(child);
            fixture.app.interaction.palette_attached_window = child.then_some(fixture.owner);
            let palette = &mut fixture.app.interaction.command_palette;
            match page {
                "commands" => palette.open(),
                "picker" => palette.start_picker(PickerKind::Theme, "Theme", "", vec![], ""),
                _ => palette.start_confirm("Confirm", "Apply", "Cancel", vec![]),
            }
            let before = (palette.mode(), palette.selected());
            assert!(fixture.app.command_palette_owns_input(fixture.owner));
            let events = json!([button("press", "left", 1, 1), button("release", "left", 1, 1)]);
            refused(&fixture.call(call, args(fixture.pane, events)), "overlay_open");
            let palette = &fixture.app.interaction.command_palette;
            assert!(palette.is_open());
            assert_eq!((palette.mode(), palette.selected()), before);
            assert!(fixture.app.__test_pty_write_log().is_empty());
        }
    }
}

// The pointer wake is a second authorization boundary; no captured coordinates or
// permission may survive an intervening ownership, visibility, overlay or policy change.
#[test]
fn mcp_input_mouse_revalidates_after_drain_before_the_first_synthetic_event() {
    for reason in ["overlay_open", "not_visible", "out_of_scope", "busy", "revoked"] {
        let mut fixture = Fixture::new(false);
        let worker = queue(&mut fixture, json!([wheel(1)]));
        match reason {
            "overlay_open" => fixture.app.interaction.command_palette.open(),
            "not_visible" => {
                fixture.app.__test_seed_tab("other");
            }
            "out_of_scope" => {
                fixture.app.registry.pane_mut(fixture.pane).unwrap().creator = PaneOwner::User
            }
            "busy" => fixture
                .app
                .registry
                .pane(fixture.pane)
                .unwrap()
                .agent_run
                .store(true, Ordering::Release),
            _ => assert!(fixture.shared.disconnect_agent(fixture.scope.session())),
        }
        dispatch_pointer(&mut fixture.app, |_, _, _| panic!("{reason} produced a pointer event"));
        refused(&fixture.finish(worker), reason);
    }
}

// A withheld pointer wake must time out on the caller, not on the event loop. A late
// delivery cannot turn the expired call into input after its client has stopped waiting.
#[test]
fn mcp_input_mouse_times_out_without_dispatch_and_discards_late_work() {
    let mut fixture = Fixture::new(false);
    let start = Instant::now();
    let worker = queue(&mut fixture, json!([wheel(1)]));
    let reply = fixture.finish(worker);
    assert_eq!(reply["isError"], true);
    assert!(start.elapsed() >= Duration::from_secs(2));
    assert!(start.elapsed() < Duration::from_secs(4));
    dispatch_pointer(&mut fixture.app, |_, _, _| panic!("expired pointer work"));
}

// A closed native queue cannot strand work for a later batch or claim a delivery.
#[test]
fn mcp_input_mouse_failed_pointer_wake_discards_the_batch() {
    let mut fixture = Fixture::new(false);
    let (sender, receiver) = sync_channel(1);
    fixture.shared.set_event_sink(sink_to(sender));
    let worker = fixture.start(call, args(fixture.pane, json!([wheel(1)])));
    fixture.queued(&worker, 1);
    assert_eq!(receiver.recv_timeout(Duration::from_secs(1)).unwrap(), UserEvent::McpRequest);
    drop(receiver);
    refused(&fixture.finish(worker), "unavailable");
    dispatch_pointer(&mut fixture.app, |_, _, _| panic!("failed wake retained input"));
}

// The generated winit events carry cell centers relative to a nonzero pane origin. After
// an unmatched press, the final synthetic release belongs to this gesture, not a real one.
#[test]
fn mcp_input_mouse_synthesizes_each_button_modifiers_drag_and_wheel_in_order() {
    for (name, expected) in [
        ("left", MouseButton::Left),
        ("middle", MouseButton::Middle),
        ("right", MouseButton::Right),
    ] {
        let mut fixture = Fixture::new(false);
        let mut press = button("press", name, 1, 2);
        press["modifiers"] = json!(["ctrl", "alt", "super", "shift"]);
        let worker = queue(
            &mut fixture,
            json!([
                press,
                button("drag", name, 2, 3),
                button("release", name, 2, 3),
                wheel(-2),
                button("press", name, 0, 0)
            ]),
        );
        let mut position = None;
        let mut modifiers = ModifiersState::empty();
        let mut buttons = Vec::new();
        let mut wheels = Vec::new();
        let mut dragged = false;
        dispatch_pointer(&mut fixture.app, |_, owner, event| {
            assert_eq!(owner, fixture.owner);
            match event {
                WindowEvent::ModifiersChanged(value) => modifiers = value.state(),
                WindowEvent::CursorMoved { position: point, .. } => {
                    position = Some((point.x, point.y));
                    dragged |= buttons.len() == 1 && position == Some((55.0, 90.0));
                }
                WindowEvent::MouseInput { state, button, .. } => {
                    assert_eq!(button, expected);
                    if buttons.is_empty() {
                        assert_eq!(position, Some((45.0, 70.0)));
                        assert_eq!(
                            modifiers,
                            ModifiersState::CONTROL
                                | ModifiersState::ALT
                                | ModifiersState::SUPER
                                | ModifiersState::SHIFT
                        );
                    }
                    buttons.push(state);
                }
                WindowEvent::MouseWheel {
                    delta: MouseScrollDelta::LineDelta(horizontal, vertical),
                    ..
                } => wheels.push((horizontal, vertical, position)),
                other => panic!("unexpected synthetic event: {other:?}"),
            }
        });
        assert!(dragged);
        assert_eq!(
            buttons,
            [
                ElementState::Pressed,
                ElementState::Released,
                ElementState::Pressed,
                ElementState::Released
            ]
        );
        assert_eq!(wheels, [(0.0, -2.0, Some((45.0, 70.0)))]);
        let reply = fixture.finish(worker);
        bounded(&reply);
        assert_eq!(reply["isError"], false);
    }
}

// Compare literal terminal bytes, not the encoder against itself. The UTF-8 case uses
// a coordinate above the single-byte range, and SGR pixels exclude the pane's origin.
#[test]
fn mcp_input_mouse_reports_each_negotiated_format_in_main_and_child() {
    for child in [false, true] {
        for (mode, press, release) in [
            ("", b"\x1b[M\x22\x23\x22".as_slice(), b"\x1b[M\x23\x23\x22".as_slice()),
            ("\x1b[?1005h", b"\x1b[M\x22\xc2\x85\x22", b"\x1b[M\x23\xc2\x85\x22"),
            ("\x1b[?1006h", b"\x1b[<2;3;2M", b"\x1b[<2;3;2m"),
            ("\x1b[?1015h", b"\x1b[34;3;2M", b"\x1b[35;3;2M"),
            ("\x1b[?1016h", b"\x1b[<2;25;30M", b"\x1b[<2;25;30m"),
        ] {
            let mut fixture = Fixture::new(child);
            let col = if mode.contains("1005") {
                let outer = sonicterm_ui::pane::Rect::new(20.0, 40.0, 1200.0, 480.0);
                if child {
                    assert!(fixture.app.__test_set_child_pane_viewport(
                        fixture.owner,
                        outer,
                        10.0,
                        20.0
                    ));
                } else {
                    assert!(fixture.app.__test_set_main_pane_viewport(outer, 10.0, 20.0));
                }
                fixture.app.registry.pane(fixture.pane).unwrap().parser.lock().resize(120, 24);
                100
            } else {
                2
            };
            fixture.feed(format!("\x1b[?1000h{mode}").as_bytes());
            let writes = send(
                &mut fixture,
                json!([button("press", "right", 1, col), button("release", "right", 1, col)]),
            );
            assert_eq!(
                writes,
                [(fixture.pane, press.to_vec()), (fixture.pane, release.to_vec())],
                "{child} {mode:?}"
            );
        }
    }
}

// A secondary drag routes through the existing motion path and releases even when its
// final cell clamps to the pane. A window-local palette in a different window is irrelevant.
#[test]
fn mcp_input_mouse_clamps_motion_and_restores_the_users_pointer_state() {
    let mut fixture = Fixture::new(true);
    fixture.feed(b"\x1b[?1002h\x1b[?1006h");
    fixture.app.interaction.command_palette.open();
    let prior_owner = fixture.app.registry.main_window_id;
    fixture.app.interaction.pointer_window = prior_owner;
    let hover = HoveredUrl {
        cells: HoveredUrlCells::single(fixture.pane, 0, 0, 4, true).unwrap(),
        url: "fixture".into(),
        label: None,
    };
    let window = fixture.app.registry.windows.get_mut(&fixture.owner).unwrap();
    window.hovered_url = Some(hover.clone());
    window.hover_link = true;
    window.cursor_pos = (92.0, 111.0);
    window.modifiers = ModifiersState::SHIFT;
    window.click_count = 2;
    window.last_click_cell = (4, 7);
    window.native_cursor.on_scrollbar = true;
    let writes = send(
        &mut fixture,
        json!([button("press", "middle", 0, 0), button("drag", "middle", 9000, 9000)]),
    );
    assert_eq!(
        writes,
        [
            (fixture.pane, b"\x1b[<1;1;1M".to_vec()),
            (fixture.pane, b"\x1b[<33;80;24M".to_vec()),
            (fixture.pane, b"\x1b[<1;80;24m".to_vec())
        ]
    );
    let window = &fixture.app.registry.windows[&fixture.owner];
    assert_eq!(window.cursor_pos, (92.0, 111.0));
    assert_eq!(window.modifiers, ModifiersState::SHIFT);
    assert_eq!(window.hovered_url.as_ref(), Some(&hover));
    assert!(window.hover_link && window.native_cursor.on_scrollbar);
    assert_eq!(fixture.app.interaction.pointer_window, prior_owner);
    assert_eq!((window.click_count, window.last_click_cell), (2, (4, 7)));
    assert!(
        !window.mouse_down && window.pointer_gesture.is_none() && window.secondary_press.is_none()
    );
    assert!(fixture.app.__test_palette_open());
}

// Free motion is emitted only in any-motion mode. Control and Alt affect the report,
// not the following unmodified release or future real input.
#[test]
fn mcp_input_mouse_free_motion_and_secondary_modifier_bits_use_published_modes() {
    for (mode, expected) in [("1000", false), ("1002", false), ("1003", true)] {
        let mut fixture = Fixture::new(false);
        fixture.feed(format!("\x1b[?{mode}h\x1b[?1006h").as_bytes());
        let writes =
            send(&mut fixture, json!([{"kind":"move","row":1,"col":2,"modifiers":["ctrl","alt"]}]));
        if expected {
            assert_eq!(writes, [(fixture.pane, b"\x1b[<59;3;2M".to_vec())]);
        } else {
            assert!(writes.is_empty());
        }
    }
}

// Primary history moves locally, while an untracked alternate screen receives the
// terminal's cursor-key mode. Neither path can operate on the other window's pane.
#[test]
fn mcp_input_mouse_wheel_scrolls_history_or_delivers_application_cursor_keys() {
    for child in [false, true] {
        let mut fixture = Fixture::new(child);
        fixture.feed(&b"row\r\n".repeat(100));
        let tail =
            fixture.app.registry.pane(fixture.pane).unwrap().parser.lock().grid().scrollback_len()
                as u64;
        assert!(send(&mut fixture, json!([wheel(2)])).is_empty());
        assert_eq!(
            fixture.app.registry.pane(fixture.pane).unwrap().viewport_top_abs,
            Some(tail - 6)
        );
    }
    for (mode, bytes) in [("", b"\x1b[B"), ("\x1b[?1h", b"\x1bOB")] {
        let mut fixture = Fixture::new(false);
        fixture.feed(format!("\x1b[?1049h{mode}").as_bytes());
        assert_eq!(send(&mut fixture, json!([wheel(-1)])), [(fixture.pane, bytes.repeat(3))]);
    }
}

// A real held gesture belongs to the user. The synthetic batch cannot complete it,
// change its anchor, or leave its own button held after returning.
#[test]
fn mcp_input_mouse_preserves_an_existing_user_gesture() {
    let mut fixture = Fixture::new(false);
    fixture.feed(b"abcdef");
    let window = fixture.app.main_mut().unwrap();
    window.mouse_down = true;
    assert!(window.begin_local_selection(fixture.pane, (0, 1), 1));
    let prior = window.pointer_gesture.unwrap();
    let worker = queue(&mut fixture, json!([button("press", "right", 1, 2)]));
    fixture.app.do_user_event(None, UserEvent::McpPointer);
    assert_eq!(fixture.finish(worker)["isError"], false);
    let window = fixture.app.main().unwrap();
    assert!(window.mouse_down);
    assert_eq!(window.pointer_gesture, Some(prior));
    assert!(window.secondary_press.is_none());
}

// A close icon the user holds stays armed through an agent's own click on a pane, which closes
// nothing and still reaches that pane.
#[test]
fn mcp_input_mouse_leaves_a_held_close_icon_armed() {
    for child in [false, true] {
        let mut fixture = Fixture::new(child);
        fixture.feed(b"\x1b[?1000h\x1b[?1006h");
        let window = fixture.app.registry.windows.get_mut(&fixture.owner).unwrap();
        let tab = window.tabs.tabs()[0].id;
        window.mouse_down = true;
        window.pressed_close = Some(tab);
        let writes = send(
            &mut fixture,
            json!([button("press", "left", 1, 2), button("release", "left", 1, 2)]),
        );
        assert_eq!(writes.len(), 2, "the pane saw the agent's click, child {child}");
        let window = &fixture.app.registry.windows[&fixture.owner];
        assert_eq!((window.mouse_down, window.pressed_close), (true, Some(tab)));
        assert_eq!(window.tabs.tabs()[0].id, tab);
    }
}

// The real user-event arm must deliver through the shared window handlers. Coordinate
// zero and a far edge both belong to the right split, not the active left pane.
#[test]
fn mcp_input_mouse_pointer_wake_clamps_inside_the_addressed_split() {
    for child in [false, true] {
        let mut fixture = Fixture::new(child);
        fixture.pane = fixture.split(PaneOwner::Agent(fixture.scope.session()));
        fixture.feed(b"\x1b[?1002h\x1b[?1006h");
        let writes = send(
            &mut fixture,
            json!([
                button("press", "left", 0, 0),
                button("drag", "left", 9999, 9999),
                button("release", "left", 9999, 9999)
            ]),
        );
        assert_eq!(
            writes,
            [
                (fixture.pane, b"\x1b[<0;1;1M".to_vec()),
                (fixture.pane, b"\x1b[<32;40;24M".to_vec()),
                (fixture.pane, b"\x1b[<0;40;24m".to_vec())
            ]
        );
        let window = &fixture.app.registry.windows[&fixture.owner];
        assert!(!window.mouse_down && window.pointer_gesture.is_none());
    }
}

// The headless viewport supplies only geometry. Both real left handlers must extend
// the selection on motion and keep it after releasing the synthetic gesture.
#[test]
fn mcp_input_mouse_shift_drag_keeps_the_selection_in_the_addressed_split() {
    for child in [false, true] {
        let mut fixture = Fixture::new(child);
        fixture.pane = fixture.split(PaneOwner::Agent(fixture.scope.session()));
        fixture.feed(b"\x1b[?1000h\x1b[?1006habcdefghij");
        let events = [("press", 1), ("drag", 5), ("release", 5)].map(|(kind, col)| {
            let mut step = button(kind, "left", 0, col);
            step["modifiers"] = json!(["shift"]);
            step
        });
        assert!(send(&mut fixture, json!(events)).is_empty());
        let window = &fixture.app.registry.windows[&fixture.owner];
        let selected = window.selection.as_ref().unwrap();
        assert_eq!(selected.pane_id, Some(fixture.pane));
        assert_eq!(selected.normalized(), ((0, 1), (0, 5)));
        assert!(!window.mouse_down && window.pointer_gesture.is_none());
    }
}

// The observer stops a resolved activation at the native opener boundary. The same left
// click outside synthesis must reach it for URI and file targets on either window role.
#[test]
fn mcp_input_mouse_disables_target_activation_only_during_synthesis() {
    for child in [false, true] {
        for target in ["https://example.invalid/docs", "file://remote/work/file.txt"] {
            let mut fixture = Fixture::new(child);
            fixture.app.testing.mcp_activation_attempts = Some(Vec::new());
            fixture.feed(format!("\x1b]8;;{target}\x1b\\label\x1b]8;;\x1b\\").as_bytes());
            let (name, modifier) = if cfg!(target_os = "macos") {
                ("super", ModifiersState::SUPER)
            } else {
                ("ctrl", ModifiersState::CONTROL)
            };
            let mut press = button("press", "left", 0, 1);
            press["modifiers"] = json!([name]);
            assert!(send(&mut fixture, json!([press])).is_empty());
            assert!(fixture.app.testing.mcp_activation_attempts.as_ref().unwrap().is_empty());
            assert_eq!(fixture.app.__test_memory_clipboard().as_deref(), Some("untouched"));
            let device_id = winit::event::DeviceId::dummy();
            for event in [
                WindowEvent::ModifiersChanged(modifier.into()),
                WindowEvent::CursorMoved {
                    device_id,
                    position: winit::dpi::PhysicalPosition::new(35., 50.),
                },
                WindowEvent::MouseInput {
                    device_id,
                    button: MouseButton::Left,
                    state: ElementState::Pressed,
                },
            ] {
                fixture.app.do_window_event(None, fixture.owner, event);
            }
            assert_eq!(
                fixture.app.testing.mcp_activation_attempts.as_deref(),
                Some([fixture.pane].as_slice()),
                "{child} {target}"
            );
        }
    }
}

// A completed pointer turn must leave the same connection able to wake the loop again.
// Re-arm explicitly so a coalesced wake cannot hide a disconnected event receiver.
#[test]
fn mcp_input_mouse_resize_wakes_after_pointer_delivery() {
    for child in [false, true] {
        let mut fixture = Fixture::new(child);
        let events = json!([{"kind":"move","row":0,"col":0}]);
        assert!(send(&mut fixture, events).is_empty());
        for (fullscreen, maximized, code) in [
            (false, false, "invalid_arguments"),
            (false, true, "maximized"),
            (true, false, "fullscreen"),
        ] {
            fixture.shared.wake_for_backlog();
            fixture.app.testing.mcp_native_size = Some((fixture.owner, fullscreen, maximized, 600));
            let args = json!({"pane_id":fixture.pane,"width_px":720,"height_px":400});
            refused(&fixture.call(sonicterm_mcp_server::test_support::resize::call, args), code);
            assert!(fixture.shared.queued() == 0);
        }
    }
}

/// Agent notches move their full distance and leave the user's trackpad gesture over another pane
/// as it was: the next small motion there still adds to that gesture.
#[test]
fn mcp_input_mouse_wheel_leaves_the_users_gesture_alone() {
    let mut fixture = Fixture::new(false);
    fixture.feed(b"\x1b[?1049h");
    let user_pane = fixture.pane + 1000;
    let nudge = |fixture: &mut Fixture| {
        fixture.app.interaction.wheel.travel(
            MouseScrollDelta::PixelDelta(winit::dpi::PhysicalPosition::new(0.0, -1.0)),
            winit::event::TouchPhase::Moved,
            16.0,
            (user_pane, crate::app::window_event::WheelRoute::LocalScrollback),
            Instant::now(),
        )
    };
    assert_eq!(nudge(&mut fixture), 1, "the gesture's first motion answers");
    let writes = send(&mut fixture, json!([wheel(-1), wheel(-1)]));
    assert_eq!(writes, vec![(fixture.pane, b"\x1b[B".repeat(3)); 2]);
    assert_eq!(nudge(&mut fixture), 0, "the same gesture goes on");
}
