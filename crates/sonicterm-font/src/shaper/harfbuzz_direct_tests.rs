//! Results converted straight from the shaper's glyphs, against the general cluster handling.

use super::*;
use crate::locator::{FontDataHandle, FontDataSource, FontOrigin};
use std::path::PathBuf;

/// A text face, then a symbol face that covers characters the first one lacks.
fn shaper() -> HarfbuzzShaper {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let faces = [
        root.join("test-fonts/rec-mono/RecMonoSt.Helens-Regular.ttf"),
        root.join("../../assets/fonts/SymbolsNerdFontMono-Regular.ttf"),
    ]
    .map(|path| {
        ParsedFont::from_locator(&FontDataHandle {
            source: FontDataSource::OnDisk(path),
            index: 0,
            variation: 0,
            origin: FontOrigin::BuiltIn,
            coverage: None,
        })
        .unwrap()
    });
    HarfbuzzShaper::new(&config::ConfigHandle::new(config::Config::default()), &faces, 2).unwrap()
}

type Shaped = (Vec<GlyphInfo>, Vec<char>);

/// The glyphs and missing characters of `text`, and how many results were converted directly.
fn shape(
    shaper: &HarfbuzzShaper,
    text: &str,
    direction: Direction,
    range: Option<Range<usize>>,
) -> (Shaped, usize) {
    let mut missing = Vec::new();
    let before = DIRECT_SHAPES.get();
    let presentation = Some(Presentation::Text);
    let glyphs =
        shaper.shape(text, 14.0, 144, &mut missing, presentation, direction, range, None).unwrap();
    ((glyphs, missing), DIRECT_SHAPES.get() - before)
}

/// Shape `text` directly where possible and through the general handling, on fresh shapers so an
/// opened face cannot matter; require every field equal and return the direct conversions.
fn compare(text: &str, direction: Direction, range: Option<Range<usize>>) -> usize {
    let (direct, converted) = shape(&shaper(), text, direction, range.clone());
    GENERAL_PATH_ONLY.set(true);
    let (general, unconverted) = shape(&shaper(), text, direction, range.clone());
    GENERAL_PATH_ONLY.set(false);
    assert_eq!(unconverted, 0);
    assert_eq!(direct, general, "{text:?} {direction:?} {range:?}");
    converted
}

/// A padded process row, every printable ASCII character, ligature candidates, a sub-range and a
/// single space convert directly and equal the general result in every field. An empty range has
/// nothing to convert and stays equal.
#[test]
fn plain_ascii_converts_directly_to_the_general_result() {
    let row =
        format!("{:<125}", "  4242 perf        20   0   811M   93M S   12    3  17:05.42 rustc");
    let printable: String = (b' '..=b'~').map(char::from).collect();
    for text in [row.as_str(), &printable, "a -> b != c === d |> e", " "] {
        assert_eq!(compare(text, Direction::LeftToRight, None), 1, "{text:?}");
    }
    let mixed = "\u{4e2d}12:34 ok\u{4e2d}";
    assert_eq!(compare(mixed, Direction::LeftToRight, Some(3..11)), 1, "offsets stay in the text");
    assert_eq!(compare(&row, Direction::LeftToRight, Some(7..60)), 1);
    compare(&row, Direction::LeftToRight, Some(9..9));
}

/// Text with a character that needs a fallback face, has no glyph, joins its neighbour or takes two
/// cells, and right-to-left text, keep the general handling for the run they are in. Only a
/// fallback run that is itself plain could convert, and none here is.
#[test]
fn other_text_keeps_the_general_handling() {
    for text in ["a\u{f015}b", "a\u{4e2d}b", "e\u{301}x", "x\u{1f600}\u{fe0e}y", "a\u{5d0}\u{5d1}b"]
    {
        assert_eq!(compare(text, Direction::LeftToRight, None), 0, "{text:?}");
        assert_eq!(compare(text, Direction::RightToLeft, None), 0, "{text:?}");
    }
    assert_eq!(compare("plain 12:34", Direction::RightToLeft, None), 0);
}

/// The shaper's glyphs decide, not the text: a ligature, a glyph split in two, a missing glyph,
/// reordered or merged clusters and a wrong count all fail for the same ASCII text.
#[test]
fn only_one_glyph_per_byte_in_order_is_direct() {
    let infos = |glyphs: &[(u32, u32)]| -> Vec<harfbuzz::hb_glyph_info_t> {
        glyphs
            .iter()
            .map(|&(codepoint, cluster)| harfbuzz::hb_glyph_info_t {
                codepoint,
                cluster,
                mask: 0,
                var1: harfbuzz::hb_var_int_t { u32_: 0 },
                var2: harfbuzz::hb_var_int_t { u32_: 0 },
            })
            .collect()
    };
    let position = harfbuzz::hb_glyph_position_t {
        x_advance: 0,
        y_advance: 0,
        x_offset: 0,
        y_offset: 0,
        var: harfbuzz::hb_var_int_t { u32_: 0 },
    };
    let direct = |glyphs: &[(u32, u32)], text: &str, range: Range<usize>| {
        let positions = vec![position; glyphs.len()];
        is_one_glyph_per_byte(&infos(glyphs), &positions, text, &range)
    };
    assert!(direct(&[(5, 2), (6, 3), (7, 4)], "xxfiz", 2..5));
    for (case, glyphs) in [
        ("ligature", &[(5, 2), (7, 4)][..]),
        ("split", &[(5, 2), (5, 2), (6, 3), (7, 4)]),
        ("missing", &[(5, 2), (0, 3), (7, 4)]),
        ("reordered", &[(6, 3), (5, 2), (7, 4)]),
        ("merged", &[(5, 2), (6, 2), (7, 4)]),
        ("range-relative", &[(5, 0), (6, 1), (7, 2)]),
        ("empty", &[]),
    ] {
        assert!(!direct(glyphs, "xxfiz", 2..5), "{case}");
    }
    for text in ["a\tb", "a\u{7f}b"] {
        assert!(!direct(&[(5, 0), (6, 1), (7, 2)], text, 0..3), "{text:?}");
    }
    let short = [position; 2];
    assert!(!is_one_glyph_per_byte(&infos(&[(5, 0), (6, 1), (7, 2)]), &short, "abc", &(0..3)));
}
