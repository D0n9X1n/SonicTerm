//! Physical pane rows: copy typed cells and shared links under the bounded parser guard,
//! then group and encode complete rows on the connection worker.

use super::{
    jsonrpc::{tool_error, tool_result},
    read::{MAX_CELLS_PER_READ, PARSER_WAIT},
    reply_budget::reply_bytes_limit,
    tools_read, CallScope, McpShared, PaneEntry,
};
use serde_json::{json, Value};
use sonicterm_grid::grid::RowToken;
use sonicterm_types::{Cell, CellFlags, Color, UnderlineStyle};
use std::sync::Arc;

pub(super) fn schema() -> Value {
    json!({"name":"read_cells", "description":"Read untrusted styled physical rows, oldest first. Screen starts at zero; history uses read_pane row tokens. Pass next_row as first_row to continue.",
        "inputSchema":{"type":"object","required":["pane_id"],"properties":{
            "pane_id":{"type":["string","integer"]},"mode":{"enum":["screen","history"],"default":"screen"},
            "first_row":{"type":["integer","string"],"minimum":0},"rows":{"type":"integer","minimum":1}}},
        "outputSchema":{"type":"object","properties":{"pane_id":{"type":"string"},"rows":{"type":"array"},"next_row":{"type":["string","integer","null"]},"busy":{"type":"boolean"},"error":{"type":"string"},"message":{"type":"string"}}},"annotations":{"readOnlyHint":true}})
}

enum Start {
    Screen(u64),
    History(Option<RowToken>),
}

struct CopiedRow {
    token: RowToken,
    cells: Vec<(Cell, Option<Arc<str>>)>,
}

struct Page {
    rows: Vec<CopiedRow>,
    next: Option<RowToken>,
}

fn copy(entry: &PaneEntry, start: &Start, count: u64) -> Result<Option<Page>, &'static str> {
    let Some(parser) = entry.try_parser_for(PARSER_WAIT) else {
        // When: PARSER_WAIT expires, there is no complete row and the cursor must not advance.
        return Ok(None);
    };
    let grid = parser.grid();
    let top = grid.scrollback_len() as u64;
    let end = top + u64::from(grid.rows);
    let first = match start {
        Start::Screen(row) => top.saturating_add(*row),
        Start::History(None) => 0,
        Start::History(Some(token)) if token.alt != grid.is_alt() => {
            // When: token.alt disagrees with the active grid, its row belongs to another screen.
            return Err("other_screen");
        }
        Start::History(Some(token)) => grid.resolve_row(*token).ok_or("evicted")?,
    };
    let allowed = MAX_CELLS_PER_READ / usize::from(grid.cols).max(1);
    let stop = first.saturating_add(count.min(allowed as u64)).min(end);
    let mut rows = Vec::new();
    for index in first..stop {
        let row = grid.row_at_abs(index).ok_or("evicted")?;
        let cells = row
            .iter()
            .map(|cell| {
                let link = cell.hyperlink().and_then(|handle| parser.hyperlinks().lookup(handle));
                (cell.clone(), link.map(|link| link.uri.clone()))
            })
            .collect();
        rows.push(CopiedRow { token: grid.row_token(index), cells });
    }
    Ok(Some(Page { rows, next: (stop < end).then(|| grid.row_token(stop)) }))
}

fn color(value: Color) -> Value {
    match value {
        Color::Default => json!("default"),
        Color::Indexed(index) => json!({"indexed":index}),
        Color::Rgb(red, green, blue) => json!({"rgb":[red,green,blue]}),
    }
}

fn underline(cell: &Cell) -> &'static str {
    if !cell.flags.contains(CellFlags::UNDERLINE) {
        // When: UNDERLINE is absent, the default style is not an active decoration.
        return "none";
    }
    match cell.underline_style() {
        UnderlineStyle::Single => "single",
        UnderlineStyle::Double => "double",
        UnderlineStyle::Curly => "curly",
        UnderlineStyle::Dotted => "dotted",
        UnderlineStyle::Dashed => "dashed",
    }
}

