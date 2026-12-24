//! Renderer inline images contracts, sharing one root fixture owner.

use super::super::core_tests::*;
use super::*;

#[test]
fn inline_image_atlas_starts_placeholder_and_promotes_once() {
    let placeholder = GlyphAtlas::new(PLACEHOLDER_ATLAS_DIM, PLACEHOLDER_ATLAS_DIM);
    assert!(!image_atlas_promotion_required(&placeholder, false));
    assert!(image_atlas_promotion_required(&placeholder, true));

    let promoted = GlyphAtlas::default_size();
    assert!(!image_atlas_promotion_required(&promoted, true));
}

#[test]
fn windows_software_presenter_uses_placeholder_gpu_atlases() {
    let atlas = GlyphAtlas::default_size();
    assert_eq!(
        desired_gpu_atlas_dimensions(true, &atlas),
        (PLACEHOLDER_ATLAS_DIM, PLACEHOLDER_ATLAS_DIM)
    );
    assert_eq!(
        desired_gpu_atlas_dimensions(false, &atlas),
        (sonicterm_text::glyph_atlas::ATLAS_DIM, sonicterm_text::glyph_atlas::ATLAS_DIM)
    );
}

#[test]
fn inline_image_atlas_skips_older_images_without_eviction() {
    let older = sonicterm_render_model::InlineImage {
        scroll_mark: 0,
        id: 1,
        row: 0,
        col: 0,
        width: 1,
        height: 1,
        bgra: std::sync::Arc::from(vec![0, 0, 255, 255]),
        kitty: None,
    };
    let newer = sonicterm_render_model::InlineImage {
        scroll_mark: 0,
        id: 2,
        row: 0,
        col: 0,
        width: 1,
        height: 1,
        bgra: std::sync::Arc::from(vec![0, 255, 0, 255]),
        kitty: None,
    };
    let mut atlas = GlyphAtlas::new(1, 1);
    let mut instances = Vec::new();
    let placements = [
        InlineImagePlacement {
            image: &older,
            origin_x: 0.0,
            origin_y: 0.0,
            content_clip: PaneRect::new(0.0, 0.0, 10.0, 10.0),
            painter_order: 0,
            slice: None,
        },
        InlineImagePlacement {
            image: &newer,
            origin_x: 0.0,
            origin_y: 0.0,
            content_clip: PaneRect::new(0.0, 0.0, 10.0, 10.0),
            painter_order: 1,
            slice: None,
        },
    ];

    let skipped =
        emit_inline_image_instances(&mut atlas, &mut instances, &placements, 1.0, 1.0, 10.0, 10.0);

    let newer_key = sonicterm_types::GlyphKey {
        ch: '\u{fffc}',
        font_slot: 0xFE,
        weight_bold: false,
        italic: false,
        glyph_id: fold_u64_to_u32(2),
        raster_variant: GlyphRasterVariant::Normal,
    };
    let older_key = sonicterm_types::GlyphKey { glyph_id: fold_u64_to_u32(1), ..newer_key };
    assert_eq!(skipped, 1);
    assert_eq!(atlas.evictions(), 0, "image pressure must never recycle atlas rectangles");
    assert!(atlas.get(newer_key).is_some(), "newest image should win bounded capacity");
    assert!(atlas.get(older_key).is_none(), "older image should be skipped once full");
    assert_eq!(instances.len(), 1);
    assert_eq!(instances[0].sample_uv, instances[0].uv, "uncut images retain their complete tile");
}

/// Image pixels beyond a pane's right edge must not overwrite its peer on either presenter.
#[test]
fn inline_image_clips_512_pixels_to_400_pixel_pane() {
    let image = striped_inline_image(512, 2);
    let mut atlas = GlyphAtlas::new(512, 2);
    let mut instances = Vec::new();
    let placement = InlineImagePlacement {
        image: &image,
        origin_x: 0.0,
        origin_y: 0.0,
        content_clip: PaneRect::new(0.0, 0.0, 400.0, 2.0),
        painter_order: 0,
        slice: None,
    };
    assert_eq!(
        emit_inline_image_instances(&mut atlas, &mut instances, &[placement], 1.0, 1.0, 520.0, 2.0),
        0
    );
    assert_eq!(instances.len(), 1);
    let sentinel = [0.0, 1.0, 0.0, 1.0];
    let gpu = crate::atlas_upload::render_image_instances_readback(
        &mut atlas, &instances, 520, 2, sentinel,
    );
    #[cfg(target_os = "windows")]
    let cpu = {
        let mut frame = crate::software_frame::SoftwareFrame::new(520, 2, sentinel).unwrap();
        frame.draw_layers(&atlas, &atlas, &[], &instances, &[], &[], &[]);
        (0..2)
            .flat_map(|y| (0..520).map(move |x| (x, y)))
            .flat_map(|(x, y)| frame.pixel_bgra_at(x, y).unwrap())
            .collect::<Vec<u8>>()
    };
    for x in 0..400 {
        let offset = x * 4;
        assert_eq!(&gpu[offset..offset + 4], &image.bgra[offset..offset + 4]);
    }
    for x in 400..520 {
        let offset = x * 4;
        assert_eq!(&gpu[offset..offset + 4], &[0, 255, 0, 255], "GPU peer pixel {x}");
        #[cfg(target_os = "windows")]
        assert_eq!(&cpu[offset..offset + 4], &[0, 255, 0, 255], "CPU peer pixel {x}");
    }
}

