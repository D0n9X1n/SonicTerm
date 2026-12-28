//! Validated, size-bounded encoding of user text and native paths for terminal paste.

use std::path::PathBuf;

use crate::{
    script_draft::write_shell_quote_powershell,
    shell_quote::{write_shell_quote_fish, write_shell_quote_posix},
    ShellDialect,
};

const PASTE_START: &str = "\x1b[200~";
const PASTE_END: &str = "\x1b[201~";

/// Caller-owned text or native paths awaiting terminal-paste encoding.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UserPayload {
    /// Clipboard text: only its line ends change, or it is refused whole.
    Text(String),
    /// Native paths, validated as a whole list before shell quoting.
    Paths(Vec<PathBuf>),
}

/// Paste protocol and shell syntax selected for the receiving pane.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PasteTarget {
    /// Whether the pane requested DECSET 2004 bracketed-paste guards.
    pub bracketed: bool,
    /// Shell syntax used only for path arguments, never for plain text.
    pub dialect: ShellDialect,
}

/// Why a user payload cannot be encoded for the selected paste target.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PasteRefusal {
    /// A native path cannot be represented without losing its original units.
    NonUnicodePath,
    /// A path contains a control character that could act as terminal input.
    ControlCharacter,
    /// A path contains a Command Prompt quote or expansion character.
    CmdUnsafeCharacter,
    /// Text for a bracketed paste contains a paste guard, which would end the paste early and turn
    /// the rest into typed input.
    EmbeddedPasteGuard,
    /// The encoded payload exceeds the caller's byte limit or overflows its length.
    TooLarge {
        /// Exact required bytes, saturated at `usize::MAX` if arithmetic overflows.
        needed: usize,
    },
}

/// Validate and encode one complete paste, allocating only its admitted output buffer.
///
/// Text keeps every byte but its line ends: a plain paste sends CR, as Enter does, for each CRLF,
/// LF or CR, and a bracketed paste sends LF for each CRLF. Text that holds a guard of its own
/// inside a bracketed paste is refused. Paths are quoted for
/// the target shell and separated by one space; an empty list emits nothing. The
/// caller supplies its transport byte limit, including quotes, spaces, and guards.
pub fn encode_payload(
    payload: &UserPayload,
    target: PasteTarget,
    max_bytes: usize,
) -> Result<Vec<u8>, PasteRefusal> {
    let needed = encoded_len(payload, target)?;
    if needed > max_bytes {
        // When: `needed` exceeds transport admission, refuse before allocating or producing a partial paste.
        return Err(PasteRefusal::TooLarge { needed });
    }
    let mut output = Vec::with_capacity(needed);
    match payload {
        UserPayload::Text(text) => {
            // Clipboard text is already UTF-8. Copy each piece between CRLFs in bulk, even when it
            // contains controls: `encoded_len` refused the one sequence that could end the paste.
            if target.bracketed {
                output.extend_from_slice(PASTE_START.as_bytes());
            }
            let text_start = output.len();
            for (index, piece) in text.split("\r\n").enumerate() {
                if index != 0 {
                    output.push(b'\n');
                }
                output.extend_from_slice(piece.as_bytes());
            }
            if !target.bracketed {
                // LF is never part of a longer UTF-8 character, so each one can change in place.
                for byte in output[text_start..].iter_mut().filter(|byte| **byte == b'\n') {
                    *byte = b'\r';
                }
            }
            if target.bracketed {
                output.extend_from_slice(PASTE_END.as_bytes());
            }
            #[cfg(test)]
            paste_encoding_tests::BULK_BYTES
                .set(paste_encoding_tests::BULK_BYTES.get() + output.len());
        }
        UserPayload::Paths(paths) => emit_paths(paths, target, |character| {
            #[cfg(test)]
            paste_encoding_tests::SCALARS.set(paste_encoding_tests::SCALARS.get() + 1);
            let mut utf8 = [0; 4];
            output.extend_from_slice(character.encode_utf8(&mut utf8).as_bytes());
        }),
    }
    debug_assert_eq!(output.len(), needed);
    Ok(output)
}

