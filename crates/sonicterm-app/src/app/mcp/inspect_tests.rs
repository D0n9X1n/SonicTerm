//! Inspection must not borrow renderer state or wait for an image decoder.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};
use sonicterm_mcp_server::test_support::inspect::{call, BEFORE_FORMAT};

use crate::app::mcp::io_tap::fixture::{check_access, check_revocation, success, Fixture};

fn inspect(fixture: &mut Fixture) -> Value {
    fixture.invoke(call, json!({"pane_id":fixture.pane}))
}

/// A read-only grant is sufficient, but another session's private pane and reports are not targets.
#[test]
fn inspect_scope_and_isolation() {
    check_access(call, json!({}));
}

/// Queued inspection cannot outlive its connection or consume another drain slice.
#[test]
fn inspect_revocation_and_drain() {
    check_revocation(call, json!({}));
}

/// Derive geometry from the addressed pane. Cursor coordinates use the same origin as read_pane.
#[test]
fn inspect_reports_cursor_geometry_and_program_title() {
    let mut fixture = Fixture::new();
    let parser = fixture.parser();
    parser.lock().resize(73, 17);
    parser.lock().set_cell_pixel_size(9.0, 19.0);
    fixture.output(b"\x1b]2;program title\x07\x1b[7;14H\x1b[?25l");
    fixture.app.__test_seed_tab("unrelated");
    let reply = inspect(&mut fixture);
    let data = success(&reply);
    assert_eq!(data["pane_id"], fixture.pane.to_string());
    assert_eq!(data["title"], "program title");
    assert_eq!(data["cursor"]["row"], 6);
    assert_eq!(data["cursor"]["col"], 13);
    assert_eq!(data["cursor"]["visible"], false);
    assert_eq!(data["size"], json!({"cols":73,"rows":17}));
    assert_eq!(data["pixels"], json!({"width":657,"height":323}));
    assert_eq!(data["cell_px"], json!({"width":9,"height":19}));
}

/// Read real parser modes, not hard-coded defaults or the last frame's published values.
#[test]
fn inspect_tracks_both_edges_of_terminal_modes() {
    let mut fixture = Fixture::new();
    fixture.output(
        b"\x1b[?1049h\x1b[?2004h\x1b[?1003h\x1b[?1006h\x1b[?1004h\x1b[>5u\x1b[?7l\x1b[?2026h",
    );
    let enabled = inspect(&mut fixture);
    let active = success(&enabled);
    for key in ["alt_screen", "bracketed_paste", "focus_reporting", "synchronized_output"] {
        assert_eq!(active[key], true, "{key}");
    }
    assert_eq!(active["mouse_tracking"], "any_motion");
    assert_eq!(active["mouse_format"], "sgr");
    assert_eq!(active["kitty_keyboard_flags"], 5);
    assert_eq!(active["auto_wrap"], false);
    fixture.output(
        b"\x1b[?2026l\x1b[?7h\x1b[<u\x1b[?1004l\x1b[?1006l\x1b[?1003l\x1b[?2004l\x1b[?1049l",
    );
    let disabled = inspect(&mut fixture);
    let reset = success(&disabled);
    for key in ["alt_screen", "bracketed_paste", "focus_reporting", "synchronized_output"] {
        assert_eq!(reset[key], false, "{key}");
    }
    assert_eq!(reset["mouse_tracking"], "off");
    assert_eq!(reset["mouse_format"], "x10");
    assert_eq!(reset["kitty_keyboard_flags"], 0);
    assert_eq!(reset["auto_wrap"], true);
}

/// Send actual graphics commands so a renderer cache ID cannot masquerade as a protocol ID.
/// The same pixels back a cursor anchor and a virtual placement with distinct boxes.
#[test]
fn inspect_describes_placements_and_omits_unavailable_fields_and_pixels() {
    let mut fixture = Fixture::new();
    fixture.output(b"\x1b[3;5H\x1b_Ga=T,f=24,s=2,v=1,c=4,r=3,i=971,p=7,q=2;AQIDBAUG\x1b\\");
    fixture.output(b"\x1b_Ga=p,U=1,i=971,p=8,c=2,r=1,q=2\x1b\\");
    fixture.output(b"\x1bPq#1~~-~~\x1b\\");
    let store = fixture.app.registry.pane(fixture.pane).unwrap().inline_images.clone();
    assert_eq!(store.lock().len(), 3, "both placements and the Sixel reached the store");
    let reply = inspect(&mut fixture);
    let data = success(&reply);
    assert_eq!(data["images_busy"], false);
    let images = data["images"].as_array().unwrap();
    assert_eq!(images.len(), 3);
    for (placement, virtual_image, cols, rows) in [(7, false, 4, 3), (8, true, 2, 1)] {
        let image = images.iter().find(|image| image["placement_id"] == placement).unwrap();
        assert_eq!(image["protocol"], "kitty");
        assert_eq!(image["image_id"], 971);
        assert_eq!(image["virtual"], virtual_image);
        assert_eq!(image["cells"], json!({"cols":cols,"rows":rows}));
        assert_eq!(image["source_px"], json!({"width":2,"height":1}));
        if !virtual_image {
            assert_eq!(image["row"], 2);
            assert_eq!(image["col"], 4);
        }
    }
    let other = images.iter().find(|image| image["protocol"] == "other").unwrap();
    assert_eq!(other["virtual"], false);
    assert!(other.get("placement_id").is_none());
    for image in images {
        for absent in ["number", "image_number", "crop", "pixels", "bgra", "base64"] {
            assert!(image.get(absent).is_none(), "unexpected {absent}");
        }
    }
    assert!(!reply.to_string().contains("AQIDBAUG"));
}

