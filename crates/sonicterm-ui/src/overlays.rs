//! Pure layout helpers for the three state-only overlays drawn over the
//! terminal grid:
//!
//! 1. Command palette — centered modal (~520×460) with a query input row
//!    and a filtered action list. State lives in
//!    [`crate::command_palette::CommandPalette`].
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

use crate::command_palette::{CommandPalette, CommandPaletteMode};
use crate::ime::ImeState;
use crate::search::SearchState;
use crate::tabbar_view::Rect;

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

/// Ideal modal width in physical pixels (Raycast-style redesign).
pub const PALETTE_WIDTH: f32 = 520.0;

/// Ideal modal height in physical pixels.
pub const PALETTE_HEIGHT: f32 = 440.0;

/// Hard upper bound on the modal width — the layout never grows past this
/// even on very wide windows. The viewport-relative clamp is
/// `viewport_w - 48`, whichever is smaller (see [`PaletteLayout::compute`]).
pub const PALETTE_MAX_WIDTH: f32 = 560.0;

/// Hard upper bound on the modal height. Viewport-relative clamp is
/// `viewport_h - 96`.
pub const PALETTE_MAX_HEIGHT: f32 = 460.0;

/// Top margin: the modal's top edge sits at `max(72, viewport_h * 0.18)`.
pub const PALETTE_TOP_RATIO: f32 = 0.18;

/// Minimum distance from the top of the viewport to the modal top edge.
pub const PALETTE_TOP_MIN: f32 = 72.0;

/// 1px chrome border around the modal.
pub const PALETTE_BORDER: f32 = 1.0;

/// Height of the query input field.
pub const PALETTE_QUERY_HEIGHT: f32 = 42.0;

/// Horizontal padding inside the query field.
pub const PALETTE_QUERY_PAD_X: f32 = 16.0;

/// Vertical padding inside the query field.
pub const PALETTE_QUERY_PAD_Y: f32 = 6.0;

/// Search icon size + offset inside the query field.
pub const PALETTE_QUERY_ICON_SIZE: f32 = 16.0;
pub const PALETTE_QUERY_ICON_X: f32 = 16.0;

/// Row height inside the action list.
pub const PALETTE_ROW_HEIGHT: f32 = 25.0;

/// Additional logical height for a command row's category and availability line.
pub const PALETTE_DETAIL_HEIGHT: f32 = 16.0;

/// Vertical gap between consecutive rows.
pub const PALETTE_ROW_GAP: f32 = 8.0;

/// Horizontal padding inside each row.
pub const PALETTE_ROW_PAD_X: f32 = 12.0;

/// Minimum gap between the command label and shortcut hint columns.
pub const PALETTE_ROW_COLUMN_GAP: f32 = 28.0;

/// Footer height (count + nav hint strip at the bottom of the modal).
pub const PALETTE_FOOTER_HEIGHT: f32 = 42.0;

/// Default inset between the modal edge and the inner content (rows, query,
/// footer). Users can override this via `appearance.panel_padding`.
pub const PALETTE_INNER_PAD: f32 = 2.0;

/// Corner radius for the modal panel (and its 1px border ring) in physical
/// pixels. Quad pipeline draws this via an SDF-style rounded-rect path
/// (see `sonicterm-shared/src/quad.rs`).
pub const PALETTE_PANEL_RADIUS: f32 = 16.0;

/// Corner radius for the query input field. Slightly tighter than the
/// panel so it reads as nested chrome.
pub const PALETTE_QUERY_RADIUS: f32 = 8.0;

/// Corner radius for the selected-row highlight quad.
pub const PALETTE_ROW_RADIUS: f32 = 6.0;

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

