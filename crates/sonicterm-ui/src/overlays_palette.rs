//! Layout of the command palette: the panel, its query field, the list and the footer.
//!
//! Sizes are logical pixels scaled by the window's scale factor; the distances that keep the panel
//! inside the window stay in window pixels. Nothing here measures text: the renderer fits labels,
//! notes and shortcuts into the rectangles.

use super::*;
use crate::command_palette::{
    AgentRowKind, CommandPaletteMode, ConfirmRow, ListLineKind, WindowNameError, HEADING_HEIGHT,
    ROW_HEIGHT,
};

/// Panel width where the window has room for it.
pub const PALETTE_WIDTH: f32 = 620.0;

/// Tallest the panel grows; a shorter list makes a shorter panel.
pub const PALETTE_MAX_HEIGHT: f32 = 440.0;

/// Top margin: the panel's top edge sits at `max(72, viewport_h * 0.18)` where it fits.
pub const PALETTE_TOP_RATIO: f32 = 0.18;

/// Minimum distance from the top of the viewport to the panel's top edge.
pub const PALETTE_TOP_MIN: f32 = 72.0;

/// Border around the panel and around the query field.
pub const PALETTE_BORDER: f32 = 1.0;

/// Inset between the panel's edge and its content; `appearance.panel_padding` adds to it.
pub const PALETTE_BASE_PAD: f32 = 13.0;

/// Corner radius of the panel.
pub const PALETTE_PANEL_RADIUS: f32 = 10.0;

/// Height of the query field, border included.
pub const PALETTE_QUERY_HEIGHT: f32 = 36.0;

/// Corner radius of the query field.
pub const PALETTE_QUERY_RADIUS: f32 = 9.0;

/// Inset of the leading mark and of `Esc` inside the query field.
pub const PALETTE_QUERY_PAD_X: f32 = 10.0;

/// Gap between the query field and the list, and between the list and the footer.
pub const PALETTE_SECTION_GAP: f32 = 8.0;

/// Corner radius of the selected row's fill.
pub const PALETTE_ROW_RADIUS: f32 = 4.0;

/// Width of the accent bar at the left end of the selected row.
pub const PALETTE_ROW_BAR_W: f32 = 3.0;

/// How far the accent bar stays from the selected row's top and bottom edge.
pub const PALETTE_ROW_BAR_INSET: f32 = 4.0;

/// Text inset inside a row, on both sides.
pub const PALETTE_ROW_PAD_X: f32 = 8.0;

/// How much further in a row's label starts than its heading, so it stays clear of the accent bar.
pub const PALETTE_ROW_LABEL_INDENT: f32 = 4.0;

/// Height of a shortcut's key cap, and its least width.
pub const PALETTE_KEY_SIZE: f32 = 20.0;

/// Corner radius of a key cap.
pub const PALETTE_KEY_RADIUS: f32 = 4.0;

/// Space on both sides of a key's name inside its cap.
pub const PALETTE_KEY_PAD_X: f32 = 5.0;

/// Gap between two key caps.
pub const PALETTE_KEY_GAP: f32 = 4.0;

/// Smallest gap between a row's label, its note and its shortcut.
pub const PALETTE_ROW_COLUMN_GAP: f32 = 16.0;

/// Height of the footer, in the modes that have one.
pub const PALETTE_FOOTER_HEIGHT: f32 = 34.0;

/// Width the query field keeps before the outer margin and the side padding do. Its rows then hold
/// the start of a label and of the reason beside it.
const PALETTE_MIN_QUERY_WIDTH: f32 = 172.0;

/// The dim mark before the query: the Command sign on macOS, a prompt elsewhere. It is drawn beside
/// the query and is never part of the editable text.
pub const PALETTE_QUERY_MARK: &str = if cfg!(target_os = "macos") { "⌘" } else { ">" };

/// The dim key name at the right end of the query field; Escape leaves every palette mode.
pub const PALETTE_ESCAPE_LABEL: &str = "Esc";