/// A busy image store must not delay inspection or erase the available parser snapshot.
#[test]
fn inspect_reports_a_busy_store_and_recovers_on_the_next_call() {
    let mut fixture = Fixture::new();
    fixture.output(b"\x1b]2;visible title\x07\x1bPq#1~~-~~\x1b\\");
    let store = fixture.app.registry.pane(fixture.pane).unwrap().inline_images.clone();
    let guard = store.lock();
    assert_eq!(guard.len(), 1);
    let reply = inspect(&mut fixture);
    let data = success(&reply);
    assert_eq!(data["images_busy"], true);
    assert_eq!(data["title"], "visible title");
    assert!(data["images"].is_null() || data["images"] == json!([]));
    drop(guard);
    let retry = inspect(&mut fixture);
    assert_eq!(success(&retry)["images_busy"], false);
    assert_eq!(success(&retry)["images"].as_array().unwrap().len(), 1);
}

/// Nonblocking image lookup and formatting happen only after the parser snapshot is owned.
#[test]
fn inspect_releases_the_parser_before_collecting_images() {
    let mut fixture = Fixture::new();
    let parser = fixture.parser();
    let reached = Arc::new(AtomicBool::new(false));
    let observed = reached.clone();
    let reply =
        fixture.scoped(call, json!({"pane_id":fixture.pane}), fixture.scope(), None, move || {
            BEFORE_FORMAT.set(Some(Box::new(move || {
                assert!(parser.try_lock().is_some(), "inspection kept the parser locked");
                observed.store(true, Ordering::SeqCst);
            })));
        });
    assert!(reached.load(Ordering::SeqCst));
    success(&reply);
}

/// A small real serialized budget must truncate metadata rather than return an oversized result.
#[test]
fn inspect_bounds_the_complete_result_with_many_placements() {
    let mut fixture = Fixture::new();
    fixture.output(b"\x1b_Ga=t,f=24,s=1,v=1,i=42,q=2;AQID\x1b\\");
    for index in 1..=80 {
        fixture.output(format!("\x1b_Ga=p,i=42,p={index},c=3,r=2,q=2,U=1\x1b\\").as_bytes());
    }
    assert_eq!(fixture.app.registry.pane(fixture.pane).unwrap().inline_images.lock().len(), 80);
    let result =
        fixture.scoped(call, json!({"pane_id":fixture.pane}), fixture.scope(), Some(4096), || {});
    let data = success(&result);
    assert_eq!(data["truncated"], true);
    assert!((1..80).contains(&data["images"].as_array().unwrap().len()));
}

/// Revoke after lookup and copying. Only the standard refusal may cross the worker boundary.
#[test]
fn inspect_revoked_while_formatting_never_returns_the_snapshot() {
    let mut fixture = Fixture::new();
    fixture.output(b"\x1b]2;PRIVATE-PANE\x07");
    let shared = fixture.shared.clone();
    let params = json!({"name":"inspect_pane","arguments":{"pane_id":fixture.pane}});
    let reply = fixture.scoped(
        |server, request, scope| {
            sonicterm_mcp_server::test_support::tool_table::call(
                server,
                &sonicterm_mcp_server::test_support::Caller::default(),
                request,
                scope,
            )
        },
        params,
        fixture.scope(),
        None,
        move || {
            BEFORE_FORMAT.set(Some(Box::new(move || shared.set_program_status_text(true))));
        },
    );
    crate::app::mcp::io_tap::fixture::refused(&reply, "revoked");
}