/// Fully pane-clipped or undecoded images must not promote residency, pack tiles, or emit geometry.
#[test]
fn inline_image_visibility_matches_empty_emission_and_residency() {
    let image = striped_inline_image(8, 2);
    let mut atlas = GlyphAtlas::new(16, 4);
    let before = atlas.retained_amount();
    let placement = InlineImagePlacement {
        image: &image,
        origin_x: 20.0,
        origin_y: 0.0,
        content_clip: PaneRect::new(0.0, 0.0, 10.0, 4.0),
        painter_order: 0,
        slice: None,
    };
    let mut instances = Vec::new();
    let visible = placement.visible_rect(1.0, 1.0, 40.0, 4.0).is_some();
    assert!(!visible, "on-surface pixels outside their pane are not renderable media");
    assert!(!image_atlas_promotion_required(&GlyphAtlas::new(1, 1), visible));
    assert_eq!(
        emit_inline_image_instances(&mut atlas, &mut instances, &[placement], 1.0, 1.0, 40.0, 4.0),
        0
    );
    assert!(instances.is_empty());
    assert!(atlas.is_empty());
    assert_eq!(atlas.retained_amount(), before);
    let empty =
        sonicterm_render_model::InlineImage { bgra: std::sync::Arc::from([]), ..image.clone() };
    let undecoded = InlineImagePlacement { image: &empty, origin_x: 0.0, ..placement };
    assert!(undecoded.visible_rect(1.0, 1.0, 40.0, 4.0).is_none());
}

/// Each pane and surface edge clips destination geometry without changing the source-image scale.
#[test]
fn inline_image_visible_rect_intersects_all_edges() {
    let image = striped_inline_image(10, 8);
    let cases = [
        (PaneRect::new(3.25, 2.0, 8.0, 8.0), PaneRect::new(3.25, 2.0, 6.75, 6.0)),
        (PaneRect::new(0.0, 0.0, 7.5, 6.25), PaneRect::new(0.0, 0.0, 7.5, 6.25)),
        (PaneRect::new(-3.0, -2.0, 20.0, 20.0), PaneRect::new(0.0, 0.0, 10.0, 8.0)),
        (PaneRect::new(1.25, 0.75, 6.5, 4.5), PaneRect::new(1.25, 0.75, 6.5, 4.5)),
    ];
    for (content_clip, expected) in cases {
        let placement = InlineImagePlacement {
            image: &image,
            origin_x: 0.0,
            origin_y: 0.0,
            content_clip,
            painter_order: 0,
            slice: None,
        };
        assert_eq!(placement.visible_rect(1.0, 1.0, 20.0, 20.0), Some(expected));
    }
    let surface = InlineImagePlacement {
        image: &image,
        origin_x: -2.25,
        origin_y: -1.5,
        content_clip: PaneRect::new(-4.0, -3.0, 30.0, 30.0),
        painter_order: 0,
        slice: None,
    };
    assert_eq!(surface.visible_rect(1.0, 1.0, 6.0, 5.0), Some(PaneRect::new(0.0, 0.0, 6.0, 5.0)));
}

