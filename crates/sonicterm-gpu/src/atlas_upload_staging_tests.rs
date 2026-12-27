//! Dirty-rectangle coalescing and bounded staging retention.

use super::super::atlas_upload_tests::*;
use super::*;
use crate::lib_tests::allocations_of;

/// Horizontal runs must be compacted before matching their width against the next row.
#[test]
fn coalesces_touching_rows_and_columns() {
    let mut rects = vec![
        coverage_rect(0, 0, 2, 1),
        coverage_rect(2, 0, 2, 1),
        coverage_rect(0, 1, 4, 1),
        coverage_rect(7, 7, 1, 1),
    ];
    coalesce_dirty_rects(&mut rects);
    assert_eq!(rects, [coverage_rect(0, 0, 4, 2), coverage_rect(7, 7, 1, 1)]);
}

/// Empty rectangles produce no writes, and a clean gap keeps the two real writes separate.
#[test]
fn separate_dirty_regions_remain_separate() {
    let mut rects = vec![
        coverage_rect(0, 0, 1, 1),
        coverage_rect(7, 0, 0, 1),
        coverage_rect(8, 0, 1, 0),
        coverage_rect(2, 0, 1, 1),
    ];
    coalesce_dirty_rects(&mut rects);
    assert_eq!(rects, [coverage_rect(0, 0, 1, 1), coverage_rect(2, 0, 1, 1)]);
}

/// Touching writes coalesce within one interpretation but never across coverage and color.
#[test]
fn coalescing_keeps_touching_pixel_kinds_separate() {
    let mut rects =
        vec![coverage_rect(0, 0, 1, 1), coverage_rect(1, 0, 1, 1), color_rect(2, 0, 1, 1)];
    coalesce_dirty_rects(&mut rects);
    assert_eq!(rects, [coverage_rect(0, 0, 2, 1), color_rect(2, 0, 1, 1)]);
}

/// Compare every queue payload with the tight row-copy oracle. The dirty drain leaves the live
/// pixel allocation in place, so a slice starting there needs no intermediate staging copy.
fn staged_pixel_bytes(
    lists: &mut UploadLists,
    atlas: &mut GlyphAtlas,
    dirty_count: usize,
    expected: &[DirtyRect],
) -> usize {
    let width = atlas.width();
    let pixels = atlas.pixels().to_vec();
    let base = atlas.pixels().as_ptr();
    let mut oracle = Vec::new();
    let mut writes = Vec::new();
    let mut submitted = 0;
    let mut staged = 0;
    let stats = lists.sync_with(atlas, |rect, payload| {
        writes.push(rect);
        copy_rect_into_scratch(&pixels, width, rect, &mut oracle);
        assert_eq!(payload, oracle.as_slice(), "{rect:?}");
        submitted += payload.len();
        let offset = ((rect.y * width + rect.x) * BYTES_PER_PIXEL) as usize;
        if payload.as_ptr() != base.wrapping_add(offset) {
            staged += payload.len();
        }
    });
    assert_eq!(writes.as_slice(), expected);
    assert_eq!(stats.dirty_rects, dirty_count);
    assert_eq!((stats.upload_calls, stats.uploaded_bytes), (expected.len(), submitted));
    assert_eq!(atlas.pixels(), pixels.as_slice(), "the software atlas must not change");
    staged
}

/// Four resident tiles cover the full texture. Growth keeps their positions but doubles the row
/// stride, so the same upload must then pack only the resident square, never its clean margins.
#[test]
fn tight_coverage_upload_full_then_growth_retry_respects_the_new_stride() {
    let mut atlas = GlyphAtlas::growable(8, 16);
    let mut lists = UploadLists::default();
    for index in 0..4 {
        let tile = list_tile(4, false, [0, 0, 0, 40 + index as u8]);
        assert!(atlas.get_or_insert(list_key(index), &mut TestTileRasterizer(tile)).is_some());
    }
    let square = [coverage_rect(0, 0, 8, 8)];
    let full = staged_pixel_bytes(&mut lists, &mut atlas, 4, &square);
    let full_capacity = lists.scratch.capacity();
    assert!(atlas.grow_to(16));
    let retry = staged_pixel_bytes(&mut lists, &mut atlas, 4, &square);
    assert_eq!(retry, 8 * 8 * 4, "strided rows need tight staging");
    assert_eq!(staged_pixel_bytes(&mut lists, &mut atlas, 0, &[]), 0);
    assert_eq!((full, full_capacity), (0, 0), "a full coverage upload needs no scratch");
}

/// A sparse subpixel row starts inside a shelf. A color pixel splits it from another mask, so
/// only that pixel needs staging and conversion, even when the same glyph is requested twice.
#[test]
fn tight_coverage_upload_sparse_rows_skip_staging_but_color_still_converts() {
    let mut atlas = GlyphAtlas::new(8, 16);
    insert_coverage(&mut atlas, 0, 8);
    insert_coverage(&mut atlas, 1, 1);
    atlas.clear_dirty_rects();
    let mut subpixel = list_tile(1, true, [10, 20, 30, 40]);
    subpixel.is_color = false;
    subpixel.is_subpixel = true;
    let mut rasterizer = TestTileRasterizer(subpixel);
    for index in [2, 2, 3] {
        assert!(atlas.get_or_insert(list_key(index), &mut rasterizer).is_some());
    }
    let color = list_tile(1, true, [40, 30, 20, 128]);
    assert!(atlas.get_or_insert(list_key(4), &mut TestTileRasterizer(color)).is_some());
    insert_coverage(&mut atlas, 5, 1);
    let mut lists = UploadLists::default();
    let writes = [coverage_rect(1, 8, 2, 1), coverage_rect(4, 8, 1, 1), color_rect(3, 8, 1, 1)];
    assert_eq!(staged_pixel_bytes(&mut lists, &mut atlas, 4, &writes), 4, "only the color pixel");
    assert_eq!(staged_pixel_bytes(&mut lists, &mut atlas, 0, &[]), 0);
}

