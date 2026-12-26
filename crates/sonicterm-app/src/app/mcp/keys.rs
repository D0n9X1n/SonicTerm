//! Encoding of the keys an agent sends, for one pane.
//!
//! It follows the pane's keyboard modes, read under its parser lock just before: Win32 input
//! records (a key-down and a key-up) when the pane negotiated win32-input mode on Windows,
//! otherwise the same logical encoder synthetic keyboard input uses, followed by a release when the
//! pane's Kitty flags ask for release events.

pub(crate) use sonicterm_mcp_server::keys::parse_key;
use sonicterm_mcp_server::keys::{KeySpec, KeysError, LogicalKey, Modifiers};
use sonicterm_vt::vt::KeyboardModes;
use winit::keyboard::{Key, ModifiersState, NamedKey, SmolStr};

use crate::app::key_encoding::{
    encode_logical_release, encode_logical_with_modes, encode_win32_key, Win32KeyEvent,
};
use crate::app::keyboard_protocol::{KeyboardProtocol, KeyboardSnapshot};

/// The keys F1 to F12 the logical encoder takes, in order.
const FUNCTION_KEYS: [NamedKey; 12] = [
    NamedKey::F1,
    NamedKey::F2,
    NamedKey::F3,
    NamedKey::F4,
    NamedKey::F5,
    NamedKey::F6,
    NamedKey::F7,
    NamedKey::F8,
    NamedKey::F9,
    NamedKey::F10,
    NamedKey::F11,
    NamedKey::F12,
];

/// The native modifiers `held` names.
pub(super) fn modifiers_state(held: Modifiers) -> ModifiersState {
    [
        (held.shift, ModifiersState::SHIFT),
        (held.control, ModifiersState::CONTROL),
        (held.alt, ModifiersState::ALT),
        (held.super_key, ModifiersState::SUPER),
    ]
    .into_iter()
    .filter(|(is_held, _)| *is_held)
    .fold(ModifiersState::empty(), |state, (_, flag)| state | flag)
}

/// The native logical key `key` names, which the encoder takes.
fn native_key(key: LogicalKey) -> Key {
    Key::Named(match key {
        LogicalKey::Enter => NamedKey::Enter,
        LogicalKey::Tab => NamedKey::Tab,
        LogicalKey::Backspace => NamedKey::Backspace,
        LogicalKey::Escape => NamedKey::Escape,
        LogicalKey::Space => NamedKey::Space,
        LogicalKey::ArrowUp => NamedKey::ArrowUp,
        LogicalKey::ArrowDown => NamedKey::ArrowDown,
        LogicalKey::ArrowLeft => NamedKey::ArrowLeft,
        LogicalKey::ArrowRight => NamedKey::ArrowRight,
        LogicalKey::Home => NamedKey::Home,
        LogicalKey::End => NamedKey::End,
        LogicalKey::PageUp => NamedKey::PageUp,
        LogicalKey::PageDown => NamedKey::PageDown,
        LogicalKey::Insert => NamedKey::Insert,
        LogicalKey::Delete => NamedKey::Delete,
        // The parser names only F1 to F12.
        LogicalKey::Function(number) => FUNCTION_KEYS[usize::from(number) - 1],
        LogicalKey::Character(character) => {
            // When: the key is a `character`, it is no named key.
            return Key::Character(SmolStr::new(character.to_string()));
        }
    })
}

/// The UTF-16 units a key-down carries: none for a key that types nothing.
fn unicode_units(unit: &[u16; 1]) -> &[u16] {
    if unit[0] == 0 {
        // When: the key's `unit` is 0, it types nothing and the record carries no units.
        return &[];
    }
    unit
}

/// Encode `keys` for a pane in `snapshot`'s keyboard state; `windows` says whether Win32 input
/// records are possible. Every key is encoded before any byte is returned.
pub(crate) fn encode_keys(
    keys: &[KeySpec],
    snapshot: KeyboardSnapshot,
    windows: bool,
) -> Result<Vec<u8>, KeysError> {
    let modes: KeyboardModes = snapshot.modes();
    let kitty_flags = snapshot.kitty_flags();
    let win32 = snapshot.protocol(windows) == KeyboardProtocol::Win32;
    let mut bytes = Vec::new();
    for spec in keys {
        if win32 {
            // When: the pane negotiated `win32` input, each key is a key-down and a key-up record.
            for key_down in [true, false] {
                let unicode = [spec.unicode];
                bytes.extend(encode_win32_key(Win32KeyEvent {
                    virtual_key: spec.virtual_key,
                    scan_code: spec.scan_code,
                    unicode: unicode_units(&unicode),
                    key_down,
                    control_key_state: spec.control_key_state,
                    repeat_count: 1,
                }));
            }
            continue;
        }
        let (key, mods) = (native_key(spec.key), modifiers_state(spec.mods));
        let press = encode_logical_with_modes(&key, mods, kitty_flags, modes)
            .filter(|press| !press.is_empty())
            .ok_or_else(|| KeysError::Unencodable(format!("{key:?}")))?;
        bytes.extend(press);
        // A release follows only when the Kitty flags ask for release events.
        bytes.extend(encode_logical_release(&key, mods, kitty_flags, modes).unwrap_or_default());
    }
    Ok(bytes)
}

#[cfg(test)]
#[path = "keys_tests.rs"]
mod keys_tests;
