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

/// Child fixture: under `SONIC_LOCALE`, a test build's app still starts in English and follows
/// `set_locale` and config reloads, never the environment.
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
    // A config reload takes the same pinned translator as construction and `set_locale`.
    let mut japanese = app.config.clone();
    japanese.locale = "ja".into();
    app.apply_new_config(japanese);
    assert_eq!(app.locale(), "ja");
    let mut english = app.config.clone();
    english.locale = "en".into();
    app.apply_new_config(english);
    assert_eq!(app.locale(), "en");
    assert_eq!(app.translate("menu-file-new-tab"), "New Tab");
    let mut automatic = app.config.clone();
    automatic.locale = String::new();
    app.apply_new_config(automatic);
    assert_eq!(app.locale(), "en", "an empty locale is pinned under test, as set_locale is");
}

/// Outside tests, an empty locale defers to `SONIC_LOCALE` and the OS, and a configured one is
/// used as given: the production path the test pin replaces.
#[test]
#[ignore = "child fixture for the_production_translator_follows_the_environment"]
fn production_translator_fixture() {
    assert!(std::env::var_os(LEAF).is_some(), "started by the parent test");
    // The selection's production arm, not only the function it calls.
    let production = |requested: &str| super::select_translator(requested, false).locale();
    assert_eq!(production(""), "ja", "SONIC_LOCALE wins");
    assert_eq!(production("zh-CN"), "ja", "over the config too");
    // The pinned arm ignores the environment.
    assert_eq!(super::select_translator("", true).locale(), "en");
    assert_eq!(super::select_translator("zh-CN", true).locale(), "zh-CN");
    std::env::remove_var("SONIC_LOCALE");
    let detected = sonicterm_ui::i18n::I18n::new(None).locale();
    assert_eq!(production(""), detected, "the OS decides");
    assert_eq!(production("zh-CN"), "zh-CN");
}

/// The production arm of the translator selection reads `SONIC_LOCALE`, run in a child so the
/// parent's environment stays untouched.
#[test]
fn the_production_translator_follows_the_environment() {
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "app::locale::locale_tests::production_translator_fixture", "--ignored"])
        .env("SONIC_LOCALE", "ja")
        .env(LEAF, "1")
        .output()
        .expect("run the fixture");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && text.contains("1 passed"), "{text}");
}

/// Calls that build or rebuild a translator from `SONIC_LOCALE` and the OS.
const ENVIRONMENT_TRANSLATORS: [&str; 3] = ["I18n::new(", "I18n::default(", ".reload_locale("];

/// Only locale.rs builds the app's translator, in its unit tests, integration tests, examples
/// and production code alike, so a new text assertion cannot depend on `SONIC_LOCALE` or the
/// host language again.
#[test]
fn app_tests_never_build_an_environment_translator() {
    fn visit(dir: &std::path::Path, hits: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("read source folder") {
            let path = entry.expect("source entry").path();
            if path.is_dir() {
                // When: `path` is a folder, search the files inside it as well.
                visit(&path, hits);
            } else if path.extension().is_some_and(|extension| extension == "rs")
                && ENVIRONMENT_TRANSLATORS
                    .iter()
                    .any(|call| std::fs::read_to_string(&path).unwrap_or_default().contains(call))
            {
                // When: the Rust file at `path` calls one of them, it is a finding.
                hits.push(path);
            }
        }
    }
    let crate_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut hits = Vec::new();
    for folder in ["src", "tests", "examples"] {
        let folder = crate_root.join(folder);
        if folder.is_dir() {
            // When: `folder` exists, every Rust file under it is searched.
            visit(&folder, &mut hits);
        }
    }
    // Exactly two files may name the calls: locale.rs builds the app's translator, and this file
    // lists them as its search pattern. Paths are compared whole, so no other file of either name
    // is exempt, whatever the platform's separator.
    let allowed = [
        crate_root.join("src").join("app").join("locale.rs"),
        crate_root.join("src").join("app").join("locale_tests.rs"),
    ];
    hits.retain(|path| !allowed.contains(path));
    assert!(hits.is_empty(), "build the app's translator only through locale.rs: {hits:?}");
}

