use std::collections::BTreeMap;

use super::resolve_tab_icons;

fn raw_icons(entries: &[(&str, toml::Value)]) -> toml::Table {
    entries.iter().map(|(key, value)| ((*key).to_string(), value.clone())).collect()
}

/// Overrides use the shared executable key, including unknown tools, without changing their raw table.
#[test]
fn resolves_normalized_unknown_executable_names_into_a_sorted_map() {
    let raw = raw_icons(&[
        (r"C:\Tools\-MY-TOOL.EXE", "\u{f120}".into()),
        ("/usr/bin/NVIM", "\u{e62b}".into()),
        ("--SHELL", "\u{f489}".into()),
        ("tool.exe.exe", "\u{f013}".into()),
        ("ÉDITOR.EXE", "\u{f0001}".into()),
    ]);
    let original = raw.clone();
    let (icons, warnings): (BTreeMap<String, char>, Vec<String>) = resolve_tab_icons(&raw);
    assert_eq!(
        icons,
        BTreeMap::from([
            ("my-tool".to_string(), '\u{f120}'),
            ("nvim".to_string(), '\u{e62b}'),
            ("-shell".to_string(), '\u{f489}'),
            ("tool.exe".to_string(), '\u{f013}'),
            ("Éditor".to_string(), '\u{f0001}'),
        ])
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(raw, original, "resolution must not rewrite raw keys or values");
    assert_eq!(resolve_tab_icons(&raw), (icons, warnings), "resolution is a pure snapshot");
}

/// Every entry in a normalized collision is rejected, even when either value is independently invalid.
#[test]
fn rejects_all_normalized_collisions_before_validating_values() {
    for (first, second) in [
        ("\u{f120}".into(), "\u{f121}".into()),
        ("\u{f120}".into(), toml::Value::Integer(42)),
        (toml::Value::Boolean(false), "\u{f121}".into()),
        ("\u{f120}".into(), "".into()),
        ("#".into(), "\u{f121}".into()),
    ] {
        let raw = raw_icons(&[
            ("/usr/bin/-CUSTOM.EXE", first),
            (r"C:\tools\custom", second),
            ("unrelated", "\u{e0b0}".into()),
        ]);
        let (icons, warnings) = resolve_tab_icons(&raw);
        assert_eq!(icons, BTreeMap::from([("unrelated".to_string(), '\u{e0b0}')]));
        assert_eq!(warnings.len(), 2, "one diagnostic per colliding raw entry: {warnings:?}");
        for raw_key in raw.keys().filter(|key| key.as_str() != "unrelated") {
            assert_eq!(
                warnings.iter().filter(|warning| warning.contains(&format!("{raw_key:?}"))).count(),
                1,
                "diagnostics identify their raw keys: {warnings:?}"
            );
        }
    }
}

/// Empty basenames and empty strings after stripping a login dash or executable suffix never become keys.
#[test]
fn rejects_each_empty_normalized_key_without_discarding_other_icons() {
    for raw_key in ["", "/usr/bin/", r"C:\bin\", "-", ".EXE", "-.EXE"] {
        let raw = raw_icons(&[(raw_key, "\u{f120}".into()), ("good", "\u{e0b0}".into())]);
        let (icons, warnings) = resolve_tab_icons(&raw);
        assert_eq!(icons, BTreeMap::from([("good".to_string(), '\u{e0b0}')]));
        assert_eq!(warnings.len(), 1, "{raw_key:?}: {warnings:?}");
        assert!(warnings[0].contains("tab_icons"));
        assert!(warnings[0].contains(&format!("{raw_key:?}")));
    }
}

/// Value validation is per entry: numbers, booleans, dates, arrays, and tables never discard a good icon.
#[test]
fn rejects_every_nonstring_value_kind_independently() {
    for value in [
        toml::Value::Integer(42),
        toml::Value::Float(1.5),
        toml::Value::Boolean(false),
        toml::Value::Datetime("2026-01-02T03:04:05Z".parse().unwrap()),
        toml::Value::Array(vec!["\u{f120}".into()]),
        toml::Value::Table(toml::Table::new()),
    ] {
        let raw = raw_icons(&[("badvalue", value), ("good", "\u{e0b0}".into())]);
        let (icons, warnings) = resolve_tab_icons(&raw);
        assert_eq!(icons, BTreeMap::from([("good".to_string(), '\u{e0b0}')]));
        assert_eq!(warnings.len(), 1, "{raw:?}: {warnings:?}");
        assert!(warnings[0].contains("badvalue"));
    }
}

/// One Unicode scalar is required, not one byte or one visible grapheme with selectors or combining marks.
#[test]
fn rejects_empty_and_multiple_scalar_icons_but_accepts_single_unicode_scalars() {
    for text in
        ["", "\u{f120}\u{f121}", "e\u{301}", "\u{2699}\u{fe0f}", "\u{1f469}\u{200d}\u{1f4bb}"]
    {
        let (icons, warnings) = resolve_tab_icons(&raw_icons(&[("custom", text.into())]));
        assert!(icons.is_empty(), "{text:?}");
        assert_eq!(warnings.len(), 1, "{text:?}: {warnings:?}");
    }
    for glyph in ['\u{e000}', '\u{f0001}', '\u{100001}', '\u{1f680}', '\u{2699}', 'é', '_', '\\'] {
        let (icons, warnings) =
            resolve_tab_icons(&raw_icons(&[("custom", glyph.to_string().into())]));
        assert_eq!(icons.get("custom"), Some(&glyph), "{glyph:?}");
        assert!(warnings.is_empty(), "{glyph:?}: {warnings:?}");
    }
}

/// Forbidden label prefixes cover every ASCII alphanumeric and control plus Unicode whitespace and controls.
#[test]
fn rejects_every_forbidden_icon_character() {
    let forbidden_ascii = (0_u8..=127).map(char::from).filter(|glyph| {
        glyph.is_ascii_alphanumeric()
            || glyph.is_control()
            || matches!(glyph, ' ' | '#' | '/' | '~')
    });
    let forbidden_unicode = [
        '\u{85}', '\u{9f}', '\u{a0}', '\u{1680}', '\u{2000}', '\u{2001}', '\u{2002}', '\u{2003}',
        '\u{2004}', '\u{2005}', '\u{2006}', '\u{2007}', '\u{2008}', '\u{2009}', '\u{200a}',
        '\u{2028}', '\u{2029}', '\u{202f}', '\u{205f}', '\u{3000}',
    ];
    for glyph in forbidden_ascii.chain(forbidden_unicode) {
        let raw =
            raw_icons(&[("forbidden", glyph.to_string().into()), ("good", "\u{e0b0}".into())]);
        let (icons, warnings) = resolve_tab_icons(&raw);
        assert_eq!(icons, BTreeMap::from([("good".to_string(), '\u{e0b0}')]), "{glyph:?}");
        assert_eq!(warnings.len(), 1, "{glyph:?}: {warnings:?}");
        assert!(warnings[0].contains("forbidden"));
    }
}
