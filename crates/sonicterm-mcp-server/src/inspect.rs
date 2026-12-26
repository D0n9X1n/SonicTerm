//! Worker-only inspection of a live parser and a separate nonblocking media snapshot.

use crate::{
    jsonrpc::{tool_error, tool_result},
    read::PARSER_WAIT,
    reply_budget::reply_bytes_limit,
    tools_read, CallScope, LoopCall, LoopReply, McpShared, PaneEntry,
};
use serde_json::{json, Value};
use sonicterm_types::CursorRequestShape;
use sonicterm_vt::vt::{MouseFormat, MouseTracking};
use std::sync::Arc;

pub(super) fn schema() -> Value {
    json!({"name":"inspect_pane", "description":"Inspect the target pane's cursor, geometry, modes and image metadata. Program titles are untrusted. Retry a busy parser or busy image store.",
        "inputSchema":{"type":"object","required":["pane_id"],"properties":{"pane_id":{"type":["string","integer"]}}},
        "outputSchema":{"type":"object","properties":{"pane_id":{"type":"string"},"cursor":{"type":"object"},"size":{"type":"object"},"pixels":{"type":["object","null"]},"cell_px":{"type":["object","null"]},"title":{"type":["string","null"]},"images":{"type":"array"},"images_busy":{"type":"boolean"},"busy":{"type":"boolean"},"truncated":{"type":"boolean"},"error":{"type":"string"},"message":{"type":"string"}}},"annotations":{"readOnlyHint":true}})
}

/// How a kitty graphics image is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageShow {
    /// Stored and not drawn.
    Upload,
    /// Drawn at its anchor in a box of `cols` x `rows` cells; 0 leaves the side to the pixels.
    Anchored {
        /// Box width in cells.
        cols: u32,
        /// Box height in cells.
        rows: u32,
    },
    /// Drawn through placeholder cells in a box of `cols` x `rows` cells; 0 leaves the side to the
    /// pixels.
    Virtual {
        /// Box width in cells.
        cols: u32,
        /// Box height in cells.
        rows: u32,
    },
}

/// A kitty graphics image's client ids, size and crop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KittyImage {
    /// The client's image id.
    pub image_id: u32,
    /// The client's image number, or 0 when it gave none.
    pub image_number: u32,
    /// The placement id.
    pub placement_id: u32,
    /// How the image is shown.
    pub show: ImageShow,
    /// The transmitted size in pixels.
    pub source_px: (u32, u32),
    /// The crop as left, top, width and height in transmitted pixels.
    pub source_rect: [u32; 4],
}

/// One inline image's metadata, without its pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageInfo {
    /// The grid row its top-left corner is anchored to.
    pub row: u16,
    /// The grid column its top-left corner is anchored to.
    pub col: u16,
    /// Its retained width in pixels.
    pub width: u32,
    /// Its retained height in pixels.
    pub height: u32,
    /// Its kitty identity; `None` for every other protocol.
    pub kitty: Option<KittyImage>,
}

/// A pane's inline images as an inspection reads them, on a connection thread.
pub trait ImageSource: Send + Sync {
    /// Every image in store order, or `None` while another thread holds the store. Never waits.
    fn try_images(&self) -> Option<Vec<ImageInfo>>;
}

/// Only handles and configured cursor defaults cross the event loop.
pub struct Target {
    /// The pane's shared handles.
    pub entry: PaneEntry,
    /// The pane's image store.
    pub images: Arc<dyn ImageSource>,
    /// The configured cursor shape, for a pane whose program set none.
    pub shape: &'static str,
    /// Whether the configured cursor blinks.
    pub blink: bool,
}

fn image_metadata(image: &ImageInfo) -> Value {
    let mut value = json!({"row":image.row,"col":image.col});
    if let Some(tag) = image.kitty {
        value["protocol"] = json!("kitty");
        value["image_id"] = json!(tag.image_id);
        value["placement_id"] = json!(tag.placement_id);
        value["source_px"] = json!({"width":tag.source_px.0,"height":tag.source_px.1});
        // An image transmitted with `I=` reports the client's number beside its id.
        if tag.image_number != 0 {
            value["image_number"] = json!(tag.image_number);
        }
        // Only an anchored placement draws with its source rectangle, so only it reports a crop;
        // virtual placements slice the whole image and uploads are not drawn.
        let [left, top, width, height] = tag.source_rect;
        let anchored = matches!(tag.show, ImageShow::Anchored { .. });
        if anchored && [left, top, width, height] != [0, 0, tag.source_px.0, tag.source_px.1] {
            value["crop"] = json!({"x":left,"y":top,"width":width,"height":height});
        }
        match tag.show {
            ImageShow::Upload => value["upload"] = json!(true),
            ImageShow::Virtual { cols, rows } | ImageShow::Anchored { cols, rows } => {
                value["cells"] = json!({"cols":cols,"rows":rows});
                value["virtual"] = json!(matches!(tag.show, ImageShow::Virtual { .. }));
            }
        }
    } else {
        // When: kitty is absent, the store has only a renderer id, retained size and anchor.
        value["protocol"] = json!("other");
        value["virtual"] = json!(false);
        value["source_px"] = json!({"width":image.width,"height":image.height});
    }
    value
}

