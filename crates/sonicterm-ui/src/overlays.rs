//! Pure layout helpers for the three state-only overlays drawn over the
//! terminal grid:
//!
//! 1. Command palette — centered modal with a query field and a filtered,
//!    grouped list. State lives in
//!    [`crate::command_palette::CommandPalette`]; its layout is in `overlays_palette.rs`.
//! 2. Search bar — bottom-right single-line status with `N/M` match
//!    counter. State lives in [`crate::search::SearchState`] (one per
//!    tab).
//! 3. IME preedit — below the cursor, with an underline. State lives in
//!    [`crate::ime::ImeState`].
//!
//! No GPU types here — these helpers compute coordinates from a viewport
//! size + the state and return rectangles + label strings. The renderer
//! turns them into `QuadInstance`s and glyphon `TextArea`s. Pure logic
//! keeps the path covered by unit tests without a wgpu device.
//!
//! Coordinate system: physical pixels, origin top-left (the same system
//! [`crate::tabbar_view`] uses).

use crate::command_palette::CommandPalette;
use crate::ime::ImeState;
use crate::search::SearchState;
use crate::tabbar_view::Rect;

#[path = "overlays_palette.rs"]
mod palette;
pub use palette::*;

/// Escape nonprinting controls and directional formatting while retaining the visible URI spelling.
pub fn link_preview_text(uri: &str) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    for character in uri.chars() {
        if character.is_control()
            || matches!(character, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        {
            // When: character is nonprinting or directional, literal escaping prevents hidden destination reordering.
            let _ = write!(text, "\\u{{{:x}}}", character as u32);
        } else {
            // When: character has no control semantics, preserve its original Unicode spelling.
            text.push(character);
        }
    }
    text
}

/// Bounded, non-interactive text bubble beside a physical-pixel pointer anchor.
#[derive(Debug, PartialEq)]
pub struct LinkPreviewLayout {
    /// Opaque chrome bounds within the window.
    pub border: Rect,
    /// Measured display lines, with an explicit ellipsis on overflow.
    pub lines: Vec<String>,
    /// Physical-pixel content inset.
    pub padding: f32,
    /// Physical-pixel distance between baselines.
    pub line_height: f32,
}

impl LinkPreviewLayout {
    /// Fit measured lines beside the pointer, flipping above it when the lower edge has no room.
    pub fn compute(
        text: &str,
        pointer: (f32, f32),
        window: (f32, f32),
        line_height: f32,
        scale: f32,
        mut measure: impl FnMut(&str) -> f32,
    ) -> Option<Self> {
        let padding = 8.0 * scale;
        let gap = 16.0 * scale;
        let max_width = (window.0 - 2.0 * padding).min(640.0 * scale);
        let content_width = max_width - 2.0 * padding;
        let max_lines = (((window.1 - 4.0 * padding) / line_height).floor() as usize).min(6);
        if text.is_empty() || content_width < measure("…") || max_lines == 0 {
            // When: text is empty or content_width/max_lines cannot hold an overflow marker, suppress the bubble.
            return None;
        }
        let mut lines = Vec::new();
        let mut chars = text.chars().peekable();
        while chars.peek().is_some() && lines.len() < max_lines {
            let mut line = String::new();
            while let Some(&character) = chars.peek() {
                let prior = line.len();
                line.push(character);
                if measure(&line) > content_width {
                    // When: line exceeds content_width, leave this character for the next display row.
                    line.truncate(prior);
                    break;
                }
                chars.next();
            }
            if line.is_empty() || (lines.len() + 1 == max_lines && chars.peek().is_some()) {
                // When: the next glyph or remaining lines cannot fit, mark omitted content explicitly.
                while measure(&format!("{line}…")) > content_width && !line.is_empty() {
                    line.pop();
                }
                line.push('…');
                lines.push(line);
                break;
            }
            lines.push(line);
        }
        let width = lines.iter().map(|line| measure(line)).fold(0.0_f32, f32::max) + 2.0 * padding;
        let height = lines.len() as f32 * line_height + 2.0 * padding;
        let left = (pointer.0 + gap).min(window.0 - width - padding).max(padding);
        let below = pointer.1 + gap;
        let top = if below + height <= window.1 - padding {
            below
        } else {
            // When: below plus height crosses the window margin, flip above pointer to keep the link exposed.
            pointer.1 - gap - height
        };
        let top = top.clamp(padding, (window.1 - height - padding).max(padding));
        Some(Self {
            border: Rect { x: left, y: top, w: width, h: height },
            lines,
            padding,
            line_height,
        })
    }
}