/// Reset discards the failed pass's pending color write without clearing storage. A clean retry
/// can submit a lower full-width band without resending the already synchronized rows above it.
#[test]
fn tight_coverage_upload_reset_retry_borrows_only_the_dirty_band() {
    let mut atlas = GlyphAtlas::new(8, 16);
    let color = list_tile(8, true, [40, 30, 20, 128]);
    assert!(atlas.get_or_insert(list_key(0), &mut TestTileRasterizer(color)).is_some());
    atlas.reset_in_place();
    atlas.set_eviction_enabled(false);
    insert_coverage(&mut atlas, 1, 8);
    let mut lists = UploadLists::default();
    let retry = staged_pixel_bytes(&mut lists, &mut atlas, 1, &[coverage_rect(0, 0, 8, 8)]);
    let lower = list_tile(8, false, [0, 0, 0, 73]);
    assert!(atlas.get_or_insert(list_key(2), &mut TestTileRasterizer(lower)).is_some());
    let band = staged_pixel_bytes(&mut lists, &mut atlas, 1, &[coverage_rect(0, 8, 8, 8)]);
    assert_eq!((retry, band, lists.scratch.capacity()), (0, 0, 0));
    assert!(!atlas.eviction_enabled());
}

/// Coverage uploads preserve every CPU atlas byte while reusing retained staging.
#[test]
fn coverage_copies_tightly_packed_subrect_and_reuses_capacity() {
    let pixels: Vec<u8> = (0..48).collect();
    let rect = coverage_rect(1, 0, 2, 2);
    let mut scratch = Vec::new();

    copy_rect_into_scratch(&pixels, 4, rect, &mut scratch);
    let capacity = scratch.capacity();

    assert_eq!(scratch, [4, 5, 6, 7, 8, 9, 10, 11, 20, 21, 22, 23, 24, 25, 26, 27]);

    copy_rect_into_scratch(&pixels, 4, coverage_rect(0, 0, 1, 1), &mut scratch);
    assert_eq!(scratch, [0, 1, 2, 3]);
    assert_eq!(scratch.capacity(), capacity);
}

/// DirectWrite subpixel coverage remains byte-exact through kind-directed GPU staging.
#[test]
fn subpixel_coverage_staging_preserves_bgra_channels() {
    let mut scratch = Vec::new();

    copy_rect_into_scratch(&[10, 20, 30, 40], 1, coverage_rect(0, 0, 1, 1), &mut scratch);

    assert_eq!(scratch, [10, 20, 30, 40]);
}

/// Color uploads convert encoded premultiplication to linear-light premultiplication for an sRGB view.
#[test]
fn premultiplied_srgb_converts_representative_pixels() {
    let pixels = [128, 128, 128, 255, 64, 64, 64, 128, 16, 32, 64, 128, 77, 88, 99, 0];
    let mut scratch = Vec::new();

    copy_rect_into_scratch(&pixels, 4, color_rect(0, 0, 4, 1), &mut scratch);

    assert_eq!(&scratch[0..4], &[128, 128, 128, 255]);
    for (actual, expected) in scratch[4..8].iter().zip([92, 92, 92, 128]) {
        assert!(actual.abs_diff(expected) <= 1, "actual={actual}, expected about {expected}");
    }
    for (actual, expected) in scratch[8..12].iter().zip([20, 44, 92, 128]) {
        assert!(actual.abs_diff(expected) <= 1, "actual={actual}, expected about {expected}");
    }
    assert_eq!(&scratch[12..16], &[0, 0, 0, 0]);
}

/// Sweep each encoded byte in each channel for every alpha, including bytes above
/// alpha. Distinct permutations expose channel swaps. Even opaque bytes use the full
/// transfer formula in the oracle, and transparent pixels discard all hidden color.
#[test]
fn opaque_staging_matches_the_exact_channel_domain() {
    let mut scratch = Vec::new();
    for alpha in 0..=u8::MAX {
        let pixels: [[u8; 4]; 256] = std::array::from_fn(|index| {
            let value = index as u8;
            [value, !value, value.wrapping_add(73), alpha]
        });
        copy_rect_into_scratch(pixels.as_flattened(), 256, color_rect(0, 0, 256, 1), &mut scratch);
        assert_eq!(scratch.len(), pixels.as_flattened().len());
        for (pixel, staged) in pixels.iter().zip(scratch.as_chunks::<4>().0) {
            let mut expected = *pixel;
            for channel in &mut expected[..3] {
                *channel = if alpha == 0 {
                    0
                } else {
                    let straight = (f64::from(*channel) / f64::from(alpha)).clamp(0.0, 1.0);
                    let linear =
                        crate::color::srgb_channel_to_linear(straight) * (f64::from(alpha) / 255.0);
                    crate::color::linear_channel_to_srgb_u8(linear as f32)
                };
            }
            assert_eq!(staged, &expected, "source {pixel:?}");
        }
    }
}

/// Measure only each copy's channel transfers. Translucent padding catches stride errors;
/// subpixel coverage keeps its independent bytes even where color would erase hidden RGB.
#[test]
fn opaque_staging_skips_transfers_and_reuses_strided_scratch() {
    let mut pixels = [[9, 17, 23, 67]; 12];
    pixels[5] = [15, 127, 230, 255];
    pixels[6] = [77, 88, 99, 0];
    pixels[9] = [41, 29, 123, 0];
    pixels[10] = [213, 32, 89, 255];
    let saved = pixels;
    let mut scratch = vec![0xff; 16];
    let buffer = scratch.as_ptr();
    let mut stage = |rect, expected: &[u8]| {
        let before = CHANNEL_TRANSFERS.get();
        copy_rect_into_scratch(pixels.as_flattened(), 4, rect, &mut scratch);
        let transfers = CHANNEL_TRANSFERS.get().wrapping_sub(before);
        assert_eq!(scratch, expected);
        assert_eq!(scratch.as_ptr(), buffer);
        transfers
    };
    let coverage = [pixels[4], pixels[5], pixels[8], pixels[9]];
    assert_eq!(stage(coverage_rect(0, 1, 2, 2), coverage.as_flattened()), 0);
    assert_eq!(stage(color_rect(2, 1, 1, 1), &[0; 4]), 0);
    let color = [pixels[5], [0; 4], [0; 4], pixels[10]];
    let transfers = stage(color_rect(1, 1, 2, 2), color.as_flattened());
    assert_eq!(pixels, saved);
    assert_eq!(transfers, 0);
}

