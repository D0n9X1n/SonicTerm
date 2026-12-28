//! Pins how placeholder runs become image slices: the exact and placement-0 lookups, the
//! no-fallback rule for a named placement, and the surface rect and uv of a run.

use std::sync::Arc;

use sonicterm_render_model::boundary::grid::grid::{Color, Grid};
use sonicterm_render_model::kitty_placeholder::{diacritic_value, PLACEHOLDER};
use sonicterm_render_model::{InlineImage, KittyShow, KittyTag};

use super::*;

/// The diacritic for `value`, found by searching the table's inverse.
fn mark(value: u32) -> char {
    (0x0300..=0x1D244)
        .filter_map(char::from_u32)
        .find(|candidate| diacritic_value(*candidate) == Some(value))
        .expect("every small value has a diacritic")
}

/// A grid whose row 0 holds `cols` placeholder cells for image row `image_row`, naming `image_id`
/// in the foreground and, when nonzero, `placement_id` in the underline colour.
fn placeholder_grid(image_id: u32, placement_id: u32, image_row: u32, cols: u16) -> Grid {
    let mut grid = Grid::new(8, 2);
    let fg = Color::Rgb((image_id >> 16) as u8, (image_id >> 8) as u8, image_id as u8);
    for col in 0..cols {
        let cell = &mut grid.row_mut(0)[usize::from(col)];
        cell.ch = PLACEHOLDER;
        cell.fg = fg;
        cell.set_extras(Some(
            format!("{}{}", mark(image_row), mark(u32::from(col))).into_boxed_str(),
        ));
        if placement_id != 0 {
            // When: placement_id is nonzero, the underline colour carries it.
            cell.set_underline_color(Some(Color::Indexed(placement_id as u8)));
        }
    }
    grid
}

/// A 40x20 px image entry tagged as a virtual placement of `image_id`/`placement_id` in a 4x2 box.
fn virtual_image(id: u64, image_id: u32, placement_id: u32) -> InlineImage {
    InlineImage {
        scroll_mark: 0,
        id,
        row: 0,
        col: 0,
        width: 40,
        height: 20,
        bgra: Arc::from(vec![0u8; 40 * 20 * 4]),
        kitty: Some(KittyTag {
            image_number: 0,
            image_id,
            placement_id,
            show: KittyShow::Virtual { cols: 4, rows: 2 },
            source_px: (40, 20),
            source_rect: [0, 0, 40, 20],
        }),
    }
}

/// The slices of `grid`'s first row for `images`, with 10x10 px cells at origin (100, 50).
fn slices<'img>(
    grid: &Grid,
    images: &'img [InlineImage],
) -> Vec<(&'img InlineImage, PlaceholderSlice)> {
    slices_for_rows(std::iter::once((0, grid.row(0))), images, (100.0, 50.0), (10.0, 10.0))
}

#[test]
fn a_placeholder_row_maps_to_its_slice_of_the_fitted_image() {
    // A 40x20 image fills a 4x2 box of 10 px cells exactly; image row 1 is its bottom half.
    let grid = placeholder_grid(7, 0, 1, 4);
    let images = [virtual_image(1, 7, 0)];
    let found = slices(&grid, &images);
    assert_eq!(found.len(), 1, "four consecutive cells form one run");
    let (image, slice) = found[0];
    assert_eq!(image.id, 1);
    assert_eq!(slice.dest, PaneRect::new(100.0, 50.0, 40.0, 10.0));
    assert_eq!(slice.source_uv, [0.0, 0.5, 1.0, 1.0]);
}

#[test]
fn placement_zero_uses_any_virtual_placement_of_the_image() {
    // A cell without an underline colour names no placement, so the image's placement serves.
    let grid = placeholder_grid(7, 0, 0, 2);
    let images = [virtual_image(1, 7, 3)];
    assert_eq!(slices(&grid, &images).len(), 1);
}

#[test]
fn a_named_placement_never_falls_back_to_another() {
    // A cell naming placement 5 draws nothing when only placement 3 exists.
    let grid = placeholder_grid(7, 5, 0, 2);
    let images = [virtual_image(1, 7, 3)];
    assert!(slices(&grid, &images).is_empty());
    let named = [virtual_image(1, 7, 3), virtual_image(2, 7, 5)];
    assert_eq!(slices(&grid, &named)[0].0.id, 2, "the exact placement is chosen");
}