/// Fractional pane cuts keep the unclipped image's interpolation and cannot redefine packed-tile edges.
#[test]
fn inline_image_fractional_clips_preserve_original_tile_sampling() {
    let image = striped_inline_image(8, 6);
    let surface = PaneRect::new(0.0, 0.0, 16.0, 12.0);
    let cases = [
        ([2.25, 1.75], PaneRect::new(4.375, 0.0, 11.625, 12.0)),
        ([2.25, 1.75], PaneRect::new(0.0, 0.0, 7.625, 12.0)),
        ([2.25, 1.75], PaneRect::new(0.0, 3.375, 16.0, 8.625)),
        ([2.25, 1.75], PaneRect::new(0.0, 0.0, 16.0, 5.625)),
        ([2.25, 1.75], PaneRect::new(4.375, 3.375, 3.25, 2.25)),
        ([-2.25, -1.75], PaneRect::new(0.375, 0.375, 4.25, 3.25)),
    ];
    let sentinel = [0.0, 1.0, 0.0, 1.0];
    for (origin, clip) in cases {
        let (mut full_atlas, full_instances) = packed_image_fixture(&image, origin, surface);
        let baseline = crate::atlas_upload::render_image_instances_readback(
            &mut full_atlas,
            &full_instances,
            16,
            12,
            sentinel,
        );
        let (mut atlas, instances) = packed_image_fixture(&image, origin, clip);
        assert_eq!(instances.len(), 1);
        let instance = instances[0];
        assert_ne!(instance.uv, instance.sample_uv);
        assert!(instance.sample_uv[0] > 0.0 && instance.sample_uv[1] > 0.0);
        assert!(instance.sample_uv[2] < 1.0 && instance.sample_uv[3] < 1.0);
        assert_eq!(instance.sample_uv, full_instances[0].sample_uv);
        let gpu = crate::atlas_upload::render_image_instances_readback(
            &mut atlas, &instances, 16, 12, sentinel,
        );
        #[cfg(target_os = "windows")]
        let cpu = {
            let mut frame = crate::software_frame::SoftwareFrame::new(16, 12, sentinel).unwrap();
            frame.draw_layers(&atlas, &atlas, &[], &instances, &[], &[], &[]);
            (0..12)
                .flat_map(|y| (0..16).map(move |x| (x, y)))
                .flat_map(|(x, y)| frame.pixel_bgra_at(x, y).unwrap())
                .collect::<Vec<u8>>()
        };
        let [left, top, width, height] = instance.rect_px;
        let mut visible_samples = 0;
        for y in 0..12 {
            for x in 0..16 {
                let offset = (y * 16 + x) * 4;
                let point = [x as f32 + 0.5, y as f32 + 0.5];
                let visible = point[0] >= left
                    && point[0] < left + width
                    && point[1] >= top
                    && point[1] < top + height;
                let expected: [u8; 4] = if visible {
                    visible_samples += 1;
                    baseline[offset..offset + 4].try_into().unwrap()
                } else {
                    [0, 255, 0, 255]
                };
                let actual = gpu[offset..offset + 4].try_into().unwrap();
                assert!(
                    pixels_close(actual, expected),
                    "clip={clip:?} pixel=({x},{y}) GPU={actual:?} expected={expected:?}"
                );
                #[cfg(target_os = "windows")]
                {
                    let actual = cpu[offset..offset + 4].try_into().unwrap();
                    assert!(
                        pixels_close(actual, expected),
                        "clip={clip:?} pixel=({x},{y}) CPU={actual:?} expected={expected:?}"
                    );
                }
            }
        }
        assert!(visible_samples > 0);
    }
}

/// Newest-first atlas packing must not change overlapping images' original painter order.
#[test]
fn inline_image_clipping_preserves_painter_order() {
    let older = striped_inline_image(4, 2);
    let newer = sonicterm_render_model::InlineImage { id: older.id + 1, ..older.clone() };
    let clip = PaneRect::new(1.25, 0.0, 2.5, 2.0);
    let placements = [
        InlineImagePlacement {
            image: &older,
            origin_x: 0.0,
            origin_y: 0.0,
            content_clip: clip,
            painter_order: 0,
            slice: None,
        },
        InlineImagePlacement {
            image: &newer,
            origin_x: 0.0,
            origin_y: 0.0,
            content_clip: clip,
            painter_order: 1,
            slice: None,
        },
    ];
    let mut atlas = GlyphAtlas::new(8, 2);
    let mut instances = Vec::new();
    assert_eq!(
        emit_inline_image_instances(&mut atlas, &mut instances, &placements, 1.0, 1.0, 8.0, 2.0),
        0
    );
    assert_eq!(instances.len(), 2);
    assert_eq!(instances[0].rect_px, instances[1].rect_px);
    assert!(
        instances[0].sample_uv[0] > instances[1].sample_uv[0],
        "newer tile packs first but paints last"
    );
}

/// A one-color image of `width` by `height`, told apart in a readback by its id.
fn solid_image(id: u64, width: u32, height: u32) -> sonicterm_render_model::InlineImage {
    let pixel = [id as u8 * 40, 0, 255 - id as u8 * 40, 255];
    sonicterm_render_model::InlineImage {
        scroll_mark: 0,
        id,
        row: 0,
        col: 0,
        width,
        height,
        bgra: std::sync::Arc::from(pixel.repeat((width * height) as usize)),
        kitty: None,
    }
}

