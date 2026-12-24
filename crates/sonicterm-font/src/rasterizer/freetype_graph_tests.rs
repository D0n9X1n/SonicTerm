//! COLRv1 graph shape: composites stay isolated, and malformed graphs end with an error.

use super::freetype_tests::*;
use super::*;

/// Fixture glyph ids, in the generator's glyph order.
const GLYPH_COMPOSED: u32 = 12;
const GLYPH_NESTED: u32 = 13;
const GLYPH_SHARED: u32 = 14;

/// The graphs a walk must bound, built by the same generator; HarfBuzz refuses this font's COLR table.
const GRAPH_FIXTURE: &[u8] = include_bytes!("../../test-fonts/colr-graph-fixture.ttf");
const GLYPH_CYCLIC: u32 = 4;
const GLYPH_DEEP: u32 = 5;
const GLYPH_FAN_FIRST: u32 = 6;
const FAN_LEVELS: u32 = 6;

/// The walk's result for `glyph_id` of the graph fixture, with its whole error chain as text.
fn graph_glyph(glyph_id: u32) -> Result<RasterizedGlyph, String> {
    let font = fixture_font_from("colr-graph-fixture", GRAPH_FIXTURE);
    try_colr_glyph(&font, glyph_id, 26.0).map_err(|error| format!("{error:#}"))
}

const BLUE: [f64; 3] = [0.0, 0.0, 255.0];
const GREEN: [f64; 3] = [0.0, 255.0, 0.0];
const YELLOW: [f64; 3] = [255.0, 255.0, 0.0];

/// Checks `glyph_id` at each font-unit point against its color, in the walker and in HarfBuzz.
fn assert_painted(glyph_id: u32, points: &[((f64, f64), [f64; 3])]) {
    for size_px in [26.0, 64.0] {
        let scale = size_px / FIXTURE_UNITS_PER_EM;
        let walked = fixture_colr_glyph(glyph_id, size_px, false);
        let reference = fixture_harfbuzz_glyph(glyph_id, size_px);
        for ((font_x, font_y), expected) in points {
            for (painter, glyph) in [("FreeType", &walked), ("HarfBuzz", &reference)] {
                let context = format!("{painter} {size_px}px at font ({font_x}, {font_y})");
                let Some((rgba, _)) = pixel_at(glyph, font_x * scale, font_y * scale) else {
                    panic!("{context}: no pixel");
                };
                assert_eq!(rgba[3], 255, "{context}: {rgba:?}");
                assert_rgb_near(rgba, *expected, 4.0, &context);
            }
        }
    }
}

/// A SRC_IN composite above another layer keeps its source only where its own backdrop is, and the
/// layer below keeps every pixel outside that backdrop.
#[test]
fn colr_composite_leaves_earlier_layers_alone() {
    assert_painted(
        GLYPH_COMPOSED,
        &[
            ((200.0, 200.0), GREEN),
            ((800.0, 200.0), BLUE),
            ((200.0, 800.0), BLUE),
            ((1200.0, 1200.0), BLUE),
        ],
    );
}

/// A composite used as another composite's backdrop is isolated the same way at every level.
#[test]
fn colr_nested_composites_are_isolated_at_every_level() {
    assert_painted(
        GLYPH_NESTED,
        &[
            ((200.0, 200.0), YELLOW),
            ((1000.0, 1000.0), GREEN),
            ((600.0, 600.0), BLUE),
            ((1400.0, 400.0), BLUE),
        ],
    );
}

/// Every group, clip and transform the walker opens is closed in order, so nothing it sets for one
/// branch reaches the next.
#[test]
fn colr_walk_closes_everything_it_opens() {
    for glyph_id in [GLYPH_COMPOSED, GLYPH_NESTED, GLYPH_SHARED] {
        let mut open = Vec::new();
        for op in fixture_walker_ops(glyph_id, 26.0) {
            match op {
                PaintOp::PushGroup => open.push("group"),
                PaintOp::PushClip(_) => open.push("clip"),
                PaintOp::PushTransform(_) => open.push("transform"),
                PaintOp::PopGroup(_) => assert_eq!(open.pop(), Some("group")),
                PaintOp::PopClip => assert_eq!(open.pop(), Some("clip")),
                PaintOp::PopTransform => assert_eq!(open.pop(), Some("transform")),
                _ => {}
            }
        }
        assert!(open.is_empty(), "glyph {glyph_id} left {open:?} open");
    }
}

/// Two branches may reuse one child paint; that is no cycle, and both copies draw.
#[test]
fn colr_graphs_may_share_a_child() {
    let size_px = 26.0;
    let scale = size_px / FIXTURE_UNITS_PER_EM;
    let glyph = fixture_colr_glyph(GLYPH_SHARED, size_px, false);
    let colors = [800.0, 2400.0].map(|font_x| {
        let (rgba, _) = pixel_at(&glyph, font_x * scale, 400.0 * scale).expect("both copies draw");
        rgba
    });
    assert_eq!(colors[0], colors[1]);
    assert_eq!(colors[0][3], 255);
}

/// A graph that refers to itself, or nests deeper than the walker follows, fails with an error that
/// names the limit instead of exhausting the stack.
#[test]
fn colr_cyclic_and_deep_graphs_end_with_an_error() {
    for glyph_id in [GLYPH_CYCLIC, GLYPH_DEEP] {
        let error = graph_glyph(glyph_id).err().expect("a bounded walk");
        assert!(error.contains("nests deeper"), "glyph {glyph_id}: {error}");
    }
}

/// A shallow graph that fans out is bounded by its total work: a moderate fan draws, and one that
/// would record hundreds of thousands of operations fails.
#[test]
fn colr_fan_out_is_bounded_by_total_work() {
    assert!(graph_glyph(GLYPH_FAN_FIRST + 2).is_ok());
    let error = graph_glyph(GLYPH_FAN_FIRST + FAN_LEVELS).err().expect("a bounded walk");
    assert!(error.contains("more than"), "{error}");
}

/// The work limit counts what an operation holds, not only how many there are: contour segments and
/// gradient stops spend it too, and spending exactly the limit is still allowed.
#[test]
fn colr_work_counts_contours_and_stops() {
    let rasterizer =
        FreeTypeRasterizer::from_locator(&fixture_font(false), DisplayPixelGeometry::RGB).unwrap();
    let mut face = rasterizer.face.borrow_mut();
    let mut walker = Walker::new(FT_LOAD_NO_HINTING as i32, &mut face);
    walker.spend(MAX_PAINT_WORK - 1).unwrap();
    walker.spend(1).unwrap();
    assert!(walker.spend(1).is_err());
    let mut walker = Walker::new(FT_LOAD_NO_HINTING as i32, &mut face);
    walker.spend(1).unwrap();
    assert!(walker.spend(usize::MAX).is_err(), "a sum past usize is over the limit too");
}
