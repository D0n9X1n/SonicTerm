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
        for (surface, background) in [
            ("panel", colors.panel),
            ("field", colors.field),
            ("selected", colors.selected),
            ("key", colors.key),
        ] {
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

/// The panel takes the theme's background unchanged, so the palette matches the terminal.
#[test]
fn the_panel_is_the_theme_background_in_every_bundled_theme() {
    for (name, theme) in bundled_themes() {
        let (red, green, blue) = sonicterm_types::theme_hex_rgb(theme.colors.background.0.as_str());
        assert_eq!(PaletteColors::from_theme(&theme).panel, Color::rgb(red, green, blue), "{name}");
    }
}

/// `palette_bg` alone sets the panel; text stays readable and the row visible on it, also when it is
/// as light as the terminal is dark.
#[test]
fn a_theme_can_set_the_panel_apart_from_the_terminal() {
    for (level, hex) in [(0x10, "#101010"), (0x80, "#808080"), (0xf5, "#f5f5f5")] {
        let mut theme = Theme::default();
        theme.colors.palette_bg = Some(sonicterm_cfg::theme::Hex(hex.into()));
        let colors = PaletteColors::from_theme(&theme);
        assert_eq!(colors.panel, Color::rgb(level, level, level));
        assert!(contrast(colors.selected, colors.panel) >= SELECTION_CONTRAST, "{hex}");
        for surface in [colors.panel, colors.field, colors.selected, colors.key] {
            assert!(contrast(colors.label, surface) >= LABEL_CONTRAST, "{hex}: label");
            assert!(contrast(colors.dim, surface) >= HINT_CONTRAST, "{hex}: hint");
        }
    }
}

/// The selected row's label takes the accent where that reads on the fill, else the label color.
#[test]
fn the_selected_label_is_the_accent_only_where_it_reads() {
    let mut theme = Theme::default();
    let colors = PaletteColors::from_theme(&theme);
    assert_eq!(colors.selected_label, colors.accent);
    theme.colors.tab.active_fg = theme.colors.background.clone();
    let colors = PaletteColors::from_theme(&theme);
    assert_eq!(colors.selected_label, colors.label);
    for (name, theme) in bundled_themes() {
        let colors = PaletteColors::from_theme(&theme);
        for surface in [colors.selected, colors.key] {
            let label = contrast(colors.selected_label, surface);
            assert!(label >= LABEL_CONTRAST, "{name}: {label}");
        }
    }
}

/// The selected row is a soft fill: it differs from the panel, but stays far closer to it than the
/// label does. The query field is darker than the panel unless the panel is already black.
#[test]
fn palette_surfaces_are_soft_steps_of_the_theme_background() {
    for (name, theme) in bundled_themes() {
        let colors = PaletteColors::from_theme(&theme);
        let fill = contrast(colors.selected, colors.panel);
        assert!(fill >= SELECTION_CONTRAST, "{name}: the selection is visible: {fill}");
        assert!(fill < 1.8, "{name}: the selection is no solid block: {fill}");
        let black = colors.panel == Color::rgb(0, 0, 0);
        assert!(
            black || luminance(colors.field) < luminance(colors.panel),
            "{name}: the field is sunk"
        );
    }
}

/// A default theme with these two colors.
fn theme_of(background: Color, foreground: Color) -> Theme {
    let hex = |color: Color| {
        sonicterm_cfg::theme::Hex(format!(
            "#{:02x}{:02x}{:02x}",
            color.red, color.green, color.blue
        ))
    };
    let mut theme = Theme::default();
    theme.colors.background = hex(background);
    theme.colors.foreground = hex(foreground);
    theme
}

/// The selected row differs from the panel and text reads on every surface, whatever a theme's
/// background and foreground are: close or equal grays, black, white and saturated colors.
#[test]
fn any_theme_shows_its_selection_and_reads() {
    let channel = [0x00, 0x33, 0x77, 0x80, 0xbb, 0xff];
    let mut backgrounds: Vec<Color> =
        (0..=255).map(|level| Color::rgb(level, level, level)).collect();
    for red in channel {
        for green in channel {
            backgrounds.extend(channel.map(|blue| Color::rgb(red, green, blue)));
        }
    }
    let gray = |level| Color::rgb(level, level, level);
    for background in backgrounds {
        let near = Color::rgb(
            background.red.saturating_add(9),
            background.green.saturating_add(9),
            background.blue.saturating_add(9),
        );
        let foregrounds = [near, background, gray(0), gray(0x80), gray(255), Color::rgb(255, 0, 0)];
        for foreground in foregrounds {
            let colors = PaletteColors::from_theme(&theme_of(background, foreground));
            let fill = contrast(colors.selected, colors.panel);
            let case = format!("{foreground:?} on {background:?}");
            assert!(fill >= SELECTION_CONTRAST, "{case}: the selection is visible: {fill}");
            for surface in [colors.panel, colors.field, colors.selected, colors.key] {
                assert!(contrast(colors.label, surface) >= LABEL_CONTRAST, "{case}: label");
                assert!(contrast(colors.dim, surface) >= HINT_CONTRAST, "{case}: hint");
            }
        }
    }
}
