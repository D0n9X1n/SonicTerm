use super::*;

/// Icon entries are fail-soft, but a scalar or array cannot stand in for the raw override table.
#[test]
fn tab_icons_rejects_non_table_config_shapes() {
    for value in ["\"icon\"", "42", "1.5", "true", "[]", "[{}]"] {
        assert!(
            toml::from_str::<Config>(&format!("tab_icons = {value}\n")).is_err(),
            "non-table tab_icons accepted: {value}"
        );
    }
}

/// An omitted or empty override table stays absent in saved defaults and resolves to no overrides.
#[test]
fn tab_icons_default_table_is_empty_and_omitted_from_serialization() {
    for config in [
        Config::default(),
        toml::from_str::<Config>("").unwrap(),
        toml::from_str::<Config>("[tab_icons]\n").unwrap(),
    ] {
        assert!(config.tab_icons.is_empty());
        let saved: toml::Table = toml::from_str(&config.to_toml().unwrap()).unwrap();
        assert!(!saved.contains_key("tab_icons"));
        let (icons, warnings) = crate::tab_icons::resolve_tab_icons(&config.tab_icons);
        assert!(icons.is_empty());
        assert!(warnings.is_empty());
    }
}

/// Canonical saves preserve rejected raw values and keys; deriving icons never serializes warnings or normalized state.
#[test]
fn tab_icons_roundtrip_preserves_invalid_raw_entries_and_resolution_is_pure() {
    let source = concat!(
        "theme = 'dracula'\n",
        "[terminal]\nscrollback = 4321\n",
        "[tab_icons]\n",
        "'C:\\Tools\\-CUSTOM.EXE' = '\u{f120}'\n",
        "badnumber = 42\n",
        "badbool = false\n",
        "badarray = ['one', 'two']\n",
        "badtable = { nested = true }\n",
        "emptyglyph = ''\n",
        "multiglyph = '\u{f120}\u{f121}'\n",
        "forbidden = '#'\n",
        "'-.EXE' = '\u{e0b0}'\n",
        "'CARGO.EXE' = '\u{e0b1}'\n",
        "cargo = 42\n",
    );
    let config: Config = toml::from_str(source).unwrap();
    let source_table: toml::Table = toml::from_str(source).unwrap();
    let raw = source_table["tab_icons"].as_table().unwrap();
    assert_eq!(&config.tab_icons, raw);
    assert!(!config.extra.contains_key("tab_icons"), "tab_icons is a recognized field");
    let before = config.to_toml().unwrap();
    let (icons, warnings) = crate::tab_icons::resolve_tab_icons(&config.tab_icons);
    assert_eq!(icons, std::collections::BTreeMap::from([("custom".to_string(), '\u{f120}')]));
    assert_eq!(warnings.len(), 10);
    assert_eq!(config.to_toml().unwrap(), before);
    let restored: Config = toml::from_str(&before).unwrap();
    assert_eq!(&restored.tab_icons, raw);
    assert_eq!(restored, config);
    assert_eq!(restored.theme, "dracula");
    assert_eq!(restored.terminal.scrollback, 4321);
    assert_eq!(crate::tab_icons::resolve_tab_icons(&restored.tab_icons), (icons, warnings));
}

fn tab_icons_startup_config_file(test_label: &str) -> PathBuf {
    use std::io::Write;

    let nonce =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    // Parallel loader tests keep distinct paths even when the clock returns the same instant.
    let path = std::env::temp_dir()
        .join(format!("sonicterm-tab-icons-{test_label}-{}-{nonce}.toml", std::process::id()));
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).unwrap();
    file.write_all(
        concat!(
            "theme = 'dracula'\n",
            "[terminal]\nscrollback = 4321\n",
            "[status_line.segment.mem]\ncolour = 'red'\n",
            "[tab_icons]\n",
            "good = '\u{e0b0}'\n",
            "'CARGO.EXE' = '\u{e0b1}'\n",
            "cargo = 42\n",
            "emptyglyph = ''\n",
            "badvalue = false\n",
            "'' = '\u{e0b2}'\n",
        )
        .as_bytes(),
    )
    .unwrap();
    path
}