#[test]
fn uploads_anchored_and_deleted_images_draw_no_placeholder() {
    // Only virtual placements are drawn through placeholders; anything else, or nothing, draws blank.
    let grid = placeholder_grid(7, 0, 0, 2);
    let mut upload = virtual_image(1, 7, 0);
    upload.kitty = Some(KittyTag {
        image_number: 0,
        image_id: 7,
        placement_id: 0,
        show: KittyShow::Upload,
        source_px: (40, 20),
        source_rect: [0, 0, 40, 20],
    });
    let mut anchored = virtual_image(2, 7, 0);
    anchored.kitty = Some(KittyTag {
        image_number: 0,
        image_id: 7,
        placement_id: 0,
        show: KittyShow::Anchored { cols: 0, rows: 0 },
        source_px: (40, 20),
        source_rect: [0, 0, 40, 20],
    });
    assert!(slices(&grid, &[upload, anchored]).is_empty());
    assert!(slices(&grid, &[]).is_empty());
    assert!(!has_virtual_placement(&[]));
}

/// A placeholder slice samples only its part of the image's atlas tile: the bottom half of a
/// 40x20 image drawn at 1:1 maps to the lower half of the tile's v range, clipped to the pane.
#[test]
fn a_slice_samples_its_part_of_the_atlas_tile() {
    let image = virtual_image(1, 7, 0);
    let mut atlas = GlyphAtlas::new(64, 64);
    let mut instances = Vec::new();
    let placement = InlineImagePlacement {
        image: &image,
        origin_x: 0.0,
        origin_y: 0.0,
        content_clip: PaneRect::new(0.0, 0.0, 30.0, 100.0),
        painter_order: 0,
        slice: Some(PlaceholderSlice {
            dest: PaneRect::new(0.0, 10.0, 40.0, 10.0),
            source_uv: [0.0, 0.5, 1.0, 1.0],
        }),
    };
    let skipped = emit_inline_image_instances(
        &mut atlas,
        &mut instances,
        &[placement],
        10.0,
        10.0,
        100.0,
        100.0,
    );
    assert_eq!(skipped, 0);
    let instance = instances[0];
    assert_eq!(instance.rect_px, [0.0, 10.0, 30.0, 10.0], "clipped to the pane's 30 px width");
    let [u0, v0, u1, v1] = instance.sample_uv;
    let expect = [u0, v0 + (v1 - v0) * 0.5, u0 + (u1 - u0) * 0.75, v1];
    for (got, want) in instance.uv.iter().zip(expect) {
        assert!((got - want).abs() < 1e-6, "uv {:?} != {expect:?}", instance.uv);
    }
}

/// A pane whose only image is a virtual placement still yields a visible placement where its
/// placeholders are, so the atlas promotion decision sees renderable media on that frame.
#[test]
fn a_placeholder_only_pane_has_renderable_media() {
    let grid = placeholder_grid(7, 0, 0, 4);
    let images = [virtual_image(1, 7, 0)];
    let mut placements = Vec::new();
    push_pane_placements(
        &mut placements,
        &mut Default::default(),
        &images,
        std::iter::once((0, grid.row(0))),
        (0.0, 0.0),
        PaneRect::new(0.0, 0.0, 200.0, 100.0),
        (10.0, 10.0),
        AnchorScroll::default(),
    );
    assert_eq!(placements.len(), 1, "drawn only through its placeholder run, never at its anchor");
    let renderable = placements
        .iter()
        .any(|placement| placement.visible_rect(10.0, 10.0, 200.0, 100.0).is_some());
    assert!(renderable);
    assert!(image_atlas_promotion_required(&GlyphAtlas::new(1, 1), renderable));
}

/// A pane without virtual placements adds only its anchored images and never reads its rows.
#[test]
fn a_pane_without_virtual_placements_is_not_scanned() {
    let images = [InlineImage { kitty: None, ..virtual_image(1, 7, 0) }];
    let mut placements = Vec::new();
    let rows = std::iter::from_fn(
        || -> Option<(u16, &sonicterm_render_model::boundary::grid::line::Line)> {
            panic!("rows must not be read for a pane without virtual placements")
        },
    );
    push_pane_placements(
        &mut placements,
        &mut Default::default(),
        &images,
        rows,
        (0.0, 0.0),
        PaneRect::new(0.0, 0.0, 9.0, 9.0),
        (1.0, 1.0),
        AnchorScroll::default(),
    );
    assert_eq!(placements.len(), 1);
    // An untagged image draws at its anchor cell and decoded pixel size.
    let dest = placements[0].slice.expect("anchored images carry their drawn rect").dest;
    assert_eq!((dest.x, dest.y, dest.w, dest.h), (0.0, 0.0, 40.0, 20.0));
}