/// Layout of the command palette.
#[derive(Debug, Clone)]
pub struct PaletteLayout {
    /// Dim layer over the whole window, under the panel.
    pub scrim: Rect,
    /// The panel including its border; a press outside it closes the palette.
    pub border: Rect,
    /// The panel inside its border.
    pub bg: Rect,
    /// The query field including its border.
    pub query_row: Rect,
    /// Whether the query field is typed into; a color or confirmation page shows its title there.
    pub query_editable: bool,
    /// Visible part of the list. Rows and headings are drawn and pressed only inside it.
    pub list: Rect,
    /// Group headings at least partly inside `list`; they are never pressed or highlighted.
    pub headings: Vec<PaletteHeading>,
    /// Rows at least partly inside `list`, top to bottom.
    pub rows: Vec<PaletteRow>,
    /// Index of the highlighted row inside `rows`, if it is visible.
    pub selected_row: Option<usize>,
    /// Marker-free text of the query field: the typed query, or the page's title. The renderer
    /// places its own caret from [`super::command_palette_query_display`].
    pub query_label: String,
    /// Dim text shown while an editable query is empty.
    pub query_placeholder: Option<String>,
    /// Label of each row in `rows`.
    pub row_labels: Vec<String>,
    /// Shortcut of each row in `rows`, if it has one and its command can run now.
    pub row_shortcuts: Vec<Option<String>>,
    /// Dim text at the right of each row in `rows`: why a command cannot run, a tab's folder, a
    /// picker's or checklist's remark.
    pub row_notes: Vec<Option<String>>,
    /// Whether each row in `rows` only informs or cannot run now, and so is drawn dim.
    pub row_disabled: Vec<bool>,
    /// Color swatch of each row in `rows`, if it has one.
    pub row_swatches: Vec<Option<String>>,
    /// What an empty list says instead of rows.
    pub empty_label: Option<String>,
    /// Dim second line of the empty list.
    pub empty_hint: Option<String>,
    /// Key help or an input error, in the modes that need one; the plain lists have none.
    pub footer: Option<PaletteFooter>,
}

/// One row of the palette's list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaletteRow {
    /// Filtered index of the item the row shows.
    pub item_index: usize,
    /// The part of the row inside the list, which takes presses.
    pub rect: Rect,
    /// The whole row, which places its text; an edge row can reach past the list.
    pub line: Rect,
}

/// One group heading of the palette's list.
#[derive(Debug, Clone, PartialEq)]
pub struct PaletteHeading {
    /// The group's name.
    pub label: String,
    /// The whole heading line; it can reach past the list at an edge.
    pub line: Rect,
}

/// The strip below the list.
#[derive(Debug, Clone, PartialEq)]
pub struct PaletteFooter {
    /// The strip; its top edge carries a hairline.
    pub rect: Rect,
    /// Key help, or why the typed name was refused.
    pub label: String,
    /// Whether `label` is a refusal.
    pub is_error: bool,
}

/// Split `text` where its first `available_px` pixels end, for a line that may continue on a second
/// one: after a space if one falls in the later half of what fits, else between two graphemes, so
/// text without spaces splits too. `advances` are the shaped `(cluster byte, advance)` pairs. A line
/// too narrow for one grapheme keeps everything in the first part.
#[must_use]
pub fn split_line<'text>(
    text: &'text str,
    advances: &[(usize, f32)],
    available_px: f32,
) -> (&'text str, &'text str) {
    use unicode_segmentation::UnicodeSegmentation;
    let mut fits = 0;
    let mut after_space = 0;
    let mut advances = advances.iter().peekable();
    let mut width_px = 0.0;
    for (start, grapheme) in text.grapheme_indices(true) {
        let end = start + grapheme.len();
        while let Some((_, advance)) = advances.next_if(|(cluster, _)| *cluster < end) {
            width_px += advance;
        }
        if width_px > available_px {
            // When: width_px passes available_px, this grapheme starts the second line.
            break;
        }
        fits = end;
        if grapheme.chars().all(char::is_whitespace) {
            after_space = end;
        }
    }
    let cut = match (fits, after_space) {
        (0, _) => text.len(),
        (fits, _) if fits == text.len() => fits,
        (fits, space) if space * 2 > fits => space,
        (fits, _) => fits,
    };
    let (first, rest) = text.split_at(cut);
    (first.trim_end(), rest)
}

/// `line` cut to `list`'s vertical span, or `None` when less than half a pixel of it is inside.
fn visible_part(line: Rect, list: Rect) -> Option<Rect> {
    let top = line.y.max(list.y);
    let bottom = (line.y + line.h).min(list.y + list.h);
    (bottom - top >= 0.5).then_some(Rect { y: top, h: bottom - top, ..line })
}

/// How the panel's parts share a window's height, in physical pixels.
struct HeightFit {
    /// Tallest the panel may be.
    tallest: f32,
    /// Space above the query field, and below the list when no footer ends the panel.
    pad: f32,
    /// Space between the query field, the list and the footer.
    gap: f32,
    /// Height of the footer; zero without one.
    footer_h: f32,
}