// Overlay design tokens live here as named constants so the renderer and the
// integration tests reference the same values by name and stay
// self-documenting.

/// Margin between the search bar and the right/top window edge.
pub const SEARCH_BAR_MARGIN: f32 = 12.0;

/// Maximum width of the small top-right search bar.
pub const SEARCH_BAR_WIDTH: f32 = 600.0;

/// Minimum width of the search bar before query text expands it.
pub const SEARCH_BAR_MIN_WIDTH: f32 = 200.0;

/// Left padding inside the search/read-only badges.
pub const SEARCH_BAR_PAD_LEFT: f32 = 20.0;

/// Right padding inside the search/read-only badges.
pub const SEARCH_BAR_PAD_RIGHT: f32 = 15.0;

/// Gap between the fixed leading Nerd Font icon and text.
pub const SEARCH_BAR_ICON_GAP: f32 = 10.0;

/// Height of the small top-right search bar.
pub const SEARCH_BAR_HEIGHT: f32 = 26.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NotificationLevel {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationBubble {
    pub level: NotificationLevel,
    pub message: String,
    pub expires_at: Option<std::time::Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NotificationBubbleLayout {
    pub bg: Rect,
    pub border: Rect,
    pub close: Rect,
}

/// Wrapped notification content and the geometry shared by painting and dismissal.
#[derive(Debug, PartialEq)]
pub struct NotificationTextLayout {
    pub geometry: NotificationBubbleLayout,
    pub lines: Vec<String>,
    pub line_height: f32,
    pub padding: f32,
}

impl NotificationBubbleLayout {
    /// Wrap explicit lines and long tokens within the available notification stack area.
    pub fn compute_text(
        window_w: f32,
        window_h: f32,
        message: &str,
        font_size: f32,
        row: u8,
        scale: f32,
        measure: impl Fn(&str) -> f32,
    ) -> NotificationTextLayout {
        let size_scale = scale.max(0.01);
        let padding = 8.0 * size_scale;
        let close_w = SEARCH_BAR_HEIGHT * size_scale;
        let line_height = (font_size * 1.4).max(1.0);
        let margin = SEARCH_BAR_MARGIN.min(window_w.max(0.0) * 0.5);
        let width = (window_w - 2.0 * margin).max(0.0).min(720.0 * size_scale);
        let text_width = (width - close_w - 2.0 * padding).max(0.0);
        let top = (SEARCH_BAR_MARGIN
            + f32::from(row.min(3)) * (SEARCH_BAR_HEIGHT + SEARCH_BAR_MARGIN) * size_scale)
            .min((window_h - line_height - 2.0 * padding).max(0.0));
        let max_lines =
            ((window_h - top - padding - 2.0 * padding) / line_height).floor().max(1.0) as usize;
        use unicode_segmentation::UnicodeSegmentation;
        let mut graphemes = message.graphemes(true).peekable();
        let mut lines = Vec::new();
        while graphemes.peek().is_some() && lines.len() < max_lines {
            let mut line = String::new();
            while let Some(&grapheme) = graphemes.peek() {
                if matches!(grapheme, "\n" | "\r\n") {
                    // When: matches! identifies newline or CRLF in grapheme, preserve the explicit line boundary.
                    graphemes.next();
                    break;
                }
                let previous_len = line.len();
                line.push_str(grapheme);
                if measure(&line) > text_width {
                    // When: the shaped line exceeds text_width, keep the entire grapheme on the next line.
                    line.truncate(previous_len);
                    break;
                }
                graphemes.next();
            }
            if (line.is_empty()
                && graphemes
                    .peek()
                    .is_some_and(|next_grapheme| measure(next_grapheme) > text_width))
                || (lines.len() + 1 == max_lines && graphemes.peek().is_some())
            {
                // When: a grapheme or remaining lines cannot fit, mark the omitted content explicitly.
                while measure(&format!("{line}…")) > text_width {
                    let Some((index, _)) = line.grapheme_indices(true).next_back() else {
                        // When: line has no remaining grapheme, only the overflow marker can be emitted.
                        break;
                    };
                    line.truncate(index);
                }
                line.push('…');
                lines.push(line);
                break;
            }
            lines.push(line);
        }
        let content_width = lines.iter().map(|line| measure(line)).fold(0.0, f32::max).ceil();
        let width = width.min(content_width + 2.0 * padding + close_w);
        let line_count = lines.len().max(1);
        let height =
            (line_count as f32 * line_height + 2.0 * padding).min((window_h - top).max(0.0));
        let border = Rect { x: (window_w - margin - width).max(0.0), y: top, w: width, h: height };
        let bg = Rect {
            x: border.x + 1.0,
            y: border.y + 1.0,
            w: (width - 2.0).max(0.0),
            h: (height - 2.0).max(0.0),
        };
        let close = Rect {
            x: border.x + (width - close_w).max(0.0),
            y: top,
            w: close_w.min(width),
            h: close_w.min(height),
        };
        NotificationTextLayout { geometry: Self { bg, border, close }, lines, line_height, padding }
    }

    /// Place a notification bubble on `row` of the bottom-right stack,
    /// reserving a square close button at its right edge.
    #[must_use]
    pub fn compute(
        window_w: f32,
        window_h: f32,
        content_w: f32,
        row: u8,
        scale: f32,
    ) -> NotificationBubbleLayout {
        let size_scale = scale.max(0.01);
        let close_w = SEARCH_BAR_HEIGHT * size_scale;
        let layout =
            SearchBarLayout::compute_at_row(window_w, window_h, content_w + close_w, row, scale);
        let close = Rect {
            x: (layout.border.x + layout.border.w - close_w).max(layout.border.x),
            y: layout.border.y,
            w: close_w.min(layout.border.w),
            h: layout.border.h,
        };
        NotificationBubbleLayout { bg: layout.bg, border: layout.border, close }
    }
}

/// Layout of the bottom-right search bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SearchBarLayout {
    pub bg: Rect,
    pub border: Rect,
}

impl SearchBarLayout {
    /// Place the bar in the top-right corner. The renderer is
    /// responsible for picking colors and drawing the label produced by
    /// [`search_bar_label`].
    #[must_use]
    pub fn compute(window_w: f32, window_h: f32, content_w: f32, scale: f32) -> SearchBarLayout {
        Self::compute_at_row(window_w, window_h, content_w, 0, scale)
    }

    /// Place the bar on a stack row, where row `0` is the topmost slot and
    /// each later row sits one bar height plus a margin below it. Rows above
    /// `3` clamp so a deep stack cannot walk off the window.
    #[must_use]
    pub fn compute_at_row(
        window_w: f32,
        window_h: f32,
        content_w: f32,
        row: u8,
        scale: f32,
    ) -> SearchBarLayout {
        // SIZE terms scale; window-relative POSITION terms (the
        // SEARCH_BAR_MARGIN edge offset, left, row_y) stay in window pixels.
        let size_scale = scale.max(0.01);
        let row = row.min(3);
        let desired_w = (content_w.max(0.0)
            + SEARCH_BAR_PAD_LEFT * size_scale
            + SEARCH_BAR_PAD_RIGHT * size_scale)
            .clamp(SEARCH_BAR_MIN_WIDTH * size_scale, SEARCH_BAR_WIDTH * size_scale);
        let width = desired_w.min((window_w - SEARCH_BAR_MARGIN * 2.0).max(40.0));
        let height =
            (SEARCH_BAR_HEIGHT * size_scale).min((window_h - SEARCH_BAR_MARGIN * 2.0).max(20.0));
        let left = (window_w - width - SEARCH_BAR_MARGIN).max(0.0);
        // Row stacking: the per-row advance (bar height + gap) is a SIZE term
        // and must scale with DPI — otherwise row 1 (search bar under the
        // read-only badge) overlaps the DPI-scaled badge at scale > 1. Only the
        // initial top margin stays a window-anchored offset.
        let row_y = SEARCH_BAR_MARGIN
            + f32::from(row) * (SEARCH_BAR_HEIGHT + SEARCH_BAR_MARGIN) * size_scale;
        let top = row_y.min((window_h - height).max(0.0));
        let border = Rect { x: left, y: top, w: width, h: height };
        let bg = Rect {
            x: border.x + 1.0,
            y: border.y + 1.0,
            w: (border.w - 2.0).max(0.0),
            h: (border.h - 2.0).max(0.0),
        };
        SearchBarLayout { bg, border }
    }
}

/// Committed field text as painted, with IME preedit spliced in and no caret marker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldDisplay {
    /// Display string: the query, with active preedit replacing the selection or inserted at the caret.
    pub text: String,
    /// UTF-8 byte offset in `text` where the renderer places the caret.
    pub caret: usize,
    /// Selected byte range in `text` to highlight; `None` while preedit replaces it or nothing is selected.
    pub selection: Option<std::ops::Range<usize>>,
}

