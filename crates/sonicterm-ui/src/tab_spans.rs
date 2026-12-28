//! Tab title text size.

/// Tab-title font size given the body terminal font size, in logical px.
#[must_use]
pub fn tab_title_font_size(body_font_size: f32) -> f32 {
    body_font_size + 1.0
}

#[cfg(test)]
#[path = "tab_spans_tests.rs"]
mod tab_spans_tests;
