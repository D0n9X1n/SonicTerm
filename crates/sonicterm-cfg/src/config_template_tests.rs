//! Starter configuration documents the same defaults the typed schema uses.

use super::*;

/// The starter offers exactly two opt-in examples whose escapes parse as single scalars, without changing defaults.
#[test]
fn tab_icons_template_examples_are_commented_valid_toml_without_a_defaults_dump() {
    let template = default_config_template();
    let lines: Vec<_> = template.lines().collect();
    let section = lines
        .iter()
        .position(|line| line.trim() == "# [tab_icons]")
        .expect("starter template has a commented tab_icons table");
    assert_eq!(lines.iter().filter(|line| line.trim() == "# [tab_icons]").count(), 1);
    let mut examples = String::from("[tab_icons]\n");
    for line in lines.iter().skip(section + 1) {
        let line = line.trim();
        if line.starts_with('[') || line.starts_with("# [") {
            break;
        }
        if let Some(comment) = line.strip_prefix('#') {
            let entry = comment.trim();
            if entry.contains('=') {
                examples.push_str(entry);
                examples.push('\n');
            }
        } else {
            assert!(line.is_empty(), "tab icon examples must be commented: {line}");
        }
    }
    let parsed_examples: toml::Table =
        toml::from_str(&examples).expect("examples use TOML escapes");
    let icons = parsed_examples["tab_icons"].as_table().unwrap();
    assert_eq!(icons.len(), 2, "show overrides, not a built-in icon catalog");
    for value in icons.values() {
        let text = value.as_str().expect("an example is a string");
        assert_eq!(text.chars().count(), 1, "{text:?}");
        let glyph = text.chars().next().unwrap();
        assert!(!glyph.is_whitespace() && !glyph.is_control() && !glyph.is_ascii_alphanumeric());
        assert!(!matches!(glyph, '#' | '/' | '~'));
    }
    let active: toml::Table = toml::from_str(&template).unwrap();
    assert!(!active.contains_key("tab_icons"));
    let config: Config = toml::from_str(&template).unwrap();
    let mut defaults = Config::default();
    // The starter explicitly records the default MCP read scope; an absent key retains its unset marker.
    defaults.mcp.read = Some(defaults.mcp.read());
    assert_eq!(config, defaults, "commented overrides preserve all starter defaults");
}

/// The generated user config states the safe default and the explicit stripe-order choices.
#[test]
fn default_template_documents_subpixel_aa_policy() {
    let template = default_config_template();

    assert!(template.contains("subpixel_aa = \"off\""));
    assert!(template.contains("\"rgb\""));
    assert!(template.contains("\"bgr\""));
    assert!(template.contains("opaque"));
    assert!(template.contains("Windows"));
}

/// The starter template explains the explicit TERM_PROGRAM compatibility override.
#[test]
fn default_template_documents_term_program_compatibility_override() {
    let template = default_config_template();
    assert!(template.contains("term_program = \"SonicTerm\""));
    assert!(template.contains("Some tools, such as Copilot"));
    assert!(template.contains("setting term_program = \"WezTerm\""));
    assert!(template.contains("enable their WezTerm/new terminal UI path"));
}

/// The generated config lists both width keys, each under its own comment with its default,
/// and parses back to the same limits.
#[test]
fn default_template_documents_both_tab_width_limits() {
    let template = default_config_template();
    assert!(template.contains("tab_min_width = 240"), "{template}");
    assert!(template.contains("tab_max_width = 320"), "{template}");
    assert!(template.contains("Default 240.\ntab_min_width = 240"));
    assert!(template.contains("Default 320.\ntab_max_width = 320"));
    let parsed: Config = toml::from_str(&template).unwrap();
    assert_eq!((parsed.tab_min_width, parsed.tab_max_width), (240.0, 320.0));
}
