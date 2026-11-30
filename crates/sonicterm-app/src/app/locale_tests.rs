//! The app's translator under test ignores `SONIC_LOCALE`, so text assertions hold in any shell.

use super::super::App;
use sonicterm_cfg::config::Config;
use sonicterm_cfg::keymap::Keymap;
use sonicterm_cfg::theme::Theme;
use std::process::Command;

const LEAF: &str = "SONICTERM_LOCALE_PIN_LEAF";

/// A test process started with `SONIC_LOCALE=ja` or `zh-CN` still builds an English app, and a
/// configured locale still wins.
#[test]
fn sonic_locale_does_not_change_the_test_translator() {
    for locale in ["ja", "zh-CN"] {
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "app::locale::locale_tests::pinned_locale_fixture", "--ignored"])
            .env("SONIC_LOCALE", locale)
            .env(LEAF, "1")
            .output()
            .expect("run the fixture");
        assert!(
            out.status.success(),
            "SONIC_LOCALE={locale}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"), "{locale}: fixture ran");
    }
}

#[test]
#[ignore = "child fixture for sonic_locale_does_not_change_the_test_translator"]
fn pinned_locale_fixture() {
    assert!(std::env::var_os(LEAF).is_some(), "started by the parent test");
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    assert_eq!(app.locale(), "en");
    app.set_locale("zh-CN");
    assert_eq!(app.locale(), "zh-CN");
    app.set_locale("");
    assert_eq!(app.locale(), "en");
}

/// No app test builds its own environment-following translator, so a new text assertion cannot
/// depend on `SONIC_LOCALE` or the host language again.
#[test]
fn app_tests_never_build_an_environment_translator() {
    fn visit(dir: &std::path::Path, hits: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).expect("read source folder") {
            let path = entry.expect("source entry").path();
            if path.is_dir() {
                // When: `path` is a folder, search the files inside it as well.
                visit(&path, hits);
            } else if path.to_string_lossy().ends_with("_tests.rs")
                && std::fs::read_to_string(&path).unwrap_or_default().contains("I18n::new(")
            {
                // When: a test file under `dir` calls `I18n::new(`, record it as a finding.
                hits.push(path.display().to_string());
            }
        }
    }
    let mut hits = Vec::new();
    visit(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut hits);
    // This file names the call only in its search pattern.
    hits.retain(|path| !path.ends_with("locale_tests.rs"));
    assert!(hits.is_empty(), "use I18n::exactly in tests: {hits:?}");
}