fn checked_add_len(total: usize, additional: usize) -> Result<usize, PasteRefusal> {
    total.checked_add(additional).ok_or(PasteRefusal::TooLarge { needed: usize::MAX })
}

fn encoded_len(payload: &UserPayload, target: PasteTarget) -> Result<usize, PasteRefusal> {
    let paths = match payload {
        UserPayload::Text(text) => {
            // When: Text has no shell quoting, its length is its UTF-8 bytes, less one for each CRLF
            // sent as one byte, and the destination's guards.
            if target.bracketed && contains_paste_guard(text) {
                // When: bracketed text carries a paste guard, the receiver would leave the paste there
                // and run what follows as typing. Refuse it whole rather than alter the user's text.
                return Err(PasteRefusal::EmbeddedPasteGuard);
            }
            return text_len(text.len() - text.matches("\r\n").count(), target.bracketed);
        }
        UserPayload::Paths(paths) => paths,
    };
    // Validate the complete list before measuring or quoting a prefix.
    for path in paths {
        let value = path.to_str().ok_or(PasteRefusal::NonUnicodePath)?;
        if value.chars().any(char::is_control) {
            // When: any path carries terminal controls, reject the entire list before measuring or quoting a prefix.
            return Err(PasteRefusal::ControlCharacter);
        }
        if target.dialect == ShellDialect::Cmd && value.contains(['"', '%', '!']) {
            // When: cmd would reinterpret a quote or expansion in `value`, no quoted prefix can make the list safe.
            return Err(PasteRefusal::CmdUnsafeCharacter);
        }
    }
    let mut needed = Ok(0);
    emit_paths(paths, target, |character| {
        #[cfg(test)]
        paste_encoding_tests::SCALARS.set(paste_encoding_tests::SCALARS.get() + 1);
        needed = needed.and_then(|total| checked_add_len(total, character.len_utf8()));
    });
    needed
}

/// Whether `text` spells a bracketed-paste start or end guard: ESC `[` or the one-character CSI
/// (U+009B), any leading zeros, `200` or `201`, then `~`.
fn contains_paste_guard(text: &str) -> bool {
    text.match_indices(['\x1b', '\u{9b}']).any(|(start, introducer)| {
        let rest = &text[start + introducer.len()..];
        // Only the two-character introducer still has its `[` to skip.
        let parameters = match introducer {
            "\x1b" => rest.strip_prefix('['),
            _ => Some(rest),
        };
        parameters
            .map(|digits| digits.trim_start_matches('0'))
            .is_some_and(|digits| ["200~", "201~"].iter().any(|guard| digits.starts_with(guard)))
    })
}

fn text_len(bytes: usize, bracketed: bool) -> Result<usize, PasteRefusal> {
    let guards = if bracketed {
        PASTE_START.len() + PASTE_END.len()
    } else {
        // When: bracketed is off, a destination can accept text up to the full transport limit.
        0
    };
    checked_add_len(bytes, guards)
}

// Sizing and encoding traverse the same borrowed paths after whole-list validation.
fn emit_paths(paths: &[PathBuf], target: PasteTarget, mut emit: impl FnMut(char)) {
    if paths.is_empty() {
        // When: paths is empty, suppress guards so a missing drop produces no terminal input.
        return;
    }
    if target.bracketed {
        for character in PASTE_START.chars() {
            emit(character);
        }
    }
    for (index, path) in paths.iter().enumerate() {
        if index != 0 {
            emit(' ');
        }
        let value = path.to_str().expect("native paths were validated before encoding");
        match target.dialect {
            ShellDialect::Posix | ShellDialect::Unknown => {
                write_shell_quote_posix(value, &mut emit)
            }
            ShellDialect::PowerShell => write_shell_quote_powershell(value, &mut emit),
            ShellDialect::Fish => write_shell_quote_fish(value, &mut emit),
            ShellDialect::Cmd => {
                emit('"');
                for character in value.chars() {
                    emit(character);
                }
                emit('"');
            }
        }
    }
    if target.bracketed {
        for character in PASTE_END.chars() {
            emit(character);
        }
    }
}

#[cfg(test)]
#[path = "paste_encoding_tests.rs"]
mod paste_encoding_tests;
