//! Presentation buffer allocation, growth, release and ledger contracts.

use super::super::wezterm_pipeline_harness_tests::*;
use super::super::wezterm_pipeline_tests::{headless_device_and_queue, uniform_test_device};
use super::*;

/// New and warm windows reuse the exact immutable pipelines, not the mutable uniform,
/// index pattern or vertex storage. Interleaving two sizes must leave both projections intact.
#[test]
fn startup_latency_siblings_share_programs_but_own_all_frame_state() {
    let mut first = FrameHarness::new(2);
    let mut second = FrameHarness::new(2);
    let programs = first.pipeline.programs();
    second.pipeline = WeztermPipeline::from_programs(
        &first.device,
        wgpu::TextureFormat::Bgra8Unorm,
        programs.clone(),
        2,
    );
    assert!(Arc::ptr_eq(&programs, &second.pipeline.programs()));
    assert_eq!(first.pipeline.image_bind_group_layout(), second.pipeline.image_bind_group_layout());
    assert_eq!(first.pipeline.glyph_bind_group_layout(), second.pipeline.glyph_bind_group_layout());
    assert_ne!(first.pipeline.uniform_buf, second.pipeline.uniform_buf);
    assert_ne!(first.pipeline.vertex_buf, second.pipeline.vertex_buf);
    assert_ne!(first.pipeline.index_buf, second.pipeline.index_buf);
    let red = [red_column(2)];
    let initial = first.draw(None, &red, &[]);
    assert_eq!(initial.red_columns, vec![2]);
    assert_eq!(second.pipeline.index_pattern_quads, 0);
    assert_eq!(second.pipeline.uniform_surface_bits, None);
    let other = second.draw_sized([16, 4], None, &red, &[]);
    assert_eq!(other.uniform_writes.0, 1);
    drop(second);
    let again = first.draw(None, &red, &[]);
    assert_eq!(again.uniform_writes.0, 0);
    assert_eq!(again.pixels, initial.pixels);
}

/// Direct users of the buffer constructor must not bind a linear program to an sRGB target,
/// even if they bypass the renderer's shared-presentation selection.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "presentation program format mismatch")]
fn startup_latency_from_programs_checks_the_compiled_format() {
    let harness = FrameHarness::new(1);
    let _pipeline = WeztermPipeline::from_programs(
        &harness.device,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        harness.pipeline.programs(),
        1,
    );
}

/// Three disjoint slices borrow only spare capacity in a single existing vertex buffer. The
/// prefix remains the ordered-write fallback. Callbacks may complete out of order or be dropped.
#[test]
fn upload_slots_are_bounded_cancel_safe_and_generation_local() {
    let mut slots = UploadSlots::default();
    assert!(slots.reserve(0, 64).is_none());
    assert!(slots.reserve(17, 64).is_none());
    let first = slots.reserve(16, 64).unwrap();
    let second = slots.reserve(16, 64).unwrap();
    let third = slots.reserve(16, 64).unwrap();
    assert_eq!([first.offset, second.offset, third.offset], [16, 32, 48]);
    assert!(slots.reserve(1, 64).is_none(), "exhaustion never overwrites an outstanding slice");
    drop(second);
    let cancelled = slots.reserve(12, 64).unwrap();
    assert_eq!(cancelled.offset, 32, "only the cancelled slice is available");
    drop(first);
    let complete = slots.reserve(16, 64).unwrap();
    assert_eq!(complete.offset, 16);
    slots.reset();
    let replacement = slots.reserve(16, 64).unwrap();
    drop((complete, cancelled, third));
    let other = slots.reserve(16, 64).unwrap();
    assert_eq!(
        (replacement.offset, other.offset),
        (16, 32),
        "loss or growth isolates late completions"
    );
    let mut sibling = UploadSlots::default();
    assert_eq!(sibling.reserve(16, 64).unwrap().offset, 16);
    drop(slots);
    drop((replacement, other));
}

/// Ordinary draws use the prefix even inside a disabled renderer nested in a counting one.
/// An untouched occupancy mask rules out reserving and immediately dropping a lease.
#[test]
fn upload_slots_stay_unarmed_without_counters() {
    use crate::frame_stats::{CollectGuard, FrameStats, FrameStatsSink};
    let mut harness = FrameHarness::with_readable_vertices();
    let mut check = |column| {
        let frame = harness.draw_in_scope(&[&[red_column(column)]]);
        assert_eq!(frame.red_columns, [column]);
        assert_eq!(frame.upload_offsets, [None]);
        assert_eq!(harness.vertex_columns()[0], column as f32);
        assert!(harness.pipeline.pending_upload.is_none());
        assert!(harness.pipeline.upload_slots.busy.is_none());
        assert!(!crate::frame_stats::collecting_uploads());
    };
    check(1);
    let sink = FrameStatsSink::default();
    let outer = CollectGuard::enter(Some(&sink));
    {
        let _disabled = CollectGuard::enter(None);
        check(2);
    }
    assert!(crate::frame_stats::collecting_uploads());
    drop(outer);
    assert_eq!(sink.snapshot(), FrameStats::ZERO);
}

