//! The `run_in_new_tab` action's argument: a program and its arguments, run directly in a new tab
//! with no shell, in a chosen folder, under an optional title.

use std::path::PathBuf;

use serde::{de, ser, Deserialize, Deserializer, Serialize, Serializer};

/// Where a `run_in_new_tab` program starts.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub enum RunCwd {
    /// The focused pane's accepted OSC 7 folder, as New Tab inherits; the default.
    #[default]
    Current,
    /// The user's home folder.
    Home,
    /// An absolute folder.
    Path(PathBuf),
}

/// Written as the text it is read from: `"current"`, `"home"` or the absolute path.
impl Serialize for RunCwd {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Current => serializer.serialize_str("current"),
            Self::Home => serializer.serialize_str("home"),
            Self::Path(path) => match path.to_str() {
                Some(text) => serializer.serialize_str(text),
                None => Err(ser::Error::custom("cwd is not valid Unicode")),
            },
        }
    }
}

impl<'de> Deserialize<'de> for RunCwd {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        match text.as_str() {
            "current" => Ok(Self::Current),
            "home" => Ok(Self::Home),
            _ => {
                // When: `text` is neither "current" nor "home", it must be an absolute folder.
                let path = PathBuf::from(&text);
                if !path.is_absolute() {
                    // When: `path` is not absolute, it is refused rather than resolved somewhere.
                    return Err(de::Error::custom(format!(
                        "cwd must be \"current\", \"home\" or an absolute path, not {text:?}"
                    )));
                }
                Ok(Self::Path(path))
            }
        }
    }
}

/// A program to run in a new tab: `argv[0]` then its arguments, passed exactly as given.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
pub struct RunInNewTab {
    /// The program, then its arguments; never empty, and the program is never empty.
    pub argv: Vec<String>,
    /// Where it starts.
    pub cwd: RunCwd,
    /// The tab's label; the program's file name when absent.
    pub title: Option<String>,
}

impl RunInNewTab {
    /// The tab's label and the palette entry's name: the title, else the program's file name.
    #[must_use]
    pub fn label(&self) -> String {
        match &self.title {
            Some(title) => crate::replace_control_characters(title),
            None => self
                .argv
                .first()
                .map(|program| crate::printable_file_name(std::ffi::OsStr::new(program)))
                .unwrap_or_default(),
        }
    }
}

impl<'de> Deserialize<'de> for RunInNewTab {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            argv: Vec<String>,
            #[serde(default)]
            cwd: RunCwd,
            title: Option<String>,
        }
        let raw = Raw::deserialize(deserializer)?;
        if raw.argv.first().is_none_or(String::is_empty) {
            // When: argv is empty or names an empty program, there is nothing to run.
            return Err(de::Error::custom("argv needs a program"));
        }
        Ok(Self { argv: raw.argv, cwd: raw.cwd, title: raw.title })
    }
}

#[cfg(test)]
#[path = "run_in_new_tab_tests.rs"]
mod run_in_new_tab_tests;
