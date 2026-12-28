//! What a config, theme or keymap file that does not load tells the user: which file, which line and
//! why, never the file's own text.

use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;

/// Longest reason shown, in characters; a list of accepted values can be long.
const MAX_REASON_CHARS: usize = 160;

/// The step of a load that failed, attached to its error: what was done to which file, and the
/// line, when the parser knew it.
#[derive(Debug)]
pub(crate) struct LoadStep {
    action: &'static str,
    path: PathBuf,
    line: Option<usize>,
}

impl LoadStep {
    pub(crate) fn new(action: &'static str, path: &Path, line: Option<usize>) -> Self {
        Self { action, path: path.to_path_buf(), line }
    }
}

impl std::fmt::Display for LoadStep {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{} {:?}", self.action, self.path)?;
        self.line.map_or(Ok(()), |line| write!(formatter, ", line {line}"))
    }
}

/// Read `path` as text; the error names the file.
pub(crate) fn read_file(path: &Path) -> anyhow::Result<String> {
    std::fs::read_to_string(path)
        .map_err(|error| anyhow::Error::new(error).context(LoadStep::new("read", path, None)))
}

/// Parse the TOML `text` of `path`. The error names the file and the line, and drops the parser's
/// copy of that line: a keymap line can hold text to send, which no log or window may show.
pub(crate) fn parse_file<T: DeserializeOwned>(text: &str, path: &Path) -> anyhow::Result<T> {
    toml::from_str(text).map_err(|mut error: toml::de::Error| {
        let line = error.span().map(|span| line_at(text, span.start));
        error.set_input(None);
        anyhow::Error::new(error).context(LoadStep::new("parse", path, line))
    })
}

/// The one-based line of byte `offset` in `text`; an offset at the end is on the last line.
pub(crate) fn line_at(text: &str, offset: usize) -> usize {
    let end = offset.min(text.len().saturating_sub(1));
    1 + text.as_bytes()[..end].iter().filter(|byte| **byte == b'\n').count()
}

/// Why a config, theme or keymap file did not load, in words that hold none of its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileProblem {
    /// The file's name, without its directory; `None` when no file was reached.
    pub file: Option<String>,
    /// The one-based line of the mistake, when the parser knew it.
    pub line: Option<usize>,
    /// What is wrong, on one line.
    pub reason: String,
}

impl FileProblem {
    /// The problem a load's `error` describes.
    #[must_use]
    pub fn of(error: &anyhow::Error) -> Self {
        let step = error.downcast_ref::<LoadStep>();
        let file = step
            .and_then(|step| step.path.file_name())
            .map(|name| sonicterm_types::replace_control_characters(&name.to_string_lossy()));
        let reason = match step.map(|step| step.action) {
            // The schema's own checks say what a key must be, outermost key first.
            Some("validate") => error
                .chain()
                .skip(1)
                .filter(|cause| !cause.is::<toml::de::Error>())
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(": "),
            _ => error
                .downcast_ref::<toml::de::Error>()
                .map(|error| reason_without_values(error.message()))
                .or_else(|| error.downcast_ref::<std::io::Error>().map(read_reason))
                .unwrap_or_else(|| error.root_cause().to_string()),
        };
        let reason = reason.lines().next().unwrap_or_default();
        let mut reason = sonicterm_types::replace_control_characters(reason);
        if let Some((end, _)) = reason.char_indices().nth(MAX_REASON_CHARS) {
            reason.truncate(end);
            reason.push('…');
        }
        Self { file, line: step.and_then(|step| step.line), reason }
    }
}

/// Why a file could not be read, in fixed words: the system's text can be in another language.
fn read_reason(error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::NotFound => "the file was not found",
        std::io::ErrorKind::PermissionDenied => "permission to read the file was denied",
        std::io::ErrorKind::InvalidData => "the file is not UTF-8 text",
        _ => "the file could not be read",
    }
    .to_owned()
}

/// A TOML parser's `message` without the value it quotes from the file. Only the kinds of message
/// that quote one are rewritten; what the schema expected comes last, so it is found from the end.
fn reason_without_values(message: &str) -> String {
    let expected = message.rfind(", expected ").map_or("", |start| &message[start..]);
    for (prefix, reason) in [("invalid type: ", "wrong type"), ("invalid value: ", "wrong value")] {
        if let Some(found) = message.strip_prefix(prefix) {
            // When: message starts with prefix, the value's type name stands before its quoted text.
            let kind = found.split(['"', '`', ',']).next().unwrap_or_default().trim_end();
            return format!("{reason}: {kind}{expected}");
        }
    }
    for (prefix, reason) in
        [("unknown variant ", "unknown value"), ("unknown field ", "unknown key")]
    {
        if message.starts_with(prefix) {
            // When: message starts with prefix, it quotes only the word the user wrote.
            return format!("{reason}{expected}");
        }
    }
    message.to_owned()
}

#[cfg(test)]
#[path = "file_problem_tests.rs"]
mod file_problem_tests;