fn assert_tab_icons_startup_warnings(config: &Config, warnings: &[String]) {
    assert_eq!(config.theme, "dracula", "invalid icons must not replace unrelated config");
    assert_eq!(config.terminal.scrollback, 4321);
    assert_eq!(warnings.first().map(String::as_str), Some("earlier warning"));
    assert_eq!(
        warnings.len(),
        7,
        "five rejected icon entries, one status warning, and the caller's warning: {warnings:?}"
    );
    assert_eq!(warnings.iter().filter(|warning| warning.contains("tab_icons")).count(), 5);
    assert_eq!(
        warnings
            .iter()
            .filter(|warning| warning.contains("status_line.segment.mem.colour"))
            .count(),
        1
    );
    for raw_key in ["CARGO.EXE", "emptyglyph", "badvalue"] {
        assert_eq!(warnings.iter().filter(|warning| warning.contains(raw_key)).count(), 1);
    }
}

/// Startup collection appends one warning per rejected icon without losing prior diagnostics or settings.
#[test]
fn tab_icons_startup_collecting_warns_once_per_rejected_entry() {
    let path = tab_icons_startup_config_file("collecting");
    let mut warnings = vec!["earlier warning".to_string()];
    let config = Config::load_or_default_collecting(&path, &mut warnings);
    std::fs::remove_file(path).unwrap();
    assert_tab_icons_startup_warnings(&config, &warnings);
}

/// Reporting startup distinguishes invalid entries from a fatal parse error and still appends their warnings.
#[test]
fn tab_icons_startup_reporting_warns_once_per_rejected_entry() {
    let path = tab_icons_startup_config_file("reporting");
    let mut warnings = vec!["earlier warning".to_string()];
    let (config, error) = Config::load_or_default_reporting(&path, &mut warnings);
    std::fs::remove_file(path).unwrap();
    assert!(error.is_none(), "individual icon rejections are not config load failures");
    assert_tab_icons_startup_warnings(&config, &warnings);
}

#[test]
fn keypad_mode_defaults_auto_and_round_trips_supported_values() {
    // Existing configs retain negotiated keypad behavior; numeric input requires an explicit choice.
    assert_eq!(Config::default().terminal.keypad_mode, KeypadMode::Auto);
    assert_eq!(toml::from_str::<Config>("").unwrap().terminal.keypad_mode, KeypadMode::Auto);
    for (name, expected) in [("auto", KeypadMode::Auto), ("numeric", KeypadMode::Numeric)] {
        let config: Config =
            toml::from_str(&format!("[terminal]\nkeypad_mode = \"{name}\"\n")).unwrap();
        assert_eq!(config.terminal.keypad_mode, expected);
        assert!(config.to_toml().unwrap().contains(&format!("keypad_mode = \"{name}\"")));
    }
    assert!(toml::from_str::<Config>("[terminal]\nkeypad_mode = \"unknown\"\n").is_err());
    let template = default_config_template();
    assert!(template.contains("keypad_mode = \"auto\""));
    assert!(template.contains("numeric"));
}

#[test]
fn default_terminal_term_program_is_sonicterm() {
    let cfg = Config::default();
    assert_eq!(cfg.terminal.term_program, "SonicTerm");
}

/// Nothing is listed by default, both lists keep the user's order, and the starter's commented
/// examples are valid values.
#[test]
fn font_fallback_and_features_default_to_none_and_keep_their_order() {
    let defaults = Config::default().font;
    assert!(defaults.fallback.is_empty() && defaults.features.is_empty());
    let font = |text: &str| toml::from_str::<Config>(text).expect("valid font table").font;
    assert_eq!(font("[font]\nsize = 13.0\n"), defaults);
    let listed = font("[font]\nfallback = [\"B\", \"A\"]\nfeatures = [\"-calt\", \"ss01\"]\n");
    assert_eq!(listed.fallback, ["B", "A"]);
    assert_eq!(listed.features, ["-calt", "ss01"]);
    let template = default_config_template();
    let examples: Vec<_> = template
        .lines()
        .filter_map(|line| line.strip_prefix("# "))
        .filter(|line| line.starts_with("fallback = ") || line.starts_with("features = "))
        .collect();
    assert_eq!(examples.len(), 2);
    let shown = font(&format!("[font]\n{}\n", examples.join("\n")));
    assert!(!shown.fallback.is_empty() && !shown.features.is_empty());
}