/// All four writes precede a single submit. Each quarter holds exactly one quad, so an
/// aliased slice overwrites an earlier column before the GPU can draw it. The fourth draw
/// must use the free prefix and only the completion callbacks can release the other three.
#[test]
fn upload_slots_read_back_three_busy_slices_and_the_exhausted_prefix() {
    let mut harness = FrameHarness::with_readable_vertices();
    let sink = crate::frame_stats::FrameStatsSink::default();
    let counting = crate::frame_stats::CollectGuard::enter(Some(&sink));
    let frame = harness.draw_in_scope(&[
        &[red_column(1)],
        &[red_column(3)],
        &[red_column(5)],
        &[red_column(7)],
    ]);
    drop(counting);
    assert_eq!(frame.red_columns, [1, 3, 5, 7]);
    assert_eq!(frame.upload_offsets, [Some(4), Some(8), Some(12), None]);
    assert_eq!(harness.vertex_columns(), [7.0, 1.0, 3.0, 5.0]);
    let stats = sink.snapshot();
    assert_eq!((stats.upload_slot_uses, stats.upload_slot_fallbacks), (3, 1));
    let mask = harness.pipeline.upload_slots.busy.as_ref().unwrap();
    assert_eq!(mask.load(Ordering::SeqCst), 0, "callbacks released all slices");
    let next = harness.draw(None, &[red_column(6)], &[]);
    assert_eq!(next.upload_offsets, [Some(4)]);
    assert_eq!(next.red_columns, [6]);
}

/// Only actual writes count: clear-only, tiny, changed, oversized, and replacement frames.
/// Headless readback verifies the selected slice, not just the number of reserved vertices.
#[test]
fn upload_slots_preserve_readback_and_measure_buffer_commands() {
    let mut harness = FrameHarness::new(8);
    let empty = harness.draw(None, &[], &[]);
    assert_eq!(empty.stats.buffer_write_calls, 0);
    assert_eq!((empty.stats.upload_slot_uses, empty.stats.upload_slot_fallbacks), (0, 0));
    let tiny = harness.draw(None, &[red_column(2)], &[]);
    assert_eq!(tiny.red_columns, [2]);
    assert_eq!(tiny.stats.buffer_write_calls, 3);
    assert_eq!(tiny.stats.uniform_bytes, std::mem::size_of::<ShaderUniform>() as u64);
    assert_eq!(tiny.stats.vertex_bytes, (VERTICES_PER_QUAD * std::mem::size_of::<Vertex>()) as u64);
    assert_eq!(tiny.stats.glyph_vertex_bytes, 0);
    assert_eq!((tiny.stats.upload_slot_uses, tiny.stats.upload_slot_fallbacks), (1, 0));
    for column in 0..8 {
        let draw = harness.draw(None, &[red_column(column)], &[]);
        assert_eq!(draw.red_columns, [column]);
        assert_eq!((draw.stats.buffer_write_calls, draw.stats.uniform_bytes), (1, 0));
        assert_eq!(draw.stats.upload_slot_uses, 1, "completed draws leave room");
    }
    let wide: Vec<_> = (0..8).map(red_column).collect();
    let fallback = harness.draw(None, &wide, &[]);
    assert_eq!((fallback.stats.upload_slot_uses, fallback.stats.upload_slot_fallbacks), (0, 1));
    assert_eq!(fallback.pixels, FrameHarness::new(8).draw(None, &wide, &[]).pixels);
}

/// Coalesced ranges are queue commands, not draws. A uniform-only update is not a slot write.
#[test]
fn upload_slots_account_for_each_retained_range_and_noop() {
    use crate::frame_stats::{note_upload_batch, CollectGuard, FrameStatsSink};
    let sink = FrameStatsSink::default();
    {
        let _counting = CollectGuard::enter(Some(&sink));
        note_upload_batch(0, 0, false, 80, false);
        note_upload_batch(2, 272, false, 0, true);
        note_upload_batch(4, 544, true, 0, false);
    }
    let stats = sink.snapshot();
    assert_eq!((stats.buffer_write_calls, stats.uniform_bytes), (8, 80));
    assert_eq!((stats.upload_slot_uses, stats.upload_slot_fallbacks), (2, 4));
    assert_eq!(stats.glyph_vertex_bytes, 816);
}

/// A slice shares only its own previous painter slots. Sparse edits must reach both ends,
/// while a move to a busy slice's neighbour must populate even the unchanged middle.
#[test]
fn upload_slots_retain_partial_writes_only_at_the_same_offset() {
    let mut harness = FrameHarness::new(16);
    let bytes = (VERTICES_PER_QUAD * std::mem::size_of::<Vertex>()) as u64;
    let mut quads = [red_column(0), red_column(2), red_column(4)];
    let cold = harness.draw(None, &quads, &[]);
    assert_eq!(cold.upload_offsets, [Some(16)]);
    let same = harness.draw(None, &quads, &[]);
    assert_eq!(same.pixels, cold.pixels);
    assert_eq!((same.stats.vertex_bytes, same.stats.buffer_write_calls), (0, 0));
    assert_eq!((same.stats.upload_slot_uses, same.stats.upload_slot_fallbacks), (0, 0));
    quads[0] = red_column(1);
    quads[2] = red_column(5);
    let edit = harness.draw(None, &quads, &[]);
    assert_eq!(edit.red_columns, [1, 2, 5]);
    assert_eq!((edit.stats.vertex_bytes, edit.stats.buffer_write_calls), (2 * bytes, 2));
    assert_eq!((edit.stats.upload_slot_uses, edit.stats.upload_slot_fallbacks), (2, 0));
    let busy = harness.pipeline.upload_slots.reserve(12, 64).unwrap();
    assert_eq!(busy.offset, 16);
    quads[2] = red_column(7);
    let moved = harness.draw(None, &quads, &[]);
    assert_eq!(moved.upload_offsets, [Some(32)]);
    assert_eq!(moved.red_columns, [1, 2, 7]);
    assert_eq!((moved.stats.vertex_bytes, moved.stats.buffer_write_calls), (3 * bytes, 1));
    drop(busy);
    let plain = harness.draw_in_scope(&[&quads]);
    assert_eq!(plain.upload_offsets, [None]);
    assert_eq!(plain.pixels, moved.pixels, "ordinary draws must initialize the prefix");
}

