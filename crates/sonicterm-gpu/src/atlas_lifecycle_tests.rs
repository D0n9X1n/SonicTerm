use super::*;
use std::time::{Duration, Instant};

#[test]
fn extracted_image_policy_preserves_promotion_reset_and_idle_threshold() {
    // Image residency retains its placeholder and sustained-absence policies after lifecycle extraction.
    let placeholder = GlyphAtlas::new(PLACEHOLDER_ATLAS_DIM, PLACEHOLDER_ATLAS_DIM);
    let promoted = GlyphAtlas::new(8, 8);
    assert!(!image_atlas_reset_warranted(&placeholder));
    assert!(image_atlas_reset_warranted(&promoted));
    assert!(image_atlas_promotion_required(&placeholder, true));
    assert!(!image_atlas_promotion_required(&placeholder, false));
    assert!(!image_atlas_promotion_required(&promoted, true));
    assert!(!image_atlas_demotion_ready(&promoted, false, IMAGE_ATLAS_IDLE_FRAMES - 1));
    assert!(image_atlas_demotion_ready(&promoted, false, IMAGE_ATLAS_IDLE_FRAMES));
    assert!(!image_atlas_demotion_ready(&promoted, true, u32::MAX));
    assert!(!image_atlas_demotion_ready(&placeholder, false, u32::MAX));
    assert_eq!(IMAGE_ATLAS_IDLE_FRAMES, 240);
}

#[test]
fn extracted_upload_policy_preserves_dimensions_and_cpu_payload() {
    // Software presentation keeps full CPU contents while GPU mirrors use placeholders.
    let atlas = GlyphAtlas::new(16, 8);
    assert_eq!(desired_gpu_atlas_dimensions(false, &atlas), (16, 8));
    assert_eq!(desired_gpu_atlas_dimensions(true, &atlas), (1, 1));
    assert!(!atlas_texture_rebuild_required((16, 8), (16, 8)));
    assert!(atlas_texture_rebuild_required((1, 1), (16, 8)));
    assert_eq!(atlas_payload_bytes(16, 8), 512);
}

/// The settlement scan over one checkout of `atlas_lifecycle.rs` and `core.rs`, read as LF.
fn check_settlement_boundaries(lifecycle: &str, core: &str) {
    let (lifecycle, core) = (lifecycle.replace("\r\n", "\n"), core.replace("\r\n", "\n"));
    let retry = lifecycle.split_once("fn reset_glyph_atlas_after_invalidation(").unwrap().1;
    let retry = retry.split_once("fn glyph_atlas_stamp(").unwrap().0;
    let mut previous = 0;
    for call in [
        "self.reset_glyph_atlas_in_place(reason)",
        "self.glyph_atlas.set_eviction_enabled(false)",
        "self.row_glyph_cache.invalidate_all()",
        "self.glyph_atlas_retry_without_eviction = true",
        "self.last_frame_key = None",
        "self.request_window_redraw()",
    ] {
        let position = retry.find(call).unwrap_or_else(|| panic!("missing {call}"));
        assert!(position > previous, "misordered {call}");
        previous = position;
    }
    assert!(!retry.contains("clear_dirty") && !retry.contains("acknowledge_receipts"));
    assert!(retry.contains("let current_epoch = self.glyph_atlas.evictions();"));
    assert!(retry.contains("current_epoch > frame_epoch"));
    assert!(retry.contains("\"eviction_compaction\""));
    assert!(retry.contains("\"content_reset_or_replacement\""));
    assert!(retry.contains("?before,") && retry.contains("?after,"));
    assert_eq!(core.matches("self.finish_glyph_atlas_retry();").count(), 1);
    // A presented frame settles the retry; it clears no grid dirt, which its receipts carry out.
    let success = core.split_once("fn finish_successful_frame(").unwrap().1;
    let success = success.split_once("\n    }\n").unwrap().0;
    assert!(success.contains("self.finish_glyph_atlas_retry();"));
    assert!(!success.contains("clear_dirty") && !success.contains("panes"));
}