/// `image` drawn whole at `(left, top)` on a 16x8 surface.
fn placed(
    image: &sonicterm_render_model::InlineImage,
    left: f32,
    top: f32,
    painter_order: usize,
) -> InlineImagePlacement<'_> {
    InlineImagePlacement {
        image,
        origin_x: left,
        origin_y: top,
        content_clip: PaneRect::new(0.0, 0.0, 16.0, 8.0),
        painter_order,
        slice: None,
    }
}

/// One frame of the reclaiming emission on the 16x8 surface: its result and its instances.
fn reclaiming_frame(
    atlas: &mut GlyphAtlas,
    full_pack: &mut Option<FullImagePack>,
    placements: &[InlineImagePlacement<'_>],
) -> (ImageEmission, Vec<ImageInstance>) {
    let mut out = Vec::new();
    let mut sort = frame_scratch::ImageSortScratch::default();
    let emission = emit_visible_inline_images(
        atlas,
        &mut out,
        &mut sort,
        placements,
        (1.0, 1.0),
        (16.0, 8.0),
        full_pack,
    );
    (emission, out)
}

/// The readback's pixel at `(column, row)`.
fn pixel_at(pixels: &[u8], column: usize, row: usize) -> [u8; 4] {
    let offset = (row * 16 + column) * 4;
    pixels[offset..offset + 4].try_into().unwrap()
}

/// Scrolling between images that cannot share the atlas draws each one when it is on screen: the
/// tile of the image that left is reclaimed although the retained media never changed.
#[test]
fn a_scrolled_away_image_gives_its_tile_to_the_visible_one() {
    let images = [solid_image(1, 8, 8), solid_image(2, 8, 8)];
    let mut atlas = GlyphAtlas::new(8, 8);
    let mut full_pack = None;
    for (round, index) in [0, 1, 0, 1].into_iter().enumerate() {
        let shown = placed(&images[index], 0.0, 0.0, 0);
        // The other image is retained but scrolled above the pane, so it draws nothing.
        let hidden = placed(&images[1 - index], 0.0, -8.0, 1);
        let (emission, instances) = reclaiming_frame(&mut atlas, &mut full_pack, &[shown, hidden]);
        assert_eq!(
            emission,
            ImageEmission { skipped: 0, repacked: round > 0, newly_refused: false },
            "round {round}"
        );
        assert_eq!(instances.len(), 1);
        let pixels = crate::atlas_upload::render_image_instances_readback(
            &mut atlas,
            &instances,
            16,
            8,
            [0.0, 1.0, 0.0, 1.0],
        );
        assert_eq!(pixel_at(&pixels, 4, 4), images[index].bgra[..4], "round {round}");
        // The same view again finds its tile resident and repacks nothing.
        let (steady, _) = reclaiming_frame(&mut atlas, &mut full_pack, &[shown, hidden]);
        assert_eq!(steady, ImageEmission { skipped: 0, repacked: false, newly_refused: false });
    }
}

/// A repack drops what the frame had already emitted, so every instance samples a tile of the new
/// packing, in painter order, and placements of one image still share its tile.
#[test]
fn a_repack_leaves_no_instance_with_an_old_coordinate() {
    let offscreen = solid_image(1, 8, 4);
    let resident = solid_image(3, 4, 4);
    let arriving = solid_image(2, 12, 4);
    let mut atlas = GlyphAtlas::new(16, 4);
    let mut full_pack = None;
    // The newest image packs after the one that leaves, so it is resident at a later column.
    let (_, before) =
        reclaiming_frame(&mut atlas, &mut full_pack, &[placed(&offscreen, 0.0, 0.0, 0)]);
    assert_eq!(before.len(), 1);
    let (_, before) =
        reclaiming_frame(&mut atlas, &mut full_pack, &[placed(&resident, 0.0, 0.0, 0)]);
    let old_tile = before[0].sample_uv;

    let placements = [
        placed(&resident, 0.0, 0.0, 2),
        placed(&arriving, 4.0, 0.0, 1),
        placed(&resident, 0.0, 4.0, 0),
    ];
    let (emission, instances) = reclaiming_frame(&mut atlas, &mut full_pack, &placements);
    assert_eq!(emission, ImageEmission { skipped: 0, repacked: true, newly_refused: false });
    assert_eq!(instances.len(), 3, "nothing from before the repack remains");
    assert_eq!(instances[0].sample_uv, instances[2].sample_uv, "one image, one tile");
    assert_ne!(instances[0].sample_uv, old_tile);
    assert_eq!(instances[1].rect_px[0], 4.0, "painter order survives the repack");
    let pixels = crate::atlas_upload::render_image_instances_readback(
        &mut atlas,
        &instances,
        16,
        8,
        [0.0, 1.0, 0.0, 1.0],
    );
    for (column, row, image) in [(2, 2, &resident), (10, 2, &arriving), (2, 6, &resident)] {
        assert_eq!(pixel_at(&pixels, column, row), image.bgra[..4], "({column},{row})");
    }
}

/// Visible images that exceed the atlas are packed once, newest first, and then left alone while
/// the same images stay visible: no reset, no new tile and no upload on later frames.
#[test]
fn an_oversized_visible_set_is_repacked_only_once() {
    let images = [solid_image(1, 8, 4), solid_image(2, 8, 4), solid_image(3, 8, 4)];
    let mut atlas = GlyphAtlas::new(8, 8);
    let mut full_pack = None;
    let older_two = [placed(&images[0], 0.0, 0.0, 0), placed(&images[1], 0.0, 4.0, 1)];
    let (fits, _) = reclaiming_frame(&mut atlas, &mut full_pack, &older_two);
    assert_eq!(fits, ImageEmission { skipped: 0, repacked: false, newly_refused: false });

    // The newest image arrives while both older ones are still visible, so nothing is stale; the
    // repack still runs once, because the newest image goes first.
    let all = [older_two[0], older_two[1], placed(&images[2], 8.0, 0.0, 2)];
    let (first, instances) = reclaiming_frame(&mut atlas, &mut full_pack, &all);
    assert_eq!(first, ImageEmission { skipped: 1, repacked: true, newly_refused: true });
    let lefts_and_tops: Vec<_> =
        instances.iter().map(|instance| (instance.rect_px[0], instance.rect_px[1])).collect();
    assert_eq!(lefts_and_tops, [(0.0, 4.0), (8.0, 0.0)], "the oldest image is the one skipped");

    atlas.clear_dirty_rects();
    let packed = atlas.identity();
    for _ in 0..3 {
        let (steady, again) = reclaiming_frame(&mut atlas, &mut full_pack, &all);
        assert_eq!(steady, ImageEmission { skipped: 1, repacked: false, newly_refused: false });
        assert_eq!(again, instances);
        assert_eq!(atlas.identity(), packed);
        assert!(atlas.take_dirty_rects().is_empty(), "a steady frame uploads nothing");
    }

    // Another visible set is judged anew, and returning to the oversized one repacks once more.
    let (oldest_alone, _) = reclaiming_frame(&mut atlas, &mut full_pack, &all[..1]);
    assert_eq!(oldest_alone, ImageEmission { skipped: 0, repacked: true, newly_refused: false });
    let (returned, _) = reclaiming_frame(&mut atlas, &mut full_pack, &all);
    assert_eq!(returned, ImageEmission { skipped: 1, repacked: true, newly_refused: true });
    let (steady, _) = reclaiming_frame(&mut atlas, &mut full_pack, &all);
    assert_eq!(steady, ImageEmission { skipped: 1, repacked: false, newly_refused: false });

    // An empty atlas has nothing to repack, yet its first refusal is new and later ones are not.
    let mut atlas = GlyphAtlas::new(8, 8);
    let mut full_pack = None;
    for newly_refused in [true, false, false] {
        let (emission, _) = reclaiming_frame(&mut atlas, &mut full_pack, &all);
        assert_eq!(emission, ImageEmission { skipped: 1, repacked: false, newly_refused });
    }
}

/// An image larger than the whole atlas can never fit, so it costs one repack, not one per frame.
#[test]
fn an_image_larger_than_the_atlas_is_not_retried_every_frame() {
    let (small, huge) = (solid_image(1, 2, 2), solid_image(2, 16, 8));
    let mut atlas = GlyphAtlas::new(8, 8);
    let mut full_pack = None;
    let placements = [placed(&small, 0.0, 0.0, 0), placed(&huge, 0.0, 0.0, 1)];
    let (first, _) = reclaiming_frame(&mut atlas, &mut full_pack, &placements[..1]);
    assert_eq!(first.skipped, 0);
    for repacked in [true, false, false] {
        let (emission, instances) = reclaiming_frame(&mut atlas, &mut full_pack, &placements);
        assert_eq!(emission, ImageEmission { skipped: 1, repacked, newly_refused: repacked });
        assert_eq!(instances.len(), 1, "the image that fits is still drawn");
    }
}