/// Glyph bytes are a subset of the one packed vertex upload. Both text layers count; skipped
/// geometry and solid quads do not. The real readback helper submits a single draw.
#[test]
fn upload_counts_only_emitted_glyph_vertices() {
    let tile = sonicterm_text::glyph_atlas::RasterTile {
        width: 1,
        height: 1,
        offset_x: 0,
        offset_y: 0,
        advance: 1.0,
        coverage: vec![255],
        is_color: false,
        is_subpixel: false,
    };
    let sink = crate::frame_stats::FrameStatsSink::default();
    {
        let _counting = crate::frame_stats::CollectGuard::enter(Some(&sink));
        let pixels = crate::atlas_upload::render_glyph_readback_on(&[tile], [0.0; 4]);
        assert_eq!(pixels, [255; 4]);
    }
    let stats = sink.snapshot();
    assert_eq!(
        stats.glyph_vertex_bytes,
        (VERTICES_PER_QUAD * std::mem::size_of::<Vertex>()) as u64
    );
    assert_eq!(stats.glyph_vertex_bytes, stats.vertex_bytes);
    assert_eq!((stats.glyph_upload_bytes, stats.glyph_upload_calls), (4, 1));
}

/// An invalid uniform-buffer descriptor surfaces as a contained validation
/// error instead of a panic. `create_buffer_init` maps the new buffer and
/// panics through `expect` when that buffer is invalid.
#[test]
fn invalid_uniform_buffer_is_a_contained_error() {
    let device = uniform_test_device();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let _buffer = create_uniform_buffer(&device, wgpu::BufferUsages::empty());
    let error = pollster::block_on(scope.pop());
    assert!(matches!(error, Some(wgpu::Error::Validation { .. })), "{error:?}");
}

/// Only the first nonempty draw initializes the uniform. Content, overlays and replacement
/// vertex/index buffers change the draw, not the projection or its buffer.
#[test]
fn unchanged_surface_reuses_uniform_across_content_growth_and_reset() {
    let mut harness = FrameHarness::new(2);
    let empty = harness.draw(None, &[], &[]);
    assert_eq!(empty.uniform_writes, (0, 0));
    let first = harness.draw(None, &[red_column(1)], &[]);
    assert_eq!(first.uniform_writes, (1, std::mem::size_of::<ShaderUniform>()));
    assert_eq!(first.red_columns, [1]);
    let content = [red_column(3)];
    let overlay = [red_column(6)];
    let changed = harness.draw(None, &content, &overlay);
    let fresh = FrameHarness::new(2).draw(None, &content, &overlay);
    assert_eq!(changed.red_columns, [3, 6]);
    assert_eq!(changed.pixels, fresh.pixels);
    assert_eq!(changed.stats.index_bytes, 0);

    let grown = harness.draw(Some(black_reset()), &[red_column(2)], &[red_column(5)]);
    assert_eq!(grown.red_columns, [2, 5]);
    assert!(harness.pipeline.vertex_capacity > 2 * VERTICES_PER_QUAD as u64);
    assert!(harness.pipeline.index_capacity > 2 * INDICES_PER_QUAD as u64);
    assert!(harness.pipeline.reset_to_initial(&harness.device) > 0);
    let reset = harness.draw(None, &[red_column(7)], &[]);
    assert_eq!(reset.red_columns, [7]);
    assert!(reset.stats.index_bytes > 0);
    assert_eq!(
        [changed.uniform_writes, grown.uniform_writes, reset.uniform_writes],
        [(0, 0); 3],
        "(calls, bytes) for changed layers, growth and reset"
    );
}

/// A resize on either axis, including a return to the original size, needs a fresh projection.
/// The bottom-right pixel exposes stale scaling on either axis. Empty draws cannot prime a size.
#[test]
fn uniform_tracks_each_surface_axis_and_belongs_to_one_pipeline() {
    let mut harness = FrameHarness::new(1);
    let full = (1, std::mem::size_of::<ShaderUniform>());
    for size @ [width, height] in [[8, 2], [16, 2], [16, 4], [8, 4], [8, 2]] {
        if size == [16, 2] {
            // A skipped draw at a new size must not suppress the first real write there.
            let empty = harness.draw_sized(size, None, &[degenerate_quad()], &[]);
            assert_eq!(empty.uniform_writes, (0, 0));
        }
        let (width_px, height_px) = (width as f32, height as f32);
        let corner = [QuadInstance::sharp(
            crate::quad::px_to_ndc(width_px - 1.0, height_px - 1.0, 1.0, 1.0, width_px, height_px),
            HARNESS_RED,
        )];
        let frame = harness.draw_sized(size, None, &corner, &[]);
        let fresh = FrameHarness::new(1).draw_sized(size, None, &corner, &[]);
        assert_eq!(frame.uniform_writes, full, "resized {size:?}");
        assert_eq!(fresh.uniform_writes, full, "new pipeline at {size:?}");
        assert_eq!(frame.pixels, fresh.pixels, "all BGRA pixels at {size:?}");
        assert_eq!(frame.pixels.last_chunk::<4>(), Some(&[0, 0, 255, 255]));
    }
}