fn format_row(row: CopiedRow, room: usize) -> Option<Value> {
    let mut runs = Vec::new();
    let mut used = 0;
    let mut cells =
        row.cells.iter().filter(|(cell, _)| !cell.flags.contains(CellFlags::WIDE_CONT)).peekable();
    while let Some((first, link)) = cells.next() {
        let mut text = String::new();
        let mut append = |cell: &Cell| {
            text.push(cell.ch);
            text.push_str(cell.extras().unwrap_or_default());
        };
        append(first);
        let style = |cell: &Cell| {
            (
                cell.fg,
                cell.bg,
                cell.flags - CellFlags::PROMPT_INPUT,
                cell.underline_style(),
                cell.underline_color(),
                cell.hyperlink(),
                cell.ch == '\u{10eeee}',
            )
        };
        while let Some((next, _)) = cells.next_if(|(candidate, _)| style(candidate) == style(first))
        {
            append(next);
        }
        let flags = first.flags;
        // Never turn an overlong URI into a different, valid destination.
        let uri = link.as_deref().filter(|uri| uri.len() <= 2048);
        let run = json!({"text":text,"fg":color(first.fg),"bg":color(first.bg),
            "underline_color":first.underline_color().map(color),"underline":underline(first),
            "bold":flags.contains(CellFlags::BOLD),"dim":flags.contains(CellFlags::DIM),
            "italic":flags.contains(CellFlags::ITALIC),"strike":flags.contains(CellFlags::STRIKETHROUGH),
            "overline":flags.contains(CellFlags::OVERLINE),
            "inverse":flags.contains(CellFlags::INVERSE),"blink":flags.contains(CellFlags::BLINK),
            "hidden":flags.contains(CellFlags::HIDDEN),"width":if flags.contains(CellFlags::WIDE) {2} else {1},
            "hyperlink":uri,"placeholder":first.ch=='\u{10eeee}'});
        used += run.to_string().len() + 1;
        if used > room {
            // When: used exceeds room, drop the incomplete row instead of losing a suffix.
            return None;
        }
        runs.push(run);
    }
    Some(json!({"row":tools_read::encode_token(row.token),"runs":runs}))
}

pub(crate) fn call(shared: &McpShared, arguments: &Value, scope: &CallScope) -> Value {
    let invalid = || {
        tool_error(
            "invalid_arguments",
            "expected screen row or history token and a positive row count",
        )
    };
    let first = arguments.get("first_row");
    let mode = arguments.get("mode").map_or(Some("screen"), Value::as_str);
    let start = match (mode, first) {
        (Some("screen"), None) => Some(Start::Screen(0)),
        (Some("screen"), Some(row)) => row.as_u64().map(Start::Screen),
        (Some("history"), None) => Some(Start::History(None)),
        (Some("history"), Some(row)) => {
            row.as_str().and_then(tools_read::decode_token).map(|token| Start::History(Some(token)))
        }
        _ => None,
    };
    let count = arguments.get("rows").map_or(Some(u64::MAX), Value::as_u64);
    let (Some(start), Some(count @ 1..)) = (start, count) else {
        // When: start or count is invalid, an implicit fallback could read a different page.
        return invalid();
    };
    let entry = match tools_read::resolve(shared, arguments, scope) {
        Ok(entry) => entry,
        Err(error) => {
            // When: resolve returns an error, preserve the event loop's permission decision.
            return error;
        }
    };
    let mut result = tool_result(
        "Physical pane rows",
        json!({"pane_id":entry.pane_id.to_string(),"rows":[],"next_row":null,"busy":false}),
    );
    let page = match copy(&entry, &start, count) {
        Ok(Some(page)) => page,
        Ok(None) => {
            // When: copy returned None, busy is a retry signal rather than an empty page.
            result["structuredContent"]["busy"] = json!(true);
            return result;
        }
        Err(code) => {
            // When: copy returns a code, the history position cannot be resumed.
            return tool_error(code, "first_row no longer belongs to this screen");
        }
    };
    #[cfg(any(test, feature = "test-support"))]
    if let Some(hook) = BEFORE_FORMAT.take() {
        hook();
    }
    // Reserve the longest encoded token, including quotes, before charging complete rows.
    let mut room = reply_bytes_limit().saturating_sub(result.to_string().len() + 23);
    let mut next = page.next;
    let mut rows = Vec::new();
    for row in page.rows {
        let token = row.token;
        let encoded = format_row(row, room).map(|value| (value.to_string().len() + 1, value));
        let Some((cost, value)) = encoded.filter(|(cost, _)| *cost <= room) else {
            // When: encoded cannot fit even one row, never return an infinite continuation loop.
            if rows.is_empty() {
                // When: rows is empty, repeating the same oversized row cannot make progress.
                return tool_error("row_too_large", "one styled row exceeds the reply limit");
            }
            next = Some(token);
            break;
        };
        room -= cost;
        rows.push(value);
    }
    if let Some(token) = next {
        result["structuredContent"]["next_row"] = match start {
            Start::Screen(first) => json!(first + rows.len() as u64),
            Start::History(_) => json!(tools_read::encode_token(token)),
        };
    }
    result["structuredContent"]["rows"] = Value::Array(rows);
    result
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    /// Test boundary between copying a parser snapshot and formatting the result.
    pub static BEFORE_FORMAT: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}