pub(crate) fn call(shared: &McpShared, arguments: &Value, scope: &CallScope) -> Value {
    let Some(pane_id) = tools_read::pane_id_arg(arguments) else {
        // When: pane_id_arg fails, do not substitute an implicit active pane.
        return tool_error("invalid_arguments", "pane_id is required");
    };
    let target = match shared.ask(LoopCall::Inspect { pane_id }, scope) {
        LoopReply::Inspection(target) => target,
        LoopReply::Refused(code, message) => {
            // When: Refused carries the authority check, return its code without accessing the pane.
            return tool_error(code, &message);
        }
        _ => {
            // When: ask returns another kind of reply, there are no valid inspection handles.
            return tool_error("internal", "unexpected inspection reply");
        }
    };
    let Some(parser) = target.entry.try_parser_for(PARSER_WAIT) else {
        // When: the bounded parser probe misses, defaults would misrepresent the pane.
        return tool_result("Parser busy", json!({"pane_id":pane_id.to_string(),"busy":true}));
    };
    let grid = parser.grid();
    let (cols, rows, cursor_row, alt, wrap) =
        (grid.cols, grid.rows, grid.cursor.row, grid.is_alt(), grid.autowrap());
    let cursor_col = grid.physical_cursor_col();
    let request = parser.cursor_request();
    let visible = parser.cursor_visible();
    let cell_px = parser.cell_pixel_size();
    let tracking = parser.mouse_tracking();
    let format = parser.mouse_format();
    let focus = parser.focus_reporting_enabled();
    let paste = parser.bracketed_paste_enabled();
    let flags = parser.kitty_keyboard_flags();
    let sync = parser.synchronized_output().set;
    let title = parser.title().map(str::to_owned);
    drop(parser);
    #[cfg(any(test, feature = "test-support"))]
    if let Some(hook) = BEFORE_FORMAT.take() {
        hook();
    }
    let shape = request.map_or(target.shape, |request| match request.shape {
        CursorRequestShape::Bar => "bar",
        CursorRequestShape::Block => "block",
        CursorRequestShape::Underline => "underline",
    });
    let blink = request.map_or(target.blink, |request| !request.steady);
    let tracking = match tracking {
        MouseTracking::Off => "off",
        MouseTracking::AnyMotion => "any_motion",
        MouseTracking::ButtonMotion => "button_motion",
        MouseTracking::Button => "button",
    };
    let format = match format {
        MouseFormat::Sgr => "sgr",
        MouseFormat::SgrPixels => "sgr_pixels",
        MouseFormat::X10 => "x10",
        MouseFormat::Utf8 => "utf8",
        MouseFormat::Urxvt => "urxvt",
    };
    let images = target.images.try_images();
    let mut result = tool_result(
        "Pane inspection",
        json!({
            "pane_id":pane_id.to_string(),"busy":false,"title":title,"size":{"cols":cols,"rows":rows},
            "cell_px":cell_px.map(|(width,height)|json!({"width":width,"height":height})),
            "pixels":cell_px.map(|(width,height)|json!({"width":u64::from(width)*u64::from(cols),"height":u64::from(height)*u64::from(rows)})),
            "cursor":{"row":cursor_row,"col":cursor_col,"visible":visible,"shape":shape,"blink":blink},
            "mouse_tracking":tracking,"mouse_format":format,"alt_screen":alt,"auto_wrap":wrap,"focus_reporting":focus,"bracketed_paste":paste,
            "kitty_keyboard_flags":flags,"synchronized_output":sync,"images_busy":images.is_none(),"images":[],"truncated":false
        }),
    );
    let limit = reply_bytes_limit();
    if result.to_string().len() > limit {
        // If an escaped title exhausts the limit, omit it rather than returning a partial string.
        result["structuredContent"]["title"] = Value::Null;
        result["structuredContent"]["truncated"] = json!(true);
    }
    let mut room = limit.saturating_sub(result.to_string().len());
    let mut records = Vec::new();
    if let Some(images) = images {
        // When: images is available, keep only complete metadata records that fit the wire budget.
        for image in images.iter() {
            let record = image_metadata(image);
            let cost = record.to_string().len() + 1;
            if cost > room {
                // When: cost exceeds room, leave out this placement and all following records.
                result["structuredContent"]["truncated"] = json!(true);
                break;
            }
            room -= cost;
            records.push(record);
        }
    }
    result["structuredContent"]["images"] = Value::Array(records);
    result
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    /// Test boundary between copying a parser snapshot and formatting the result.
    pub static BEFORE_FORMAT: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}