#[test]
fn font_weight_scale_defaults_to_identity_and_is_documented() {
    let cfg = Config::default();
    assert_eq!(cfg.font.weight_scale, 1.0);
    assert!(default_config_template().contains("weight_scale = 1"));
}

#[test]
fn font_weight_scale_rejects_non_finite_and_out_of_range_values() {
    for value in [f32::NAN, f32::INFINITY, 0.0, 0.49, 5.01] {
        let font = FontConfig { weight_scale: value, ..FontConfig::default() };
        assert_eq!(font.effective_weight_scale(), 1.0);
    }
    let font = FontConfig { weight_scale: 1.1, ..FontConfig::default() };
    assert_eq!(font.effective_weight_scale(), 1.1);
    // Guards the range extension: the renderer and font-stack clamps must
    // accept the same span, otherwise a value valid here is silently reset
    // to 1.0 further down the pipeline.
    for value in [2.5, 5.0] {
        let font = FontConfig { weight_scale: value, ..FontConfig::default() };
        assert_eq!(font.effective_weight_scale(), value);
    }
}

/// LCD coverage is opt-in and all three portable configuration values round-trip.
#[test]
fn subpixel_aa_defaults_off_and_parses_lowercase_modes() {
    assert_eq!(Config::default().font.subpixel_aa, SubpixelAaMode::Off);

    for (value, expected) in
        [("off", SubpixelAaMode::Off), ("rgb", SubpixelAaMode::Rgb), ("bgr", SubpixelAaMode::Bgr)]
    {
        let config: Config = toml::from_str(&format!("[font]\nsubpixel_aa = \"{value}\"\n"))
            .expect("supported subpixel AA mode parses");
        assert_eq!(config.font.subpixel_aa, expected);
        assert!(config
            .to_toml()
            .expect("serialize config")
            .contains(&format!("subpixel_aa = \"{value}\"")));
    }
}

#[test]
fn default_warm_window_pool_keeps_one_spare() {
    let cfg = Config::default();
    assert_eq!(cfg.window.warm_window_pool, 1);
    let template = default_config_template();
    assert!(template.contains("warm_window_pool = 1"));
    assert!(template.contains("0 disables"));
}

/// The titlebar is integrated by default on macOS and native elsewhere; the file chooses either,
/// an unknown value fails the load like any other enum, and the starter template documents it.
#[test]
fn the_titlebar_mode_has_a_platform_default_and_rejects_unknown_values() {
    // Integrated on macOS and Windows; Linux keeps its system titlebar.
    let expected = if cfg!(any(target_os = "macos", target_os = "windows")) {
        TitlebarMode::Integrated
    } else {
        TitlebarMode::Native
    };
    assert_eq!(Config::default().window.titlebar, expected);
    // A file written before the key existed, with a [window] table but no titlebar, gets the
    // platform default too, so an upgraded macOS install opens integrated.
    let omitted: Config =
        toml::from_str("[window]\ndecorations = true\n").expect("titlebar is optional");
    assert_eq!(omitted.window.titlebar, expected);
    let integrated: Config =
        toml::from_str("[window]\ntitlebar = \"integrated\"\n").expect("integrated parses");
    assert_eq!(integrated.window.titlebar, TitlebarMode::Integrated);
    let native: Config =
        toml::from_str("[window]\ntitlebar = \"native\"\n").expect("native parses");
    assert_eq!(native.window.titlebar, TitlebarMode::Native);
    assert!(toml::from_str::<Config>("[window]\ntitlebar = \"hidden\"\n").is_err());
    assert!(default_config_template().contains("titlebar = "));
}