#[test]
fn extracted_retry_and_success_keep_distinct_settlement_boundaries() {
    // Rejection invalidates UVs before requesting redraw; only acknowledged presentation settles retry.
    // Windows CI checks sources out with CRLF line ends, so the scan runs on a CRLF copy too.
    scan_settlement_in_both_line_ends(include_str!("atlas_lifecycle.rs"), crate::core::CORE_SOURCE);
}

/// Run the settlement scan over the checkout as given and over its CRLF form, built from the
/// LF-normalized text so an already-CRLF checkout never becomes `\r\r\n`.
fn scan_settlement_in_both_line_ends(lifecycle: &str, core: &str) {
    check_settlement_boundaries(lifecycle, core);
    let (lifecycle, core) = (lifecycle.replace("\r\n", "\n"), core.replace("\r\n", "\n"));
    check_settlement_boundaries(&lifecycle.replace('\n', "\r\n"), &core.replace('\n', "\r\n"));
}

#[test]
fn settlement_scan_accepts_a_checkout_that_is_already_crlf() {
    // A Windows checkout hands include_str! CRLF text; building the CRLF variant from it must not
    // produce `\r\r\n`, which one normalization leaves as `\r\n` and LF delimiters then miss.
    let lifecycle = include_str!("atlas_lifecycle.rs").replace("\r\n", "\n").replace('\n', "\r\n");
    let core = crate::core::CORE_SOURCE.replace("\r\n", "\n").replace('\n', "\r\n");
    scan_settlement_in_both_line_ends(&lifecycle, &core);
}

#[test]
fn extracted_upload_rebuilds_still_admit_device_work_before_allocation() {
    // Moving atlas methods cannot move GPU allocation ahead of the device gate.
    let source = include_str!("atlas_lifecycle.rs");
    for (start, end, gate) in [
        (
            "fn rebuild_glyph_upload_if_needed(",
            "fn rebuild_image_upload_if_needed(",
            "glyph_upload.rebuild",
        ),
        (
            "fn rebuild_image_upload_if_needed(",
            "fn log_atlas_upload_stats(",
            "image_upload.rebuild",
        ),
    ] {
        let body = source.split_once(start).unwrap().1.split_once(end).unwrap().0;
        assert_eq!(body.matches("AtlasUpload::new_sized(").count(), 1);
        assert!(body.find(gate).unwrap() < body.find("AtlasUpload::new_sized(").unwrap());
    }
}

#[test]
fn interval_release_is_due_at_thirty_seconds_of_absence_only_for_a_promoted_atlas() {
    // The interval trigger fires at exactly 30 s without renderable media, never for a placeholder or
    // while media is visible (no absence instant).
    let absent_since = Instant::now();
    let just_before = absent_since + IMAGE_ATLAS_IDLE_INTERVAL - Duration::from_millis(1);
    let at_deadline = absent_since + IMAGE_ATLAS_IDLE_INTERVAL;
    assert_eq!(IMAGE_ATLAS_IDLE_INTERVAL, Duration::from_secs(30));
    assert!(!image_atlas_release_due(true, Some(absent_since), just_before));
    assert!(image_atlas_release_due(true, Some(absent_since), at_deadline));
    assert!(image_atlas_release_due(
        true,
        Some(absent_since),
        at_deadline + Duration::from_secs(5)
    ));
    assert!(!image_atlas_release_due(false, Some(absent_since), at_deadline));
    assert!(!image_atlas_release_due(true, None, at_deadline));
}

#[test]
fn absence_starts_once_and_clears_when_media_returns() {
    // The absence instant is set by the first media-free assembly and kept by later ones, so repeated
    // idle frames never push the deadline back; a frame with media clears it.
    let first = Instant::now();
    let later = first + Duration::from_secs(10);
    assert_eq!(next_inline_media_absent_since(None, false, first), Some(first));
    assert_eq!(next_inline_media_absent_since(Some(first), false, later), Some(first));
    assert_eq!(next_inline_media_absent_since(Some(first), true, later), None);
    assert_eq!(next_inline_media_absent_since(None, true, later), None);
}

