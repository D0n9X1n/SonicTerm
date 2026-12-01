use super::*;

/// Test builds pin the App's translator, so text assertions read the configured locale (or English)
/// whatever `SONIC_LOCALE` or the OS says on the developer's machine; the pin follows `test` and
/// `test-support`, never a release build.
#[test]
fn unit_test_builds_pin_the_app_translator() {
    let source = include_str!("locale.rs");
    assert!(
        source.contains("const PINS_LOCALE: bool = cfg!(any(test, feature = \"test-support\"));")
    );
    // `app_translator` serves the configured tag, or English, as only the pin does.
    assert_eq!(app_translator("").locale(), "en");
    assert_eq!(app_translator("ja").locale(), "ja");
    assert_eq!(app_translator("zh-CN").locale(), "zh-CN");
}

/// Production builds keep the documented priority: without the pin, an empty configured locale
/// defers to `SONIC_LOCALE` and the OS, exactly as `I18n::new(None)` does, and a configured tag
/// is negotiated as `I18n::new(Some(tag))` negotiates it.
#[test]
fn without_the_pin_the_translator_negotiates_as_before() {
    assert_eq!(translator_for("", false).locale(), sonicterm_ui::i18n::I18n::new(None).locale());
    assert_eq!(
        translator_for("ja", false).locale(),
        sonicterm_ui::i18n::I18n::new(Some("ja")).locale()
    );
    assert_eq!(translator_for("", true).locale(), "en");
}

/// Every App translator is built through `app_translator` and every test translator through
/// `I18n::exactly`, so no path (startup, a locale change, a config reload, a test fixture) reads
/// `SONIC_LOCALE` in a test; a new `I18n::new` or `reload_locale` call in this crate fails here.
#[test]
fn every_app_translator_goes_through_the_pin() {
    let crate_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut direct = Vec::new();
    let mut directories = vec![crate_dir.join("src"), crate_dir.join("tests")];
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(&directory).expect("a source directory") {
            let entry_path = entry.expect("a source entry").path();
            if entry_path.is_dir() {
                directories.push(entry_path);
                continue;
            }
            let name = entry_path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            // `locale.rs` owns the one negotiating call and its tests compare against it.
            if !name.ends_with(".rs") || name == "locale.rs" || name == "locale_tests.rs" {
                continue;
            }
            let source = std::fs::read_to_string(&entry_path).expect("a source file");
            if source.contains("I18n::new(") || source.contains("reload_locale(") {
                direct.push(name);
            }
        }
    }
    direct.sort();
    assert!(direct.is_empty(), "use app_translator or I18n::exactly: {direct:?}");
}

/// The test modules that assert spoken or displayed text.
const TEXT_SUITES: &[&str] = &["app::accessibility", "app::about_window"];

/// Run this test binary's `TEXT_SUITES` with `SONIC_LOCALE` set to `locale`, or removed for
/// `None`, and return how many tests passed; the run must succeed.
fn text_suites_pass_under(locale: Option<&str>) -> usize {
    let mut command = std::process::Command::new(std::env::current_exe().expect("test binary"));
    command.args(TEXT_SUITES).args(["--test-threads", "4"]);
    match locale {
        Some(locale) => command.env("SONIC_LOCALE", locale),
        None => command.env_remove("SONIC_LOCALE"),
    };
    let output = command.output().expect("rerun the text suites");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "SONIC_LOCALE={locale:?}:\n{stdout}");
    // libtest's summary line: `test result: ok. N passed; ...`.
    stdout
        .lines()
        .find_map(|line| line.strip_prefix("test result: ok. "))
        .and_then(|rest| rest.split(' ').next())
        .and_then(|count| count.parse().ok())
        .expect("a libtest summary line")
}

/// The accessibility and About suites pass, and run the same tests, whatever `SONIC_LOCALE` says,
/// so a new test that reads the process locale fails on every machine, not only on one set to
/// another language.
#[test]
fn text_suites_pass_under_every_shipped_locale() {
    let plain = text_suites_pass_under(None);
    assert!(plain > 0, "the filters name no test");
    for locale in ["ja", "zh-CN"] {
        assert_eq!(text_suites_pass_under(Some(locale)), plain, "SONIC_LOCALE={locale}");
    }
}
