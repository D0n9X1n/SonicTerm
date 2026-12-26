//! Pins how `wait_for` chooses its source.

use super::*;

/// An unknown `source` is refused, and `"screen"` or none selects the row scan.
#[test]
fn the_source_argument_is_checked() {
    assert!(!wants_stream(&serde_json::json!({})).unwrap());
    assert!(!wants_stream(&serde_json::json!({ "source": "screen" })).unwrap());
    assert!(wants_stream(&serde_json::json!({ "source": "stream" })).unwrap());
    assert!(wants_stream(&serde_json::json!({ "source": "log" })).is_err());
}