/// A translucent pixel must reach the real transfer loop for all three color channels.
#[test]
fn opaque_staging_translucent_work_is_counted() {
    let mut scratch = Vec::new();
    let pixel = [16, 32, 64, 128];
    let before = CHANNEL_TRANSFERS.get();
    copy_rect_into_scratch(&pixel, 1, color_rect(0, 0, 1, 1), &mut scratch);
    assert_eq!(CHANNEL_TRANSFERS.get().wrapping_sub(before), 3);
    assert_ne!(scratch, pixel);
}

/// Only the two translucent pixels in a mixed row need three channel transfers each.
#[test]
fn opaque_staging_mixed_row_converts_only_translucent_neighbors() {
    let pixels = [
        [15, 127, 230, 255],
        [16, 32, 64, 128],
        [77, 88, 99, 0],
        [12, 33, 57, 96],
        [213, 32, 89, 255],
    ];
    let mut scratch = Vec::new();
    let before = CHANNEL_TRANSFERS.get();
    copy_rect_into_scratch(pixels.as_flattened(), 5, color_rect(0, 0, 5, 1), &mut scratch);
    assert_eq!(CHANNEL_TRANSFERS.get().wrapping_sub(before), 2 * 3);
    assert_eq!(&scratch[..4], &pixels[0]);
    assert_eq!(&scratch[8..12], &[0; 4]);
    assert_eq!(&scratch[16..], &pixels[4]);
}

/// Both encoding modes reuse one bounded staging allocation rather than retaining converted atlases.
#[test]
fn staging_capacity_is_reused_and_bounded_in_both_modes() {
    let width = 64u32;
    let height = 8u32;
    let pixels = vec![128u8; width as usize * height as usize * BYTES_PER_PIXEL as usize];
    let mut scratch = Vec::new();

    copy_rect_into_scratch(&pixels, width, color_rect(0, 0, width, height), &mut scratch);
    let capacity = scratch.capacity();
    copy_rect_into_scratch(&pixels, width, coverage_rect(0, 0, width, height), &mut scratch);

    let whole_atlas = ATLAS_DIM as usize * ATLAS_DIM as usize * BYTES_PER_PIXEL as usize;
    assert_eq!(scratch.capacity(), capacity);
    assert!(scratch.capacity() <= whole_atlas);
}

/// Growing staging to one full atlas never retains geometric spare capacity above that bound.
#[test]
fn full_atlas_staging_growth_stays_at_the_atlas_bound() {
    let width = ATLAS_DIM;
    let pixels = vec![0u8; width as usize * ATLAS_DIM as usize * BYTES_PER_PIXEL as usize];
    let mut scratch = Vec::new();

    copy_rect_into_scratch(
        &pixels,
        width,
        coverage_rect(0, 0, width, ATLAS_DIM * 3 / 4),
        &mut scratch,
    );
    copy_rect_into_scratch(&pixels, width, coverage_rect(0, 0, width, ATLAS_DIM), &mut scratch);

    let whole_atlas = ATLAS_DIM as usize * ATLAS_DIM as usize * BYTES_PER_PIXEL as usize;
    assert_eq!(scratch.capacity(), whole_atlas);
}

/// What the retained staging buffer can hold, measured rather than assumed.
///
/// The test above establishes that capacity survives the call — deliberately,
/// because reallocating per frame on this path would cost more than the memory
/// does. What it does not say is how much memory that is, and the class is
/// recorded `UnchargedRetention` on exactly that figure, so it is worth having
/// under a test rather than only in a comment.
///
/// Derived from the atlas constants rather than typed, because a dirty rect
/// cannot exceed the atlas it comes from.
#[test]
fn retained_staging_is_bounded_by_one_whole_atlas() {
    let whole_atlas = ATLAS_DIM as usize * ATLAS_DIM as usize * BYTES_PER_PIXEL as usize;

    assert_eq!(
        whole_atlas,
        16 * 1024 * 1024,
        "a full-atlas dirty rect stages this much, and it is retained after the copy"
    );

    // Measured on the real function rather than argued from the constants: a
    // copy of a given size leaves at least that much capacity behind.
    let width = 512u32;
    let height = 64u32;
    let pixels = vec![0u8; width as usize * height as usize * BYTES_PER_PIXEL as usize];
    let mut scratch = Vec::new();
    copy_rect_into_scratch(&pixels, width, coverage_rect(0, 0, width, height), &mut scratch);

    let copied = width as usize * height as usize * BYTES_PER_PIXEL as usize;
    assert!(
        scratch.capacity() >= copied,
        "a {copied}-byte copy left {} bytes of capacity; the retained figure scales with \
         the rect, up to {whole_atlas} for a whole atlas",
        scratch.capacity()
    );
}