impl HeightFit {
    /// Fit this wanted spacing and footer around `needed_h`, the height of the borders, the query
    /// field and one row, into a window of `window_h`. What does not fit comes out of the outer
    /// margin first, then out of the spacing, and then the footer goes, so a window with room for
    /// `needed_h` shows a whole row.
    fn into_window(self, window_h: f32, needed_h: f32, has_list: bool) -> Self {
        let whole_window = self.tallest.min(window_h).floor();
        let has_footer = self.footer_h > 0.0 && needed_h + self.footer_h <= whole_window;
        let footer_h = if has_footer { self.footer_h } else { 0.0 };
        let fixed_h = needed_h + footer_h;
        let pad_count = if has_footer { 1.0 } else { 2.0 };
        let gap_count = f32::from(u8::from(has_list) + u8::from(has_footer));
        let space = self.pad * pad_count + self.gap * gap_count;
        let tallest = (window_h - 96.0).max(120.0).max(fixed_h + space).min(whole_window);
        // The gaps shrink in proportion and the padding takes the rest, so no strip of the next row
        // is left over.
        let left = (tallest - fixed_h).clamp(0.0, space);
        let gap = (self.gap * left / space.max(1.0)).floor();
        let pad = ((left - gap * gap_count) / pad_count).floor();
        Self { tallest, pad, gap, footer_h }
    }
}

impl PaletteLayout {
    /// Build the layout for a window of `window_w × window_h` physical pixels. Returns `None` when
    /// the palette is closed.
    ///
    /// `panel_padding` is the configured extra inset in logical pixels. The palette is borrowed
    /// mutably because the visible height of the list is published back to it: arrow keys then keep
    /// the highlighted row inside that height.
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
        let scale = scale.max(0.01);
        let border_px = (PALETTE_BORDER * scale).round().max(1.0);
        // No panel is wider than its design width, so a larger inset means the same. A value that is
        // no positive number adds nothing.
        let extra_pad = Some(panel_padding).filter(|extra| *extra > 0.0).unwrap_or_default();
        let wanted_pad = ((PALETTE_BASE_PAD + extra_pad.min(PALETTE_WIDTH)) * scale).round();
        let query_h = (PALETTE_QUERY_HEIGHT * scale).round();
        let (empty_label, empty_hint) = empty_state(palette).unzip();

        // The panel is as tall as its content up to its maximum; the list scrolls past that.
        let content = if empty_label.is_some() {
            ROW_HEIGHT + HEADING_HEIGHT
        } else {
            // When: empty_label is None, the list's own lines, if any, give its height.
            palette.content_height()
        };
        let content_h = content as f32 * scale;
        let footer_label = footer_label(palette);
        let wanted_footer = if footer_label.is_some() { PALETTE_FOOTER_HEIGHT } else { 0.0 };
        let wanted = HeightFit {
            tallest: PALETTE_MAX_HEIGHT * scale,
            pad: wanted_pad,
            gap: (PALETTE_SECTION_GAP * scale).round(),
            footer_h: (wanted_footer * scale).round(),
        };
        let row_h = (content.min(ROW_HEIGHT) as f32 * scale).ceil();
        let needed_h = border_px * 2.0 + query_h + row_h;
        let HeightFit { tallest, pad, gap, footer_h } =
            wanted.into_window(window_h, needed_h, content > 0);
        let footer_label = footer_label.filter(|_| footer_h > 0.0);
        let above_list = pad + query_h + if content > 0 { gap } else { 0.0 };
        // Without a footer the panel ends with its own padding.
        let below_list = footer_label.as_ref().map_or(pad, |_| gap + footer_h);
        let chrome_h = border_px * 2.0 + above_list + below_list;
        let modal_h = (chrome_h + content_h).min(tallest).round();

