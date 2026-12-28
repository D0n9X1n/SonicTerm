//! Physical row paging and exact display-cell attributes on a workerless pane.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};
use sonicterm_mcp_server::test_support::cells::{call, BEFORE_FORMAT};

use crate::app::mcp::io_tap::fixture::{check_access, check_revocation, refused, success, Fixture};

fn page(first: u64, rows: u64) -> Value {
    json!({"mode":"screen", "first_row":first, "rows":rows})
}

fn read(fixture: &mut Fixture, mut args: Value) -> Value {
    args["pane_id"] = json!(fixture.pane);
    fixture.invoke(call, args)
}

fn runs(result: &Value, index: usize) -> &[Value] {
    success(result)["rows"][index]["runs"].as_array().expect("row runs")
}

fn text(result: &Value, index: usize) -> String {
    runs(result, index).iter().map(|run| run["text"].as_str().unwrap()).collect()
}

/// Reads use read scope, enforce per-session ownership and exclude both report roles.
#[test]
fn cells_scope_and_isolation() {
    check_access(call, page(0, 1));
}

/// An admitted request waiting for its pane may be revoked by reload or disconnect.
#[test]
fn cells_revocation_and_drain() {
    check_revocation(call, page(0, 1));
}

/// A physical run groups identical styles, preserves independent colors and splits on reset.
#[test]
fn cells_preserve_all_sgr_fields_and_reset_boundaries() {
    let mut fixture = Fixture::new();
    fixture.output(b"\x1b[1;2;3;4:3;5;7;8;9;53;38:2::1:2:3;48:5:101;58:2::5:6:7mAB\x1b[0mC");
    let reply = read(&mut fixture, page(0, 1));
    let row = runs(&reply, 0);
    assert_eq!(row[0]["text"], "AB");
    assert_eq!(row[0]["fg"], json!({"rgb":[1,2,3]}));
    assert_eq!(row[0]["bg"], json!({"indexed":101}));
    assert_eq!(row[0]["underline_color"], json!({"rgb":[5,6,7]}));
    assert_eq!(row[0]["underline"], "curly");
    for field in ["bold", "dim", "italic", "strike", "overline", "inverse", "blink", "hidden"] {
        assert_eq!(row[0][field], true, "{field}");
        assert_eq!(row[1][field], false, "reset {field}");
    }
    assert_eq!(row[1]["underline"], "none");
    assert!(row[1]["text"].as_str().unwrap().starts_with('C'));
    assert!(row[1]["underline_color"].is_null());
    assert_eq!(row[1]["fg"], "default");
    assert_eq!(row[1]["bg"], "default");
    assert_ne!(row[0]["fg"], row[1]["fg"]);
    assert_ne!(row[0]["bg"], row[1]["bg"]);
}

/// Width represents cell occupancy; a continuation is not a second glyph. Preserve combining
/// marks and split placeholders from adjacent ordinary text even when their colors match.
#[test]
fn cells_keep_wide_combining_linked_and_placeholder_text() {
    let mut fixture = Fixture::new();
    fixture.output(
        "\x1b]8;;https://example.invalid/a\x1b\\漢\x1b]8;;\x1b\\e\u{301}\u{10eeee}\u{305}Z"
            .as_bytes(),
    );
    let reply = read(&mut fixture, page(0, 1));
    let row = runs(&reply, 0);
    assert_eq!(row[0]["text"], "漢");
    assert_eq!(row[0]["width"], 2);
    assert_eq!(row[0]["hyperlink"], "https://example.invalid/a");
    assert!(row[1]["hyperlink"].is_null());
    assert_eq!(row[1]["text"], "e\u{301}");
    assert_eq!(row[1]["width"], 1);
    assert_eq!(row[1]["placeholder"], false);
    assert_eq!(row[2]["text"], "\u{10eeee}\u{305}");
    assert_eq!(row[2]["placeholder"], true);
    assert_eq!(row[3]["placeholder"], false);
    assert!(text(&reply, 0).starts_with("漢e\u{301}\u{10eeee}\u{305}Z"));
}