#[test]
fn release_deadline_exists_only_while_the_atlas_is_promoted() {
    // A placeholder atlas has nothing to release, so it arms no deadline even after long absence.
    let absent_since = Instant::now();
    assert_eq!(
        image_atlas_release_deadline_for(true, Some(absent_since)),
        Some(absent_since + IMAGE_ATLAS_IDLE_INTERVAL)
    );
    assert_eq!(image_atlas_release_deadline_for(false, Some(absent_since)), None);
    assert_eq!(image_atlas_release_deadline_for(true, None), None);
}

/// The release-body scan over `source`: one placeholder build, inside the shared body, called by both
/// triggers, and the service-time entry re-checks the rule.
fn check_release_triggers(source: &str) {
    // A CRLF checkout is read as LF, so the method-end delimiters match either way.
    let source = source.replace("\r\n", "\n");
    assert_eq!(
        source.matches("GlyphAtlas::new(PLACEHOLDER_ATLAS_DIM, PLACEHOLDER_ATLAS_DIM)").count(),
        1
    );
    let body = source.split_once("fn release_image_atlas(").unwrap().1;
    let body = body.split_once("\n    }\n").unwrap().0;
    assert!(body.contains("GlyphAtlas::new(PLACEHOLDER_ATLAS_DIM, PLACEHOLDER_ATLAS_DIM)"));
    assert!(body.contains("reason,"));
    assert!(source.contains("self.release_image_atlas(\"idle_frames\")"));
    assert!(source.contains("self.release_image_atlas(\"idle_interval\")"));
    let idle = source.split_once("pub fn release_idle_image_atlas(").unwrap().1;
    let idle = idle.split_once("\n    }\n").unwrap().0;
    assert!(idle.contains("image_atlas_release_due("), "the service-time call re-checks the rule");
}

#[test]
fn both_release_triggers_share_one_body_and_name_their_reason() {
    // The frame-count and interval triggers release through one body whose debug line carries the reason.
    // Windows CI checks sources out with CRLF line ends, so the scan runs on a CRLF copy too.
    let lf = include_str!("atlas_lifecycle.rs").replace("\r\n", "\n");
    check_release_triggers(&lf);
    check_release_triggers(&lf.replace('\n', "\r\n"));
}

/// The body of the free settlement function, read as LF.
fn settlement_body(lifecycle: &str) -> String {
    let lifecycle = lifecycle.replace("\r\n", "\n");
    let body = lifecycle.split_once("fn settle_glyph_atlas_retry(").expect("the settlement").1;
    body.split_once("\n}\n").expect("the settlement ends").0.to_string()
}

/// Secondary structural check beside the behavioural test below: the settlement re-enables
/// eviction, drops the preedit cache and calls nothing that clears rows (`invalidate_all` or
/// `release_all`), and the renderer's settle step delegates to it. Scanned as LF and as CRLF,
/// as Windows checks out.
#[test]
fn the_settlement_source_keeps_rows_and_drops_preedit() {
    let lifecycle = include_str!("atlas_lifecycle.rs").replace("\r\n", "\n");
    for text in [lifecycle.clone(), lifecycle.replace('\n', "\r\n")] {
        let body = settlement_body(&text);
        assert!(body.contains("atlas.set_eviction_enabled(true)"), "{body}");
        assert!(body.contains("*preedit = None"), "{body}");
        assert!(!body.contains("invalidate_all"), "rows are kept: {body}");
        assert!(!body.contains("release_all"), "rows are kept: {body}");
    }
    let method = lifecycle.split_once("fn finish_glyph_atlas_retry(").expect("the method").1;
    assert!(method.contains("settle_glyph_atlas_retry("), "the renderer settles through it");
}