/// Local target and contextual bare-name activation are default-on and documented kill switches.
#[test]
fn clickable_local_target_switches_default_on_and_parse_independently() {
    let defaults = Config::default();
    assert!(defaults.terminal.clickable_local_targets);
    assert!(defaults.terminal.clickable_bare_names);
    let template = default_config_template();
    assert!(template.contains("clickable_local_targets = true"));
    assert!(template.contains("clickable_bare_names = true"));

    let cfg: Config = toml::from_str(
        r#"
[terminal]
clickable_local_targets = false
clickable_bare_names = true
"#,
    )
    .unwrap();
    assert!(!cfg.terminal.clickable_local_targets);
    assert!(cfg.terminal.clickable_bare_names);
}

/// The cursor jumps by default; `smooth` parses, the template documents the default, and an
/// unknown value is refused rather than read as `none`.
#[test]
fn cursor_animation_defaults_to_none_and_parses_smooth() {
    assert_eq!(Config::default().terminal.cursor_animation, CursorAnimation::None);
    assert!(default_config_template().contains("cursor_animation = \"none\""));
    let parsed: Config = toml::from_str("[terminal]\ncursor_animation = \"smooth\"\n").unwrap();
    assert_eq!(parsed.terminal.cursor_animation, CursorAnimation::Smooth);
    assert!(toml::from_str::<Config>("[terminal]\ncursor_animation = \"bounce\"\n").is_err());
}

/// Both the built-in default and the generated file keep ten thousand rows of history.
#[test]
fn default_scrollback_is_ten_thousand_rows() {
    assert_eq!(Config::default().terminal.scrollback, 10_000);
    assert!(default_config_template().contains("\nscrollback = 10000\n"));
}

#[test]
fn default_cursor_does_not_blink() {
    let cfg = Config::default();
    assert!(!cfg.terminal.cursor_blink);
    assert!(default_config_template().contains("cursor_blink = false"));
}

#[test]
fn parses_terminal_term_program_override() {
    let cfg: Config = toml::from_str(
        r#"
[terminal]
term_program = "WezTerm"
"#,
    )
    .unwrap();
    assert_eq!(cfg.terminal.term_program, "WezTerm");
    assert_eq!(cfg.terminal.scrollback, TerminalConfig::default().scrollback);
}

#[test]
fn default_config_paths_live_under_dot_sonicterm() {
    let dir = default_config_dir().expect("home dir should exist in tests");
    assert!(dir.ends_with(".sonicterm"));
    assert_eq!(Config::default_path().unwrap(), dir.join("sonicterm.toml"));
}

/// Canonical typed serialization intentionally omits source-only TOML state.
#[test]
fn canonical_toml_is_not_a_format_preserving_persistence_path() {
    let config: Config = toml::from_str(concat!(
        "# source comment\n",
        "future_top = \"source only\"\n",
        "[font]\n",
        "size = 13\n",
        "future_font = true\n",
    ))
    .unwrap();

    let canonical = config.to_toml().unwrap();
    assert!(!canonical.contains("source comment"));
    assert!(canonical.contains("future_top"));
    assert!(!canonical.contains("future_font"));
    assert!(canonical.contains("size = 13"));
}

#[test]
fn legacy_glyph_fit_values_parse_without_remaining_active_config() {
    // Contract: old v1/v2 files keep loading after the never-wired switch leaves the schema.
    for value in ["v1", "v2"] {
        let cfg: Config = toml::from_str(&format!(
            "[render]\nglyph_fit = \"{value}\"\nalt_screen_bg_fill = \"v2\"\n"
        ))
        .unwrap();

        assert_eq!(cfg.render.alt_screen_bg_fill, RenderImpl::V2);
        assert!(!cfg.to_toml().unwrap().contains("glyph_fit"));
    }
    assert!(!default_config_template().contains("glyph_fit"));
}