/// Bound each link separately; a large but valid URI must not displace surrounding cell text.
#[test]
fn cells_bound_hyperlink_text_on_a_character_boundary() {
    let mut fixture = Fixture::new();
    let uri = format!("https://example.invalid/{}", "界".repeat(1600));
    fixture.output(format!("\x1b]8;;{uri}\x1b\\X\x1b]8;;\x1b\\Y").as_bytes());
    let reply = read(&mut fixture, page(0, 1));
    let link = &runs(&reply, 0)[0]["hyperlink"];
    if let Some(prefix) = link.as_str() {
        assert!(prefix.len() <= 2048 && uri.starts_with(prefix));
    } else {
        assert!(link.is_null());
    }
    assert!(text(&reply, 0).starts_with("XY"));
}

/// Screen row zero starts at the live top; history tokens identify retained rows across scrolling.
#[test]
fn cells_page_screen_and_history_without_crossing_screens() {
    let mut fixture = Fixture::new();
    let parser = fixture.parser();
    parser.lock().resize(12, 3);
    parser.lock().grid_mut().set_scrollback_limit(8);
    fixture.output(b"\x1b[2J\x1b[Hfirst\r\nsecond\r\nthird\r\nfourth");
    let screen = read(&mut fixture, page(1, 2));
    assert_eq!(text(&screen, 0).trim_end(), "third");
    assert_eq!(text(&screen, 1).trim_end(), "fourth");
    assert!(success(&screen)["next_row"].is_null());
    let token = sonicterm_mcp_server::test_support::tools_read::encode_token(
        parser.lock().grid().row_token(0),
    );
    let history = json!({"mode":"history","first_row":token,"rows":1});
    let first = read(&mut fixture, history.clone());
    assert_eq!(text(&first, 0).trim_end(), "first");
    let next = success(&first)["next_row"].as_str().expect("history continuation");
    fixture.output(b"\r\nfifth");
    let second = read(&mut fixture, json!({"mode":"history","first_row":next,"rows":1}));
    assert_eq!(text(&second, 0).trim_end(), "second");
    fixture.output(b"\x1b[?1049h");
    refused(&read(&mut fixture, history.clone()), "other_screen");
    fixture.output(b"\x1b[?1049l");
    for _ in 0..15 {
        fixture.output(b"\r\nx");
    }
    refused(&read(&mut fixture, history), "evicted");
}

/// A large uniform grid hits the physical-cell limit before the serialized byte limit.
#[test]
fn cells_budget_counts_columns_not_style_runs_and_resumes_at_first_unread_row() {
    let mut fixture = Fixture::new();
    fixture.parser().lock().resize(256, 130);
    fixture.output(b"\x1b[128;1Hlast\x1b[129;1Hnext\x1b[130;1Hend");
    let first = read(&mut fixture, page(0, 130));
    let data = success(&first);
    assert_eq!(data["rows"].as_array().unwrap().len(), 128);
    assert_eq!(data["next_row"], 128);
    assert_eq!(text(&first, 127).trim_end(), "last");
    let rest = read(&mut fixture, page(128, 2));
    assert_eq!(text(&rest, 0).trim_end(), "next");
    assert_eq!(text(&rest, 1).trim_end(), "end");
    assert!(success(&rest)["next_row"].is_null());
}

/// Alternating styles and JSON escapes force a byte cutoff independently of the cell cutoff.
/// Each next page starts on an intact row, with neither duplicates nor omissions.
#[test]
fn cells_serialized_limit_preserves_complete_rows() {
    let mut fixture = Fixture::new();
    fixture.parser().lock().resize(96, 120);
    let mut expected = Vec::new();
    for index in 0..120 {
        let row = format!("{index:03}{}", "\"\\".repeat(40));
        let styled =
            format!("\x1b[{};1H{index:03}{}", index + 1, "\x1b[31m\"\x1b[32m\\".repeat(40));
        fixture.output(styled.as_bytes());
        expected.push(row);
    }
    let mut first = 0;
    let mut seen = Vec::new();
    for _ in 0..120 {
        let reply = read(&mut fixture, page(first, 120));
        let data = success(&reply);
        let count = data["rows"].as_array().unwrap().len();
        assert!(count > 0 && count < 120);
        seen.extend((0..count).map(|index| text(&reply, index).trim_end().to_owned()));
        if data["next_row"].is_null() {
            break;
        }
        first = data["next_row"].as_u64().unwrap();
        assert_eq!(first as usize, seen.len());
    }
    assert_eq!(seen, expected);
}