/// A preedit slot holding one drawn run, stamped against `atlas`.
fn populated_preedit(atlas: &GlyphAtlas) -> PreeditGlyphCache {
    PreeditGlyphCache {
        text: "\u{3042}".to_owned(),
        font_size: 14.0,
        start_x: 0.0,
        top_y: 0.0,
        color_bits: 0,
        atlas_stamp: GlyphContentStamp::capture(0, 0, atlas),
        glyphs: Vec::new(),
        missing_boxes: Vec::new(),
        missing_chrome_chars: Vec::new(),
    }
}

/// Settling a presented eviction-disabled retry, on a real atlas, row cache and preedit slot:
/// the row the recovered frame admitted still hits at the unchanged atlas identity, eviction is
/// on again and the preedit slot is empty. A second settlement with nothing pending changes
/// nothing, so a preedit filled after the first one survives it.
#[test]
fn settling_a_presented_retry_keeps_the_admitted_row_and_drops_preedit() {
    const PANE: u64 = 7;
    const KEY: u64 = 0x5eed;
    let mut atlas = GlyphAtlas::new(256, 256);
    // The retry's frame ran with eviction off and left one glyph resident.
    atlas.set_eviction_enabled(false);
    let glyph = sonicterm_types::glyph_key::GlyphKey {
        ch: 'a',
        font_slot: 0,
        weight_bold: false,
        italic: false,
        glyph_id: 1,
        raster_variant: GlyphRasterVariant::Normal,
    };
    let tile = || sonicterm_text::glyph_atlas::RasterTile {
        width: 4,
        height: 4,
        offset_x: 0,
        offset_y: 0,
        advance: 4.0,
        coverage: vec![255; 16],
        is_color: false,
        is_subpixel: false,
    };
    assert!(atlas.get_or_insert_lazy_without_eviction(glyph, 4, 4, tile).is_some());
    let identity = row_cache_atlas_identity(&atlas);
    let mut rows = sonicterm_text::row_glyph_cache::RowGlyphCache::new();
    rows.begin_frame(&[(PANE, 4, 10)]);
    let row = sonicterm_text::row_glyph_cache::CachedRow {
        missing_chars: vec!['a'],
        ..Default::default()
    };
    assert!(rows.insert(PANE, KEY, identity, row.clone()), "precondition: the row is admitted");
    let mut pending = true;
    let mut preedit = Some(populated_preedit(&atlas));

    let kept = settle_glyph_atlas_retry(&mut pending, &mut atlas, &mut rows, &mut preedit);
    // Row reuse is checked first: it is the contract the pre-fix row clear broke.
    assert_eq!(rows.get(PANE, KEY, identity, |_| true), Some(&row), "the admitted row is reused");
    assert_eq!(row_cache_atlas_identity(&atlas), identity, "re-enabling eviction keeps identity");
    assert!(atlas.eviction_enabled(), "eviction is on again");
    assert!(preedit.is_none(), "the preedit slot is dropped");
    assert!(!pending, "the retry is no longer pending");
    assert_eq!(kept, Some(1), "the settlement ran and kept the one row");

    // A second settlement, with a preedit drawn since, finds nothing pending and changes nothing.
    preedit = Some(populated_preedit(&atlas));
    let again = settle_glyph_atlas_retry(&mut pending, &mut atlas, &mut rows, &mut preedit);
    assert_eq!(again, None, "nothing was pending");
    assert!(preedit.is_some(), "an idle settlement leaves the preedit slot alone");
    assert!(atlas.eviction_enabled(), "eviction stays on");
    assert_eq!(row_cache_atlas_identity(&atlas), identity, "the identity is unchanged");
    assert_eq!(rows.get(PANE, KEY, identity, |_| true), Some(&row), "the row still hits");
}

/// A covered window's atlas shrinks only when it grew past its start, and never while a retry or a
/// growth timing is pending: those must settle on the atlas that armed them.
#[test]
fn a_covered_atlas_shrinks_only_when_grown_and_settled() {
    assert!(glyph_atlas_shrink_due(2048, 512, false));
    assert!(glyph_atlas_shrink_due(1024, 512, false));
    assert!(!glyph_atlas_shrink_due(512, 512, false), "at its start");
    assert!(!glyph_atlas_shrink_due(512, 1024, false), "below the target is never grown to it");
    assert!(!glyph_atlas_shrink_due(2048, 512, true), "a retry or growth timing is pending");
}