/// Layout of the command-palette modal.
#[derive(Debug, Clone)]
pub struct PaletteLayout {
    /// Full-window scrim (dim layer under the modal). Covers the entire
    /// viewport behind `border`.
    pub scrim: Rect,
    /// 1px border rectangle (drawn under everything else).
    pub border: Rect,
    /// Modal background rectangle, inset by [`PALETTE_BORDER`] from
    /// `border`.
    pub bg: Rect,
    /// Query-input row at the top of the modal.
    pub query_row: Rect,
    /// Search-icon rectangle inside the query field.
    pub query_icon: Rect,
    /// One rect per visible action row. May be empty when the palette
    /// hides every action (e.g. a query with no matches).
    pub rows: Vec<PaletteRow>,
    /// Index of the highlighted row inside `rows`, if any. The highlight
    /// is only emitted when the selected index actually falls inside the
    /// visible window (see scroll clamping in [`PaletteLayout::compute`]).
    pub selected_row: Option<usize>,
    /// Marker-free text the renderer paints into `query_row`: the typed
    /// query, or the tab-color title. The renderer places its own caret from
    /// [`command_palette_query_caret_prefix`]; no `> ` prefix or caret glyph is included.
    pub query_label: String,
    /// Placeholder shown inside the query field when `query_label` is
    /// effectively empty (just the cursor). Renderer paints this in the
    /// muted placeholder color and only when the user hasn't typed.
    pub query_placeholder: Option<String>,
    /// Display labels for each row in `rows`, parallel order.
    pub row_labels: Vec<String>,
    /// Display shortcut hints for each row in `rows`, parallel order.
    pub row_shortcuts: Vec<Option<String>>,
    /// Localized category and disabled reason for command rows.
    pub row_details: Vec<Option<String>>,
    /// Whether a command row is unavailable for execution.
    pub row_disabled: Vec<bool>,
    /// Optional color swatches for each row in `rows`, parallel order.
    pub row_swatches: Vec<Option<String>>,
    /// When the filter produced zero matches, the layout still emits a
    /// modal + query row but `rows` is empty; the renderer should paint
    /// this centered placeholder string instead of the unfiltered list.
    /// `None` whenever `rows` is non-empty.
    pub empty_label: Option<String>,
    /// Secondary hint shown under the empty placeholder.
    pub empty_hint: Option<String>,
    /// Footer rectangle at the bottom of the modal (count + nav hints).
    pub footer: Rect,
    /// Footer label, e.g. `"42 commands · ↑↓ navigate · ↵ run · esc close"`.
    pub footer_label: String,
}

/// One row inside the palette action list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaletteRow {
    /// Index into [`CommandPalette::visible`] that this row paints.
    pub item_index: usize,
    pub rect: Rect,
}

