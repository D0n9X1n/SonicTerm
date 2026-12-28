use super::*;
use crate::config::Config;

/// The plain form keeps loading as it always did, the pair names one theme for each appearance,
/// and both survive a write and a reload.
#[test]
fn a_theme_is_one_name_or_a_light_and_dark_pair() {
    let load = |text: &str| toml::from_str::<Config>(text).expect("loads").theme;
    let plain = load("theme = \"nord\"\n");
    assert_eq!(plain, ThemeChoice::Name("nord".into()));
    let pair = load("theme = { light = \"github-light\", dark = \"nord\" }\n");
    assert_eq!(pair, load("[theme]\nlight = \"github-light\"\ndark = \"nord\"\n"));
    assert_eq!(load(""), Config::default().theme);
    for (choice, light, follows) in [(&plain, "nord", false), (&pair, "github-light", true)] {
        assert_eq!(choice.name_for(Appearance::Light), light);
        assert_eq!(choice.name_for(Appearance::Dark), "nord");
        assert_eq!(choice.follows_system(), follows);
        let written = Config { theme: choice.clone(), ..Config::default() }.to_toml().unwrap();
        assert_eq!(&load(&written), choice, "{written}");
    }
}

/// A pair needs both names, and another kind of value says what is accepted.
#[test]
fn an_incomplete_theme_pair_does_not_load() {
    for (text, reason) in [
        ("theme = { light = \"paper\" }\n", "missing field `dark`"),
        ("theme = { dark = \"nord\", lite = \"paper\" }\n", "missing field `light`"),
        ("theme = 3\n", "expected a theme name, or { light = \"...\", dark = \"...\" }"),
    ] {
        let error = toml::from_str::<Config>(text).unwrap_err();
        assert!(error.message().contains(reason), "{text}: {}", error.message());
        assert!(error.span().is_some(), "{text}: the line is known");
    }
}