#[test]
fn seeding_user_examples_writes_theme_and_platform_keymaps() {
    let nonce =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "sonicterm-config-seed-{}-{}",
        std::process::id(),
        nonce
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    seed_user_examples(&dir).unwrap();
    assert!(dir.join("themes/wezterm.toml").exists());
    assert!(dir.join("keymaps/sonicterm-macos.toml").exists());
    assert!(dir.join("keymaps/sonicterm-windows.toml").exists());
    assert!(dir.join("keymaps/sonicterm-linux.toml").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

pub(super) fn font_persist_test_dir(label: &str) -> std::path::PathBuf {
    let nonce =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir()
        .join(format!("sonicterm-config-font-persist-{label}-{}-{nonce}", std::process::id(),));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `quit_on_last_window_close` is accepted and ignored: a config that sets it
/// to `false` still loads, and the parsed value survives. Removing the field
/// would break this test, so that removal needs an explicit decision.
#[test]
fn quit_on_last_window_close_false_still_loads() {
    let cfg: Config = toml::from_str("quit_on_last_window_close = false\n").unwrap();
    assert!(!cfg.quit_on_last_window_close);
    assert!(Config::default().quit_on_last_window_close);
}

/// A one-letter title gets a comfortable tab and a long title a roomier cap: the tab width
/// limits default to 240 and 320 logical pixels, with or without a config file.
#[test]
fn tab_width_limits_default_to_240_and_320() {
    let defaults = Config::default();
    assert_eq!((defaults.tab_min_width, defaults.tab_max_width), (240.0, 320.0));
    let parsed: Config = toml::from_str("").unwrap();
    assert_eq!((parsed.tab_min_width, parsed.tab_max_width), (240.0, 320.0));
}

/// Each width key parses on its own, as a float or an integer, and a key the config omits
/// keeps its default.
#[test]
fn tab_width_keys_parse_whether_present_or_missing() {
    let min_only: Config = toml::from_str("tab_min_width = 180.0\n").unwrap();
    assert_eq!((min_only.tab_min_width, min_only.tab_max_width), (180.0, 320.0));
    let max_only: Config = toml::from_str("tab_max_width = 400\n").unwrap();
    assert_eq!((max_only.tab_min_width, max_only.tab_max_width), (240.0, 400.0));
    let both: Config = toml::from_str("tab_min_width = 200\ntab_max_width = 260\n").unwrap();
    assert_eq!((both.tab_min_width, both.tab_max_width), (200.0, 260.0));
}

/// An unset `clickable_path_max_chars` defaults to 1024, the template documents it, and values clamp to 1..=1024.
#[test]
fn clickable_path_max_chars_defaults_and_clamps() {
    let defaults = Config::default();
    assert_eq!(defaults.terminal.clickable_path_max_chars, DEFAULT_CLICKABLE_PATH_CHARS);
    assert_eq!(DEFAULT_CLICKABLE_PATH_CHARS, 1024);
    assert!(default_config_template().contains("clickable_path_max_chars = 1024"));
    // A config without the key keeps the default.
    let unset: Config = toml::from_str("[terminal]\nclickable_bare_names = true\n").unwrap();
    assert_eq!(unset.terminal.effective_clickable_path_max_chars(), 1024);
    for (configured, effective) in [(0, 1), (1, 1), (200, 200), (1024, 1024), (5000, 1024)] {
        let cfg: Config =
            toml::from_str(&format!("[terminal]\nclickable_path_max_chars = {configured}\n"))
                .unwrap();
        assert_eq!(cfg.terminal.effective_clickable_path_max_chars(), effective, "{configured}");
    }
    assert_eq!(MAX_CLICKABLE_PATH_CHARS, 1024);
}

/// A non-empty `SONICTERM_CONFIG_DIR` replaces `~/.sonicterm`, so a diagnostic
/// run reads and writes only its scratch copy of the config.
#[test]
fn config_dir_override_replaces_the_default() {
    let dir = config_dir_with(|name| match name {
        CONFIG_DIR_ENV => Some("/scratch/config".into()),
        "HOME" => Some("/home/user".into()),
        _ => None,
    });
    assert_eq!(dir, Some(PathBuf::from("/scratch/config")));
}

/// An empty override is ignored and the home directory decides, as before.
#[test]
fn empty_config_dir_override_falls_back_to_home() {
    let dir = config_dir_with(|name| match name {
        CONFIG_DIR_ENV => Some("".into()),
        "HOME" => Some("/home/user".into()),
        _ => None,
    });
    assert_eq!(dir, Some(PathBuf::from("/home/user/.sonicterm")));
}

/// With no override and no home directory there is no config directory, which
/// callers already handle by running on defaults.
#[test]
fn config_dir_is_none_without_override_or_home() {
    assert_eq!(config_dir_with(|_| None), None);
}

#[test]
fn load_strict_rejects_an_invalid_status_line_and_template_resolves() {
    // An invalid `[status_line]` fails the whole load; the starter template's table is the default.
    let dir = font_persist_test_dir("status-line-invalid");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("sonicterm.toml");
    std::fs::write(&path, "[status_line]\nupdate_interval_ms = 1\n").unwrap();
    assert!(Config::load_strict(&path).is_err());
    let mut warnings = Vec::new();
    let fallback = Config::load_or_default_collecting(&path, &mut warnings);
    assert_eq!(fallback.status_line, crate::status_line::StatusLineConfig::default());
    assert_eq!(warnings.len(), 1);
    std::fs::write(&path, "[status_line.segment.mem]\ncolour = \"red\"\n").unwrap();
    let mut warnings = Vec::new();
    let _ = Config::load_or_default_collecting(&path, &mut warnings);
    assert_eq!(warnings.len(), 1, "unknown keys are reported once per load");
    assert!(warnings[0].contains("status_line.segment.mem.colour"));
    let template: Config = toml::from_str(&default_config_template()).unwrap();
    assert_eq!(template.status_line, crate::status_line::StatusLineConfig::default());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn program_notification_keys_default_on_and_reject_unknown_values() {
    // OSC 9 goes to the app and progress mirrors to the taskbar by default; a misspelled
    // delivery fails the load rather than silently turning notifications off.
    let defaults = NotificationsConfig::default();
    assert_eq!(defaults.osc9, Osc9Delivery::App);
    assert!(defaults.taskbar_progress);
    let parsed: Config =
        toml::from_str("[notifications]\nosc9 = \"off\"\ntaskbar_progress = false\n").unwrap();
    assert_eq!(parsed.notifications.osc9, Osc9Delivery::Off);
    assert!(!parsed.notifications.taskbar_progress);
    let desktop: Config = toml::from_str("[notifications]\nosc9 = \"desktop\"\n").unwrap();
    assert_eq!(desktop.notifications.osc9, Osc9Delivery::Desktop);
    assert!(toml::from_str::<Config>("[notifications]\nosc9 = \"toast\"\n").is_err());
}

/// A fresh config names the host's own monospace family, never a bundled font, so an
/// unconfigured install renders with a face the platform already provides.
#[test]
fn default_font_family_is_the_platform_monospace() {
    let expected = if cfg!(target_os = "macos") {
        "Menlo"
    } else if cfg!(windows) {
        "Cascadia Mono"
    } else {
        "monospace"
    };
    assert_eq!(DEFAULT_FONT_FAMILY, expected);
    assert_eq!(FontConfig::default().family, expected);
    assert_eq!(Config::default().font.family, expected);
}

/// Only text that names `[font] family` sets it: the starter template leaves the family to the
/// platform default, and text that does not parse counts as setting one.
#[test]
fn only_a_named_family_sets_the_font_family() {
    assert!(!Config::sets_font_family(&default_config_template()));
    assert!(!Config::sets_font_family(""));
    assert!(!Config::sets_font_family("[font]\nsize = 14.0\n"));
    assert!(Config::sets_font_family("[font]\nfamily = \"Monaco\"\n"));
    assert!(Config::sets_font_family("[font\nfamily = "));
    let template: Config = toml::from_str(&default_config_template()).unwrap();
    assert_eq!(template.font.family, DEFAULT_FONT_FAMILY);
}

/// `[terminal] osc52` defaults to `"allow"`, parses `"ask"` and `"deny"`, and refuses any other
/// value.
#[test]
fn osc52_policy_defaults_to_allow_and_parses_each_value() {
    use crate::config::Osc52Policy;
    assert_eq!(Config::default().terminal.osc52, Osc52Policy::Allow);
    for (name, expected) in [("ask", Osc52Policy::Ask), ("deny", Osc52Policy::Deny)] {
        let parsed: Config = toml::from_str(&format!("[terminal]\nosc52 = \"{name}\"\n")).unwrap();
        assert_eq!(parsed.terminal.osc52, expected, "{name}");
    }
    assert!(toml::from_str::<Config>("[terminal]\nosc52 = \"yes\"\n").is_err());
    assert!(crate::config::default_config_template().contains("\nosc52 = \"allow\"\n"));
}

/// `[terminal] osc52_read` defaults to `"ask"`, parses each policy, refuses any other value, and
/// the starter template names the default.
#[test]
fn osc52_read_policy_defaults_to_ask_and_parses_each_value() {
    use crate::config::Osc52ReadPolicy;
    assert_eq!(Config::default().terminal.osc52_read, Osc52ReadPolicy::Ask);
    for (name, expected) in [
        ("ask", Osc52ReadPolicy::Ask),
        ("allow", Osc52ReadPolicy::Allow),
        ("deny", Osc52ReadPolicy::Deny),
    ] {
        let parsed: Config =
            toml::from_str(&format!("[terminal]\nosc52_read = \"{name}\"\n")).unwrap();
        assert_eq!(parsed.terminal.osc52_read, expected, "{name}");
    }
    assert!(toml::from_str::<Config>("[terminal]\nosc52_read = \"yes\"\n").is_err());
    assert!(crate::config::default_config_template().contains("\nosc52_read = \"ask\"\n"));
}

/// The starter template is written only into an absent file: a config that already exists,
/// such as one another writer created a moment earlier, keeps its bytes.
#[test]
fn the_starter_template_never_replaces_an_existing_config() {
    let dir = font_persist_test_dir("starter-absent-only");
    let path = dir.join("sonicterm.toml");
    super::write_template_if_absent(&path).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), default_config_template());
    std::fs::write(&path, "# mine\n").unwrap();
    super::write_template_if_absent(&path).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "# mine\n", "the existing file is kept");
    let _ = std::fs::remove_dir_all(dir);
}

/// Option keeps composing characters unless the user picks a side to act as Alt; every value
/// parses on every platform, so one shared config file loads everywhere, and others fail the load.
#[test]
fn macos_option_as_alt_defaults_none_and_round_trips() {
    assert_eq!(Config::default().terminal.macos_option_as_alt, OptionAsAlt::None);
    for (name, expected) in [
        ("none", OptionAsAlt::None),
        ("left", OptionAsAlt::Left),
        ("right", OptionAsAlt::Right),
        ("both", OptionAsAlt::Both),
    ] {
        let config: Config =
            toml::from_str(&format!("[terminal]\nmacos_option_as_alt = \"{name}\"\n")).unwrap();
        assert_eq!(config.terminal.macos_option_as_alt, expected);
        assert!(config.to_toml().unwrap().contains(&format!("macos_option_as_alt = \"{name}\"")));
    }
    assert!(toml::from_str::<Config>("[terminal]\nmacos_option_as_alt = \"meta\"\n").is_err());
    assert!(default_config_template().contains("macos_option_as_alt = \"none\""));
}

/// `[terminal] click_to_move` defaults to `"any-prompt"`, parses `"declared"` and `"off"`, refuses
/// any other value, and the shipped template names the default.
#[test]
fn click_to_move_defaults_to_any_prompt_and_parses_each_mode() {
    use crate::config::ClickToMove;
    assert_eq!(Config::default().terminal.click_to_move, ClickToMove::AnyPrompt);
    for (text, mode) in [
        ("any-prompt", ClickToMove::AnyPrompt),
        ("declared", ClickToMove::Declared),
        ("off", ClickToMove::Off),
    ] {
        let parsed: Config =
            toml::from_str(&format!("[terminal]\nclick_to_move = \"{text}\"\n")).unwrap();
        assert_eq!(parsed.terminal.click_to_move, mode, "{text}");
    }
    assert!(toml::from_str::<Config>("[terminal]\nclick_to_move = \"always\"\n").is_err());
    assert!(crate::config::default_config_template().contains("click_to_move = \"any-prompt\""));
}

/// `[terminal] confirm_close` asks about running programs by default, loads each policy, refuses
/// any other value, and the template names the default.
#[test]
fn confirm_close_defaults_to_running_and_parses_each_policy() {
    use crate::config::ConfirmClose;
    assert_eq!(Config::default().terminal.confirm_close, ConfirmClose::Running);
    for (text, policy) in [
        ("running", ConfirmClose::Running),
        ("never", ConfirmClose::Never),
        ("always", ConfirmClose::Always),
    ] {
        let parsed: Config =
            toml::from_str(&format!("[terminal]\nconfirm_close = \"{text}\"\n")).unwrap();
        assert_eq!(parsed.terminal.confirm_close, policy, "{text}");
    }
    assert!(toml::from_str::<Config>("[terminal]\nconfirm_close = \"ask\"\n").is_err());
    let template = crate::config::default_config_template();
    assert!(template.contains("\nconfirm_close = \"running\"\n"));
}

/// `[terminal] copy_on_select` is on only where it writes a primary selection, both values load,
/// and the template names this platform's default.
#[test]
fn copy_on_select_defaults_to_the_platforms_habit() {
    let default = Config::default().terminal.copy_on_select;
    assert_eq!(default, cfg!(target_os = "linux"));
    for value in [true, false] {
        let parsed: Config =
            toml::from_str(&format!("[terminal]\ncopy_on_select = {value}\n")).unwrap();
        assert_eq!(parsed.terminal.copy_on_select, value);
    }
    let documented = format!("\ncopy_on_select = {default}\n");
    assert!(crate::config::default_config_template().contains(&documented));
}

/// `clipboard_write_limit_bytes` defaults to 64 MiB, the template documents it, and values clamp
/// to at most 512 MiB, so one program write can never stage more than that in memory.
#[test]
fn clipboard_write_limit_defaults_and_clamps() {
    let defaults = Config::default();
    assert_eq!(defaults.terminal.clipboard_write_limit_bytes, DEFAULT_CLIPBOARD_WRITE_LIMIT_BYTES);
    assert_eq!(DEFAULT_CLIPBOARD_WRITE_LIMIT_BYTES, 64 * 1024 * 1024);
    assert!(default_config_template().contains("clipboard_write_limit_bytes = 67108864"));
    let unset: Config = toml::from_str("[terminal]\nosc52 = \"allow\"\n").unwrap();
    assert_eq!(unset.terminal.effective_clipboard_write_limit_bytes(), 64 * 1024 * 1024);
    for (configured, effective) in [(0, 0), (1024, 1024), (usize::MAX, 512 * 1024 * 1024)] {
        let cfg: Config =
            toml::from_str(&format!("[terminal]\nclipboard_write_limit_bytes = {configured}\n"))
                .unwrap();
        assert_eq!(cfg.terminal.effective_clipboard_write_limit_bytes(), effective);
    }
    assert_eq!(MAX_CLIPBOARD_WRITE_LIMIT_BYTES, 512 * 1024 * 1024);
}

/// `[terminal] shell_args` is a list of strings beside `shell`. A file without it loads with none,
/// and a single string, which would have to be split somewhere, fails the load.
#[test]
fn shell_args_parse_as_a_list_and_default_to_none() {
    let load = |text: &str| toml::from_str::<Config>(text);
    let config =
        load("[terminal]\nshell = \"wsl.exe\"\nshell_args = [\"-d\", \"Ubuntu\"]\n").unwrap();
    assert_eq!(config.terminal.shell_args, ["-d", "Ubuntu"]);
    let old = load("[terminal]\nshell = \"zsh\"\n").unwrap();
    assert!(old.terminal.shell_args.is_empty());
    assert!(load("[terminal]\nshell_args = \"-d Ubuntu\"\n").is_err());
}
