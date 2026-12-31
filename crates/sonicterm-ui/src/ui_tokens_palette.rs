//! Colors of the command palette, all taken from theme roles.
//!
//! Every surface is opaque, so the contrast checked here is the contrast on screen. The
//! selected row's fill always differs visibly from the panel, whatever the theme's colors are.

use sonicterm_cfg::theme::{Color, Theme};

/// Least contrast of label text on every palette surface.
pub const LABEL_CONTRAST: f32 = 4.5;

/// Least contrast of dim text (shortcuts, notes, headings, placeholders) on every palette surface.
pub const HINT_CONTRAST: f32 = 3.0;

/// Least contrast of the selected row's fill with the panel around it.
pub const SELECTION_CONTRAST: f32 = 1.15;

/// How far a dark theme's query field sinks from the panel toward black, strongest first.
const DARK_FIELD_STEPS: [f32; 3] = [0.20, 0.10, 0.0];

/// How far a light theme's query field sinks from the panel toward the text, strongest first. A
/// theme whose foreground has little contrast to spare gets a smaller step.
const LIGHT_FIELD_STEPS: [f32; 3] = [0.05, 0.03, 0.0];

/// How far the selected row's fill leaves the panel toward the text, strongest first: a smaller
/// step leaves the label more contrast.
const FILL_STEPS: [f32; 4] = [0.13, 0.10, 0.08, 0.06];

/// How far the fill leaves the panel away from the text, softest first: every step adds to the
/// label's contrast, so the first visible one is enough.
const AWAY_STEPS: [f32; 4] = [0.13, 0.20, 0.30, 0.45];

/// The command palette's colors for one theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaletteColors {
    /// Panel background: the theme's `palette_bg`, else its background.
    pub panel: Color,
    /// Border around the panel, around a field that takes no text, and above the footer.
    pub border: Color,
    /// Query field background, slightly darker than the panel.
    pub field: Color,
    /// Border of a query field that takes text: the theme's accent.
    pub accent: Color,
    /// Fill of the selected row.
    pub selected: Color,
    /// Fill of a shortcut's key caps, between the panel and the selected row's fill.
    pub key: Color,
    /// Row labels and the query.
    pub label: Color,
    /// Label and keys of the selected row: the accent where it reads there, else `label`.
    pub selected_label: Color,
    /// Shortcuts, notes, headings, placeholders and labels that cannot be chosen.
    pub dim: Color,
}

impl PaletteColors {
    /// Resolve the palette's colors from `theme`.
    #[must_use]
    pub fn from_theme(theme: &Theme) -> Self {
        // Colors are read as the terminal draws them, so a malformed value has one meaning.
        let drawn = |hex: &sonicterm_cfg::theme::Hex| {
            let (red, green, blue) = sonicterm_types::theme_hex_rgb(hex.0.as_str());
            Color::rgb(red, green, blue)
        };
        let colors = &theme.colors;
        // The panel is a theme color itself; its border and the scrim around it set it apart. Only
        // the field and the selected row's fill are derived shades.
        let panel = drawn(colors.palette_bg.as_ref().unwrap_or(&colors.background));
        let foreground = drawn(&colors.foreground);
        let dark = luminance(foreground) >= luminance(panel);
        let (white, black) = (Color::rgb(255, 255, 255), Color::rgb(0, 0, 0));
        let sink = if dark { black } else { foreground };
        let field_steps = if dark { DARK_FIELD_STEPS } else { LIGHT_FIELD_STEPS };
        // The theme's own foreground comes first; the later colors serve themes whose foreground
        // cannot reach the contrast on the panel, the field and a visible fill.
        let bright = drawn(if dark { &colors.bright.white } else { &colors.ansi.black });
        let extreme = if dark { white } else { black };
        let other_extreme = if dark { black } else { white };
        let resolved = [foreground, bright, extreme, other_extreme].into_iter().find_map(|label| {
            let away = if luminance(label) >= luminance(panel) { black } else { white };
            // A fill tinted by the theme's foreground comes first. A foreground close to the
            // background makes no visible one, so the label's own color is next, then the side
            // away from the label, which has room whenever the label's side has none.
            let tints = [(foreground, FILL_STEPS), (label, FILL_STEPS), (away, AWAY_STEPS)];
            let reads = |surface: &Color| contrast(label, *surface) >= LABEL_CONTRAST;
            let field =
                field_steps.map(|step| panel.shift_toward(sink, step)).into_iter().find(reads)?;
            tints.into_iter().filter(|_| reads(&panel)).find_map(|(tint, fill_steps)| {
                fill_steps
                    .map(|fill_step| panel.shift_toward(tint, fill_step))
                    .into_iter()
                    .find(|fill| reads(fill) && contrast(*fill, panel) >= SELECTION_CONTRAST)
                    .map(|selected| (label, field, selected))
            })
        });
        // White or black reads on any flat background, so one of the candidates always resolves.
        let (label, field, selected) = resolved.unwrap_or((other_extreme, panel, foreground));
        let readable = |color: &Color| {
            [panel, field, selected]
                .into_iter()
                .all(|surface| contrast(*color, surface) >= HINT_CONTRAST)
        };
        // The theme's muted color when it reads and is weaker than a label, else the weakest mix of
        // label and panel that reads.
        let muted = Some(drawn(&colors.bright.black))
            .filter(|muted| contrast(*muted, panel) < contrast(label, panel) * 0.85);
        let dim = muted
            .into_iter()
            .chain(
                [0.45, 0.40, 0.35, 0.30, 0.25, 0.20, 0.10]
                    .map(|step| label.shift_toward(panel, step)),
            )
            .find(readable)
            .unwrap_or(label);
        let accent = drawn(&colors.tab.active_fg);
        // A shade between two surfaces that text reads on is itself one.
        let key = panel.shift_toward(selected, 0.6);
        let accent_reads =
            [selected, key].iter().all(|surface| contrast(accent, *surface) >= LABEL_CONTRAST);
        Self {
            panel,
            border: panel.shift_toward(foreground, 0.18),
            field,
            accent,
            selected,
            key,
            label,
            selected_label: if accent_reads { accent } else { label },
            dim,
        }
    }
}

/// Relative luminance of an opaque color.
fn luminance(color: Color) -> f32 {
    let [red, green, blue, _] = color.to_rgba_f32_linear(1.0);
    0.2126 * red + 0.7152 * green + 0.0722 * blue
}

/// WCAG contrast ratio of two opaque colors.
#[must_use]
pub fn contrast(first: Color, second: Color) -> f32 {
    let (first, second) = (luminance(first), luminance(second));
    (first.max(second) + 0.05) / (first.min(second) + 0.05)
}

#[cfg(test)]
#[path = "ui_tokens_palette_tests.rs"]
mod ui_tokens_palette_tests;
