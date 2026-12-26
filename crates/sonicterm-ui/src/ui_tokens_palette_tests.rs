//! Palette colors keep their contrast and their roles in every bundled theme.

use super::*;

/// Every bundled theme with its file name.
fn bundled_themes() -> Vec<(String, Theme)> {
    let themes = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/themes");
    let mut loaded: Vec<(String, Theme)> = std::fs::read_dir(&themes)
        .expect("bundled themes")
        .map(|entry| {
            let path = entry.expect("theme entry").path();
            let theme = Theme::load_strict(&path).expect("bundled theme parses");
            (path.display().to_string(), theme)
        })
        .collect();
    loaded.sort_by(|left, right| left.0.cmp(&right.0));
    assert!(!loaded.is_empty(), "the bundled themes are read");
    loaded
}

/// In every bundled light and dark theme, labels reach 4.5:1 and dim text 3:1 on the panel, the
/// query field and the selected row, and dim text stays weaker than a label.
#[test]
fn palette_text_is_readable_on_every_surface_of_every_bundled_theme() {
    for (name, theme) in bundled_themes() {
        let colors = PaletteColors::from_theme(&theme);
        for (surface, background) in
            [("panel", colors.panel), ("field", colors.field), ("selected", colors.selected)]
        {
            let label = contrast(colors.label, background);
            let dim = contrast(colors.dim, background);
            assert!(label >= LABEL_CONTRAST, "{name} label on {surface}: {label}");
            assert!(dim >= HINT_CONTRAST, "{name} hint on {surface}: {dim}");
        }
        assert!(
            contrast(colors.dim, colors.panel) < contrast(colors.label, colors.panel),
            "{name}: hints are weaker than labels"
        );
    }
}

/// The selected row is a soft fill: it differs from the panel, but stays far closer to it than the
/// label does. The query field is never lighter than the panel.
#[test]
fn palette_surfaces_are_soft_steps_of_the_theme_background() {
    for (name, theme) in bundled_themes() {
        let colors = PaletteColors::from_theme(&theme);
        let fill = contrast(colors.selected, colors.panel);
        assert!(fill > 1.03, "{name}: the selection is visible: {fill}");
        assert!(fill < 1.8, "{name}: the selection is no solid block: {fill}");
        assert!(luminance(colors.field) <= luminance(colors.panel), "{name}: the field is sunk");
    }
}

/// A theme whose foreground reads poorly on its own background still gets readable labels and hints.
#[test]
fn palette_text_stays_readable_for_a_low_contrast_theme() {
    for (background, foreground) in [("#777777", "#808080"), ("#202020", "#303030")] {
        let mut theme = Theme::default();
        theme.colors.background = sonicterm_cfg::theme::Hex(background.into());
        theme.colors.foreground = sonicterm_cfg::theme::Hex(foreground.into());
        let colors = PaletteColors::from_theme(&theme);
        assert!(contrast(colors.label, colors.selected) >= LABEL_CONTRAST, "{background}");
        assert!(contrast(colors.dim, colors.selected) >= HINT_CONTRAST, "{background}");
    }
}