        // A narrow window takes room from the side margins first, then from the side padding. Half of
        // the width stays with the content too: a larger font needs wider rows, and it comes with a
        // wider smallest window.
        let widest = (PALETTE_WIDTH * scale).min(window_w);
        let least_query_w = (PALETTE_MIN_QUERY_WIDTH * scale).max(widest * 0.5);
        let least_w = (least_query_w + border_px * 2.0).round();
        let modal_w =
            (window_w - 48.0).max(160.0).max(least_w + wanted_pad * 2.0).min(widest).round();
        let side_pad = wanted_pad.min(((modal_w - least_w) * 0.5).floor().max(0.0));
        let border = Rect {
            x: ((window_w - modal_w) * 0.5).max(0.0).round(),
            y: (window_h * PALETTE_TOP_RATIO)
                .max(PALETTE_TOP_MIN)
                .min((window_h - modal_h).max(0.0))
                .round(),
            w: modal_w,
            h: modal_h,
        };
        let bg = Rect {
            x: border.x + border_px,
            y: border.y + border_px,
            w: (border.w - border_px * 2.0).max(0.0),
            h: (border.h - border_px * 2.0).max(0.0),
        };
        let query_row = Rect {
            x: bg.x + side_pad,
            y: bg.y + pad,
            w: (bg.w - side_pad * 2.0).max(0.0),
            h: query_h,
        };
        let list_top = bg.y + above_list;
        let list = Rect {
            x: query_row.x,
            y: list_top,
            w: query_row.w,
            h: (bg.y + bg.h - below_list - list_top).max(0.0),
        };
        // A panel that holds everything reports the whole height, so rounding never scrolls it.
        let list_height = if content_h <= list.h + 1.0 {
            content
        } else {
            // When: content_h is taller than the list, only whole logical pixels count as visible.
            // Zero would mean that nothing limits the list.
            ((list.h / scale).floor() as usize).max(1)
        };
        palette.set_list_height(list_height);

        let mut layout = PaletteLayout {
            scrim: Rect { x: 0.0, y: 0.0, w: window_w, h: window_h },
            border,
            bg,
            query_row,
            query_editable: is_editable(palette.mode()),
            list,
            headings: Vec::new(),
            rows: Vec::new(),
            selected_row: None,
            query_label: query_label(palette),
            query_placeholder: query_placeholder(palette),
            row_labels: Vec::new(),
            row_shortcuts: Vec::new(),
            row_notes: Vec::new(),
            row_disabled: Vec::new(),
            row_swatches: Vec::new(),
            empty_label,
            empty_hint,
            footer: footer_label.map(|label| PaletteFooter {
                rect: Rect { x: bg.x, y: bg.y + bg.h - footer_h, w: bg.w, h: footer_h },
                label,
                is_error: palette.window_name_error().is_some(),
            }),
        };
        layout.place_lines(palette, scale);
        Some(layout)
    }

    /// Place every line that is at least partly inside the list.
    fn place_lines(&mut self, palette: &CommandPalette, scale: f32) {
        let list = self.list;
        let scroll = palette.scroll_offset() as f32;
        // Both edges are rounded from the list's top, so neighbors share one pixel edge.
        let edge = |offset: usize| list.y + ((offset as f32 - scroll) * scale).round();
        for line in palette.lines() {
            let (top, bottom) = (edge(line.top), edge(line.top + line.height));
            let whole = Rect { x: list.x, y: top, w: list.w, h: bottom - top };
            let Some(rect) = visible_part(whole, list) else {
                // When: visible_part is None, the line is scrolled out of the list.
                continue;
            };
            match line.kind {
                ListLineKind::Heading(label) => {
                    self.headings.push(PaletteHeading { label: label.to_owned(), line: whole });
                }
                ListLineKind::Row(item_index) => {
                    if item_index == palette.selected() {
                        self.selected_row = Some(self.rows.len());
                    }
                    self.rows.push(PaletteRow { item_index, rect, line: whole });
                    self.push_row_text(palette, item_index);
                }
            }
        }
    }

    /// Append what the row of `item_index` shows, in the order the parallel vectors keep.
    fn push_row_text(&mut self, palette: &CommandPalette, item_index: usize) {
        let mut disabled = palette.disabled_reason_for_visible_index(item_index).is_some();
        // The shortcut of a command that cannot run does nothing, so its reason stands in its place.
        let shortcut = palette.shortcut_hint_for_visible_index(item_index).filter(|_| !disabled);
        let mut swatch = None;
        let label = match palette.mode() {
            CommandPaletteMode::StatusSegments => {
                palette.status_segment_rows().get(item_index).map(|row| row.label.clone())
            }
            CommandPaletteMode::Agents => palette.agent_rows().get(item_index).map(|row| {
                disabled = row.kind == AgentRowKind::Info;
                row.label.clone()
            }),
            CommandPaletteMode::Picker => {
                palette.picker_rows().get(item_index).map(|row| row.value.clone())
            }
            CommandPaletteMode::Confirm => palette.confirm_rows().get(item_index).map(|row| {
                disabled = matches!(row, ConfirmRow::Item(_));
                row.label().to_owned()
            }),
            CommandPaletteMode::TabColor => {
                palette.tab_color_choices().get(item_index).map(|choice| {
                    swatch = choice.hex.clone();
                    choice.name.clone()
                })
            }
            CommandPaletteMode::Commands
            | CommandPaletteMode::RenameTab
            | CommandPaletteMode::RenameWindow => {
                palette.label_for_visible_index(item_index).map(str::to_owned)
            }
        };
        // A missing label keeps a blank row, so the later rows stay aligned with their items.
        self.row_labels.push(label.unwrap_or_default());
        self.row_shortcuts.push(shortcut.map(str::to_owned));
        self.row_notes.push(palette.note_for_visible_index(item_index).map(str::to_owned));
        self.row_disabled.push(disabled);
        self.row_swatches.push(swatch);
    }
}

