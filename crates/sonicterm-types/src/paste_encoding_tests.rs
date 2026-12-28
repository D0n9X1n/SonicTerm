use super::*;
use crate::{shell_quote_posix, shell_quote_powershell, ShellDialect};
use std::path::PathBuf;

thread_local! {
    pub(super) static SCALARS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static BULK_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn text_admission_matches_a_scalar_oracle_at_the_byte_limit() {
    // Vary scalar widths, boundaries, unrelated control sequences and line endings. The
    // oracle deliberately encodes one character at a time independently of the slice copier.
    let pieces = ["", "a", "日", "é", "🦀", "\u{301}", "\r\n", "\r", "\n", "\0", "\x1b[20~"];
    for first in pieces {
        for second in pieces {
            let text = format!("{first}{second}{first}");
            for bracketed in [false, true] {
                let mut oracle = Vec::new();
                if bracketed {
                    oracle.extend_from_slice(b"\x1b[200~");
                }
                let mut previous = None;
                for scalar in text.chars() {
                    let sent = match (previous, scalar, bracketed) {
                        (Some('\r'), '\n', true) => {
                            // The pair's CR gives way to its LF.
                            oracle.pop();
                            '\n'
                        }
                        (Some('\r'), '\n', false) => {
                            previous = Some(scalar);
                            continue;
                        }
                        (_, '\n', false) => '\r',
                        _ => scalar,
                    };
                    previous = Some(scalar);
                    oracle.extend_from_slice(sent.encode_utf8(&mut [0; 4]).as_bytes());
                }
                if bracketed {
                    oracle.extend_from_slice(b"\x1b[201~");
                }
                assert_encoding(
                    &UserPayload::Text(text.clone()),
                    target(ShellDialect::Cmd, bracketed),
                    &oracle,
                );
            }
        }
    }
}

#[test]
fn text_uses_no_scalar_callbacks_and_copies_only_admitted_bytes() {
    // Count both preflight and output callbacks. A quoted path is the positive control for
    // the scalar counter; even large refusals must not copy an admitted prefix.
    let payload = UserPayload::Text("a日🦀".repeat(32768));
    for bracketed in [false, true] {
        let destination = target(ShellDialect::Posix, bracketed);
        let needed = 262144 + if bracketed { 12 } else { 0 };
        SCALARS.set(0);
        BULK_BYTES.set(0);
        let output = encode_payload(&payload, destination, needed).unwrap();
        assert_eq!(output.len(), needed);
        assert_eq!((SCALARS.get(), BULK_BYTES.get()), (0, needed));
        BULK_BYTES.set(0);
        assert_eq!(
            encode_payload(&payload, destination, needed - 1),
            Err(PasteRefusal::TooLarge { needed })
        );
        assert_eq!((SCALARS.get(), BULK_BYTES.get()), (0, 0));
        let path = encode_payload(&paths(&["file name"]), destination, 128).unwrap();
        assert_eq!(SCALARS.get(), 2 * path.len());
        assert_eq!(BULK_BYTES.get(), 0);
    }
}

fn target(dialect: ShellDialect, bracketed: bool) -> PasteTarget {
    PasteTarget { bracketed, dialect }
}

fn paths(values: &[&str]) -> UserPayload {
    UserPayload::Paths(values.iter().map(PathBuf::from).collect())
}

fn assert_encoding(payload: &UserPayload, target: PasteTarget, expected: &[u8]) {
    let needed = encoded_len(payload, target).expect("valid payload length");
    let encoded = crate::encode_payload(payload, target, expected.len()).expect("encode payload");
    assert_eq!(encoded, expected);
    assert_eq!(needed, encoded.len(), "the preflight length must equal the emitted bytes");
    if !expected.is_empty() {
        assert_eq!(
            crate::encode_payload(payload, target, expected.len() - 1),
            Err(PasteRefusal::TooLarge { needed: expected.len() })
        );
    }
}

#[test]
fn text_changes_only_its_line_ends_with_and_without_brackets() {
    // Other bytes stay, control bytes and empty input included. A plain paste sends what Enter
    // sends for each line end, once; a bracketed one keeps the text's own LF and CR.
    for (text, plain, wrapped) in [
        ("", "", "\x1b[200~\x1b[201~"),
        ("hello", "hello", "\x1b[200~hello\x1b[201~"),
        ("a\r\nb\n", "a\rb\r", "\x1b[200~a\nb\n\x1b[201~"),
        ("a\nb\rc", "a\rb\rc", "\x1b[200~a\nb\rc\x1b[201~"),
        ("\r\r\n\n", "\r\r\r", "\x1b[200~\r\n\n\x1b[201~"),
        ("日本 ü\t\0\x1b[31m", "日本 ü\t\0\x1b[31m", "\x1b[200~日本 ü\t\0\x1b[31m\x1b[201~"),
    ] {
        for dialect in [
            ShellDialect::Posix,
            ShellDialect::PowerShell,
            ShellDialect::Cmd,
            ShellDialect::Fish,
            ShellDialect::Unknown,
        ] {
            let payload = UserPayload::Text(text.to_owned());
            assert_encoding(&payload, target(dialect, false), plain.as_bytes());
            assert_encoding(&payload, target(dialect, true), wrapped.as_bytes());
        }
    }
}

#[test]
fn powershell_paths_double_ascii_and_typographic_single_quotes() {
    // A quote inside a path remains one literal character after PowerShell parses the argument.
    for (path, expected) in [
        (r"C:\O'Brien\a.txt", r"'C:\O''Brien\a.txt'"),
        (r"C:\O’Brien\a.txt", r"'C:\O’’Brien\a.txt'"),
        (r"C:\‘a’\b.txt", r"'C:\‘‘a’’\b.txt'"),
        (r"C:\‚b‛\c.txt", r"'C:\‚‚b‛‛\c.txt'"),
        (r#"C:\“x”\"„.txt"#, r#"'C:\“x”\"„.txt'"#),
    ] {
        assert_encoding(
            &paths(&[path]),
            target(ShellDialect::PowerShell, false),
            expected.as_bytes(),
        );
    }
}

#[test]
fn cmd_paths_use_double_quotes_and_refuse_expansion_characters() {
    // cmd receives a spaced path as one argument; its quote and expansion characters fail closed.
    assert_encoding(
        &paths(&[r"C:\My Files\a.txt"]),
        target(ShellDialect::Cmd, false),
        br#""C:\My Files\a.txt""#,
    );
    for path in [r#"C:\a"b.txt"#, r"C:\%TEMP%\a.txt", r"C:\wow!\a.txt"] {
        assert_eq!(
            crate::encode_payload(&paths(&[path]), target(ShellDialect::Cmd, false), usize::MAX),
            Err(PasteRefusal::CmdUnsafeCharacter)
        );
    }
}

#[test]
fn unknown_paths_match_posix_quoting() {
    // An unknown shell uses the existing POSIX contract, including embedded apostrophes.
    let payload = paths(&["/tmp/it's/a.txt", "/tmp/a&b/c.txt", ""]);
    let expected = b"'/tmp/it'\\''s/a.txt' '/tmp/a&b/c.txt' ''";
    assert_encoding(&payload, target(ShellDialect::Posix, false), expected);
    assert_encoding(&payload, target(ShellDialect::Unknown, false), expected);
}

#[test]
fn paths_join_with_one_space_and_wrap_as_one_paste() {
    // The complete Unicode path list gets one pair of paste guards, not one pair per argument.
    let payload = paths(&["日本 ü/a.txt", "my files/b.txt"]);
    for dialect in [ShellDialect::Posix, ShellDialect::PowerShell, ShellDialect::Unknown] {
        assert_encoding(
            &payload,
            target(dialect, false),
            "'日本 ü/a.txt' 'my files/b.txt'".as_bytes(),
        );
        assert_encoding(
            &payload,
            target(dialect, true),
            "\x1b[200~'日本 ü/a.txt' 'my files/b.txt'\x1b[201~".as_bytes(),
        );
    }
    assert_encoding(
        &payload,
        target(ShellDialect::Cmd, true),
        "\x1b[200~\"日本 ü/a.txt\" \"my files/b.txt\"\x1b[201~".as_bytes(),
    );
}

#[test]
fn empty_path_list_emits_no_bytes_even_when_bracketed() {
    // No dropped paths means no input, whereas empty Text still follows wrap_paste's guard rule.
    for bracketed in [false, true] {
        for dialect in [
            ShellDialect::Posix,
            ShellDialect::PowerShell,
            ShellDialect::Cmd,
            ShellDialect::Fish,
            ShellDialect::Unknown,
        ] {
            assert_encoding(&paths(&[]), target(dialect, bracketed), b"");
        }
    }
}

#[test]
fn path_controls_refuse_the_whole_list_before_size_admission() {
    // Validate every member before sizing or emitting an accepted prefix, including Unicode controls.
    for control in ['\0', '\n', '\r', '\t', '\x1b', '\u{7f}', '\u{85}'] {
        let invalid = format!("bad{control}path");
        for dialect in [
            ShellDialect::Posix,
            ShellDialect::PowerShell,
            ShellDialect::Cmd,
            ShellDialect::Fish,
            ShellDialect::Unknown,
        ] {
            assert_eq!(
                crate::encode_payload(&paths(&["valid path", &invalid]), target(dialect, true), 0),
                Err(PasteRefusal::ControlCharacter)
            );
        }
    }
}

#[test]
fn one_cmd_unsafe_member_refuses_the_whole_list() {
    // A safe prefix never bypasses validation of a later cmd expansion character.
    for invalid in ["percent%", "bang!", "double\"quote"] {
        assert_eq!(
            crate::encode_payload(
                &paths(&["valid path", invalid]),
                target(ShellDialect::Cmd, false),
                0
            ),
            Err(PasteRefusal::CmdUnsafeCharacter)
        );
    }
}

#[cfg(unix)]
#[test]
fn non_unicode_unix_member_refuses_without_lossy_conversion() {
    // Native filename bytes must remain distinguishable from a replacement-character path.
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let payload = UserPayload::Paths(vec![
        PathBuf::from("valid path"),
        PathBuf::from(OsStr::from_bytes(b"/tmp/invalid-\xff")),
    ]);
    assert_eq!(
        crate::encode_payload(&payload, target(ShellDialect::Posix, false), 0),
        Err(PasteRefusal::NonUnicodePath)
    );
}

#[cfg(windows)]
#[test]
fn non_unicode_windows_member_refuses_without_lossy_conversion() {
    // An unpaired UTF-16 surrogate is a native filename unit, not a Unicode replacement character.
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    let payload = UserPayload::Paths(vec![
        PathBuf::from("valid path"),
        PathBuf::from(OsString::from_wide(&[0x0043, 0x003a, 0x005c, 0xd800])),
    ]);
    assert_eq!(
        crate::encode_payload(&payload, target(ShellDialect::PowerShell, false), 0),
        Err(PasteRefusal::NonUnicodePath)
    );
}

#[test]
fn exact_byte_limit_includes_multibyte_quote_doubling_and_guards() {
    // Admission counts the doubled UTF-8 scalar and both guards, accepting equality and rejecting one byte less.
    let payload = paths(&["’"]);
    assert_encoding(&payload, target(ShellDialect::PowerShell, false), "'’’'".as_bytes());
    assert_encoding(
        &payload,
        target(ShellDialect::PowerShell, true),
        "\x1b[200~'’’'\x1b[201~".as_bytes(),
    );
}

#[test]
fn checked_encoded_length_saturates_overflow_without_wrapping() {
    // Synthetic length terms reach the arithmetic boundary without allocating an impossible payload.
    assert_eq!(text_len(usize::MAX, false), Ok(usize::MAX));
    assert_eq!(text_len(usize::MAX - 12, true), Ok(usize::MAX));
    assert_eq!(text_len(usize::MAX - 11, true), Err(PasteRefusal::TooLarge { needed: usize::MAX }));
    assert_eq!(checked_add_len(usize::MAX - 2, 1), Ok(usize::MAX - 1));
    assert_eq!(checked_add_len(usize::MAX - 1, 1), Ok(usize::MAX));
    assert_eq!(
        checked_add_len(usize::MAX - 1, 2),
        Err(PasteRefusal::TooLarge { needed: usize::MAX })
    );
    assert_eq!(checked_add_len(usize::MAX, 1), Err(PasteRefusal::TooLarge { needed: usize::MAX }));
}

#[test]
fn encoded_lengths_and_quote_helpers_agree_for_all_supported_dialects() {
    // Sizing and final emission share the existing quote rules across empty, special and Unicode values.
    for value in ["", "plain", "a b", "a'b", "a\\b\\'c", "‘’‚‛", "a&b", "日本ü"] {
        for dialect in [
            ShellDialect::Posix,
            ShellDialect::PowerShell,
            ShellDialect::Cmd,
            ShellDialect::Fish,
            ShellDialect::Unknown,
        ] {
            let quoted = match dialect {
                ShellDialect::Posix | ShellDialect::Unknown => shell_quote_posix(value),
                ShellDialect::PowerShell => shell_quote_powershell(value),
                ShellDialect::Cmd => format!("\"{value}\""),
                ShellDialect::Fish => {
                    format!("'{}'", value.replace('\\', r"\\").replace('\'', r"\'"))
                }
            };
            for bracketed in [false, true] {
                let expected =
                    if bracketed { format!("\x1b[200~{quoted}\x1b[201~") } else { quoted.clone() };
                assert_encoding(&paths(&[value]), target(dialect, bracketed), expected.as_bytes());
            }
        }
    }
}

/// Read a fish single-quoted word as fish does: only `\\` and `\'` are escapes, and an unescaped
/// quote ends the word. Returns the argument and whatever follows the word.
fn parse_fish_word(word: &str) -> (String, &str) {
    let mut argument = String::new();
    let mut characters = word.strip_prefix('\'').expect("opening quote").char_indices();
    while let Some((index, character)) = characters.next() {
        match character {
            '\'' => return (argument, &word[index + 2..]),
            '\\' if word[index + 2..].starts_with(['\\', '\'']) => {
                argument.push(characters.next().expect("escaped character").1);
            }
            _ => argument.push(character),
        }
    }
    panic!("unterminated fish word: {word}");
}

/// Every path stays one fish argument, whatever mix of backslashes, quotes and command characters
/// it holds, and the bytes are the ones fish documents.
#[test]
fn fish_paths_escape_backslashes_and_quotes() {
    for (path, expected) in [
        (r"/tmp/foo\'; touch x; #", r"'/tmp/foo\\\'; touch x; #'"),
        (r"/tmp/it's", r"'/tmp/it\'s'"),
        (r"/tmp/back\slash", r"'/tmp/back\\slash'"),
        (r"/tmp/end\", r"'/tmp/end\\'"),
        (r"/tmp/a b/$HOME/(id)/日本 ü", r"'/tmp/a b/$HOME/(id)/日本 ü'"),
    ] {
        assert_encoding(&paths(&[path]), target(ShellDialect::Fish, false), expected.as_bytes());
        assert_eq!(parse_fish_word(expected), (path.to_owned(), ""), "{path}");
    }
    assert_encoding(
        &paths(&[r"a\", "b'"]),
        target(ShellDialect::Fish, true),
        b"\x1b[200~'a\\\\' 'b\\''\x1b[201~",
    );
}

/// Text that spells a paste guard is refused whole for a bracketed paste, before its size is
/// judged, and keeps its guard where no guards are used.
#[test]
fn bracketed_text_with_an_embedded_guard_is_refused() {
    for guard in ["\x1b[201~", "\x1b[200~", "\x1b[0201~", "\u{9b}201~", "\u{9b}200~"] {
        for text in [
            guard.to_owned(),
            format!("{guard}rm x\n"),
            format!("ls{guard}\nrm x\n"),
            format!("ls\x1b{guard}"),
            format!("日本{guard}{guard}"),
        ] {
            let payload = UserPayload::Text(text.clone());
            for limit in [0, usize::MAX] {
                assert_eq!(
                    encode_payload(&payload, target(ShellDialect::Posix, true), limit),
                    Err(PasteRefusal::EmbeddedPasteGuard),
                    "{text:?}"
                );
            }
            let plain = text.replace('\n', "\r");
            assert_encoding(&payload, target(ShellDialect::Posix, false), plain.as_bytes());
        }
    }
    // Text that only resembles a guard stays ordinary text.
    for text in
        ["[201~", "\x1b[201", "\x1b[2010~", "\x1b[20~1~", "\x1b [201~", "201~", "\x1b[1;201~"]
    {
        let guarded = format!("\x1b[200~{text}\x1b[201~");
        assert_encoding(
            &UserPayload::Text(text.to_owned()),
            target(ShellDialect::Posix, true),
            guarded.as_bytes(),
        );
    }
}