/// The recorded figure must be the atlas arithmetic, not a number beside it.
///
/// `sonicterm-types` is a contract crate and cannot depend on
/// `sonicterm-text`, so the figure in the coverage table is typed rather than
/// derived — the same constraint that makes the pane-charge list a hand-kept
/// mirror. A typed figure drifts silently when `ATLAS_DIM` changes, and every
/// accounting defect this milestone found had that shape.
///
/// This crate sees both, so the check belongs here: it recomputes the figure
/// from the constants and compares it to what the table records. Change the
/// atlas and this fails until the row is updated.
#[test]
fn the_recorded_class_figure_matches_the_atlas_constants() {
    use sonicterm_types::{ClassCoverage, ResourceClass};

    let per_upload = ATLAS_DIM as usize * ATLAS_DIM as usize * BYTES_PER_PIXEL as usize;
    // One for glyphs, one for images; `GpuRenderer` holds both for its life.
    let uploads_per_renderer = 2;
    // The class allows four entry sets per upload for rect capacity, not four live lists.
    let rect_lists = uploads_per_renderer
        * 4
        * sonicterm_text::glyph_atlas::MAX_ATLAS_ENTRIES
        * std::mem::size_of::<DirtyRect>();
    let derived = per_upload * uploads_per_renderer + rect_lists;

    let ClassCoverage::UnchargedRetention { per_owner_bytes } =
        ResourceClass::UploadStaging.coverage()
    else {
        panic!(
            "`UploadStaging` retains its staging buffer between copies and nothing charges \
             it, so it must record `UnchargedRetention` with what it holds"
        );
    };

    assert_eq!(
        per_owner_bytes, derived,
        "the coverage table records {per_owner_bytes} bytes for `UploadStaging` but the \
         atlas constants give {derived} ({uploads_per_renderer} x {per_upload}); the typed \
         figure has drifted from the atlas it describes"
    );
}

/// Prototype an R8 plane for monochrome masks and a separate BGRA plane for LCD and emoji.
/// The reversible split uses tile metadata, not the shared coverage kind of a merged upload.
#[test]
fn adaptive_atlas_r8_oracle_preserves_mixed_pixels_across_growth() {
    let mut atlas = GlyphAtlas::growable(16, 32);
    let mut mono = list_tile(16, false, [0; 4]);
    mono.coverage = (0..=255).collect();
    let mut lcd = list_tile(1, true, [5, 17, 61, 90]);
    lcd.is_color = false;
    lcd.is_subpixel = true;
    let emoji = list_tile(1, true, [13, 25, 40, 128]);
    let tiles = [mono, lcd, emoji];
    let mut mask = Vec::new();
    let mut separate = Vec::new();
    for (index, tile) in tiles.iter().enumerate() {
        if tile.is_color || tile.is_subpixel {
            separate.extend_from_slice(&tile.coverage);
        } else {
            mask.extend_from_slice(&tile.coverage);
        }
        atlas.get_or_insert(list_key(index as u32), &mut TestTileRasterizer(tile.clone())).unwrap();
    }
    assert_eq!((atlas.width(), atlas.growths(), atlas.evictions()), (32, 1, 0));
    assert_eq!((mask.len(), separate.len()), (256, 8));
    let original = atlas.pixels_bgra().to_vec();
    let mut restored = Vec::new();
    let mut offset = 0;
    for (index, tile) in tiles.iter().enumerate() {
        let info = atlas.get(list_key(index as u32)).unwrap();
        let left = (info.uv[0] * atlas.width() as f32) as usize;
        let top = (info.uv[1] * atlas.height() as f32) as usize;
        let mut expanded = tile.clone();
        if info.is_color || info.is_subpixel {
            let end = offset + tile.coverage.len();
            expanded.coverage = separate[offset..end].to_vec();
            offset = end;
        } else {
            expanded.coverage.clone_from(&mask);
        }
        for row in 0..tile.height as usize {
            for col in 0..tile.width as usize {
                let pixel = row * tile.width as usize + col;
                let start = ((top + row) * atlas.width() as usize + left + col) * 4;
                let expected = &original[start..start + 4];
                if info.is_color || info.is_subpixel {
                    assert_eq!(expected, &expanded.coverage[pixel * 4..pixel * 4 + 4]);
                    assert_ne!(expected, [expected[3]; 4], "a single channel loses LCD or color");
                } else {
                    assert_eq!(expected, [expanded.coverage[pixel]; 4]);
                }
            }
        }
        restored.push(expanded);
    }
    let mut fresh = GlyphAtlas::new(32, 32);
    for (index, tile) in restored.into_iter().enumerate() {
        fresh.get_or_insert(list_key(index as u32), &mut TestTileRasterizer(tile)).unwrap();
    }
    let writes = staged_writes(&mut atlas);
    assert_eq!(writes, staged_writes(&mut fresh));
    assert_eq!(writes.iter().map(|(_, bytes)| bytes.len()).sum::<usize>(), 258 * 4);
    assert_eq!(atlas.pixels_bgra(), original);
    assert!(staged_writes(&mut atlas).is_empty());
}

/// After an earlier sync, growth re-uploads every tile typed by its own kind: the coverage tile is
/// copied, the translucent color tile converted, and the bytes equal a fresh atlas's first upload.
#[test]
fn a_growth_reupload_is_typed_and_equals_a_fresh_first_upload() {
    let mono = list_tile(4, false, [0, 0, 0, 90]);
    let color = list_tile(4, true, [40, 30, 20, 128]);
    let fill = |atlas: &mut GlyphAtlas| {
        atlas.get_or_insert(list_key(0), &mut TestTileRasterizer(mono.clone()));
        atlas.get_or_insert(list_key(1), &mut TestTileRasterizer(color.clone()));
    };
    let mut grown = GlyphAtlas::growable(sonicterm_text::glyph_atlas::MIN_ATLAS_DIM, ATLAS_DIM);
    fill(&mut grown);
    let _earlier_sync = staged_writes(&mut grown);
    assert!(grown.grow_to(512), "the next doubling is allowed");
    let reupload = staged_writes(&mut grown);
    let mut fresh = GlyphAtlas::new(ATLAS_DIM, ATLAS_DIM);
    fill(&mut fresh);
    assert_eq!(reupload, staged_writes(&mut fresh), "the re-upload equals a first upload");
    let kinds: Vec<AtlasPixelKind> = reupload.iter().map(|(rect, _)| rect.kind).collect();
    assert_eq!(kinds, [AtlasPixelKind::Coverage, AtlasPixelKind::Color]);
    assert_eq!(reupload[0].1, vec![90; 4 * 4 * 4], "coverage is copied into all four channels");
    assert_ne!(reupload[1].1, [40, 30, 20, 128].repeat(16), "translucent color is converted");
}