/// Whether the mode's query field is typed into.
fn is_editable(mode: CommandPaletteMode) -> bool {
    !matches!(mode, CommandPaletteMode::TabColor | CommandPaletteMode::Confirm)
}

/// The query field's text: the typed query, or the title of a page that takes no text.
fn query_label(palette: &CommandPalette) -> String {
    match palette.mode() {
        CommandPaletteMode::TabColor => palette.text().color_title(palette.tab_color_title()),
        CommandPaletteMode::Confirm => palette.confirm_title().to_owned(),
        _ => command_palette_query_label(palette, ""),
    }
}

/// What an empty query field asks for; `None` once there is text, or on a page with a title.
fn query_placeholder(palette: &CommandPalette) -> Option<String> {
    if !palette.query().is_empty() {
        // When: palette query already holds text, a placeholder would cover what the user typed.
        return None;
    }
    let text = palette.text();
    let placeholder = match palette.mode() {
        CommandPaletteMode::Commands if palette.tabs_only() => Some(text.tabs_placeholder.as_str()),
        CommandPaletteMode::Commands => Some(text.command_placeholder.as_str()),
        CommandPaletteMode::RenameTab => Some(text.rename_placeholder.as_str()),
        CommandPaletteMode::RenameWindow => Some(text.window_name_placeholder.as_str()),
        CommandPaletteMode::StatusSegments => Some(palette.status_title()),
        CommandPaletteMode::Picker => Some(palette.picker_title()),
        CommandPaletteMode::Agents => Some(palette.agents_title()),
        CommandPaletteMode::TabColor | CommandPaletteMode::Confirm => None,
    };
    placeholder.map(str::to_owned)
}

/// The two lines of a list with nothing to show, or `None` when it has rows or needs no words.
fn empty_state(palette: &CommandPalette) -> Option<(String, String)> {
    let names_or_confirms = matches!(
        palette.mode(),
        CommandPaletteMode::RenameTab
            | CommandPaletteMode::RenameWindow
            | CommandPaletteMode::Confirm
    );
    if names_or_confirms || !palette.is_empty() {
        // When: names_or_confirms holds or the palette has rows, no empty-state words are needed.
        return None;
    }
    let text = palette.text();
    if palette.tabs_only() {
        // When: tabs_only lists nothing, the words are about tabs, with or without a query.
        return Some((text.tabs_empty.clone(), text.tabs_hint.clone()));
    }
    (!palette.query().is_empty()).then(|| (text.no_matches.clone(), text.empty_hint.clone()))
}

/// The footer of the modes whose keys or limits the list cannot show; `None` for the plain command
/// and tab lists.
fn footer_label(palette: &CommandPalette) -> Option<String> {
    let text = palette.text();
    let window_name = match palette.window_name_error() {
        Some(WindowNameError::ControlCharacter) => &text.window_name_controls,
        Some(WindowNameError::TooLong) => &text.window_name_too_long,
        None => &text.window_name_footer,
    };
    let label = match palette.mode() {
        CommandPaletteMode::Commands => None,
        CommandPaletteMode::RenameTab => Some(text.rename_footer.as_str()),
        CommandPaletteMode::RenameWindow => Some(window_name.as_str()),
        CommandPaletteMode::TabColor => Some(text.color_footer.as_str()),
        CommandPaletteMode::Confirm => Some(text.confirm_footer.as_str()),
        CommandPaletteMode::StatusSegments => Some(palette.status_footer()),
        CommandPaletteMode::Picker => Some(palette.picker_footer()),
        CommandPaletteMode::Agents => Some(palette.agents_footer()),
    };
    label.map(str::to_owned)
}

#[cfg(test)]
#[path = "overlays_palette_tests.rs"]
mod overlays_palette_tests;
