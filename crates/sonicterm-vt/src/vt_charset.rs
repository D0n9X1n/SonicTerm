//! The character sets G0 and G1, and which of them printed text uses.
//!
//! `ESC ( 0` and `ESC ) 0` put DEC special graphics, the line-drawing set, in G0 or G1. SO selects
//! G1 and SI selects G0. Any other set prints as ASCII, because UTF-8 text already has its
//! characters. G2 and G3 cannot be selected, so designating them does nothing.

/// What the bytes 0x60 to 0x7e print in DEC special graphics.
const SPECIAL_GRAPHICS: [char; 31] = [
    '◆', '▒', '␉', '␌', '␍', '␊', '°', '±', '␤', '␋', '┘', '┐', '┌', '└', '┼', '⎺', '⎻', '─', '⎼',
    '⎽', '├', '┤', '┴', '┬', '│', '≤', '≥', 'π', '≠', '£', '·',
];

/// The sets in G0 and G1 and the shift state, as DECSC saves them.
#[derive(Debug, Clone, Copy, Default)]
pub(in crate::vt) struct Charsets {
    /// Whether G0 and G1 hold DEC special graphics rather than ASCII.
    special: [bool; 2],
    /// Whether SO selected G1; otherwise G0 is in use.
    shifted_out: bool,
}

impl Charsets {
    /// Whether printed letters are drawn as DEC special graphics now.
    #[inline]
    pub(in crate::vt) fn graphics_active(self) -> bool {
        self.special[usize::from(self.shifted_out)]
    }

    /// Select G1 (SO) or G0 (SI).
    pub(in crate::vt) fn shift(&mut self, out: bool) {
        self.shifted_out = out;
    }

    /// Put the set that `final_byte` names in the slot of `intermediates`: `(` for G0, `)` for G1.
    pub(in crate::vt) fn designate(&mut self, intermediates: &[u8], final_byte: u8) {
        let special = final_byte == b'0';
        match intermediates {
            b"(" => self.special[0] = special,
            b")" => self.special[1] = special,
            _ => {
                // When: intermediates name G2, G3 or a longer designation, no selectable set changes.
            }
        }
    }

    /// What `character` prints as in the set in use.
    #[inline]
    pub(in crate::vt) fn map(self, character: char) -> char {
        if !self.graphics_active() {
            // When: graphics_active is false, every character prints as itself.
            return character;
        }
        (character as usize)
            .checked_sub(0x60)
            .and_then(|index| SPECIAL_GRAPHICS.get(index))
            .copied()
            .unwrap_or(character)
    }
}

#[cfg(test)]
#[path = "vt_charset_tests.rs"]
mod vt_charset_tests;