/// A sync reports all 5,000 rects, then leaves the atlas and upload lists empty with capacity
/// at most 64, so both reported figures fall for glyphs and images.
#[test]
fn a_large_sync_reports_its_work_then_releases_both_lists() {
    let growable = GlyphAtlas::growable(sonicterm_text::glyph_atlas::MIN_ATLAS_DIM, ATLAS_DIM);
    for (name, mut atlas) in [("glyph", growable), ("image", GlyphAtlas::default_size())] {
        let mut rasterizer = TestTileRasterizer(list_tile(8, false, [0, 0, 0, 200]));
        for index in 0..5000 {
            atlas.get_or_insert(list_key(index), &mut rasterizer);
        }
        let atlas_before = atlas.retained_amount().bytes;
        let pixel_bytes = atlas.retained_pixel_bytes();
        assert_eq!(atlas_before, pixel_bytes + atlas.dirty_capacity() * 20, "{name}");
        let mut lists = UploadLists::default();
        // Reserve the whole batch to compare list capacity before and after release.
        lists.dirty_rects.reserve(5000);
        let lists_before = lists.retained_list_bytes();
        let (mut writes, mut written_bytes) = (0, 0);
        let stats = lists.sync_with(&mut atlas, |_, staged| {
            writes += 1;
            written_bytes += staged.len();
        });
        assert_eq!(stats.dirty_rects, 5000, "{name}");
        assert_eq!((stats.upload_calls, stats.uploaded_bytes), (writes, written_bytes), "{name}");
        assert!(stats.upload_calls > 0 && stats.uploaded_bytes >= 5000 * 8 * 8 * 4, "{name}");
        assert!(lists.dirty_rects.is_empty(), "{name}");
        assert!(lists.dirty_rects.capacity() <= UPLOAD_LIST_RETAINED, "{name}");
        assert!(atlas.dirty_capacity() <= UPLOAD_LIST_RETAINED, "{name}");
        assert!(lists.retained_list_bytes() < lists_before, "{name}: UploadStaging falls");
        assert!(atlas.retained_amount().bytes < atlas_before, "{name}: glyph_atlas falls");
        let glyph_envelope = envelope_bytes(sonicterm_types::ResourceClass::GlyphAtlas);
        assert!(atlas_before <= glyph_envelope, "{name}");
        let staging_envelope = envelope_bytes(sonicterm_types::ResourceClass::UploadStaging);
        assert!(2 * lists_before <= staging_envelope, "{name}: two uploads' lists fit");
    }
}

/// An idle sync writes nothing but still releases excess rect capacity.
#[test]
fn a_zero_dirty_sync_releases_an_oversized_list() {
    let mut lists = UploadLists::default();
    lists.dirty_rects.reserve(5000);
    let mut atlas = GlyphAtlas::new(16, 16);
    let stats = lists.sync_with(&mut atlas, |_, _| panic!("nothing is dirty"));
    assert_eq!(stats, AtlasUploadStats::default());
    assert!(lists.dirty_rects.capacity() <= UPLOAD_LIST_RETAINED);
}

/// Check the recorded capacity allowances separately from live storage. Both uploads feed
/// the renderer's `UploadStaging` report, including the rect list each keeps between syncs.
#[test]
fn envelopes_and_the_staging_report_include_the_rect_lists() {
    use sonicterm_text::glyph_atlas::MAX_ATLAS_ENTRIES;
    let rect_bytes = std::mem::size_of::<DirtyRect>();
    assert_eq!(rect_bytes, 20);
    let atlas_bytes = (ATLAS_DIM * ATLAS_DIM * BYTES_PER_PIXEL) as usize;
    assert_eq!(
        envelope_bytes(sonicterm_types::ResourceClass::GlyphAtlas),
        atlas_bytes + 2 * MAX_ATLAS_ENTRIES * rect_bytes
    );
    assert_eq!(
        envelope_bytes(sonicterm_types::ResourceClass::UploadStaging),
        2 * atlas_bytes + 2 * 4 * MAX_ATLAS_ENTRIES * rect_bytes
    );
    let core: String = crate::core::CORE_SOURCE.split_whitespace().collect();
    assert!(core.contains("vertex_scratch:self.upload_staging_retained(),"));
    let report = core.split_once("fnupload_staging_retained(&self)").unwrap().1;
    let report = report.split_once("pubfninvalidate_pane_caches").expect("next method").0;
    let call = "upload_staging_amount(self.present_pipeline.vertex_scratch_retained(),\
                &self.glyph_upload,&self.image_upload,)";
    assert!(report.contains(call), "the renderer reports through the tested sum");
}

/// Even an empty upload owns just the drained rectangle vector and the pixel scratch vector.
#[test]
fn upload_lists_hold_only_one_rect_vector_and_pixel_scratch() {
    assert_eq!(
        std::mem::size_of::<UploadLists>(),
        std::mem::size_of::<Vec<DirtyRect>>() + std::mem::size_of::<Vec<u8>>()
    );
}