/// The index pattern is uploaded on the first frame, once and for the whole capacity, and
/// draws the right quads; a second frame at the same capacity writes no index bytes.
#[test]
fn first_frame_uploads_the_index_pattern_once_and_the_next_uploads_nothing() {
    let mut harness = FrameHarness::new(8);

    let first = harness.draw(None, &[red_column(1), red_column(4)], &[]);
    assert_eq!(first.red_columns, vec![1, 4]);
    assert_eq!(first.stats.index_bytes, pattern_bytes(harness.pipeline.index_capacity));
    assert_eq!(
        harness.index_buffer(),
        build_indices((harness.pipeline.index_capacity / INDICES_PER_QUAD as u64) as usize),
        "the buffer holds the pattern for its whole quad capacity"
    );

    let second = harness.draw(None, &[red_column(2), red_column(5), red_column(6)], &[]);
    assert_eq!(second.red_columns, vec![2, 5, 6]);
    assert_eq!(second.stats.index_bytes, 0, "an unchanged capacity writes no index bytes");
}

/// Growth re-uploads the pattern for the new capacity, and a smaller frame afterwards draws
/// from the larger pattern's prefix without another upload.
#[test]
fn growth_uploads_the_larger_pattern_and_smaller_frames_draw_from_its_prefix() {
    let mut harness = FrameHarness::new(1);
    let small = harness.draw(None, &[red_column(0)], &[]);
    assert_eq!(small.red_columns, vec![0]);

    let wide: Vec<QuadInstance> = (0..5).map(red_column).collect();
    let grown = harness.draw(None, &wide, &[]);
    let new_index_capacity = harness.pipeline.index_capacity;
    assert!(new_index_capacity >= 5 * INDICES_PER_QUAD as u64, "the index buffer grew");
    assert_eq!(grown.red_columns, vec![0, 1, 2, 3, 4]);
    assert_eq!(grown.stats.index_bytes, pattern_bytes(new_index_capacity));
    assert_eq!(
        harness.index_buffer(),
        build_indices((new_index_capacity / INDICES_PER_QUAD as u64) as usize)
    );

    let after = harness.draw(None, &[red_column(7), red_column(3)], &[]);
    assert_eq!(after.red_columns, vec![3, 7]);
    assert_eq!(after.stats.index_bytes, 0);
}

/// At an unchanged capacity no frame writes index bytes, with or without a reset and with
/// overlay quads, and every frame still draws exactly its own quads.
#[test]
fn frames_at_unchanged_capacity_write_no_index_bytes() {
    let mut harness = FrameHarness::new(8);
    harness.draw(None, &[red_column(0)], &[]);
    let frames: [(Option<QuadInstance>, Vec<QuadInstance>, Vec<QuadInstance>, Vec<u32>); 3] = [
        (Some(black_reset()), vec![red_column(2)], vec![red_column(6)], vec![2, 6]),
        (None, vec![red_column(1), red_column(3), red_column(5)], vec![], vec![1, 3, 5]),
        (Some(black_reset()), vec![], vec![red_column(7)], vec![7]),
    ];
    for (reset, quads, overlay, expected) in frames {
        let frame = harness.draw(reset, &quads, &overlay);
        assert_eq!(frame.red_columns, expected);
        assert_eq!(frame.stats.index_bytes, 0);
        assert!(frame.stats.vertex_bytes > 0, "each changed scene needs new vertices");
    }
}

/// Draw ranges come from the vertices actually emitted: a skipped degenerate primitive
/// shortens the range, with or without a reset, and with overlays.
#[test]
fn draw_ranges_follow_emitted_vertices() {
    let surface = (HARNESS_WIDTH as f32, HARNESS_HEIGHT as f32);
    let quads = [red_column(0), degenerate_quad(), red_column(2)];
    let overlay = [degenerate_quad(), red_column(5)];
    let layers = PipelineLayers {
        quads: &quads,
        images: &[],
        glyphs: &[],
        overlay_quads: &overlay,
        overlay_glyphs: &[],
    };
    let cases =
        [(None, 0_u32, 18_u32), (Some(black_reset()), 6, 24), (Some(degenerate_quad()), 0, 18)];
    for (reset, reset_end, main_end) in cases {
        let mut batch = vertices::VertexBatch::default();
        let reset_vertices = assemble_vertices(
            &mut batch,
            reset.as_ref(),
            &[],
            &layers,
            surface.0,
            surface.1,
            SubpixelAaMode::Off,
        );
        let (reset_range, main_range) = draw_index_ranges(reset_vertices, batch.vertices.len());
        assert_eq!(reset_range, 0..reset_end);
        assert_eq!(main_range, reset_end..main_end);
    }
}

