//! Remembered glyph sizes, against the answers of the font they were taken from.

use super::*;
use crate::ftwrap;

fn handle() -> FontDataHandle {
    FontDataHandle {
        source: FontDataSource::BuiltIn {
            name: "extents-font",
            data: include_bytes!("../test-fonts/rec-mono/RecMonoSt.Helens-Regular.ttf"),
        },
        index: 0,
        variation: 0,
        origin: crate::locator::FontOrigin::BuiltIn,
        coverage: None,
    }
}

/// Every answer of `font` for `glyph`, straight from HarfBuzz.
fn ask(font: *mut hb_font_t, glyph: hb_codepoint_t) -> Option<[hb_position_t; 4]> {
    let mut size = hb_glyph_extents_t { x_bearing: 0, y_bearing: 0, width: 0, height: 0 };
    let found =
        // SAFETY: `font` is live for the test and `size` is writable for this call.
        unsafe { hb_font_get_glyph_extents(font, glyph, &mut size) };
    (found != 0).then_some([size.x_bearing, size.y_bearing, size.width, size.height])
}

/// The first and the remembered answer both equal the parent's, for every glyph, for a glyph the
/// font does not have, and past the bound, where the table starts again.
#[test]
fn remembered_extents_equal_the_parent_font() {
    let library = ftwrap::Library::new().unwrap();
    let mut face = library.face_from_locator(&handle()).unwrap();
    face.set_font_size(14.0, 144).unwrap();
    let mut font =
        // SAFETY: `face` is live and HarfBuzz takes its own reference to it.
        unsafe { Font::new(face.face) };
    font.font_changed();
    let remembering =
        // SAFETY: `font.font` is live, and the reference is released at the end of the test.
        unsafe { remembering_extents(font.font) }.unwrap();
    let glyph_count =
        // SAFETY: `face` is live.
        unsafe { (*face.face).num_glyphs } as hb_codepoint_t;
    assert!(glyph_count as usize > MAX_MEASURED_GLYPHS, "the font has to overflow the table");
    let mut sized = 0;
    for glyph in 0..glyph_count + 1 {
        let expected = ask(font.font, glyph);
        assert_eq!(ask(remembering, glyph), expected, "first answer for {glyph}");
        assert_eq!(ask(remembering, glyph), expected, "remembered answer for {glyph}");
        sized += usize::from(expected.is_some_and(|size| size[2] != 0));
    }
    assert!(sized > MAX_MEASURED_GLYPHS, "only {sized} glyphs have a size to compare");
    // SAFETY: this releases the one reference the test owns.
    unsafe { hb_font_destroy(remembering) };
}

/// A glyph is measured once, a missing size is remembered too, and a full table starts again
/// instead of growing.
#[test]
fn a_glyph_is_measured_once_until_the_table_is_full() {
    let measured = MeasuredExtents::default();
    let calls = std::cell::Cell::new(0);
    let ask = |glyph: usize| {
        let size = hb_glyph_extents_t { x_bearing: 0, y_bearing: 0, width: 1, height: 1 };
        recall(&measured, glyph as hb_codepoint_t, || {
            calls.set(calls.get() + 1);
            (glyph != 0).then_some(size)
        })
        .is_some()
    };
    for _ in 0..2 {
        assert!(!ask(0) && ask(1));
    }
    assert_eq!(calls.get(), 2);
    for glyph in 0..MAX_MEASURED_GLYPHS {
        ask(glyph);
    }
    assert_eq!((calls.get(), measured.borrow().len()), (MAX_MEASURED_GLYPHS, MAX_MEASURED_GLYPHS));
    ask(MAX_MEASURED_GLYPHS);
    assert_eq!(measured.borrow().len(), 1);
}