/// The cold sync is the counter's positive control. Equal work on the next two shelves must
/// reuse both buffers, including during the merge where a temporary vector could escape reporting.
#[test]
fn warm_nonempty_sync_allocates_nothing() {
    let mut atlas = GlyphAtlas::new(16, 16);
    let mut lists = UploadLists::default();
    let mut color = TestTileRasterizer(list_tile(4, true, [40, 30, 20, 128]));
    for first in [0, 8] {
        // Each shelf ends with a color tile, so both merged bands require staging.
        for index in first..first + 8 {
            if index % 4 == 3 {
                assert!(atlas.get_or_insert(list_key(index), &mut color).is_some());
            } else {
                insert_coverage(&mut atlas, index, 4);
            }
        }
        let (stats, allocations) = allocations_of(|| {
            lists.sync_with(&mut atlas, |rect, payload| {
                std::hint::black_box((rect, payload));
            })
        });
        assert_eq!(
            stats,
            AtlasUploadStats { dirty_rects: 8, upload_calls: 2, uploaded_bytes: 16 * 8 * 4 }
        );
        if first == 0 {
            assert!(allocations > 0, "the counter must observe cold storage allocation");
        } else {
            assert_eq!(allocations, 0, "a warm sync needs no transient list");
        }
    }
}

/// A larger replacement cannot reuse any evicted slot. The drain must count even the pending
/// writes for those slots, not truncate at the resident entry limit.
#[test]
fn eviction_can_leave_more_dirty_rects_than_the_entry_limit() {
    use sonicterm_text::glyph_atlas::MAX_ATLAS_ENTRIES;

    let rows = MAX_ATLAS_ENTRIES as u32 / ATLAS_DIM;
    let mut atlas = GlyphAtlas::new(ATLAS_DIM, rows + 2);
    let mut rasterizer = TestTileRasterizer(list_tile(1, false, [0, 0, 0, 200]));
    for index in 0..MAX_ATLAS_ENTRIES as u32 {
        assert!(atlas.get_or_insert(list_key(index), &mut rasterizer).is_some());
    }
    insert_coverage(&mut atlas, MAX_ATLAS_ENTRIES as u32, 2);
    assert!(atlas.evictions() > 0 && atlas.len() <= MAX_ATLAS_ENTRIES);
    // At equal kind and left edge the vertical pass orders the narrow tile before the full band.
    let writes = [coverage_rect(0, rows, 2, 2), coverage_rect(0, 0, ATLAS_DIM, rows)];
    let mut lists = UploadLists::default();
    let staged = staged_pixel_bytes(&mut lists, &mut atlas, MAX_ATLAS_ENTRIES + 1, &writes);
    assert_eq!(staged, 2 * 2 * 4, "only the narrow replacement needs packing");
    assert!(lists.dirty_rects.capacity() <= UPLOAD_LIST_RETAINED);
}

/// Two adjacent tiles force one strided glyph write and one converted image write. Both uploads
/// reuse one drained list and scratch across equal work and idle, then release both on trim.
#[test]
fn small_glyph_and_image_syncs_retain_one_list_and_scratch_until_trim() {
    let (device, queue) = headless_device();
    let pipeline = crate::wezterm_pipeline::WeztermPipeline::new(
        &device,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        1,
    );
    let mut glyphs = GlyphAtlas::new(64, 64);
    let mut images = GlyphAtlas::new(64, 64);
    let mut glyph_upload = AtlasUpload::new(
        &device,
        &glyphs,
        pipeline.glyph_bind_group_layout(),
        AtlasBindingKind::Glyph,
    );
    let mut image_upload = AtlasUpload::new(
        &device,
        &images,
        pipeline.image_bind_group_layout(),
        AtlasBindingKind::Image,
    );
    let vertex = pipeline.vertex_scratch_retained();
    let pixels = [40, 30, 20, 128].repeat(16);
    let mut warm = None;
    for first in [Some(0), Some(2), None] {
        let expected = if let Some(first) = first {
            for index in first..first + 2 {
                insert_coverage(&mut glyphs, index, 4);
                images
                    .get_or_insert_color_pixels_without_eviction(list_key(index), 4, 4, &pixels)
                    .expect("image fits");
            }
            AtlasUploadStats { dirty_rects: 2, upload_calls: 1, uploaded_bytes: 8 * 4 * 4 }
        } else {
            AtlasUploadStats::default()
        };
        // Charge each actual coalesced queue write to its binding, not the raw dirty count.
        let sink = crate::frame_stats::FrameStatsSink::default();
        {
            let _counting = crate::frame_stats::CollectGuard::enter(Some(&sink));
            assert_eq!(glyph_upload.sync(&device, &queue, &mut glyphs), expected);
        }
        let glyph = sink.snapshot();
        assert_eq!(
            (glyph.glyph_upload_calls, glyph.glyph_upload_bytes),
            (expected.upload_calls as u64, expected.uploaded_bytes as u64)
        );
        assert_eq!((glyph.image_upload_calls, glyph.image_upload_bytes), (0, 0));
        {
            let _counting = crate::frame_stats::CollectGuard::enter(Some(&sink));
            assert_eq!(image_upload.sync(&device, &queue, &mut images), expected);
        }
        let both = sink.snapshot();
        assert_eq!(
            (both.image_upload_calls, both.image_upload_bytes),
            (expected.upload_calls as u64, expected.uploaded_bytes as u64)
        );
        assert_eq!(both.glyph_upload_bytes, glyph.glyph_upload_bytes);
        assert_eq!(both.buffer_write_calls, 0);

        let storage = [&glyph_upload, &image_upload].map(|upload| {
            let rects = &upload.lists.dirty_rects;
            let scratch = &upload.lists.scratch;
            assert!(rects.is_empty() && scratch.is_empty());
            assert!(rects.capacity() >= 2 && scratch.capacity() >= 8 * 4 * 4);
            let bytes = rects.capacity() * std::mem::size_of::<DirtyRect>() + scratch.capacity();
            assert_eq!(upload_retained_bytes(upload), bytes, "physical storage");
            assert_eq!(upload.retained_bytes(), bytes, "reported storage");
            (rects.as_ptr(), scratch.as_ptr(), bytes)
        });
        if let Some(previous) = warm {
            assert_eq!(storage, previous, "reuse the warm allocations");
        }
        warm = Some(storage);
        let reported = crate::core::upload_staging_amount(vertex, &glyph_upload, &image_upload);
        assert_eq!(reported.bytes, vertex.bytes + storage[0].2 + storage[1].2);
    }
    glyph_upload.release_scratch();
    image_upload.release_scratch();
    assert_eq!(upload_retained_bytes(&glyph_upload) + upload_retained_bytes(&image_upload), 0);
    assert_eq!(crate::core::upload_staging_amount(vertex, &glyph_upload, &image_upload), vertex);
}

