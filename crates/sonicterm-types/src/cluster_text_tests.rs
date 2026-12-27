//! Short and long cluster text behave the same; only where the bytes live differs.
use super::*;

/// Appending keeps every character across the move to the heap, and only then costs heap bytes.
#[test]
fn text_grows_from_inline_to_the_heap_without_losing_a_character() {
    let mut text = ClusterText::from('\u{301}');
    let mut expected = String::from('\u{301}');
    for character in std::iter::repeat_n(['\u{200d}', '\u{1f467}', '\u{fe0f}'], 6).flatten() {
        text.push(character);
        expected.push(character);
        assert_eq!(text.as_str(), expected);
        let heap_bytes = if expected.len() > INLINE_BYTES { expected.len() } else { 0 };
        assert_eq!(text.heap_bytes(), heap_bytes, "{} bytes", expected.len());
        assert_eq!(text, ClusterText::from(expected.clone().into_boxed_str()));
    }
    assert!(text.heap_bytes() > 0, "the sequence is long enough to leave the inline form");
    assert_eq!(&*text.into_boxed_str(), expected);
}

/// Text that exactly fills the inline form costs no heap, and one byte more does, whichever way it
/// was built. Clones, equality and hashes follow the characters, not where they live.
#[test]
fn text_leaves_the_inline_form_only_past_its_last_byte() {
    use std::hash::{BuildHasher, RandomState};
    let hasher = RandomState::new();
    let full = "\u{301}".repeat(INLINE_BYTES / 2);
    assert_eq!(full.len(), INLINE_BYTES);
    // One, two, three and four byte characters that end on, or cross, the last inline byte.
    for (kept, last) in
        [(20, '\u{301}'), (22, 'a'), (20, '\u{fe0f}'), (20, '\u{e0100}'), (18, '\u{e0100}')]
    {
        let mut expected = full[..kept].to_owned();
        let mut pushed = ClusterText::from(expected.clone().into_boxed_str());
        assert_eq!(pushed.heap_bytes(), 0);
        pushed.push(last);
        expected.push(last);
        let boxed = ClusterText::from(expected.clone().into_boxed_str());
        let heap_bytes = if expected.len() > INLINE_BYTES { expected.len() } else { 0 };
        for text in [&pushed, &boxed, &pushed.clone()] {
            assert_eq!(text.as_str(), expected);
            assert_eq!(text.heap_bytes(), heap_bytes, "{} bytes", expected.len());
            assert_eq!(text, &boxed);
            assert_eq!(hasher.hash_one(text), hasher.hash_one(&boxed));
        }
        assert_ne!(pushed, ClusterText::from(full[..kept].to_owned().into_boxed_str()));
        assert_eq!(&*pushed.into_boxed_str(), expected);
    }
}

/// The inline form makes no rare-attribute box larger than the allocator's next size step.
#[test]
fn inline_text_keeps_the_rare_attribute_box_small() {
    assert_eq!(size_of::<Option<ClusterText>>(), 24);
    assert!(size_of::<crate::FatAttributes>() <= 48);
}
