//! Wire, PNG and bounded worker contracts for the screenshot read.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD;
use serde_json::json;
use sonicterm_cfg::config::{McpControl, McpRead};

use super::*;
use crate::server::Caller;
use crate::{jsonrpc, tools_read, LoopCall, LoopReply, LoopRequest};

const BASE64_LIMIT: usize = 560 * 1024;

/// A frame of one color, RGBA (236, 34, 12, 255), as the renderer delivers it.
fn solid(width: u32, height: u32) -> Pixels {
    Pixels { width, height, bgra: [12, 34, 236, 255].repeat((width * height) as usize) }
}

// Seeded high-entropy pixels make the byte limit, not a compressor-specific byte count,
// determine whether a downscale is required.
fn noise(side: u32) -> Pixels {
    let mut pixels = solid(side, side);
    let mut seed = 0x5354_1234_u32;
    for byte in &mut pixels.bgra {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        *byte = seed as u8;
    }
    pixels
}

fn png(reply: &Value, dimensions: (u32, u32)) -> image::RgbaImage {
    assert_eq!(reply["isError"], false);
    let items = reply["content"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let item = items.iter().find(|item| item["type"] == "image").expect("one image");
    assert_eq!(item["mimeType"], "image/png");
    let data = item["data"].as_str().unwrap();
    assert!(data.len() <= BASE64_LIMIT);
    let summary =
        items.iter().find(|item| item["type"] == "text").unwrap()["text"].as_str().unwrap();
    assert!(summary.len() < 256);
    for size in [dimensions.0, dimensions.1] {
        assert!(summary.contains(&size.to_string()), "{summary}");
    }
    assert_eq!(reply["structuredContent"]["width"], dimensions.0);
    assert_eq!(reply["structuredContent"]["height"], dimensions.1);
    let wire =
        jsonrpc::response(&json!("x".repeat(jsonrpc::MAX_REQUEST_ID_BYTES - 2)), reply.clone());
    assert!(wire.len() < 768 * 1024);
    assert!(!reply["structuredContent"].to_string().contains(data));
    assert_eq!(wire.matches(data).count(), 1, "no second binary in structuredContent");
    let bytes = STANDARD.decode(data).expect("standard base64");
    let image =
        image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).unwrap().into_rgba8();
    assert_eq!(image.dimensions(), dimensions);
    image
}

// Echo real loop message types on the test thread. The reader of those pixels is a
// different thread, as on a connection; no event-loop thread encodes an image.
fn worker_reply(
    arguments: Value,
    answer: impl FnOnce(&McpShared, &LoopRequest) -> LoopReply,
) -> Value {
    let shared = McpShared::new(McpControl::Off, None);
    let scope = CallScope::admit(&shared, &Arc::new(AtomicBool::new(false)));
    let (events, wake) = mpsc::sync_channel(1);
    shared.set_event_sink(Box::new(move |event| events.try_send(event).is_ok()));
    let worker_shared = Arc::clone(&shared);
    let started = Instant::now();
    let worker = std::thread::spawn(move || {
        let params = json!({"name":"screenshot", "arguments":arguments});
        tools_read::call(&worker_shared, &Caller::default(), &params, &scope)
    });
    let guard = started + Duration::from_secs(5);
    while !worker.is_finished() {
        if wake.recv_timeout(Duration::from_millis(5)).is_ok() {
            let mut requests = shared.take_requests();
            assert_eq!(requests.len(), 1);
            let request = requests.pop().unwrap();
            let delivered = answer(&shared, &request);
            if let LoopReply::Screenshot(pixels) = &delivered {
                // A successful loop reply carries tight pixels, not a pre-encoded image.
                assert_eq!(pixels.bgra.len(), (pixels.width * pixels.height * 4) as usize);
            }
            let _ = request.reply.try_send(delivered);
            let result = worker.join().unwrap();
            assert!(request.deadline > started);
            assert!(
                request.deadline <= Instant::now() + Duration::from_secs(2),
                "not the generic loop timeout"
            );
            return result;
        }
        assert!(Instant::now() < guard, "worker did not enqueue or finish");
    }
    worker.join().unwrap()
}

// Bad selectors and non-integral or out-of-range limits must not enqueue a capture.
#[test]
fn screenshot_spec_invalid_arguments_are_rejected_before_loop_work() {
    let shared = McpShared::new(McpControl::Off, None);
    let scope = CallScope::admit(&shared, &Arc::new(AtomicBool::new(false)));
    for arguments in [
        json!({}),
        json!({"pane_id":"7","window_index":0}),
        json!({"pane_id":"bad"}),
        json!({"window_index":-1}),
        json!({"window_index":0.5}),
        json!({"window_index":"0"}),
        json!({"pane_id":"7","max_side":255}),
        json!({"pane_id":"7","max_side":4097}),
        json!({"window_index":0,"max_side":256.5}),
        json!({"window_index":0,"max_side":null}),
        json!({"window_index":0,"max_side":4294967552_u64}),
    ] {
        let result = call(&shared, &arguments, &scope);
        assert_eq!(result["structuredContent"]["error"], "invalid_arguments", "{arguments}");
        assert!(shared.take_requests().is_empty());
    }
}

