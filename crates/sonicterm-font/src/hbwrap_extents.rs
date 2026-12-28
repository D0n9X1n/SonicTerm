//! Measured glyph sizes, kept so that placing marks does not load each glyph again.
//!
//! HarfBuzz places a mark by the sizes of its base and of the mark when the font has no rules for
//! it. The FreeType font functions load the whole glyph for each answer, from the open font file.

use super::*;
use std::cell::RefCell;
use std::collections::HashMap;

/// Most glyphs one font remembers, as many as fill a table of 1,024 slots. Text rarely stacks
/// marks on more, and a full table starts again.
const MAX_MEASURED_GLYPHS: usize = 896;

/// The size of each measured glyph, or `None` for one that has no size.
type MeasuredExtents = RefCell<HashMap<hb_codepoint_t, Option<hb_glyph_extents_t>>>;

/// A font that answers everything as `parent` does, but asks it for each glyph's size only once.
/// It copies the scale and variation of `parent`, so a change to either needs a new one. `None` when
/// HarfBuzz cannot create it.
///
/// # Safety
///
/// `parent` must point to a live `hb_font_t`; the result holds its own reference to it.
// SAFETY: callers must provide a live `parent`; the caller owns the returned font reference.
pub(super) unsafe fn remembering_extents(parent: *mut hb_font_t) -> Option<*mut hb_font_t> {
    // SAFETY: `parent` is live. The new font and callback table are checked against HarfBuzz's
    // immutable empty objects before use, and `measured` is freed by `release` with the font.
    unsafe {
        let font = hb_font_create_sub_font(parent);
        let funcs = hb_font_funcs_create();
        if font == hb_font_get_empty() || funcs == hb_font_funcs_get_empty() {
            // When: `font` or `funcs` is the shared empty object, HarfBuzz is out of memory.
            hb_font_funcs_destroy(funcs);
            hb_font_destroy(font);
            return None;
        }
        hb_font_funcs_set_glyph_extents_func(funcs, Some(extents), std::ptr::null_mut(), None);
        let measured: Box<MeasuredExtents> = Box::default();
        hb_font_set_funcs(font, funcs, Box::into_raw(measured) as *mut c_void, Some(release));
        // The font keeps its own reference to the callback table.
        hb_font_funcs_destroy(funcs);
        Some(font)
    }
}

/// The size of `glyph` from `measured`, or from `measure` the first time.
fn recall(
    measured: &MeasuredExtents,
    glyph: hb_codepoint_t,
    measure: impl FnOnce() -> Option<hb_glyph_extents_t>,
) -> Option<hb_glyph_extents_t> {
    let known = measured.borrow().get(&glyph).copied();
    known.unwrap_or_else(|| {
        let answer = measure();
        let mut measured = measured.borrow_mut();
        if measured.len() >= MAX_MEASURED_GLYPHS {
            measured.clear();
        }
        measured.insert(glyph, answer);
        answer
    })
}

/// Answer one size request from the table, or from the parent font the first time.
// SAFETY: HarfBuzz passes the live font that `remembering_extents` created, the `MeasuredExtents` it
// owns as `font_data`, and writable storage for one record in `out`.
unsafe extern "C" fn extents(
    font: *mut hb_font_t,
    font_data: *mut c_void,
    glyph: hb_codepoint_t,
    out: *mut hb_glyph_extents_t,
    _user_data: *mut c_void,
) -> hb_bool_t {
    let measured =
        // SAFETY: `font_data` is the table the font owns, which lives until `release`.
        unsafe { &*(font_data as *const MeasuredExtents) };
    let answer = recall(measured, glyph, || {
        let mut size = hb_glyph_extents_t { x_bearing: 0, y_bearing: 0, width: 0, height: 0 };
        let found =
            // SAFETY: `font` is live and holds its parent, and `size` is writable for this call.
            unsafe { hb_font_get_glyph_extents(hb_font_get_parent(font), glyph, &mut size) };
        (found != 0).then_some(size)
    });
    let Some(size) = answer else {
        // When: `answer` is `None`, the glyph has no size and HarfBuzz leaves the mark in place.
        return 0;
    };
    // SAFETY: HarfBuzz supplies `out` as writable storage for one record.
    unsafe { *out = size };
    1
}

/// Free the table of a font that is gone.
// SAFETY: HarfBuzz calls this once, with the pointer `remembering_extents` took from its `Box`.
unsafe extern "C" fn release(font_data: *mut c_void) {
    let measured =
        // SAFETY: `font_data` is the unreclaimed `Box` this font owned.
        unsafe { Box::from_raw(font_data as *mut MeasuredExtents) };
    drop(measured);
}

#[cfg(test)]
#[path = "hbwrap_extents_tests.rs"]
mod hbwrap_extents_tests;