/// Map a query, caret, selection, and preedit into marker-free display text.
///
/// Nonempty preedit visually replaces the selected committed range (or sits at
/// the caret) without mutating the query; the caret then follows the preedit.
fn field_display(
    query: &str,
    caret: usize,
    selection: Option<std::ops::Range<usize>>,
    preedit: &str,
) -> FieldDisplay {
    if preedit.is_empty() {
        // When: preedit is empty, the committed query and its selection display unchanged.
        return FieldDisplay { text: query.to_string(), caret, selection };
    }
    let range = selection.unwrap_or(caret..caret);
    let mut text = String::with_capacity(query.len() - range.len() + preedit.len());
    text.push_str(&query[..range.start]);
    text.push_str(preedit);
    text.push_str(&query[range.end..]);
    FieldDisplay { text, caret: range.start + preedit.len(), selection: None }
}

/// Display mapping for the palette query field, for label, caret, and selection highlight.
#[must_use]
pub fn command_palette_query_display(palette: &CommandPalette, preedit: &str) -> FieldDisplay {
    field_display(palette.query(), palette.cursor(), palette.selected_range(), preedit)
}

/// Render the palette query as marker-free display text with any `preedit`
/// spliced at the caret or over the selection. The renderer draws the caret
/// at [`command_palette_query_caret_prefix`], so a literal `▏` in the query stays text.
#[must_use]
pub fn command_palette_query_label(palette: &CommandPalette, preedit: &str) -> String {
    command_palette_query_display(palette, preedit).text
}