/// A frame whose degenerate primitives are skipped draws only its own vertices: a range
/// sized from the input slices would reach the previous frame's stale vertices.
#[test]
fn skipped_primitives_never_draw_stale_vertices() {
    let mut harness = FrameHarness::new(8);
    let earlier: Vec<QuadInstance> = (0..4).map(red_column).collect();
    assert_eq!(harness.draw(None, &earlier, &[]).red_columns, vec![0, 1, 2, 3]);

    let frame = harness.draw(None, &[degenerate_quad(), red_column(5), degenerate_quad()], &[]);

    assert_eq!(frame.red_columns, vec![5]);
}

/// An invalid index-buffer descriptor, at creation or at growth, is a contained wgpu
/// validation error rather than a panic.
#[test]
fn invalid_index_buffer_is_a_contained_error() {
    let (device, _queue) = headless_device_and_queue();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let _buffer = create_index_buffer(&device, 6, wgpu::BufferUsages::empty());
    let error = pollster::block_on(scope.pop());
    assert!(matches!(error, Some(wgpu::Error::Validation { .. })), "{error:?}");

    let mut pipeline = WeztermPipeline::new(&device, wgpu::TextureFormat::Bgra8Unorm, 1);
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let oversized = device.limits().max_buffer_size;
    pipeline.ensure_capacity(&device, 4, oversized);
    let error = pollster::block_on(scope.pop());
    assert!(matches!(error, Some(wgpu::Error::Validation { .. })), "{error:?}");
}

/// The vertex scratch is reused across frames without carrying the previous frame's
/// vertices, and grows when a frame needs more room.
#[test]
fn vertex_scratch_is_reused_without_stale_vertices_and_grows() {
    let mut harness = FrameHarness::new(8);
    harness.draw(None, &[red_column(0), red_column(1), red_column(2)], &[]);
    let reused = harness.pipeline.vertex_scratch.as_ptr();
    let capacity = harness.pipeline.vertex_scratch.capacity();
    assert!(capacity >= 3 * VERTICES_PER_QUAD, "the scratch holds the first frame");

    let frame = harness.draw(None, &[red_column(6)], &[]);
    assert_eq!(frame.red_columns, vec![6]);
    assert_eq!(harness.pipeline.vertex_scratch.len(), VERTICES_PER_QUAD, "no stale vertices");
    assert_eq!(harness.pipeline.vertex_scratch.as_ptr(), reused, "the allocation is reused");

    let wide: Vec<QuadInstance> = (0..8).map(red_column).collect();
    harness.draw(None, &wide, &[]);
    assert!(harness.pipeline.vertex_scratch.capacity() >= 8 * VERTICES_PER_QUAD);
}

/// The scratch is shrunk to twice a frame's use once its capacity exceeds four times that
/// use and 1 MiB, and kept otherwise; its capacity is the retained figure.
#[test]
fn vertex_scratch_release_policy_and_retained_figure() {
    let vertex_size = std::mem::size_of::<Vertex>();
    let large = (2 * 1024 * 1024) / vertex_size;
    let mut scratch: Vec<Vertex> = Vec::with_capacity(large);
    scratch.resize(100, Vertex::default());
    release_scratch_excess(&mut scratch, 100);
    assert!(scratch.capacity() >= 200 && scratch.capacity() < large, "oversized scratch shrinks");
    assert_eq!(scratch.len(), 100, "the frame's vertices are untouched");

    let small = (512 * 1024) / vertex_size;
    let mut under_floor: Vec<Vertex> = Vec::with_capacity(small);
    release_scratch_excess(&mut under_floor, 10);
    assert_eq!(under_floor.capacity(), small, "scratch under 1 MiB is kept");

    let mut busy: Vec<Vertex> = Vec::with_capacity(large);
    release_scratch_excess(&mut busy, large / 3);
    assert_eq!(busy.capacity(), large, "scratch within four times the frame's use is kept");

    let mut harness = FrameHarness::new(8);
    assert_eq!(harness.pipeline.vertex_scratch_retained(), ResourceAmount::default());
    harness.draw(None, &[red_column(0), red_column(1)], &[]);
    assert_eq!(
        harness.pipeline.vertex_scratch_retained(),
        ResourceAmount {
            bytes: harness.pipeline.vertex_scratch.capacity() * vertex_size,
            items: 1
        }
    );
}

/// A frame that emits no vertices still applies the scratch release policy: after a frame
/// large enough to leave over 1 MiB of scratch, an empty frame and an all-degenerate frame
/// each release the allocation (twice zero use is zero), and the retained figure that
/// `retained_amounts` reads drops to nothing. Both exits of `draw_frame` are covered.
#[test]
fn zero_vertex_frames_release_a_large_scratch() {
    const LARGE_QUADS: u32 = 5_000;
    let large: Vec<QuadInstance> = (0..LARGE_QUADS).map(|index| red_column(index % 8)).collect();
    let empty: Vec<QuadInstance> = Vec::new();
    let degenerate = vec![degenerate_quad(); 3];
    for (case, zero_use) in [("empty", &empty), ("all-degenerate", &degenerate)] {
        let mut harness = FrameHarness::new(8);
        harness.draw(None, &large, &[]);
        let peak = harness.pipeline.vertex_scratch_retained();
        assert!(peak.bytes > 1024 * 1024, "{case}: the large frame retains {} bytes", peak.bytes);

        let frame = harness.draw(None, zero_use, &[]);

        assert!(frame.red_columns.is_empty(), "{case}: nothing is drawn");
        assert_eq!(harness.pipeline.vertex_scratch.capacity(), 0, "{case}: allocation released");
        assert_eq!(
            harness.pipeline.vertex_scratch_retained(),
            ResourceAmount::default(),
            "{case}: the retained report shows the released scratch"
        );
    }
}

