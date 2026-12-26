//! Pins `send_keys` naming: names parse with modifiers, an unknown name is no key, and shifted or
//! punctuation characters carry a US keyboard's key and Win32 codes.

use super::*;

/// Names parse case-insensitively with stacked modifiers; anything else names no key.
#[test]
fn key_names_parse_with_modifiers() {
    let ctrl_c = parse_key("Ctrl+C").unwrap();
    assert_eq!(ctrl_c.mods, Modifiers { control: true, ..Modifiers::default() });
    assert_eq!((ctrl_c.virtual_key, ctrl_c.unicode), (0x43, 0x03));
    let alt_x = parse_key("alt+x").unwrap();
    assert_eq!(alt_x.mods, Modifiers { alt: true, ..Modifiers::default() });
    assert_eq!(parse_key("F12").unwrap().virtual_key, 0x7B);
    assert_eq!(parse_key("PageDown").unwrap().control_key_state, ENHANCED_KEY);
    assert_eq!(
        parse_key("Ctrl+Shift+Up").unwrap().mods,
        Modifiers { control: true, shift: true, ..Modifiers::default() }
    );
    for unknown in ["F13", "F0", "Hyper+a", "ab", "Ctrl+", "é", ""] {
        assert_eq!(parse_key(unknown), None, "{unknown:?}");
    }
}

/// ignores its case, and Ctrl with `[` types ESC.
#[test]
fn shift_and_punctuation_follow_a_us_layout() {
    let shift_a = parse_key("Shift+a").unwrap();
    assert_eq!(shift_a.key, LogicalKey::Character('A'));
    assert_eq!((shift_a.virtual_key, shift_a.unicode), (0x41, u16::from(b'A')));
    assert_ne!(shift_a.control_key_state & SHIFT_PRESSED, 0);
    let upper = parse_key("A").unwrap();
    assert_eq!(
        (upper.virtual_key, upper.scan_code, upper.mods),
        (0x41, 0x1E, Modifiers::default())
    );
    assert_ne!(upper.control_key_state & SHIFT_PRESSED, 0, "uppercase is typed with Shift");
    for (name, typed, virtual_key, scan_code) in
        [("!", b'!', 0x31, 0x02), ("Shift+1", b'!', 0x31, 0x02), ("Shift+/", b'?', 0xBF, 0x35)]
    {
        let spec = parse_key(name).unwrap();
        assert_eq!(spec.key, LogicalKey::Character(char::from(typed)), "{name}");
        assert_eq!(
            (spec.virtual_key, spec.scan_code, spec.unicode),
            (virtual_key, scan_code, u16::from(typed))
        );
        assert_ne!(spec.control_key_state & SHIFT_PRESSED, 0, "{name}");
    }
    let close = parse_key(")").unwrap();
    assert_eq!((close.virtual_key, close.scan_code), (0x30, 0x0B));
    let slash = parse_key("/").unwrap();
    assert_eq!((slash.virtual_key, slash.scan_code, slash.control_key_state), (0xBF, 0x35, 0));
    let (lower, upper) = (parse_key("Ctrl+c").unwrap(), parse_key("Ctrl+C").unwrap());
    assert_eq!(lower, upper, "Ctrl+C is Ctrl+c, with no Shift");
    assert_eq!((upper.unicode, upper.control_key_state), (0x03, LEFT_CTRL_PRESSED));
    let ctrl_shift_a = parse_key("Ctrl+Shift+a").unwrap();
    assert_eq!((ctrl_shift_a.virtual_key, ctrl_shift_a.unicode), (0x41, 0x01));
    let escape = parse_key("Ctrl+[").unwrap();
    assert_eq!((escape.virtual_key, escape.unicode), (0xDB, 0x1B));
    // No printable character is left without a key: none falls back to an unrelated code.
    for byte in b'!'..=b'~' {
        let spec = parse_key(&char::from(byte).to_string()).unwrap();
        assert!(spec.virtual_key != 0 && spec.scan_code != 0, "{:?}", char::from(byte));
        assert_ne!(spec.virtual_key, 0x21, "{:?} is not PageUp", char::from(byte));
    }
}
