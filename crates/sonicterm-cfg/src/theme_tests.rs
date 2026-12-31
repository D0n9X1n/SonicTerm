use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_TMP: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let id = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("sonicterm-{label}-{}-{id}", std::process::id()));
    std::fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn hex_parsing_accepts_hash_or_plain_and_rejects_malformed_values() {
    assert_eq!(Hex("#102030".into()).rgb(), Some((0x10, 0x20, 0x30)));
    assert_eq!(Hex("abcdef".into()).rgba(), Some([0xab, 0xcd, 0xef, 255]));
    for bad in ["", "#123", "#gg0000", "#12345678", "#0é000"] {
        assert_eq!(Hex(bad.into()).color(), None);
    }
}

#[test]
fn color_shift_clamps_amount_and_linear_conversion_covers_both_branches() {
    let from = Color::rgb(0, 10, 128);
    let to = Color::rgb(255, 110, 255);
    assert_eq!(from.shift_toward(to, -1.0), from);
    assert_eq!(from.shift_toward(to, 2.0), to);
    assert_eq!(from.shift_toward(to, 0.5), Color::rgb(128, 60, 192));

    let linear = from.to_rgba_f32_linear(0.5);
    assert_eq!(linear[0], 0.0);
    assert!((linear[1] - (10.0 / 255.0 / 12.92)).abs() < 1e-6);
    assert!((linear[2] - 0.21586).abs() < 1e-4);
    assert_eq!(linear[3], 0.5);
}

#[test]
fn path_resolution_honors_direct_user_then_bundled_precedence() {
    let assets = Path::new("/bundle/assets");
    assert_eq!(
        Theme::resolve_path_with("./theme.toml", assets, None),
        PathBuf::from("./theme.toml")
    );

    let home = temp_dir("theme-path");
    let user_theme = home.join("themes/custom.toml");
    std::fs::create_dir_all(user_theme.parent().unwrap()).unwrap();
    std::fs::write(&user_theme, "x").unwrap();
    assert_eq!(Theme::resolve_path_with("custom", assets, Some(&home)), user_theme);
    assert_eq!(
        Theme::resolve_path_with("missing", assets, Some(&home)),
        assets.join("themes/missing.toml")
    );
    std::fs::remove_dir_all(home).unwrap();
}

#[test]
fn bundled_default_and_accessibility_override_are_stable() {
    let mut theme = Theme::bundled_default();
    assert_eq!(theme.name, "Modified Gruvbox Dark Hard");
    assert_eq!(theme.appearance, Appearance::Dark);
    let before = theme.colors.background.clone();
    theme.apply_accessibility(&AccessibilityConfig::default());
    assert_eq!(theme.colors.background, before);
    theme.apply_accessibility(&AccessibilityConfig { high_contrast: true, ..Default::default() });
    assert_eq!(theme.colors.foreground.0, "#ffffff");
    assert_eq!(theme.colors.background.0, "#000000");
    assert_eq!(theme.colors.palette_bg, None, "the palette is black too");
    // Every tab slot is light text on black, so chrome text stays readable on a light theme too.
    let tab = &theme.colors.tab;
    assert_eq!((tab.bar_bg.0.as_str(), tab.active_bg.0.as_str()), ("#000000", "#000000"));
    assert_eq!((tab.inactive_bg.0.as_str(), tab.hover_bg.0.as_str()), ("#000000", "#333333"));
    assert_eq!((tab.active_fg.0.as_str(), tab.hover_fg.0.as_str()), ("#ffffff", "#ffffff"));
    assert_eq!(tab.inactive_fg.0, "#c0c0c0");
}

/// `palette_bg` is optional: a theme without it still loads and exports without it, and a set one
/// survives the round trip.
#[test]
fn the_palette_background_is_an_optional_theme_key() {
    let mut theme = Theme::bundled_default();
    let exported = toml::to_string_pretty(&theme).unwrap();
    assert!(theme.colors.palette_bg.is_none() && !exported.contains("palette_bg"));
    let set = exported.replace("[colors]\n", "[colors]\npalette_bg = \"#101010\"\n");
    theme.colors.palette_bg = Some(Hex("#101010".into()));
    assert_eq!(toml::from_str::<Theme>(&set).unwrap(), theme);
    assert_eq!(toml::from_str::<Theme>(&toml::to_string_pretty(&theme).unwrap()).unwrap(), theme);
}

#[test]
fn strict_load_export_and_fallback_cover_file_branches() {
    let root = temp_dir("theme-io");
    let src = root.join("source.toml");
    let exported = root.join("exported.toml");
    let theme = Theme::bundled_default();
    theme.export_to_file(&src).unwrap();
    let loaded = Theme::load_strict(&src).unwrap();
    assert_eq!(loaded, theme);
    loaded.export_to_file(&exported).unwrap();
    assert_eq!(Theme::load_strict(&exported).unwrap(), theme);

    let malformed = root.join("bad.toml");
    std::fs::write(&malformed, "not = [valid").unwrap();
    assert!(Theme::load_strict(&malformed).is_err());
    assert_eq!(Theme::load_or_default(&malformed), Theme::bundled_default());
    std::fs::remove_dir_all(root).unwrap();
}

/// Every bundled theme parses strictly, declares the appearance its background implies, and is
/// listed in the Windows installer, whose theme files are named one by one; a theme added to
/// `assets/themes/` without its MSI entry would be missing from Windows installs.
#[test]
fn bundled_themes_parse_and_ship_in_the_windows_installer() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let wix = std::fs::read_to_string(root.join("crates/sonicterm-windows/wix/main.wxs"))
        .expect("read the WiX source");
    let mut light_count = 0;
    for entry in std::fs::read_dir(root.join("assets/themes")).expect("bundled themes") {
        let path = entry.expect("theme entry").path();
        let file_name = path.file_name().and_then(|name| name.to_str()).expect("UTF-8 name");
        let theme = Theme::load_strict(&path).expect("bundled theme parses");
        let (red, green, blue) = theme.colors.background.rgb().expect("background is a color");
        // A background brighter than mid grey is a light theme; the rough luma is enough here.
        let looks_light =
            u32::from(red) * 299 + u32::from(green) * 587 + u32::from(blue) * 114 > 128_000;
        assert_eq!(looks_light, theme.appearance == Appearance::Light, "{file_name} appearance");
        light_count += usize::from(looks_light);
        assert!(wix.contains(&format!("Name='{file_name}'")), "{file_name} is not in main.wxs");
    }
    assert!(light_count >= 4, "light themes are bundled");
}