// The worker honors the default, both endpoints and both target kinds without upscaling.
#[test]
fn screenshot_spec_worker_returns_one_png_and_text_at_the_requested_size() {
    for (args, expected, size) in [
        (json!({"pane_id":"7"}), Target::Pane(7), (1600, 16)),
        (json!({"window_index":0,"max_side":256}), Target::Window(0), (256, 3)),
        (json!({"pane_id":7,"max_side":4096}), Target::Pane(7), (3200, 32)),
    ] {
        let reply = worker_reply(args, |_, request| {
            assert!(matches!(request.call, LoopCall::Screenshot { target } if target == expected));
            LoopReply::Screenshot(solid(3200, 32))
        });
        let image = png(&reply, size);
        assert_eq!(image.get_pixel(0, 0).0, [236, 34, 12, 255]);
    }
}

// A tall frame shrinks proportionally; a tiny capture retains all four channels exactly.
#[test]
fn screenshot_spec_downscales_portrait_and_preserves_small_rgba() {
    let _ = png(&encode(solid(256, 512), 256, BASE64_LIMIT), (128, 256));
    let bgra = vec![251, 7, 3, 13, 60, 40, 20, 255];
    let result = encode(Pixels { width: 2, height: 1, bgra }, 1600, BASE64_LIMIT);
    assert_eq!(png(&result, (2, 1)).into_raw(), [3, 7, 251, 13, 20, 40, 60, 255]);
}

// A noisy 640 square cannot fit at native size. Halving once fits; the byte bound is
// applied to base64, not the raw PNG. The last trial clamps to 256 rather than 160.
#[test]
fn screenshot_spec_base64_budget_halves_to_fit_and_never_below_floor() {
    let _ = png(&encode(noise(640), 1600, BASE64_LIMIT), (320, 320));
    // A raw 320-square PNG fits this smaller limit, but its base64 does not.
    let _ = png(&encode(noise(320), 1600, 440 * 1024), (256, 256));
    let refusal = encode(noise(320), 1600, 128);
    assert_eq!(refusal["structuredContent"]["error"], "too_large");
    assert!(refusal["content"].as_array().unwrap().iter().all(|item| item["type"] != "image"));
}

// A screenshot refused by the window must remain a tool error with its original reason.
#[test]
fn screenshot_spec_worker_preserves_capture_refusals() {
    for code in ["busy", "not_visible", "unavailable", "out_of_scope", "pane_gone", "too_large"] {
        let reply = worker_reply(json!({"window_index":0}), |_, _| {
            LoopReply::Refused(code, "fixture".into())
        });
        assert_eq!(reply["isError"], true);
        assert_eq!(reply["structuredContent"]["error"], code);
    }
}

// A completed read must not cross a scope downgrade, disconnect or stop, even when the loop
// already owns the pixels and hands them to the worker instead of a refusal.
#[test]
fn screenshot_spec_revocation_suppresses_in_flight_pixels() {
    for reason in ["read", "closed", "stopped"] {
        let result = worker_reply(json!({"pane_id":"7"}), |shared, request| {
            match reason {
                "read" => shared.set_read(McpRead::Agent),
                "closed" => request.closed.store(true, Ordering::Release),
                _ => shared.stop(),
            }
            LoopReply::Screenshot(solid(2, 2))
        });
        assert_eq!(result["structuredContent"]["error"], "revoked", "{reason}");
        assert!(!result.to_string().contains("image/png"));
    }
}

// Keep the inbox and its reply sender alive but never service the loop. A short injected
// deadline distinguishes the capture's own timeout from the generic revoked request path.
#[test]
fn screenshot_spec_worker_deadline_without_a_loop_reply_is_unavailable() {
    let shared = McpShared::new(McpControl::Off, None);
    let scope = CallScope::admit(&shared, &Arc::new(AtomicBool::new(false)));
    let worker_shared = Arc::clone(&shared);
    let (sent, result) = mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        WAIT_OVERRIDE.set(Some(Duration::from_millis(30)));
        let reply = call(&worker_shared, &json!({"window_index":0}), &scope);
        let _ = sent.send(reply);
    });
    let reply = result.recv_timeout(Duration::from_secs(1));
    let pending = shared.take_requests();
    shared.stop();
    drop(pending);
    worker.join().unwrap();
    let reply = reply.expect("the connection worker must enforce the capture deadline itself");
    assert_eq!(reply["structuredContent"]["error"], "unavailable");
    assert_eq!(reply["isError"], true);
}
