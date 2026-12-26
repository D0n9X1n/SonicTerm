//! The key messages a typed character becomes.

use super::*;
use crate::record::typed_character;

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
