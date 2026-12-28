use super::*;
use crate::app::{FrontmostKind, StartupLoads};
use sonicterm_cfg::{config::Config, keymap::Keymap, theme::Theme};
use sonicterm_ui::overlays::NotificationLevel;

/// A headless app with one tab whose config file is `path`.
fn app_reading(path: &std::path::Path) -> App {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    app.configs.runtime_config_path = Some(path.to_path_buf());
    app
}

/// A failed reload shows the file, the line and the reason with the status line off; the file that
/// then loads clears that notification at once.
#[test]
fn a_failed_reload_is_shown_until_the_file_loads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sonicterm.toml");
    let mut app = app_reading(&path);
    std::fs::write(&path, "[font]\nsize = \"big\"\n").unwrap();
    app.force_reload_config();
    let shown = app.__test_main_notification_message().expect("a notification").to_owned();
    assert_eq!(shown, "sonicterm.toml, line 2: wrong type: string, expected f32");
    assert_eq!(app.main().unwrap().notification.as_ref().unwrap().level, NotificationLevel::Error);
    std::fs::write(&path, "[font]\nsize = 15\n").unwrap();
    app.force_reload_config();
    assert_eq!(app.__test_main_notification_message(), None);
}

/// The theme and keymap files a loaded config names are reported the same way, each on its own
/// line, and only the ones still wrong stay after the next reload.
#[test]
fn theme_and_keymap_mistakes_are_shown_beside_each_other() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sonicterm.toml");
    let (theme, keymap) = (dir.path().join("mine.toml"), dir.path().join("keys.toml"));
    let quoted = |path: &std::path::Path| format!("'{}'", path.display());
    std::fs::write(&path, format!("theme = {}\nkeymap = {}\n", quoted(&theme), quoted(&keymap)))
        .unwrap();
    std::fs::write(&theme, "name = \"mine\"\nappearance = \"dim\"\n").unwrap();
    let meta = "[meta]\nname = \"x\"\nversion = \"1\"\n";
    let binding = |action: &str| format!("[[binding]]\nkeys = \"f1\"\naction = \"{action}\"\n");
    std::fs::write(&keymap, format!("{meta}{}", binding("no_such_action"))).unwrap();
    let mut app = app_reading(&path);
    app.force_reload_config();
    let shown = app.__test_main_notification_message().expect("a notification").to_owned();
    let lines: Vec<&str> = shown.lines().collect();
    assert_eq!(lines.len(), 2, "{shown}");
    assert!(lines[0].starts_with("mine.toml, line 2: "), "{shown}");
    assert!(lines[1].starts_with("keys.toml, line 6: "), "{shown}");
    std::fs::write(&keymap, format!("{meta}{}", binding("new_tab"))).unwrap();
    app.force_reload_config();
    let shown = app.__test_main_notification_message().expect("the theme is still wrong");
    assert!(shown.starts_with("mine.toml") && !shown.contains("keys.toml"), "{shown}");
}

/// A mistake found at startup is shown in the first window, and a clean start shows nothing. A
/// reload that finds nothing wrong leaves another notification alone.
#[test]
fn startup_mistakes_are_shown_and_other_notifications_stay() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sonicterm.toml");
    std::fs::write(&path, "[window\n").unwrap();
    let (_, config) = Config::load_or_default_reporting(&path, &mut Vec::new());
    let mut app = app_reading(&path);
    app.set_startup_loads(StartupLoads { config, ..Default::default() });
    app.record_startup_load_errors();
    app.show_load_problems();
    let shown = app.__test_main_notification_message().expect("a notification");
    assert!(shown.starts_with("sonicterm.toml, line 1: "), "{shown}");

    let mut clean = app_reading(&path);
    clean.set_startup_loads(StartupLoads::default());
    clean.record_startup_load_errors();
    clean.show_load_problems();
    assert_eq!(clean.__test_main_notification_message(), None);
    std::fs::write(&path, "").unwrap();
    clean.show_notification_for_kind(FrontmostKind::Main, NotificationLevel::Info, "Saved".into());
    clean.force_reload_config();
    assert_eq!(clean.__test_main_notification_message(), Some("Saved"));
}

/// Every window startup shows reads the problems only after the window is registered, because a
/// notification has no window to live in before that.
#[test]
fn startup_shows_problems_after_the_window_exists() {
    let source = include_str!("event_loop.rs").replace("\r\n", "\n");
    let start = source.find("fn do_resumed").expect("startup");
    let body = &source[start..];
    let inserted = body.find("self.insert_window_registered(").expect("the window is registered");
    let shown = body.find("self.show_load_problems()").expect("the problems are shown");
    let visible = body.find("window.set_visible(true)").expect("the window is revealed");
    assert!(inserted < shown && shown < visible);
}
