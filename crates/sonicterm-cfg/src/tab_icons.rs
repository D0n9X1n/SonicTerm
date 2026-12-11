//! Validation of raw per-executable tab-icon overrides.

use std::collections::BTreeMap;

use sonicterm_types::normalize_proc_name;

/// Resolve exact executable keys and single-scalar icons without changing the raw table.
///
/// Every rejected raw entry contributes one warning; colliding normalized keys are all rejected,
/// even when a colliding value is invalid. The returned map contains only user overrides.
pub fn resolve_tab_icons(raw: &toml::Table) -> (BTreeMap<String, char>, Vec<String>) {
    let mut counts = BTreeMap::new();
    for key in raw.keys() {
        *counts.entry(normalize_proc_name(key)).or_insert(0usize) += 1;
    }

    let mut icons = BTreeMap::new();
    let mut warnings = Vec::new();
    for (raw_key, value) in raw {
        let key = normalize_proc_name(raw_key);
        let resolved = if key.is_empty() {
            Err("executable name normalizes to an empty key")
        } else if counts[&key] > 1 {
            // When: multiple raw keys share `key`, reject all of them before inspecting their values.
            Err("executable name collides with another normalized key")
        } else {
            // When: `key` is nonempty and `counts` records no collision, validate this entry's value.
            validate_icon(value)
        };
        match resolved {
            Ok(icon) => {
                icons.insert(key, icon);
            }
            Err(reason) => {
                // Retain one diagnostic for this raw entry without discarding unrelated icons.
                warnings.push(format!("tab_icons entry {raw_key:?} ignored: {reason}"));
            }
        }
    }
    (icons, warnings)
}

fn validate_icon(value: &toml::Value) -> Result<char, &'static str> {
    let text = value.as_str().ok_or("icon must be a string")?;
    let mut characters = text.chars();
    let icon = characters.next().ok_or("icon must contain exactly one Unicode scalar")?;
    if characters.next().is_some() {
        // When: `characters` yields another scalar, one visible grapheme still cannot be one icon.
        return Err("icon must contain exactly one Unicode scalar");
    }
    if icon.is_whitespace()
        || icon.is_control()
        || icon.is_ascii_alphanumeric()
        || matches!(icon, '#' | '/' | '~')
    {
        // When: `icon` is invisible or resembles a title prefix, it cannot safely mark the executable.
        return Err("icon must not be whitespace, control, ASCII alphanumeric, #, /, or ~");
    }
    Ok(icon)
}

#[cfg(test)]
#[path = "tab_icons_tests.rs"]
mod tab_icons_tests;
