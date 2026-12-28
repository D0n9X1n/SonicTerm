use super::*;
use crate::app::StartupLoads;
use sonicterm_cfg::{
    config::Config,
    keymap::Keymap,
    theme::{Hex, Theme},
};

/// Write a theme file named `name` with `background` and `appearance` into `dir`'s themes.
fn write_theme(dir: &std::path::Path, name: &str, appearance: Appearance, background: &str) {
    let mut theme = Theme::bundled_default();
    theme.name = name.into();
    theme.appearance = appearance;
    theme.colors.background = Hex(background.into());
    theme.export_to_file(&dir.join(format!("themes/{name}.toml"))).expect("theme writes");
}

/// An App on `theme` with a main and a child window, whose user themes are `day` (light) and
/// `night` (dark) in a scratch directory.
fn app_on(theme: ThemeChoice) -> (App, winit::window::WindowId, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("themes")).unwrap();
    write_theme(dir.path(), "day", Appearance::Light, "#fafafa");
    write_theme(dir.path(), "night", Appearance::Dark, "#101010");
    let night = Theme::load_strict(&dir.path().join("themes/night.toml")).unwrap();
    let config = Config { theme, ..Config::default() };
    let mut app = App::new(night, config, Keymap::default());
    app.configs.runtime_config_path = Some(dir.path().join("sonicterm.toml"));
    app.__test_seed_tab("main");
    let child = app.__test_seed_child_window(&["child"]);
    (app, child, dir)
}

fn day_and_night() -> ThemeChoice {
    ThemeChoice::BySystem { light: "day".into(), dark: "night".into() }
}

/// The scheme each window's active pane answers DSR 996 with: 1 dark, 2 light.
fn answered_schemes(app: &App) -> Vec<Vec<u8>> {
    let windows = app.registry.windows.values();
    windows
        .map(|window| {
            let pane = &window.panes[&window.tab_states[0].active_pane];
            pane.parser.lock().advance_with_replies(b"\x1b[?996n").2
        })
        .collect()
}

/// When the system changes, the pair's other theme shows in every window and programs there read
/// the new scheme; the setting itself stays the pair, so the next change switches back.
#[test]
fn a_system_change_switches_the_theme_in_every_window() {
    let (mut app, _child, _dir) = app_on(day_and_night());
    app.follow_system_appearance(Appearance::Light);
    assert_eq!(app.theme.name, "day");
    assert_eq!(app.config.theme, day_and_night());
    assert_eq!(answered_schemes(&app), vec![b"\x1b[?997;2n".to_vec(); 2]);
    app.follow_system_appearance(Appearance::Dark);
    assert_eq!(app.theme.name, "night");
    assert_eq!(answered_schemes(&app), vec![b"\x1b[?997;1n".to_vec(); 2]);
}

/// One theme name ignores the system, and a reload that names a pair uses the appearance the
/// system had changed to in the meantime.
#[test]
fn a_plain_name_ignores_the_system_and_a_reload_uses_its_present_appearance() {
    let (mut app, _child, _dir) = app_on("night".into());
    app.follow_system_appearance(Appearance::Light);
    assert_eq!(app.theme.name, "night");
    app.apply_new_config(Config { theme: day_and_night(), ..Config::default() });
    assert_eq!(app.theme.name, "day");
}

/// Startup loads the dark theme before the system can be asked; a light system then replaces it,
/// and its load result, before the first window reports it.
#[test]
fn startup_in_light_mode_replaces_the_dark_theme_and_its_load_result() {
    let (mut app, _child, dir) = app_on(day_and_night());
    app.set_startup_loads(StartupLoads {
        theme: Some(anyhow::anyhow!("the dark theme did not load")),
        ..Default::default()
    });
    app.follow_system_appearance(Appearance::Light);
    app.record_startup_load_errors();
    app.show_load_problems();
    assert_eq!(app.theme.name, "day");
    assert_eq!(app.__test_main_notification_message(), None);

    // A light theme that does not load leaves the dark one in place and is reported.
    std::fs::remove_file(dir.path().join("themes/night.toml")).unwrap();
    app.follow_system_appearance(Appearance::Dark);
    assert_eq!(app.theme.name, "day");
    let shown = app.__test_main_notification_message().expect("a notification");
    assert!(shown.starts_with("night.toml"), "{shown}");
}

/// A theme chosen in the picker or by a key pins that theme for the session, and Escape or the
/// original row brings the pair back. A change while the picker is open ends its preview first.
#[test]
fn choosing_a_theme_pins_it_and_cancelling_keeps_following() {
    use sonicterm_cfg::keymap::Action;
    let (mut app, child, dir) = app_on(day_and_night());
    assert!(app.run_action_for_window(&Action::ChooseTheme, child));
    app.interaction.command_palette.input_str("day");
    app.preview_picker();
    assert_eq!(app.theme.name, "day");
    app.close_picker(false);
    assert_eq!((app.theme.name.as_str(), &app.config.theme), ("night", &day_and_night()));

    assert!(app.run_action_for_window(&Action::ChooseTheme, child));
    app.interaction.command_palette.input_str("day");
    app.preview_picker();
    app.follow_system_appearance(Appearance::Light);
    assert!(app.configs.theme_picker.is_none());
    assert_eq!((app.theme.name.as_str(), &app.config.theme), ("day", &day_and_night()));

    let themes = dir.path().join("themes");
    let loader = move |name: &str| Theme::load_strict(&themes.join(format!("{name}.toml")));
    app.set_loaders(Some(Box::new(loader)), None);
    app.apply_theme_by_name("night");
    app.follow_system_appearance(Appearance::Dark);
    app.follow_system_appearance(Appearance::Light);
    assert_eq!(app.theme.name, "night", "the chosen theme stays");
}
