//! Colors of the command palette, all taken from theme roles.
//!
//! Every surface is opaque, so the contrast checked here is the contrast on screen.

use sonicterm_cfg::theme::{Color, Theme};

/// Least contrast of label text on every palette surface.
pub const LABEL_CONTRAST: f32 = 4.5;

/// Least contrast of dim text (shortcuts, notes, headings, placeholders) on every palette surface.
pub const HINT_CONTRAST: f32 = 3.0;

/// How far the panel is raised from the terminal background, strongest first. A theme whose
/// foreground has little contrast to spare gets a smaller step.
const PANEL_STEPS: [f32; 3] = [0.05, 0.03, 0.0];

/// How far the selected row's fill leaves the panel, strongest first.
const FILL_STEPS: [f32; 4] = [0.13, 0.10, 0.08, 0.06];

/// The command palette's colors for one theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaletteColors {
    /// Panel background.
    pub panel: Color,
    /// Border around the panel, around a field that takes no text, and above the footer.
    pub border: Color,
    /// Query field background, slightly darker than the panel.
    pub field: Color,
    /// Border of a query field that takes text: the theme's accent.
    pub accent: Color,
    /// Fill of the selected row.
    pub selected: Color,
    /// Row labels and the query.
    pub label: Color,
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
        let background = drawn(&colors.background);
        let foreground = drawn(&colors.foreground);
        let dark = luminance(foreground) >= luminance(background);
        // A dark theme raises the panel and keeps its background for the field; a light theme keeps
        // its background for the panel and sinks the field.
        let surfaces = |step: f32| match (background.shift_toward(foreground, step), dark) {
            (raised, true) => (raised, background),
            (sunk, false) => (background, sunk),
        };
        let (white, black) = (Color::rgb(255, 255, 255), Color::rgb(0, 0, 0));
        // The theme's own foreground is preferred over a stronger surface; the later colors serve
        // themes whose foreground cannot reach the contrast on any of the steps.
        let bright = drawn(if dark { &colors.bright.white } else { &colors.ansi.black });
        let extreme = if dark { white } else { black };
        let steps =
            || PANEL_STEPS.into_iter().flat_map(|panel| FILL_STEPS.map(|fill| (panel, fill)));
        let resolved = [foreground, bright, extreme].into_iter().find_map(|label| {
            steps().find_map(|(panel_step, fill_step)| {
                let (panel, field) = surfaces(panel_step);
                let selected = panel.shift_toward(foreground, fill_step);
                [panel, field, selected]
                    .into_iter()
                    .all(|surface| contrast(label, surface) >= LABEL_CONTRAST)
                    .then_some((label, panel, field, selected))
            })
        });
        let (label, panel, field, selected) = resolved.unwrap_or_else(|| {
            // A mid-gray background leaves only flat surfaces and the stronger extreme.
            let white_reads = contrast(white, background) >= contrast(black, background);
            let label = if white_reads { white } else { black };
            (label, background, background, background)
        });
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
        Self {
            panel,
            border: panel.shift_toward(foreground, 0.18),
            field,
            accent: drawn(&colors.tab.active_fg),
            selected,
            label,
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