/// The renderer's `UploadStaging` part counts every byte its two uploads keep after a real sync,
/// the staging buffer included: after a 5,000-tile glyph sync and an image sync on a headless
/// queue, it equals the vertex scratch plus both uploads' lists and staging buffers.
#[test]
fn the_staging_part_counts_each_uploads_staging_buffer_after_a_large_sync() {
    let (device, queue) = headless_device();
    let pipeline = crate::wezterm_pipeline::WeztermPipeline::new(
        &device,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        1,
    );
    let mut glyphs = GlyphAtlas::growable(sonicterm_text::glyph_atlas::MIN_ATLAS_DIM, ATLAS_DIM);
    let mut rasterizer = TestTileRasterizer(list_tile(8, false, [0, 0, 0, 200]));
    for index in 0..5000 {
        glyphs.get_or_insert(list_key(index), &mut rasterizer);
    }
    let mut images = GlyphAtlas::new(64, 64);
    images.get_or_insert(list_key(0), &mut TestTileRasterizer(list_tile(16, true, [9, 8, 7, 255])));
    let mut glyph_upload = AtlasUpload::new_sized(
        &device,
        glyphs.width(),
        glyphs.height(),
        pipeline.glyph_bind_group_layout(),
        AtlasBindingKind::Glyph,
    );
    let mut image_upload = AtlasUpload::new(
        &device,
        &images,
        pipeline.image_bind_group_layout(),
        AtlasBindingKind::Image,
    );
    let glyph_stats = glyph_upload.sync(&device, &queue, &mut glyphs);
    let _image_stats = image_upload.sync(&device, &queue, &mut images);
    assert_eq!(glyph_stats.dirty_rects, 5000, "the large sync ran");
    assert!(glyph_upload.lists.scratch.capacity() > 0, "precondition: staging is retained");

    let vertex = pipeline.vertex_scratch_retained();
    let reported = crate::core::upload_staging_amount(vertex, &glyph_upload, &image_upload);
    let kept = upload_retained_bytes(&glyph_upload) + upload_retained_bytes(&image_upload);
    assert_eq!(reported.bytes, vertex.bytes + kept, "every retained upload byte is reported");
    let staging_envelope = envelope_bytes(sonicterm_types::ResourceClass::UploadStaging);
    assert!(kept <= staging_envelope, "the uploads stay inside the UploadStaging envelope");
}

/// Releasing a promoted image atlas replaces its upload with a 1x1 mirror, which also frees the old
/// upload's staging buffer and rect list, so the renderer's `UploadStaging` part drops by them as
/// well as the image atlas part dropping. After a 32x32 image sync, the old upload keeps at least one
/// 32x32 staged write and the 1x1 replacement keeps nothing, and the reported part moves by exactly
/// what the old upload kept. A caller checking the aggregate must count both parts.
#[test]
fn releasing_the_image_upload_frees_its_staging_from_the_upload_staging_part() {
    let (device, queue) = headless_device();
    let pipeline = crate::wezterm_pipeline::WeztermPipeline::new(
        &device,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        1,
    );
    let glyph_upload = AtlasUpload::new_sized(
        &device,
        1,
        1,
        pipeline.glyph_bind_group_layout(),
        AtlasBindingKind::Glyph,
    );
    let mut images = GlyphAtlas::default_size();
    images.get_or_insert(list_key(0), &mut TestTileRasterizer(list_tile(32, true, [9, 8, 7, 255])));
    let mut promoted = AtlasUpload::new(
        &device,
        &images,
        pipeline.image_bind_group_layout(),
        AtlasBindingKind::Image,
    );
    let _stats = promoted.sync(&device, &queue, &mut images);
    let vertex = pipeline.vertex_scratch_retained();
    let before = crate::core::upload_staging_amount(vertex, &glyph_upload, &promoted).bytes;
    let promoted_kept = upload_retained_bytes(&promoted);
    assert!(promoted_kept >= 32 * 32 * 4, "the 32x32 write stays staged: {promoted_kept}");
    // The release body: the image mirror is rebuilt at the placeholder size.
    let released = AtlasUpload::new_sized(
        &device,
        1,
        1,
        pipeline.image_bind_group_layout(),
        AtlasBindingKind::Image,
    );
    assert_eq!(upload_retained_bytes(&released), 0, "a fresh mirror keeps no staging");
    let after = crate::core::upload_staging_amount(vertex, &glyph_upload, &released).bytes;
    println!("image upload staging released: {promoted_kept} bytes ({before} -> {after})");
    assert_eq!(before - after, promoted_kept, "the part drops by everything the upload kept");
}

/// Headless wgpu draws the scrolled frame's warm (replayed) and cold (shaped) rows to the same
/// pixels. Uploading drains an atlas's pending tiles, so each side draws from its own atlas,
/// built by the same deterministic sequence; the atlases are checked equal first.
#[test]
fn gpu_readback_of_warm_and_cold_rows_is_identical() {
    let (mut cold_atlas, cold, _, (width, height)) = crate::core::warm_and_cold_row_glyphs();
    let (mut warm_atlas, _, warm, _) = crate::core::warm_and_cold_row_glyphs();
    assert_eq!(cold_atlas.pixels_bgra(), warm_atlas.pixels_bgra(), "both atlases packed alike");
    let clear = [0.05, 0.05, 0.08, 1.0];
    let cold_pixels =
        render_instances_readback(&mut cold_atlas, &[], &cold, (width, height), clear);
    let warm_pixels =
        render_instances_readback(&mut warm_atlas, &[], &warm, (width, height), clear);
    let first = cold_pixels[..4].to_vec();
    assert!(cold_pixels.chunks(4).filter(|pixel| *pixel != first.as_slice()).count() > 50);
    assert!(warm_pixels == cold_pixels, "warm and cold GPU readbacks differ");
}