/// A covered trim cannot discard outstanding texture writes, or oscillate after a measured
/// regrowth. The guard belongs before the destructive shrink and is rearmed only on success.
#[test]
fn adaptive_atlas_trim_requires_a_drained_stable_working_set() {
    let body = super::super::core_tests::method_body(
        include_str!("atlas_lifecycle.rs"),
        "fn shrink_glyph_atlas_to_start(",
    );
    let (guards, success) = body.split_once("self.glyph_atlas.shrink_to(target)").unwrap();
    assert!(guards.contains("has_pending_uploads()"), "a pending upload must survive trim");
    assert!(guards.contains("glyph_trim.target("), "regrowth must influence the next target");
    assert!(success.contains("glyph_trim.shrunk("), "a refused trim must not start a cooldown");
}

/// A first cover still releases a grown atlas. Regrowth at the same scale keeps the measured
/// demand for a full present window; a smaller fit can then release only the excess level.
#[test]
fn adaptive_atlas_regrowth_waits_for_headroom_and_successful_frames() {
    use sonicterm_text::glyph_atlas::FitOutcome;
    let mut policy = GlyphTrim::default();
    let start = 512;
    assert_eq!(policy.target(start, 0, || panic!("first cover needs no replay")), Some(start));
    policy.shrunk(start, 20);
    for frame in [20, 21, 619] {
        assert_eq!(policy.target(start, frame, || panic!("cooldown needs no replay")), None);
    }
    assert_eq!(policy.target(1024, 21, || unreachable!()), Some(1024), "scale change");
    for (fit, target) in [
        (FitOutcome::Fits(256), Some(512)),
        (FitOutcome::Fits(512), Some(512)),
        (FitOutcome::Fits(1024), Some(1024)),
        (FitOutcome::FitsWithoutHeadroom, None),
        (FitOutcome::DoesNotFit, None),
        (FitOutcome::Evicted, None),
    ] {
        assert_eq!(policy.target(start, 620, || fit), target);
    }
    policy.shrunk(start, 620);
    assert_eq!(policy.target(start, 621, || unreachable!()), None);
}

/// The shrink invalidates everything that names the old atlas before the GPU texture is rebuilt,
/// and the covered trim reaches it after the caches it already drops: the replacement marker
/// (preedit UVs), the row glyph UVs and the frame key, then the one upload seam, which records the
/// ledger.
#[test]
fn the_shrink_invalidates_the_old_atlas_before_rebuilding_its_texture() {
    // `method_body` normalizes line endings, so a CRLF checkout (Windows) reads the same.
    let body = super::super::core_tests::method_body(
        include_str!("atlas_lifecycle.rs"),
        "fn shrink_glyph_atlas_to_start(",
    );
    let order = [
        "glyph_atlas_shrink_due(",
        "self.glyph_atlas.shrink_to(target)",
        "self.mark_glyph_atlas_replaced();",
        "self.row_glyph_cache.invalidate_all();",
        "self.last_frame_key = None;",
        "self.rebuild_glyph_upload_if_needed();",
    ];
    let mut at = 0;
    for step in order {
        let found = body[at..].find(step).unwrap_or_else(|| panic!("{step} out of order"));
        at += found + step.len();
    }
    let retention = include_str!("core_retention.rs").replace("\r\n", "\n");
    let trim = retention.split_once("pub fn trim_for_occlusion(").expect("the trim").1;
    let released = trim.find("self.row_glyph_cache.release_all();").expect("row caches released");
    let shrunk = trim.find("self.shrink_glyph_atlas_to_start()").expect("the trim shrinks");
    assert!(released < shrunk, "the trim releases its caches before it shrinks the atlas");
}