/// A change to a placement alone — its box, or its deletion — changes the frame's media identity.
#[test]
fn placement_only_changes_change_the_media_hash() {
    let base = [virtual_image(1, 7, 0)];
    let hash_of = |images: &[InlineImage]| inline_media_hash(std::iter::once((3, images)));
    let mut resized = base.clone();
    resized[0].kitty =
        Some(KittyTag { show: KittyShow::Virtual { cols: 8, rows: 2 }, ..base[0].kitty.unwrap() });
    let mut uploaded = base.clone();
    uploaded[0].kitty = Some(KittyTag { show: KittyShow::Upload, ..base[0].kitty.unwrap() });
    assert_eq!(hash_of(&base), hash_of(&base.clone()));
    assert_ne!(hash_of(&base), hash_of(&resized));
    assert_ne!(hash_of(&base), hash_of(&uploaded));
}

/// Without `c`/`r`, the box comes from the transmitted size: an image downscaled for retention
/// still covers its natural cells, and is drawn 1:1 from the box's corner, not enlarged.
#[test]
fn natural_size_uses_the_transmitted_size() {
    let grid = placeholder_grid(7, 0, 0, 4);
    let mut image = virtual_image(1, 7, 0);
    image.kitty = Some(KittyTag {
        image_number: 0,
        image_id: 7,
        placement_id: 0,
        show: KittyShow::Virtual { cols: 0, rows: 0 },
        source_px: (80, 40),
        source_rect: [0, 0, 80, 40],
    });
    let images = [image];
    let found = slices(&grid, &images);
    assert_eq!(
        found[0].1.dest,
        PaneRect::new(100.0, 50.0, 40.0, 10.0),
        "row 0 of an 8x4-cell box, first 4 cells"
    );
    assert_eq!(found[0].1.source_uv, [0.0, 0.0, 0.5, 0.25]);
}

/// An unchanged frame returns before the image phase, so no placeholder row is decoded for it:
/// placeholder runs are scanned only when assembly proceeds. The media hash, computed before
/// planning, reads only image metadata.
#[test]
fn an_unchanged_frame_returns_before_any_placeholder_scan() {
    let source = crate::core::CORE_SOURCE.replace("\r\n", "\n");
    let unchanged = source.find("return Ok(Assembled::Unchanged {").expect("unchanged fast path");
    let image_phase = source.find("self.assemble_inline_images(").expect("image phase call");
    // The hash is computed, or reused from the media revisions, before planning.
    let hash = source.find("self.media_identity.figures(panes)").expect("media hash");
    assert!(hash < unchanged && unchanged < image_phase);
    let phase = source.find("pub(super) fn assemble_inline_images(").expect("image phase");
    let phase_body = &source[phase..phase + source[phase..].find("\n    }\n").expect("phase end")];
    assert!(phase_body.contains("push_pane_placements("), "runs are decoded only in the phase");
    let hash_fn = source.find("pub(super) fn inline_media_hash<").expect("hash fn");
    let hash_body = &source[hash_fn..hash_fn + source[hash_fn..].find("\n}\n").expect("hash end")];
    assert!(!hash_body.contains("decode_row"), "the hash never decodes rows");
}

/// The rect an anchored image of `show` at row 3, column 2 draws, with 10x20 px cells at origin
/// (100, 50) and `scroll`.
fn anchored_rect(show: KittyShow, scroll_mark: u64, scroll: AnchorScroll) -> (f32, f32, f32, f32) {
    let mut image = virtual_image(1, 7, 0);
    image.row = 3;
    image.col = 2;
    image.scroll_mark = scroll_mark;
    image.kitty = Some(KittyTag {
        image_number: 0,
        image_id: 7,
        placement_id: 0,
        show,
        source_px: (40, 20),
        source_rect: [0, 0, 40, 20],
    });
    let mut placements = Vec::new();
    push_pane_placements(
        &mut placements,
        &mut Default::default(),
        std::slice::from_ref(&image),
        std::iter::empty(),
        (100.0, 50.0),
        PaneRect::new(0.0, 0.0, 1000.0, 1000.0),
        (10.0, 20.0),
        scroll,
    );
    let dest = placements[0].slice.expect("anchored rect").dest;
    (dest.x, dest.y, dest.w, dest.h)
}