/// The real sequence: a full write, a growth re-upload of every resident tile, then a sync with
/// nothing dirty. The zero-dirty sync releases the staging buffer the re-upload left behind.
#[test]
fn a_zero_dirty_sync_after_a_growth_reupload_releases_the_staging_buffer() {
    let (mut lists, mut atlas) = after_large_sync();
    assert!(atlas.grow_to(ATLAS_DIM), "the next doubling is allowed");
    let reupload = recorded_sync(&mut lists, &mut atlas);
    assert_eq!(reupload.iter().max(), Some(&LARGE_TILE_BYTES), "growth re-uploads the tile");
    assert!(lists.scratch.capacity() > MIB, "precondition: staging over 1 MiB before the sync");
    assert!(recorded_sync(&mut lists, &mut atlas).is_empty(), "nothing is dirty");
    assert_eq!(lists.scratch.capacity(), 0);
}

/// A large sync then a small one: the small sync releases the large buffer to at most twice
/// its own write.
#[test]
fn a_small_sync_after_a_large_one_shrinks_the_staging_buffer() {
    let (mut lists, mut atlas) = after_large_sync();
    insert_coverage(&mut atlas, 1, 64);
    let capacity = lists.scratch.capacity();
    // Over 1 MiB is also over four small tiles (64 KiB), so the shrink rule applies.
    assert!(capacity > MIB, "precondition: {capacity}");
    assert_eq!(recorded_sync(&mut lists, &mut atlas), [SMALL_TILE_BYTES]);
    assert!(lists.scratch.capacity() <= 2 * SMALL_TILE_BYTES, "{}", lists.scratch.capacity());
}

/// A borrowed band as large as the shrink floor must not keep an earlier staging buffer
/// alive. A small color tile alongside it needs scratch only for its converted pixels.
#[test]
fn tight_coverage_upload_releases_oversized_staging_even_when_submitting_a_large_band() {
    for with_color in [false, true] {
        let (mut lists, mut atlas) = after_large_sync();
        assert!(lists.scratch.capacity() > MIB);
        atlas.reset_in_place();
        for index in 1..=4 {
            insert_coverage(&mut atlas, index, 256);
        }
        let mut writes = vec![MIB];
        let mut staged = 0;
        if with_color {
            let color = list_tile(32, true, [40, 30, 20, 128]);
            assert!(atlas.get_or_insert(list_key(5), &mut TestTileRasterizer(color)).is_some());
            staged = 32 * 32 * 4;
            writes.push(staged);
        }
        assert_eq!(recorded_sync(&mut lists, &mut atlas), writes);
        assert!(lists.scratch.capacity() <= 2 * staged, "retained={}", lists.scratch.capacity());
    }
}

/// The rule keys on the largest staged write, not the last: a sync whose strided coverage
/// write comes before a small colour write keeps the large capacity.
#[test]
fn the_staging_rule_keys_on_the_largest_write_not_the_last() {
    let mut atlas = GlyphAtlas::growable(1024, ATLAS_DIM);
    insert_coverage(&mut atlas, 0, 768);
    let color = list_tile(32, true, [9, 8, 7, 255]);
    assert!(atlas.get_or_insert(list_key(1), &mut TestTileRasterizer(color)).is_some());
    let mut lists = UploadLists::default();
    assert_eq!(recorded_sync(&mut lists, &mut atlas), [LARGE_TILE_BYTES, 32 * 32 * 4]);
    assert!(lists.scratch.capacity() >= LARGE_TILE_BYTES, "{}", lists.scratch.capacity());
}

/// Repeated small syncs, each writing a new glyph, reuse one staging allocation.
#[test]
fn repeated_small_syncs_reuse_one_staging_allocation() {
    let mut atlas = GlyphAtlas::new(ATLAS_DIM, ATLAS_DIM);
    let mut lists = UploadLists::default();
    insert_coverage(&mut atlas, 0, 64);
    assert_eq!(recorded_sync(&mut lists, &mut atlas), [SMALL_TILE_BYTES]);
    let (pointer, capacity) = (lists.scratch.as_ptr(), lists.scratch.capacity());
    for index in 1..5 {
        insert_coverage(&mut atlas, index, 64);
        assert_eq!(recorded_sync(&mut lists, &mut atlas), [SMALL_TILE_BYTES]);
        assert_eq!((lists.scratch.as_ptr(), lists.scratch.capacity()), (pointer, capacity));
    }
}

/// The floor is strict: a staging buffer of exactly 1 MiB survives a zero-dirty sync.
#[test]
fn a_staging_buffer_of_exactly_one_mib_is_kept() {
    let mut atlas = GlyphAtlas::new(1024, 1024);
    let mut lists = UploadLists::default();
    insert_coverage(&mut atlas, 0, 512);
    assert_eq!(recorded_sync(&mut lists, &mut atlas), [MIB]);
    assert_eq!(lists.scratch.capacity(), MIB, "precondition: exactly 1 MiB");
    assert!(recorded_sync(&mut lists, &mut atlas).is_empty());
    assert_eq!(lists.scratch.capacity(), MIB);
}

/// A trim releases both the oversized staging buffer and a warm rect list entirely.
#[test]
fn release_scratch_leaves_nothing_retained() {
    let (mut lists, _atlas) = after_large_sync();
    lists.dirty_rects.reserve(100);
    assert!(lists.retained_bytes() > MIB, "precondition: storage is retained");
    lists.release_scratch();
    assert_eq!(lists.retained_bytes(), 0);
}