/// Portion of the palette query label that precedes the caret, including any
/// `preedit` text. The renderer measures this string to position the block
/// caret, so it is cut from the same display mapping as the full query label.
#[must_use]
pub fn command_palette_query_caret_prefix(palette: &CommandPalette, preedit: &str) -> String {
    let mut display = command_palette_query_display(palette, preedit);
    display.text.truncate(display.caret);
    display.text
}

/// Prompt that precedes the query in [`search_bar_label`].
pub const SEARCH_BAR_PROMPT: &str = "/ ";

/// Display mapping for the search query alone, without the prompt or match counter.
///
/// Offsets are relative to the query; add [`SEARCH_BAR_PROMPT`]`.len()` to
/// address the same bytes in [`search_bar_label`].
#[must_use]
pub fn search_query_display(search: &SearchState, preedit: &str) -> FieldDisplay {
    field_display(&search.query, search.cursor(), search.selected_range(), preedit)
}

/// Produce the marker-free text label for the bottom-right search bar.
///
/// `N/M` is `current/total` (1-based) when there are matches; otherwise
/// the bar shows `0/0`. An empty query renders as `/ ` so the user sees
/// the prompt. The renderer draws the caret as a non-spacing block over this
/// text instead of inserting a cursor glyph into the label.
#[must_use]
pub fn search_bar_label(search: &SearchState, preedit: &str) -> String {
    let total = search.matches.len();
    let cur = search.current.map(|index| index + 1).unwrap_or(0);
    // Preedit replaces the selection or splices at the caret, keeping the counter to its right.
    let display = search_query_display(search, preedit);
    if search.history_pending() {
        // When: history_pending, the visible matches do not yet prove a total or global index.
        return format!("{SEARCH_BAR_PROMPT}{} · …", display.text);
    }
    format!("{SEARCH_BAR_PROMPT}{} · {cur}/{total}", display.text)
}