/// Exercise metadata through the real Kitty parser, without assuming the store has fields it
/// cannot represent. Only a command preserved in canonical metadata can supply a crop or number.
#[test]
fn inspect_optional_kitty_metadata_matches_the_available_store() {
    use sonicterm_vt::vt::KittyCommand;
    let mut fixture = Fixture::new();
    let numbered = b"a=T,f=24,s=2,v=1,p=13,I=712,q=2";
    let cropped = b"a=T,f=24,s=2,v=1,p=14,i=798,x=1,y=0,w=1,h=1,q=2";
    let number_available = KittyCommand::parse(numbered).is_ok();
    let crop_available = KittyCommand::parse(cropped).unwrap().control_text().contains("x=1");
    for metadata in [numbered.as_slice(), cropped.as_slice()] {
        fixture.output(
            format!("\x1b_G{};AQIDBAUG\x1b\\", std::str::from_utf8(metadata).unwrap()).as_bytes(),
        );
    }
    let reply = inspect(&mut fixture);
    let images = success(&reply)["images"].as_array().unwrap();
    let numbered_image = images.iter().find(|image| image["placement_id"] == 13);
    if number_available {
        assert_eq!(numbered_image.expect("numbered placement")["image_number"], 712);
    } else {
        assert!(numbered_image.is_none());
    }
    let placed = images.iter().find(|image| image["placement_id"] == 14).unwrap();
    if crop_available {
        assert_eq!(placed["crop"], json!({"x":1,"y":0,"width":1,"height":1}));
    } else {
        assert!(placed.get("crop").is_none());
    }
}

/// A virtual placement draws its whole image through placeholder cells and an upload is not drawn,
/// so a source rectangle on either command must not appear as a crop the screen does not show.
#[test]
fn inspect_reports_no_crop_for_a_virtual_placement_or_an_upload() {
    let mut fixture = Fixture::new();
    fixture.output(b"\x1b_Ga=T,U=1,f=24,s=2,v=1,c=2,r=1,i=811,p=15,x=1,w=1,q=2;AQIDBAUG\x1b\\");
    fixture.output(b"\x1b_Ga=t,f=24,s=2,v=1,i=812,x=1,w=1,q=2;AQIDBAUG\x1b\\");
    let reply = inspect(&mut fixture);
    let images = success(&reply)["images"].as_array().unwrap().clone();
    let placed = images.iter().find(|image| image["placement_id"] == 15).unwrap();
    assert_eq!(placed["virtual"], true);
    assert!(placed.get("crop").is_none(), "{placed}");
    let upload = images.iter().find(|image| image["image_id"] == 812).unwrap();
    assert_eq!(upload["upload"], true);
    assert!(upload.get("crop").is_none(), "{upload}");
}

/// DECSCUSR controls the requested shape and steadiness; zero restores the configured cursor.
#[test]
fn inspect_cursor_shape_and_blink_follow_requests_and_reset() {
    let mut fixture = Fixture::new();
    fixture.app.config.terminal.cursor_shape = sonicterm_cfg::config::CursorShape::Block;
    fixture.app.config.terminal.cursor_blink = false;
    for (request, shape, blink) in
        [(4, "underline", false), (5, "bar", true), (1, "block", true), (0, "block", false)]
    {
        fixture.output(format!("\x1b[{request} q").as_bytes());
        let result = inspect(&mut fixture);
        let cursor = &success(&result)["cursor"];
        assert_eq!(cursor["shape"], shape);
        assert_eq!(cursor["blink"], blink);
    }
}

/// Holding the parser across the call must return a bounded busy answer, not guessed state.
#[test]
fn inspect_parser_busy_withholds_unread_metadata() {
    let mut fixture = Fixture::new();
    fixture.output(b"\x1b]2;busy title\x07");
    let parser = fixture.parser();
    let held = parser.lock();
    let started = std::time::Instant::now();
    let reply = inspect(&mut fixture);
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    let data = success(&reply);
    assert_eq!(data["busy"], true);
    for name in [
        "title",
        "cursor",
        "size",
        "pixels",
        "cell_px",
        "alt_screen",
        "bracketed_paste",
        "mouse_tracking",
        "mouse_format",
        "focus_reporting",
        "kitty_keyboard_flags",
        "synchronized_output",
        "auto_wrap",
    ] {
        assert!(data.get(name).is_none(), "guessed {name}");
    }
    drop(held);
    assert_eq!(success(&inspect(&mut fixture))["title"], "busy title");
}

/// After a row is filled exactly the reported cursor is on its last cell, and inspecting leaves the
/// next character to wrap.
#[test]
fn inspect_reports_the_cell_the_cursor_is_on() {
    let mut fixture = Fixture::new();
    let parser = fixture.parser();
    parser.lock().resize(4, 2);
    fixture.output(b"abcd");
    assert_eq!(success(&inspect(&mut fixture))["cursor"]["col"], 3);
    fixture.output(b"Z");
    assert_eq!(parser.lock().grid().row(1)[0].ch, 'Z');
}
