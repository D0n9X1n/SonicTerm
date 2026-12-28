//! The `theme` setting: one theme, or a light and a dark one that follow the system.

use serde::{de, Deserialize, Serialize};

use crate::theme::Appearance;

/// What `theme` in `sonicterm.toml` names. Each name is a bundled or user theme or a `.toml` path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum ThemeChoice {
    /// One theme, whatever the system shows.
    Name(String),
    /// The theme for each system appearance.
    BySystem {
        /// The theme while the system is light.
        light: String,
        /// The theme while the system is dark.
        dark: String,
    },
}

impl ThemeChoice {
    /// The theme to use while the system has `appearance`.
    #[must_use]
    pub fn name_for(&self, appearance: Appearance) -> &str {
        match self {
            Self::Name(name) => name,
            Self::BySystem { light, dark } => match appearance {
                Appearance::Light => light,
                Appearance::Dark => dark,
            },
        }
    }

    /// The theme startup loads before the system can be asked: a pair's dark one.
    #[must_use]
    pub fn startup_name(&self) -> &str {
        self.name_for(Appearance::Dark)
    }

    /// Whether a change of the system's appearance changes the theme.
    #[must_use]
    pub fn follows_system(&self) -> bool {
        matches!(self, Self::BySystem { .. })
    }
}

impl From<&str> for ThemeChoice {
    fn from(name: &str) -> Self {
        Self::Name(name.to_owned())
    }
}

impl PartialEq<str> for ThemeChoice {
    fn eq(&self, name: &str) -> bool {
        matches!(self, Self::Name(own) if own == name)
    }
}

impl PartialEq<&str> for ThemeChoice {
    fn eq(&self, name: &&str) -> bool {
        self == *name
    }
}

impl<'de> Deserialize<'de> for ThemeChoice {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Pair {
            light: String,
            dark: String,
        }

        // A visitor, not an untagged enum, so a mistake names what is missing or accepted.
        struct ChoiceVisitor;
        impl<'de> de::Visitor<'de> for ChoiceVisitor {
            type Value = ThemeChoice;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a theme name, or { light = \"...\", dark = \"...\" }")
            }

            fn visit_str<E: de::Error>(self, name: &str) -> Result<Self::Value, E> {
                Ok(name.into())
            }

            fn visit_map<M: de::MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                let Pair { light, dark } =
                    Pair::deserialize(de::value::MapAccessDeserializer::new(map))?;
                Ok(ThemeChoice::BySystem { light, dark })
            }
        }
        deserializer.deserialize_any(ChoiceVisitor)
    }
}

#[cfg(test)]
#[path = "theme_choice_tests.rs"]
mod theme_choice_tests;