/// A direct kitty placement draws at its anchor cell in its `c` x `r` box, as kitty sizes it: both
/// sides stretch, one side keeps the 2:1 aspect ratio, neither draws the 40x20 source pixels.
#[test]
fn an_anchored_kitty_image_draws_in_its_cell_box() {
    let at =
        |cols, rows| anchored_rect(KittyShow::Anchored { cols, rows }, 0, AnchorScroll::default());
    assert_eq!(at(8, 3), (120.0, 110.0, 80.0, 60.0), "8x3 cells of 10x20 px from cell (3, 2)");
    assert_eq!(at(0, 2), (120.0, 110.0, 80.0, 40.0), "r=2 is 40 px tall, so 80 px wide");
    assert_eq!(at(6, 0), (120.0, 110.0, 60.0, 30.0), "c=6 is 60 px wide, so 30 px tall");
    assert_eq!(at(0, 0), (120.0, 110.0, 40.0, 20.0), "no box draws the source size");
}

/// An anchored image moves up by the rows its pane scrolled since it was anchored, and down by the
/// rows the viewport is scrolled back, so it stays beside the text it was drawn with.
#[test]
fn an_anchored_image_follows_scrolled_text() {
    let show = KittyShow::Anchored { cols: 8, rows: 3 };
    let scrolled = AnchorScroll { lines_scrolled: 5, rows_back: 0 };
    assert_eq!(anchored_rect(show, 3, scrolled).1, 50.0 + 1.0 * 20.0, "two rows scrolled: row 1");
    assert_eq!(anchored_rect(show, 0, scrolled).1, 50.0 - 2.0 * 20.0, "partly above the pane");
    let back = AnchorScroll { lines_scrolled: 5, rows_back: 4 };
    assert_eq!(anchored_rect(show, 3, back).1, 50.0 + 5.0 * 20.0, "viewport four rows back");
    assert_eq!(
        anchored_rect(show, 7, scrolled).1,
        50.0 + 5.0 * 20.0,
        "a higher screen took two back"
    );
}

/// An image whose scroll mark is past the pane's count was anchored on an alternate screen that is
/// no longer shown, so it draws nothing on the primary screen.
#[test]
fn an_image_from_another_screen_is_not_drawn() {
    let show = KittyShow::Anchored { cols: 8, rows: 3 };
    let primary = AnchorScroll { lines_scrolled: 5, rows_back: 0 };
    let rect = anchored_rect(show, 1 << 40, primary);
    assert_eq!((rect.2, rect.3), (0.0, 0.0), "an alternate-screen image is not drawn");
}

/// Place an 80x40 source retained at half size. The natural rectangle and normalized UVs
/// must use the transmitted extent; a cell box stretches only the destination.
#[test]
fn kitty_crop_anchored_box_and_uv_use_source_pixels() {
    for (cols, rows, width, height) in [(0, 0, 40.0, 20.0), (6, 3, 60.0, 60.0)] {
        let mut image = virtual_image(1, 7, 0);
        let mut tag = image.kitty.unwrap();
        tag.show = KittyShow::Anchored { cols, rows };
        tag.source_px = (80, 40);
        image.kitty = Some(tag.with_source_rect([20, 10, 40, 20]));
        let mut placements = Vec::new();
        // Clip the destination to its left half so atlas emission must compose two UV transforms.
        push_pane_placements(
            &mut placements,
            &mut Default::default(),
            std::slice::from_ref(&image),
            std::iter::empty(),
            (10.0, 20.0),
            PaneRect::new(10.0, 20.0, width / 2.0, height),
            (10.0, 20.0),
            AnchorScroll::default(),
        );
        assert_eq!(placements.len(), 1);
        let slice = placements[0].slice.unwrap();
        assert_eq!(slice.dest, PaneRect::new(10.0, 20.0, width, height));
        assert_eq!(slice.source_uv, [0.25, 0.25, 0.75, 0.75]);
        let mut atlas = GlyphAtlas::new(64, 64);
        let mut instances = Vec::new();
        assert_eq!(
            emit_inline_image_instances(
                &mut atlas,
                &mut instances,
                &placements,
                10.0,
                20.0,
                200.0,
                200.0
            ),
            0
        );
        assert_eq!(instances.len(), 1);
        let instance = instances[0];
        assert_eq!(instance.rect_px, [10.0, 20.0, width / 2.0, height]);
        let [left, top, right, bottom] = instance.sample_uv;
        let expected = [
            left + (right - left) * 0.25,
            top + (bottom - top) * 0.25,
            left + (right - left) * 0.5,
            top + (bottom - top) * 0.75,
        ];
        for (got, want) in instance.uv.into_iter().zip(expected) {
            assert!((got - want).abs() < 1e-6, "{got} != {want}");
        }
    }
}