/// Formatting must operate on an owned copy. Mutating the grid at the formatting boundary
/// both proves the guard has dropped and detects a second parser read during encoding.
#[test]
fn cells_release_the_parser_before_style_and_json_work() {
    let mut fixture = Fixture::new();
    fixture.output(b"before");
    let parser = fixture.parser();
    let observed = Arc::new(AtomicBool::new(false));
    let reached = observed.clone();
    let args = json!({"pane_id":fixture.pane,"first_row":0,"rows":1});
    let reply = fixture.scoped(call, args, fixture.scope(), None, move || {
        BEFORE_FORMAT.set(Some(Box::new(move || {
            let mut guard = parser.try_lock().expect("formatting under the parser lock");
            guard.advance(b"\rafter!");
            reached.store(true, Ordering::SeqCst);
        })));
    });
    assert!(observed.load(Ordering::SeqCst), "format boundary not reached");
    assert_eq!(text(&reply, 0).trim_end(), "before");
}

/// A busy parser returns bounded retry information without emitting any copied rows.
#[test]
fn cells_busy_parser_is_not_an_empty_successful_page() {
    let mut fixture = Fixture::new();
    let parser = fixture.parser();
    let _guard = parser.lock();
    let reply = read(&mut fixture, page(0, 1));
    let data = success(&reply);
    assert_eq!(data["busy"], true);
    assert_eq!(data["rows"], json!([]));
}

/// Invalid coordinates, modes and token syntax must not silently fall back to the active screen.
#[test]
fn cells_validate_row_selection() {
    let mut fixture = Fixture::new();
    for arguments in [
        page(0, 0),
        json!({"first_row":-1,"rows":1}),
        json!({"mode":"tail","rows":1}),
        json!({"mode":"history","first_row":"bad","rows":1}),
    ] {
        refused(&read(&mut fixture, arguments), "invalid_arguments");
    }
}

/// Revoke after lookup and copying. Only the standard refusal may cross the worker boundary.
#[test]
fn cells_revoked_while_formatting_never_returns_the_snapshot() {
    let mut fixture = Fixture::new();
    fixture.output(b"PRIVATE-PANE!");
    let shared = fixture.shared.clone();
    let params = json!({"name":"read_cells","arguments":{"pane_id":fixture.pane,"mode":"screen","first_row":0,"rows":1}});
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

/// SGR underline variants must split runs, even with the same default colors throughout.
#[test]
fn cells_preserve_each_underline_and_default_colors() {
    let mut fixture = Fixture::new();
    fixture.output(b"\x1b[4:1mA\x1b[4:2mB\x1b[4:3mC\x1b[4:4mD\x1b[4:5mE\x1b[24mF");
    let reply = read(&mut fixture, page(0, 1));
    let row = runs(&reply, 0);
    assert_eq!(row.len(), 6);
    for (run, kind) in row.iter().zip(["single", "double", "curly", "dotted", "dashed", "none"]) {
        assert_eq!(run["underline"], kind);
        assert_eq!(run["fg"], "default");
        assert_eq!(run["bg"], "default");
        assert_eq!(run.get("underline_color"), Some(&Value::Null));
    }
}

/// With no continuation token history starts at the oldest retained physical row, not screen zero.
#[test]
fn cells_history_starts_at_oldest_when_first_row_is_missing() {
    let mut fixture = Fixture::new();
    fixture.parser().lock().grid_mut().set_scrollback_limit(3);
    for index in 0..30 {
        fixture.output(format!("line-{index}\r\n").as_bytes());
    }
    let reply = read(&mut fixture, json!({"mode":"history", "rows":2}));
    assert_eq!(text(&reply, 0).trim_end(), "line-4");
    assert_eq!(text(&reply, 1).trim_end(), "line-5");
    assert_eq!(success(&reply)["next_row"], "p6");
}