/// The portion of [`search_bar_label`] that precedes the non-spacing caret:
/// the `/ ` prompt prefix, committed query prefix, and active preedit.
/// Measuring this string's width gives the x-offset of the renderer-owned
/// block before the committed suffix and match counter.
///
/// Both the block-cursor renderer (`sonicterm-gpu`) and the OS candidate
/// area (`sonicterm-app`) measure this same string so they agree on the
/// caret position regardless of how long the suffix grows.
#[must_use]
pub fn search_query_caret_prefix(search: &SearchState, preedit: &str) -> String {
    let display = search_query_display(search, preedit);
    format!("{SEARCH_BAR_PROMPT}{}", &display.text[..display.caret])
}

#[cfg(test)]
#[path = "overlays_tests.rs"]
mod overlays_tests;
/// Layout of the IME preedit popover, placed just below the text cursor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImePreeditLayout {
    /// Background rectangle behind the preedit text.
    pub bg: Rect,
    /// Underline rectangle drawn at the bottom of `bg`.
    pub underline: Rect,
}

impl ImePreeditLayout {
    /// Place the preedit popover under the cursor cell. `cursor_x` and
    /// `cursor_y` are the **top-left** of the cursor cell in physical
    /// pixels; `cell_w` and `cell_h` are the cell size. Returns `None`
    /// when there is no in-flight preedit text.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn compute(
        ime: &ImeState,
        cursor_x: f32,
        cursor_y: f32,
        cell_w: f32,
        cell_h: f32,
        window_w: f32,
        window_h: f32,
        scale: f32,
    ) -> Option<ImePreeditLayout> {
        let text = ime.preedit();
        if text.is_empty() {
            // When: ime holds no in-flight preedit text, so there is no
            // composition box to draw under the cursor.
            return None;
        }
        // SIZE sub-pads scale; cursor_x/cursor_y and the window clamps are
        // POSITION terms and stay in window pixels.
        let size_scale = scale.max(0.01);
        let char_count = text.chars().count().max(1) as f32;
        let width = (cell_w * char_count + 12.0 * size_scale).min(window_w.max(40.0));
        let height = cell_h + 6.0 * size_scale;
        let mut left = cursor_x;
        let top = (cursor_y + cell_h).min((window_h - height).max(0.0));
        if left + width > window_w {
            left = (window_w - width).max(0.0);
        }
        let bg = Rect { x: left, y: top, w: width, h: height };
        let underline = Rect {
            x: bg.x + 2.0 * size_scale,
            y: bg.y + bg.h - 2.0 * size_scale,
            w: (bg.w - 4.0 * size_scale).max(0.0),
            h: 2.0 * size_scale,
        };
        Some(ImePreeditLayout { bg, underline })
    }
}
