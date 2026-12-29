//! The zero-width characters that follow a cell's own, stored without an allocation when short.

use std::hash::{Hash, Hasher};

/// Trailing characters of one grapheme cluster. A lone combining mark or variation selector, which
/// is what ordinary text holds, fits inside; a longer ZWJ sequence goes to the heap.
#[derive(Clone)]
pub struct ClusterText(Repr);

#[derive(Clone)]
enum Repr {
    /// `length` bytes of valid UTF-8 at the start of `bytes`.
    Inline {
        length: u8,
        bytes: [u8; INLINE_BYTES],
    },
    Heap(Box<str>),
}

/// What fits beside the length in the space a boxed string and its tag take.
const INLINE_BYTES: usize = 22;

/// The bytes of a key as numbers, which compare and hash faster.
#[inline]
fn words_of(key: &[u8; 24]) -> [u64; 3] {
    std::array::from_fn(|index| {
        u64::from_le_bytes(std::array::from_fn(|offset| key[index * 8 + offset]))
    })
}

impl ClusterText {
    /// The characters.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match &self.0 {
            // Only whole strings are stored, so the bytes are valid; the fallback cannot be reached.
            Repr::Inline { length, bytes } => {
                std::str::from_utf8(&bytes[..usize::from(*length)]).unwrap_or_default()
            }
            Repr::Heap(text) => text,
        }
    }

    /// The bytes of the characters, which comparing needs no check of.
    fn as_bytes(&self) -> &[u8] {
        match &self.0 {
            Repr::Inline { length, bytes } => &bytes[..usize::from(*length)],
            Repr::Heap(text) => text.as_bytes(),
        }
    }

    /// The text and its length as three numbers, equal exactly for equal texts, or `None` for one that is
    /// too long to fit inside.
    #[doc(hidden)]
    #[inline]
    #[must_use]
    pub fn short_key(&self) -> Option<[u64; 3]> {
        let Repr::Inline { length, bytes } = &self.0 else {
            // When: the text is not Inline, no fixed size holds it.
            return None;
        };
        // Bytes past the length were never written, so they are zero.
        let mut key = [0; 24];
        key[0] = *length;
        key[1..=INLINE_BYTES].copy_from_slice(bytes);
        Some(words_of(&key))
    }

    /// [`Self::short_key`] of the text whose UTF-8 bytes are `text`, without building it.
    #[doc(hidden)]
    #[inline]
    #[must_use]
    pub fn short_key_of(text: &[u8]) -> Option<[u64; 3]> {
        let mut key = [0; 24];
        key.get_mut(1..=text.len()).filter(|_| text.len() <= INLINE_BYTES)?.copy_from_slice(text);
        key[0] = text.len() as u8;
        Some(words_of(&key))
    }

    /// The length of the text in bytes, which is not read for it.
    #[must_use]
    pub fn byte_len(&self) -> usize {
        match &self.0 {
            Repr::Inline { length, .. } => usize::from(*length),
            Repr::Heap(text) => text.len(),
        }
    }

    /// Bytes this text holds on the heap: none while it fits inside.
    #[must_use]
    pub fn heap_bytes(&self) -> usize {
        match &self.0 {
            Repr::Inline { .. } => 0,
            Repr::Heap(text) => text.len(),
        }
    }

    /// Append one character, moving to the heap only when it no longer fits.
    pub fn push(&mut self, character: char) {
        if let Repr::Inline { length, bytes } = &mut self.0 {
            // When: the text is Inline, its spare bytes may hold the character.
            let start = usize::from(*length);
            let end = start + character.len_utf8();
            if end <= INLINE_BYTES {
                // When: `end` is within INLINE_BYTES, no allocation is needed.
                character.encode_utf8(&mut bytes[start..end]);
                *length = end as u8;
                return;
            }
        }
        let mut text = String::with_capacity(self.as_str().len() + character.len_utf8());
        text.push_str(self.as_str());
        text.push(character);
        self.0 = Repr::Heap(text.into_boxed_str());
    }
}

impl From<char> for ClusterText {
    fn from(character: char) -> Self {
        let mut text = Self(Repr::Inline { length: 0, bytes: [0; INLINE_BYTES] });
        text.push(character);
        text
    }
}

impl From<Box<str>> for ClusterText {
    fn from(text: Box<str>) -> Self {
        if text.len() > INLINE_BYTES {
            // When: `text` does not fit inside, it keeps the allocation it came with.
            return Self(Repr::Heap(text));
        }
        let mut bytes = [0; INLINE_BYTES];
        bytes[..text.len()].copy_from_slice(text.as_bytes());
        Self(Repr::Inline { length: text.len() as u8, bytes })
    }
}

impl std::fmt::Debug for ClusterText {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.as_str().fmt(formatter)
    }
}

impl PartialEq for ClusterText {
    fn eq(&self, other: &Self) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl Eq for ClusterText {}

impl Hash for ClusterText {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_bytes().hash(state);
    }
}

#[cfg(test)]
#[path = "cluster_text_tests.rs"]
mod cluster_text_tests;