/// The 600-draw hysteresis: a steady 20,000-quad load never shrinks; a 30,000-quad window then a
/// 2,000-quad window shrinks exactly once, at call 1,200, to `next_pow2(2 × 2,000)` floored at the
/// initial 4,096; alternating windows of 30,000 and 20,000 never shrink.
#[test]
fn present_buffers_shrink_once_after_a_quiet_window() {
    let mut window = ShrinkWindow::default();
    let mut capacity = 4096;
    assert!(feed(&mut window, &mut capacity, 600, 20_000, 0).is_empty(), "steady load");

    let mut window = ShrinkWindow::default();
    let mut capacity = 4096;
    assert!(feed(&mut window, &mut capacity, 600, 30_000, 0).is_empty());
    assert_eq!(feed(&mut window, &mut capacity, 600, 2_000, 600), [(1200, 4096)]);
    assert!(feed(&mut window, &mut capacity, 600, 2_000, 1200).is_empty(), "already small");

    let mut window = ShrinkWindow::default();
    let mut capacity = 4096;
    for (index, quads) in [30_000, 20_000, 30_000, 20_000].into_iter().enumerate() {
        let offset = 600 * index as u32;
        assert!(feed(&mut window, &mut capacity, 600, quads, offset).is_empty(), "{quads}");
    }
}

/// A shrink and a reset both clear the index pattern, so the next draw writes the pattern for the
/// new capacity and the index buffer reads back as `build_indices`.
#[test]
fn a_shrink_or_a_reset_rewrites_the_index_pattern() {
    let mut harness = FrameHarness::new(1);
    let wide: Vec<QuadInstance> = (0..64).map(|index| red_column(index % HARNESS_WIDTH)).collect();
    let _grown = harness.draw(None, &wide, &[]);
    assert!(harness.pipeline.index_capacity >= 64 * INDICES_PER_QUAD as u64, "precondition");
    // The wide draw opened the first window, so that window's peak is 64 and it closes without a
    // shrink; the next window of single-quad draws closes oversized and shrinks to twice its peak.
    for _ in 0..2 * SHRINK_WINDOW_CALLS - 2 {
        let _frame = harness.draw(None, &[red_column(0)], &[]);
    }
    assert!(harness.pipeline.index_capacity >= 64 * INDICES_PER_QUAD as u64, "no shrink yet");
    let closing = harness.draw(None, &[red_column(1)], &[]);
    assert_eq!(closing.red_columns, vec![1], "the closing frame still draws its quad");
    assert_eq!(harness.pipeline.index_capacity, 2 * INDICES_PER_QUAD as u64, "shrunk to 2 quads");
    // The shrink cleared the pattern before this draw's upload, so the closing draw rewrote it.
    assert_eq!(closing.stats.index_bytes, pattern_bytes(harness.pipeline.index_capacity));
    assert_eq!(harness.index_buffer(), build_indices(2));
    let next = harness.draw(None, &[red_column(2), red_column(3)], &[]);
    assert_eq!(next.red_columns, vec![2, 3]);
    assert_eq!(next.stats.index_bytes, 0, "the rewritten pattern covers the new capacity");

    let _grown = harness.draw(None, &wide, &[]);
    let released = harness.pipeline.reset_to_initial(&harness.device);
    assert!(released > 0, "the reset releases the grown buffers");
    assert_eq!(harness.pipeline.index_pattern_quads, 0, "the reset cleared the pattern");
    assert_eq!(harness.pipeline.vertex_scratch.capacity(), 0, "the scratch is emptied");
    let after = harness.draw(None, &[red_column(5)], &[]);
    assert_eq!(after.red_columns, vec![5]);
    assert_eq!(harness.index_buffer(), build_indices(1));
}

/// Empty draws count toward the 600-call shrink window: after one wide draw, a window made only of
/// empty draws closes oversized and shrinks the buffers, and the next non-empty draw rewrites the
/// index pattern for the new capacity.
#[test]
fn a_window_of_empty_draws_still_shrinks_the_buffers() {
    let mut harness = FrameHarness::new(1);
    let wide: Vec<QuadInstance> = (0..64).map(|index| red_column(index % HARNESS_WIDTH)).collect();
    let _grown = harness.draw(None, &wide, &[]);
    assert!(harness.pipeline.index_capacity >= 64 * INDICES_PER_QUAD as u64, "precondition");
    // The wide draw opened the first window (peak 64), which closes unshrunk; the second window
    // holds only empty draws, so its peak is zero and it closes oversized.
    for _ in 0..2 * SHRINK_WINDOW_CALLS - 1 {
        let empty = harness.draw(None, &[], &[]);
        assert!(empty.red_columns.is_empty(), "an empty draw draws nothing");
    }
    assert_eq!(harness.pipeline.index_capacity, INDICES_PER_QUAD as u64, "shrunk to 1 quad");
    let next = harness.draw(None, &[red_column(4)], &[]);
    assert_eq!(next.red_columns, vec![4]);
    assert_eq!(harness.index_buffer(), build_indices(1));
}