/// A crop-only change invalidates the frame. An empty clamped crop has no visible pixels,
/// even when given an explicit box; virtual placeholders still sample their own row slices.
#[test]
fn kitty_crop_empty_is_invisible_and_virtual_slices_are_unchanged() {
    let mut image = virtual_image(1, 7, 0);
    let tag = image.kitty.unwrap();
    let grid = placeholder_grid(7, 0, 1, 4);
    let reference = slices(&grid, std::slice::from_ref(&image))[0].1;
    image.kitty = Some(tag.with_source_rect([10, 5, 20, 10]));
    assert_eq!(slices(&grid, std::slice::from_ref(&image))[0].1, reference);
    let anchored = KittyTag { show: KittyShow::Anchored { cols: 4, rows: 2 }, ..tag };
    let hash =
        |entry: &InlineImage| inline_media_hash(std::iter::once((7, std::slice::from_ref(entry))));
    image.kitty = Some(anchored.with_source_rect([0, 0, 20, 10]));
    let first = hash(&image);
    image.kitty = Some(anchored.with_source_rect([10, 0, 20, 10]));
    assert_ne!(first, hash(&image));
    image.kitty = Some(anchored.with_source_rect([40, 0, 0, 20]));
    let mut placements = Vec::new();
    push_pane_placements(
        &mut placements,
        &mut Default::default(),
        std::slice::from_ref(&image),
        std::iter::empty(),
        (0.0, 0.0),
        PaneRect::new(0.0, 0.0, 200.0, 200.0),
        (10.0, 20.0),
        AnchorScroll::default(),
    );
    assert!(placements
        .iter()
        .all(|placement| placement.visible_rect(10.0, 20.0, 200.0, 200.0).is_none()));
    let mut instances = Vec::new();
    emit_inline_image_instances(
        &mut GlyphAtlas::new(64, 64),
        &mut instances,
        &placements,
        10.0,
        20.0,
        200.0,
        200.0,
    );
    assert!(instances.is_empty());
}

/// A thumbnail's four 64x16 bands share a tile, not a UV rectangle. When scrolled, the two
/// remaining placements start at the first visible row but still sample the lower half.
#[test]
fn kitty_thumbnail_rows_sample_only_their_own_quarter() {
    for first_band in [0u16, 2] {
        let mut base = virtual_image(41, 71, 0);
        base.width = 64;
        base.height = 64;
        base.bgra = Arc::from(vec![255; 64 * 64 * 4]);
        let images: Vec<_> = (first_band..4)
            .map(|band| {
                let mut tag = base.kitty.unwrap();
                tag.placement_id = u32::from(band + 1);
                tag.show = KittyShow::Anchored { cols: 8, rows: 1 };
                tag.source_px = (64, 64);
                InlineImage {
                    row: band - first_band,
                    col: 2,
                    kitty: Some(tag.with_source_rect([0, u32::from(band) * 16, 64, 16])),
                    ..base.clone()
                }
            })
            .collect();
        let mut placements = Vec::new();
        push_pane_placements(
            &mut placements,
            &mut Default::default(),
            &images,
            std::iter::empty(),
            (0.0, 0.0),
            PaneRect::new(0.0, 0.0, 120.0, 100.0),
            (10.0, 20.0),
            AnchorScroll::default(),
        );
        let mut instances = Vec::new();
        assert_eq!(
            emit_inline_image_instances(
                &mut GlyphAtlas::new(128, 128),
                &mut instances,
                &placements,
                10.0,
                20.0,
                120.0,
                100.0
            ),
            0
        );
        assert_eq!(placements.len(), usize::from(4 - first_band));
        assert_eq!(instances.len(), placements.len());
        for (slot, instance) in instances.iter().enumerate() {
            let top = (f32::from(first_band) + slot as f32) * 16.0 / 64.0;
            let bottom = top + 16.0 / 64.0;
            let slice = placements[slot].slice.unwrap();
            assert_eq!(slice.source_uv, [0.0, top, 1.0, bottom]);
            assert_eq!(instance.rect_px, [20.0, slot as f32 * 20.0, 80.0, 20.0]);
            assert_eq!(instance.sample_uv, instances[0].sample_uv);
            let [left, start, right, end] = instance.sample_uv;
            let expected =
                [left, start + (end - start) * top, right, start + (end - start) * bottom];
            for (got, want) in instance.uv.into_iter().zip(expected) {
                assert!((got - want).abs() < 1e-6, "band at {top}: {got} != {want}");
            }
        }
    }
}
