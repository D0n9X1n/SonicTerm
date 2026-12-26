//! The key messages a typed character becomes.

use super::*;
use crate::{probe::probe_tests::typing_probe, record::typed_character};

/// Every character the typing scenario types has a key that needs no modifier.
#[test]
fn every_typed_character_has_its_own_key() {
    for index in 0..36 {
        let character = typed_character(index);
        let key = virtual_key(character).expect("a typed character has a key");
        assert_eq!(char::from(key as u8).to_ascii_lowercase(), character);
    }
    assert_eq!((virtual_key('a'), virtual_key('9')), (Some(0x41), Some(0x39)));
    assert_eq!((virtual_key('!'), virtual_key('é')), (None, None), "these need more than one key");
}

/// A press counts one repeat with its scan code; a release also says the key was down and went up.
#[test]
fn key_data_separates_a_press_from_a_release() {
    assert_eq!(key_data(0x1e, true), 0x001e_0001);
    assert_eq!(key_data(0x1e, false) as u32, 0xc01e_0001);
}

/// Only the posted character's own first press or release is taken for it. Another key, the other
/// direction or a repeat comes from a keyboard, and crediting it would time the wrong key.
#[test]
fn only_the_posted_transition_is_taken_for_it() {
    use winit::keyboard::NamedKey;
    let letter = |text: &str| Key::Character(text.into());
    for state in [ElementState::Pressed, ElementState::Released] {
        let other = if state.is_pressed() { ElementState::Released } else { ElementState::Pressed };
        let posted = PostedKey { character: '1', state };
        let arrives =
            |key: &Key, state, repeat| posted.is_event((key, KeyLocation::Standard), state, repeat);
        assert!(arrives(&letter("1"), state, false));
        assert!(!arrives(&letter("1"), state, true), "a repeat");
        assert!(!arrives(&letter("1"), other, false), "the other direction");
        for key in [letter("2"), letter("a"), letter("11"), Key::Named(NamedKey::Enter)] {
            assert!(!arrives(&key, state, false), "{key:?}");
        }
        assert!(!posted.is_event((&letter("1"), KeyLocation::Numpad), state, false), "the keypad");
    }
}

/// A phase whose last press or release never arrived is invalid, though every character was typed.
#[test]
fn a_phase_that_ends_with_a_key_on_its_way_is_invalid() {
    let (mut probe, _) = typing_probe("S2", "keys");
    assert_eq!(probe.lost_key_problem(), None);
    for state in [ElementState::Pressed, ElementState::Released] {
        probe.posted_key = Some(PostedKey { character: 'z', state });
        let problem = probe.lost_key_problem().expect("the key is still on its way");
        assert!(problem.contains("'z'") && problem.contains(&format!("{state:?}")), "{problem}");
    }
}