/// The accessibility tests read English text, so they must not depend on `SONIC_LOCALE`: they are
/// run in child processes with it unset, `ja` and `zh-CN`, and must pass under each.
#[test]
fn the_accessibility_tests_pass_under_every_locale() {
    if std::env::var_os(LEAF).is_some() {
        // When: this is itself a child run, it does not start more.
        return;
    }
    // How many accessibility tests there are, as the harness lists them: every run must pass all
    // of them, so a filter that matches nothing, or a run that skips some, fails.
    let listed = Command::new(std::env::current_exe().unwrap())
        .args(["app::accessibility", "--list"])
        .env(LEAF, "1")
        .output()
        .expect("list the accessibility tests");
    let expected = String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter(|line| line.ends_with(": test"))
        .count();
    assert!(expected > 0, "no accessibility test is listed");
    for locale in [None, Some("ja"), Some("zh-CN")] {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child.args(["app::accessibility", "--test-threads=4"]).env(LEAF, "1");
        match locale {
            Some(tag) => child.env("SONIC_LOCALE", tag),
            None => child.env_remove("SONIC_LOCALE"),
        };
        let out = child.output().expect("run the accessibility tests");
        let text = String::from_utf8_lossy(&out.stdout);
        let errors = String::from_utf8_lossy(&out.stderr);
        let summary = format!("test result: ok. {expected} passed;");
        assert!(out.status.success() && text.contains(&summary), "{locale:?}: {text}{errors}");
    }
}

/// An app that does not pin its translator, as a shipping build's does not, follows the
/// environment through every path that builds it, construction included: `set_locale` and a config reload take
/// `SONIC_LOCALE` over the configured locale, and with it unset an empty locale is the OS's.
#[test]
#[ignore = "child fixture for an_unpinned_app_follows_the_environment"]
fn unpinned_app_fixture() {
    assert!(std::env::var_os(LEAF).is_some(), "started by the parent test");
    let pinned = App::new(Theme::default(), Config::default(), Keymap::default());
    assert!(pinned.locale_pinned, "a test build pins by default");
    assert_eq!(pinned.locale(), "en");
    super::PIN_OVERRIDE.set(Some(false));
    let configured = Config { locale: "zh-CN".into(), ..Config::default() };
    let mut app = App::new(Theme::default(), configured, Keymap::default());
    super::PIN_OVERRIDE.set(None);
    assert_eq!(app.locale(), "ja", "built unpinned: SONIC_LOCALE wins");
    app.set_locale("zh-CN");
    assert_eq!(app.locale(), "ja", "set_locale: SONIC_LOCALE wins");
    let mut chinese = app.config.clone();
    chinese.locale = "en".into();
    app.apply_new_config(chinese);
    assert_eq!(app.locale(), "ja", "a reload: SONIC_LOCALE wins");
    std::env::remove_var("SONIC_LOCALE");
    let detected = sonicterm_ui::i18n::I18n::new(None).locale();
    app.set_locale("");
    assert_eq!(app.locale(), detected, "the OS decides");
    app.set_locale("zh-CN");
    assert_eq!(app.locale(), "zh-CN", "the configured locale, with no SONIC_LOCALE");
}

/// The app's own locale paths follow the environment once unpinned, run in a child so the
/// parent's environment stays untouched.
#[test]
fn an_unpinned_app_follows_the_environment() {
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "app::locale::locale_tests::unpinned_app_fixture", "--ignored"])
        .env("SONIC_LOCALE", "ja")
        .env(LEAF, "1")
        .output()
        .expect("run the fixture");
    let text = String::from_utf8_lossy(&out.stdout);
    let errors = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && text.contains("1 passed"), "{text}{errors}");
}

/// A shipping build, `test_build == false`, leaves the translator unpinned, so the user's
/// `SONIC_LOCALE` and OS language reach it; a test build pins it.
#[test]
fn a_shipping_build_does_not_pin_the_translator() {
    assert!(!super::pins_locale(false), "a shipping build is unpinned");
    assert!(super::pins_locale(true), "a test build is pinned");
}

/// The default passes exactly `cfg!(any(test, feature = "test-support"))` to the decision, read
/// from locale.rs's code with comments blanked, so a shipping build reaches the `false` arm.
#[test]
fn the_default_passes_whether_this_is_a_test_build() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/app/locale.rs");
    let source = std::fs::read_to_string(path).expect("read locale.rs");
    let (code, _) = crate::app::source_scan_support::code_views(&source);
    let start = code.find("fn pin_locale_by_default").expect("the default");
    let body = &code[start..code[start..].find("\n}\n").map_or(code.len(), |end| start + end)];
    let calls: Vec<&str> = body.match_indices("pins_locale(").map(|(at, _)| &body[at..]).collect();
    assert_eq!(calls.len(), 1, "one call to the decision: {body}");
    assert!(
        calls[0].starts_with("pins_locale(cfg!(any(test, feature = \"test-support\")))"),
        "the shipping call site passes whether this is a test build: {body}"
    );
}