/// Contract: the present pipeline records its own buffer requests at the real creation sites:
/// attaching reports all three buffers, a growth replaces the grown buffer, the covered-window
/// trim's reset returns both to their initial size, and the ledger then holds exactly the
/// pipeline's current request; releasing everything, as the renderer's drop does, reads zero.
#[test]
fn present_buffer_growth_and_reset_move_the_graphics_ledger() {
    use crate::graphics_ledger::{GraphicsClass, GraphicsLedgerHandle};
    let device = uniform_test_device();
    let mut pipeline = WeztermPipeline::new(&device, wgpu::TextureFormat::Bgra8UnormSrgb, 4);
    let ledger = GraphicsLedgerHandle::default();
    pipeline.attach_graphics_ledger(ledger.clone());
    let uniform_bytes = std::mem::size_of::<ShaderUniform>() as u64;
    let present =
        |ledger: &GraphicsLedgerHandle| ledger.snapshot().class(GraphicsClass::PresentBuffers);
    let initial = present(&ledger);
    assert_eq!(initial.live_bytes, pipeline.present_buffer_bytes() + uniform_bytes);
    assert_eq!(initial.live_resources, 3);

    pipeline.ensure_capacity(&device, 4 * 4 * 64, 6 * 64);
    let grown = present(&ledger);
    assert_eq!(grown.live_bytes, pipeline.present_buffer_bytes() + uniform_bytes);
    assert!(grown.live_bytes > initial.live_bytes);
    assert_eq!(grown.created_resources, 5, "three at attach, then one vertex and one index growth");

    let released = pipeline.reset_to_initial(&device);
    let reset = present(&ledger);
    assert_eq!(reset.live_bytes, initial.live_bytes);
    assert_eq!(
        grown.live_bytes - reset.live_bytes,
        released,
        "the trim's figure matches the ledger"
    );

    ledger.release_all();
    let dropped = present(&ledger);
    assert_eq!((dropped.live_bytes, dropped.live_resources), (0, 0));
    assert_eq!(dropped.created_bytes, dropped.released_bytes);
}

/// On a device with mapped uploads the ledger must hold exactly the buffers that live: the ring as it
/// fills, is trimmed and is refilled to the same size, and each uniform buffer a resize replaces.
/// What is drawn equals the frames of a device whose queue writes the buffers.
#[test]
fn the_mapped_ring_and_uniform_stay_exact_in_the_graphics_ledger() {
    use crate::graphics_ledger::{GraphicsClass, GraphicsLedgerHandle};
    let Some(mut mapped) = FrameHarness::mapped(4) else {
        return;
    };
    let mut plain = FrameHarness::new(4);
    let ledger = GraphicsLedgerHandle::default();
    mapped.pipeline.attach_graphics_ledger(ledger.clone());
    let present = || ledger.snapshot().class(GraphicsClass::PresentBuffers);
    let quads: Vec<QuadInstance> = (0..6).map(red_column).collect();
    let check = |mapped: &FrameHarness, stage: &str| {
        let ring_buffers = mapped.pipeline.ring_now().live.resources;
        let expected = mapped.pipeline.present_buffer_bytes() + mapped.pipeline.uniform_buf.size();
        assert_eq!(present().live_bytes, expected, "{stage}");
        assert_eq!(present().live_resources, 3 + ring_buffers, "{stage}");
        assert!(stage == "attached" || stage == "trimmed" || ring_buffers > 0, "{stage}");
    };
    check(&mapped, "attached");
    let mut uniforms_replaced = Vec::new();
    for (stage, width) in [("first", 8), ("same", 8), ("wide", 16), ("narrow", 8)] {
        let before = present().created_resources;
        let uniform = mapped.pipeline.uniform_buf.clone();
        let size = [width, HARNESS_HEIGHT];
        let drawn = mapped.draw_sized(size, None, &quads, &[]);
        assert_eq!(drawn.pixels, plain.draw_sized(size, None, &quads, &[]).pixels, "{stage}");
        check(&mapped, stage);
        let replaced = uniform != mapped.pipeline.uniform_buf;
        assert!(!replaced || present().created_resources > before, "{stage}");
        uniforms_replaced.push(replaced);
    }
    assert_eq!(uniforms_replaced, [true, false, true, true]);
    for _ in 0..2 {
        mapped.pipeline.reset_to_initial(&mapped.device);
        assert_eq!(mapped.pipeline.ring_now().live, ResourceSum::default());
        check(&mapped, "trimmed");
        mapped.draw(None, &quads, &[]);
        check(&mapped, "refilled");
    }
}