impl PaletteLayout {
    /// Build the layout for a window of `window_w × window_h` physical
    /// pixels. Returns `None` when the palette is closed — callers should
    /// not draw anything in that case.
    ///
    /// Takes the palette by `&mut` so it can publish the current
    /// `visible_rows` count back into the state — subsequent arrow-key
    /// navigation uses that to keep the highlighted row inside the
    /// rendered viewport. Without it the selection can move past the
    /// visible window and the highlight quad is drawn offscreen below the
    /// modal.
    #[must_use]
    pub fn compute(
        palette: &mut CommandPalette,
        window_w: f32,
        window_h: f32,
        panel_padding: f32,
        scale: f32,
    ) -> Option<PaletteLayout> {
        if !palette.is_open() {
            // When: palette is_open reports closed, so there is no modal to
            // place and the renderer draws nothing.
            return None;
        }
        // DPI scale for SIZE terms only. Window-relative POSITION terms
        // (centering, top ratio/min, the `window_w - 48` / `window_h - 96`
        // clamps) stay in window pixels and are NOT multiplied by `size_scale`.
        let size_scale = scale.max(0.01);
        // panel_padding is a caller-supplied inset that contributes to the
        // inner content size, so it scales with the other SIZE terms.
        let panel_padding = panel_padding.max(0.0) * size_scale;
        let border_px = PALETTE_BORDER * size_scale;
        // Spec: width is `min(560, viewport_w - 48)`, ideal 520.
        // Height: `min(520, viewport_h - 96)`, ideal 460. The ideal/max
        // SIZE bounds scale; the viewport-relative clamp does not.
        let modal_w = (PALETTE_WIDTH * size_scale)
            .min(PALETTE_MAX_WIDTH * size_scale)
            .min((window_w - 48.0).max(160.0));
        let modal_h = (PALETTE_HEIGHT * size_scale)
            .min(PALETTE_MAX_HEIGHT * size_scale)
            .min((window_h - 96.0).max(120.0));
        let border_x = ((window_w - modal_w) * 0.5).max(0.0);
        let border_y =
            (window_h * PALETTE_TOP_RATIO).max(PALETTE_TOP_MIN).min((window_h - modal_h).max(0.0));
        let scrim = Rect { x: 0.0, y: 0.0, w: window_w, h: window_h };
        let border = Rect { x: border_x, y: border_y, w: modal_w, h: modal_h };
        let bg = Rect {
            x: border.x + border_px,
            y: border.y + border_px,
            w: (border.w - border_px * 2.0).max(0.0),
            h: (border.h - border_px * 2.0).max(0.0),
        };
        let query_row = Rect {
            x: bg.x + panel_padding,
            y: bg.y + panel_padding,
            w: (bg.w - panel_padding * 2.0).max(0.0),
            h: PALETTE_QUERY_HEIGHT * size_scale,
        };
        let query_icon = Rect {
            x: query_row.x + PALETTE_QUERY_ICON_X * size_scale,
            y: query_row.y + (query_row.h - PALETTE_QUERY_ICON_SIZE * size_scale) * 0.5,
            w: PALETTE_QUERY_ICON_SIZE * size_scale,
            h: PALETTE_QUERY_ICON_SIZE * size_scale,
        };
        let footer_h = PALETTE_FOOTER_HEIGHT * size_scale;
        let footer = Rect {
            x: bg.x,
            y: (bg.y + bg.h - footer_h).max(query_row.y + query_row.h),
            w: bg.w,
            h: footer_h,
        };

        // Action list region (everything between the query row and the footer).
        let detail_height = if palette.mode() == CommandPaletteMode::Commands {
            PALETTE_DETAIL_HEIGHT
        } else {
            0.0
        };
        let row_height = (PALETTE_ROW_HEIGHT + detail_height) * size_scale;
        let row_gap = PALETTE_ROW_GAP * size_scale;
        let list_top = query_row.y + query_row.h + panel_padding;
        let list_bottom = footer.y - panel_padding;
        let avail = (list_bottom - list_top).max(0.0);
        let row_stride = row_height + row_gap;
        let max_rows = if row_stride > 0.0 {
            ((avail + row_gap) / row_stride).floor() as usize
        } else {
            // When: row_stride collapses to zero because row height and gap are
            // both zero, so no row fits and the division would be undefined.
            0
        };

        // Publish viewport size to the state so the next key press can
        // clamp scroll_offset correctly.
        palette.set_visible_rows(max_rows);

        let visible = palette.visible();
        let color_choices = palette.tab_color_choices();
        let confirm_rows = palette.confirm_rows();
        let status_rows = palette.status_segment_rows();
        let picker_rows = palette.picker_rows();
        let agent_rows = palette.agent_rows();
        let total = match palette.mode() {
            CommandPaletteMode::TabColor => color_choices.len(),
            CommandPaletteMode::Confirm => confirm_rows.len(),
            CommandPaletteMode::StatusSegments => status_rows.len(),
            CommandPaletteMode::Picker => picker_rows.len(),
            CommandPaletteMode::Agents => agent_rows.len(),
            _ => visible.len(),
        };

        let window_start = palette.scroll_offset().min(total.saturating_sub(max_rows));
        let window_end = (window_start + max_rows).min(total);
        let selected = palette.selected();

        let mut rows = Vec::with_capacity(window_end.saturating_sub(window_start));
        let mut row_labels = Vec::with_capacity(rows.capacity());
        let mut row_shortcuts = Vec::with_capacity(rows.capacity());
        let mut row_details = Vec::with_capacity(rows.capacity());
        let mut row_disabled = Vec::with_capacity(rows.capacity());
        let mut row_swatches = Vec::with_capacity(rows.capacity());
        for (row_offset, item_index) in (window_start..window_end).enumerate() {
            let row_rect = Rect {
                x: bg.x + panel_padding,
                y: list_top + (row_offset as f32) * row_stride,
                w: (bg.w - panel_padding * 2.0).max(0.0),
                h: row_height,
            };
            rows.push(PaletteRow { item_index, rect: row_rect });
            row_details.push(palette.detail_for_visible_index(item_index));
            row_disabled.push(
                palette.disabled_reason_for_visible_index(item_index).is_some()
                    || matches!(
                        confirm_rows.get(item_index),
                        Some(crate::command_palette::ConfirmRow::Item(_))
                    )
                    || status_rows.get(item_index).is_some_and(|row| {
                        row.kind == crate::command_palette::StatusSegmentRowKind::Heading
                    })
                    || agent_rows
                        .get(item_index)
                        .is_some_and(|row| row.kind == crate::command_palette::AgentRowKind::Info),
            );
            match palette.mode() {
                CommandPaletteMode::StatusSegments => {
                    // A checklist row shows its prepared text; a heading is drawn dimmed.
                    row_labels.push(
                        status_rows
                            .get(item_index)
                            .map(|row| row.label.clone())
                            .unwrap_or_default(),
                    );
                    row_shortcuts.push(None);
                    row_swatches.push(None);
                }
                CommandPaletteMode::Agents => {
                    // An Agents row shows its prepared text; an info row is drawn dimmed.
                    row_labels.push(
                        agent_rows.get(item_index).map(|row| row.label.clone()).unwrap_or_default(),
                    );
                    row_shortcuts.push(None);
                    row_swatches.push(None);
                }
                CommandPaletteMode::Picker => {
                    // A picker row shows its value, marked when it is the live one.
                    row_labels.push(
                        picker_rows
                            .get(item_index)
                            .map(|row| row.label.clone())
                            .unwrap_or_default(),
                    );
                    row_shortcuts.push(None);
                    row_swatches.push(None);
                }
                CommandPaletteMode::Confirm => {
                    // A confirmation page's rows are Apply, Cancel and the dimmed affected items.
                    row_labels.push(
                        confirm_rows
                            .get(item_index)
                            .map(|row| row.label().to_string())
                            .unwrap_or_default(),
                    );
                    row_shortcuts.push(None);
                    row_swatches.push(None);
                }
                CommandPaletteMode::TabColor => {
                    if let Some(choice) = color_choices.get(item_index) {
                        row_labels.push(format!("{} — {}", choice.name, palette.tab_color_title()));
                        row_shortcuts.push(None);
                        row_swatches.push(choice.hex.clone());
                    } else {
                        // When: color_choices has no entry at item_index, so
                        // the row stays blank instead of shifting the rest.
                        row_labels.push(String::new());
                        row_shortcuts.push(None);
                        row_swatches.push(None);
                    }
                }
                _ => {
                    if let Some(label) = palette.label_for_visible_index(item_index) {
                        row_labels.push(label.to_string());
                        row_shortcuts.push(
                            palette.shortcut_hint_for_visible_index(item_index).map(str::to_string),
                        );
                    } else {
                        // When: item_index has no command label, leave a blank row to preserve alignment.
                        row_labels.push(String::new());
                        row_shortcuts.push(None);
                    }
                    row_swatches.push(None);
                }
            }
        }
        let selected_row = if total > 0 && selected >= window_start && selected < window_end {
            Some(selected - window_start)
        } else {
            // When: selected falls outside the window_start..window_end slice,
            // so no painted row carries the highlight.
            None
        };
        let query_label = if palette.mode() == CommandPaletteMode::TabColor {
            palette.text().color_title(palette.tab_color_title())
        } else if palette.mode() == CommandPaletteMode::Confirm {
            // When: mode is Confirm, the query row carries the page title; nothing is typed there.
            palette.confirm_title().to_string()
        } else {
            // When: mode is any palette other than TabColor, so the row shows
            // the typed query with its caret rather than a tab title.
            command_palette_query_label(palette, "")
        };
        let query_placeholder = if palette.query().is_empty()
            && !matches!(palette.mode(), CommandPaletteMode::TabColor | CommandPaletteMode::Confirm)
        {
            Some(match palette.mode() {
                CommandPaletteMode::Commands if palette.tabs_only() => {
                    palette.text().tabs_placeholder.clone()
                }
                CommandPaletteMode::Commands => palette.text().search_placeholder.clone(),
                CommandPaletteMode::RenameTab => palette.text().rename_placeholder.clone(),
                CommandPaletteMode::RenameWindow => palette.text().window_name_placeholder.clone(),
                CommandPaletteMode::StatusSegments => palette.status_title().to_string(),
                CommandPaletteMode::Picker => palette.picker_title().to_string(),
                CommandPaletteMode::Agents => palette.agents_title().to_string(),
                CommandPaletteMode::TabColor | CommandPaletteMode::Confirm => String::new(),
            })
        } else {
            // When: palette query already holds text, or mode is TabColor,
            // so a placeholder would cover what the user typed.
            None
        };

        let empty_label = if matches!(
            palette.mode(),
            CommandPaletteMode::RenameTab
                | CommandPaletteMode::RenameWindow
                | CommandPaletteMode::Confirm
        ) {
            None
        } else if total == 0 && (palette.tabs_only() || !palette.query().is_empty()) {
            // When: `total` is zero, explain an empty tabs-only inventory or an unmatched command query.
            Some(if palette.tabs_only() {
                palette.text().tabs_empty.clone()
            } else {
                // When: `tabs_only` is false, describe a command-query miss rather than a missing tab inventory.
                palette.text().no_matches.clone()
            })
        } else {
            // When: `total` is nonzero or the command query is empty, no empty-state explanation is needed.
            None
        };
        let empty_hint = if empty_label.is_some() {
            Some(if palette.tabs_only() {
                palette.text().tabs_hint.clone()
            } else {
                // When: `tabs_only` is false, offer command-search guidance without implying tab-only results.
                palette.text().empty_hint.clone()
            })
        } else {
            // When: empty_label is absent, so there is no empty state for a
            // hint to elaborate on.
            None
        };

        let footer_label = match palette.mode() {
            CommandPaletteMode::Commands if palette.tabs_only() => {
                palette.text().tabs_footer.clone()
            }
            CommandPaletteMode::Commands => palette.text().command_footer(total),
            CommandPaletteMode::RenameTab => palette.text().rename_footer.clone(),
            CommandPaletteMode::RenameWindow => match palette.window_name_error() {
                Some(crate::command_palette::WindowNameError::ControlCharacter) => {
                    palette.text().window_name_controls.clone()
                }
                Some(crate::command_palette::WindowNameError::TooLong) => {
                    palette.text().window_name_too_long.clone()
                }
                None => palette.text().window_name_footer.clone(),
            },
            CommandPaletteMode::TabColor => palette.text().color_footer.clone(),
            CommandPaletteMode::Confirm => palette.text().confirm_footer.clone(),
            CommandPaletteMode::StatusSegments => palette.status_footer().to_string(),
            CommandPaletteMode::Picker => palette.picker_footer().to_string(),
            CommandPaletteMode::Agents => palette.agents_footer().to_string(),
        };

        Some(PaletteLayout {
            scrim,
            border,
            bg,
            query_row,
            query_icon,
            rows,
            selected_row,
            query_label,
            query_placeholder,
            row_labels,
            row_shortcuts,
            row_details,
            row_disabled,
            row_swatches,
            empty_label,
            empty_hint,
            footer,
            footer_label,
        })
    }
}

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
