//! `send_mouse`: the schema, the bounded parse of a pane-relative pointer batch and its reply. The
//! host authorizes the batch and delivers it in its own turn.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::{
    jsonrpc::{tool_error, tool_result},
    keys::Modifiers,
    tools_read::pane_id_arg,
    CallScope, LoopCall, LoopReply, McpShared,
};

const MAX_EVENTS: usize = 64;
const MAX_DELTA: i64 = 10;
const MAX_NOTCHES: u64 = 64;

/// A mouse button an agent may press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerButton {
    /// The left button.
    Left,
    /// The right button.
    Right,
    /// The middle button.
    Middle,
}

/// What one pointer step does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerKind {
    /// Press the button.
    Press(PointerButton),
    /// Release the button.
    Release(PointerButton),
    /// Move without a button.
    Move,
    /// Move with the button held.
    Drag(PointerButton),
    /// Turn the wheel by this many signed notches.
    Wheel(i8),
}

/// Zero-based pane coordinates, resolved to a new physical hit at delivery time.
#[derive(Clone, Copy, Debug)]
pub struct PointerStep {
    /// The pane's row.
    pub row: u32,
    /// The pane's column.
    pub col: u32,
    /// The modifiers held during the step.
    pub modifiers: Modifiers,
    /// What the step does.
    pub kind: PointerKind,
}

pub(super) fn schema() -> Value {
    let coordinate = json!({"type":"integer","minimum":0,"maximum":u32::MAX});
    json!({
        "name": "send_mouse",
        "description": "Send zero-based pane coordinates. Press, release and drag need a button. Wheel delta is signed notches, at most 64 absolute notches per batch.",
        "annotations": {"readOnlyHint": false, "destructiveHint": true},
        "inputSchema": {"type": "object", "required": ["pane_id", "events"], "properties": {
            "pane_id": {"type": "string"},
            "events": {"type": "array", "minItems": 1, "maxItems": MAX_EVENTS, "items": {
                "type": "object", "required": ["kind", "row", "col"], "properties": {
                    "kind": {"enum": ["press", "release", "move", "drag", "wheel"]},
                    "button": {"enum": ["left", "right", "middle"]},
                    "row": coordinate, "col": coordinate,
                    "modifiers": {"type": "array", "items": {"enum": ["shift", "ctrl", "alt", "super"]}},
                    "delta": {"type": "integer", "minimum": -MAX_DELTA, "maximum": MAX_DELTA}
                }
            }}
        }},
        "outputSchema": {"type": "object", "properties": {
            "events": {"type": "integer"}, "error": {"type": "string"}, "message": {"type": "string"}
        }}
    })
}

fn parse(args: &Value) -> Option<Vec<PointerStep>> {
    let input =
        args["events"].as_array().filter(|items| (1..=MAX_EVENTS).contains(&items.len()))?;
    let mut total = 0;
    let mut steps = Vec::with_capacity(input.len());
    for item in input {
        let row = u32::try_from(item["row"].as_u64()?).ok()?;
        let col = u32::try_from(item["col"].as_u64()?).ok()?;
        let mut modifiers = Modifiers::default();
        if let Some(names) = item.get("modifiers") {
            // When: names is present, reject any malformed modifier rather than silently dropping it.
            for name in names.as_array()? {
                match name.as_str()? {
                    "shift" => modifiers.shift = true,
                    "ctrl" => modifiers.control = true,
                    "alt" => modifiers.alt = true,
                    "super" => modifiers.super_key = true,
                    _ => {
                        // When: name is unknown, interpreting it as unmodified could send a different command.
                        return None;
                    }
                }
            }
        }
        let button = match item.get("button").map(Value::as_str) {
            Some(Some("left")) => Some(PointerButton::Left),
            Some(Some("right")) => Some(PointerButton::Right),
            Some(Some("middle")) => Some(PointerButton::Middle),
            None => None,
            _ => {
                // When: item supplies an invalid button, do not reinterpret the event as a left click.
                return None;
            }
        };
        let kind = match item["kind"].as_str()? {
            "press" => PointerKind::Press(button?),
            "release" => PointerKind::Release(button?),
            "move" => PointerKind::Move,
            "drag" => PointerKind::Drag(button?),
            "wheel" => {
                // When: the wheel item repeats reports, bound delta before taking its magnitude.
                let delta = item["delta"]
                    .as_i64()
                    .filter(|delta| (-MAX_DELTA..=MAX_DELTA).contains(delta))?;
                total += delta.unsigned_abs();
                if total > MAX_NOTCHES {
                    // When: total exceeds MAX_NOTCHES, even opposite directions must count toward the work bound.
                    return None;
                }
                PointerKind::Wheel(delta as i8)
            }
            _ => {
                // When: item has an unknown kind, reject all steps rather than deliver a valid prefix.
                return None;
            }
        };
        steps.push(PointerStep { row, col, modifiers, kind });
    }
    Some(steps)
}

pub(crate) fn call(shared: &McpShared, args: &Value, scope: &CallScope) -> Value {
    let (Some(pane_id), Some(events)) = (pane_id_arg(args), parse(args)) else {
        // When: pane_id or any step is invalid, never deliver a partial prefix of events.
        return tool_error(
            "invalid_arguments",
            "provide pane_id and 1 to 64 valid pointer events within the wheel limits",
        );
    };
    let count = events.len();
    match shared.ask_until(
        LoopCall::SendMouse { pane_id, events },
        scope,
        Instant::now() + Duration::from_secs(2),
    ) {
        LoopReply::MouseSent => tool_result("Dispatched pointer events", json!({"events":count})),
        LoopReply::Refused(code, message) => tool_error(code, &message),
        _ => tool_error("internal", "unexpected pointer reply"),
    }
}