/// A larger frame replaces one mapped buffer. The ledger must count that one creation and one
/// release, and nothing for the buffers that stayed; a frame that reuses a buffer counts nothing.
#[test]
fn a_mapped_buffer_that_stays_is_neither_created_nor_released() {
    use crate::graphics_ledger::{GraphicsClass, GraphicsLedgerHandle};
    const STEP_BYTES: u64 = 64 << 10;
    let Some(mut mapped) = FrameHarness::mapped(1024) else {
        return;
    };
    let ledger = GraphicsLedgerHandle::default();
    mapped.pipeline.attach_graphics_ledger(ledger.clone());
    let quads = |count: usize| vec![red_column(0); count];
    let mut draw = |count: usize| {
        let before = ledger.snapshot().class(GraphicsClass::PresentBuffers);
        mapped.draw(None, &quads(count), &[]);
        // The driver finishes with the frame's buffer before the next draw looks for one.
        mapped.device.poll(wgpu::PollType::wait_indefinitely()).expect("the frame completes");
        let after = ledger.snapshot().class(GraphicsClass::PresentBuffers);
        (
            (
                after.created_bytes - before.created_bytes,
                after.created_resources - before.created_resources,
            ),
            (
                after.released_bytes - before.released_bytes,
                after.released_resources - before.released_resources,
            ),
        )
    };
    draw(1);
    assert_eq!(draw(1), ((0, 0), (0, 0)), "a reused buffer");
    let frame_bytes = |count: u64| {
        let bytes = count * (VERTICES_PER_QUAD * std::mem::size_of::<Vertex>()) as u64;
        (bytes + bytes / 4).next_multiple_of(STEP_BYTES)
    };
    let grown = frame_bytes(900);
    assert!(grown > STEP_BYTES, "the larger frame needs a larger buffer");
    assert_eq!(draw(900), ((grown, 1), (STEP_BYTES, 1)), "one buffer replaced");
    assert_eq!(draw(900), ((0, 0), (0, 0)), "the larger buffer is reused");
}

// Six solid cells cover three rows of each split. A new target is cleared on each
// draw, so matching a cold pipeline proves reuse of geometry, not stale pixels.
#[test]
fn retained_vertex_work_reuses_exact_slots_and_updates_only_changed_rows() {
    let bytes = (VERTICES_PER_QUAD * std::mem::size_of::<Vertex>()) as u64;
    let mut harness = FrameHarness::new(8);
    let mut quads: [_; 6] = std::array::from_fn(|index| {
        let left = if index < 3 { 0.0 } else { 4.0 };
        let top = (index % 3) as f32 * 2.0;
        QuadInstance::sharp(crate::quad::px_to_ndc(left, top, 4.0, 2.0, 8.0, 6.0), HARNESS_RED)
    });
    let mut work = Vec::new();
    let mut size = [8, 6];
    for stage in ["cold", "same", "edit", "scroll", "resize", "theme", "repaint"] {
        match stage {
            "edit" => quads[4].color = [0.0, 1.0, 0.0, 1.0],
            "scroll" => {
                quads[3].color = quads[4].color;
                quads[4].color = quads[5].color;
                quads[5].color = [0.0, 0.0, 1.0, 1.0];
            }
            "resize" => size = [16, 12],
            "theme" => quads.iter_mut().for_each(|quad| quad.color = [1.0; 4]),
            _ => {}
        }
        vertices::ENCODED.set(0);
        let actual = harness.draw_sized(size, None, &quads, &[]);
        work.push((stage, vertices::ENCODED.get(), actual.stats.vertex_bytes));
        let cold = FrameHarness::new(8).draw_sized(size, None, &quads, &[]);
        assert_eq!(actual.pixels, cold.pixels, "{stage}");
        assert_eq!(actual.stats.index_bytes != 0, stage == "cold");
    }
    eprintln!("retained_vertex_work (stage, encoded quads, uploaded bytes): {work:?}");
    assert_eq!(
        work,
        [
            ("cold", 6, 6 * bytes),
            ("same", 0, 0),
            ("edit", 1, bytes),
            ("scroll", 3, 3 * bytes),
            ("resize", 6, 6 * bytes),
            ("theme", 6, 6 * bytes),
            ("repaint", 0, 0)
        ]
    );
}

// Valid bytes belong to one GPU buffer. A matching CPU prefix cannot initialize
// replacement storage, and removing a suffix must not draw or upload the stale tail.
#[test]
fn retained_vertex_work_reinitializes_replaced_buffers_and_truncates_draws() {
    let mut harness = FrameHarness::new(2);
    let quads = [red_column(0), red_column(3), red_column(6)];
    let bytes = (VERTICES_PER_QUAD * std::mem::size_of::<Vertex>()) as u64;
    harness.draw(None, &quads[..2], &[]);
    let grown = harness.draw(None, &quads, &[]);
    assert_eq!(grown.stats.vertex_bytes, 3 * bytes);
    assert_eq!(grown.red_columns, [0, 3, 6]);
    harness.pipeline.recreate_buffers(&harness.device, 4);
    let replaced = harness.draw(None, &quads, &[]);
    assert_eq!(replaced.stats.vertex_bytes, 3 * bytes);
    assert_eq!(replaced.pixels, grown.pixels);
    let shortened = harness.draw(None, &quads[..1], &[]);
    assert_eq!(shortened.red_columns, [0]);
    assert_eq!(shortened.stats.vertex_bytes, 0);
    let restored = harness.draw(None, &quads, &[]);
    assert_eq!(restored.pixels, grown.pixels);
    assert_eq!(restored.stats.vertex_bytes, 2 * bytes);
}
