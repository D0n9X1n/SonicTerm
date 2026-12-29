//! Renderer surface contracts, sharing one root fixture owner.

use super::super::core_tests::*;
use super::*;

#[test]
fn renderer_resize_has_no_unchecked_wrapper() {
    const SOURCE: &str = crate::core::CORE_SOURCE;
    assert!(!SOURCE.contains("pub fn resize(&mut self, width: u32, height: u32)"));
    let lines = SOURCE.lines().collect::<Vec<_>>();
    assert!(lines.windows(2).any(|pair| {
        pair[0].trim() == "#[must_use]" && pair[1].trim_start().starts_with("pub fn try_resize")
    }));
}

/// Padded dirty damage clears real GPU glyph ink outside a compressed cell row.
#[cfg(target_os = "windows")]
#[test]
fn warp_retained_redraw_clears_overhanging_glyph_ink() {
    const WIDTH: u32 = 2;
    const HEIGHT: u32 = 64;
    const BYTES_PER_ROW: u32 = 256;

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::DX12,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        compatible_surface: None,
        force_fallback_adapter: true,
        apply_limit_buckets: false,
    }))
    .expect("Windows WARP fallback adapter");
    let (device, queue) = pollster::block_on(
        adapter.request_device(&device_descriptor_for(true, wgpu::Features::empty())),
    )
    .expect("WARP device");
    let mut pipeline =
        crate::wezterm_pipeline::WeztermPipeline::new(&device, wgpu::TextureFormat::Bgra8Unorm, 2);
    let mut atlas = GlyphAtlas::new(1, 30);
    let glyph = atlas
        .get_or_insert(sonicterm_types::GlyphKey::new('T', false, false), &mut SolidTallAtlasGlyph)
        .expect("tall glyph inserts");
    let image_upload = crate::atlas_upload::AtlasUpload::new(
        &device,
        &atlas,
        pipeline.image_bind_group_layout(),
        crate::atlas_upload::AtlasBindingKind::Image,
    );
    let mut glyph_upload = crate::atlas_upload::AtlasUpload::new(
        &device,
        &atlas,
        pipeline.glyph_bind_group_layout(),
        crate::atlas_upload::AtlasBindingKind::Glyph,
    );
    glyph_upload.sync(&device, &queue, &mut atlas);
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("retained overhang test target"),
        size: wgpu::Extent3d { width: WIDTH, height: HEIGHT, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("retained overhang readback"),
        size: u64::from(BYTES_PER_ROW) * u64::from(HEIGHT),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let glyphs = [sonicterm_text::GlyphInstance {
        rect: crate::quad::px_to_ndc(0.0, 10.0, 1.0, 30.0, WIDTH as f32, HEIGHT as f32),
        uv: glyph.uv,
        color: [1.0; 4],
        flags: [0.0; 4],
    }];
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("retained overhang initial pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pipeline.draw_frame(
            &device,
            &queue,
            &mut pass,
            image_upload.image_bind_group(),
            glyph_upload.glyph_bind_group(),
            WIDTH as f32,
            HEIGHT as f32,
            SubpixelAaMode::Off,
            None,
            &[],
            &[],
            &[],
            &glyphs,
            &[],
            &[],
        );
    }
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(BYTES_PER_ROW),
                rows_per_image: Some(HEIGHT),
            },
        },
        wgpu::Extent3d { width: WIDTH, height: HEIGHT, depth_or_array_layers: 1 },
    );
    queue.submit([encoder.finish()]);
    let slice = readback.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely()).expect("poll initial WARP readback");
    let bytes = slice.get_mapped_range().expect("mapped initial WARP readback");
    assert_ne!(&bytes[35 * BYTES_PER_ROW as usize..35 * BYTES_PER_ROW as usize + 3], &[0, 0, 0]);
    drop(bytes);
    readback.unmap();

    let damage = dirty_rows_damage_rect_with_ink_pad(
        [0usize],
        sonicterm_render_model::geometry::PixelRect { x: 0, y: 10, w: WIDTH, h: 40 },
        0.0,
        10.0,
        1,
        2.0,
        12.0,
        18.0,
        WIDTH,
        HEIGHT,
    )
    .expect("dirty row produces padded damage");
    let clear = crate::quad::QuadInstance::sharp(
        crate::quad::px_to_ndc(
            damage.x as f32,
            damage.y as f32,
            damage.w as f32,
            damage.h as f32,
            WIDTH as f32,
            HEIGHT as f32,
        ),
        [0.0, 0.0, 0.0, 1.0],
    );
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("retained overhang clear pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_scissor_rect(damage.x as u32, damage.y as u32, damage.w, damage.h);
        pipeline.draw_frame(
            &device,
            &queue,
            &mut pass,
            image_upload.image_bind_group(),
            glyph_upload.glyph_bind_group(),
            WIDTH as f32,
            HEIGHT as f32,
            SubpixelAaMode::Off,
            Some(clear),
            &[],
            &[],
            &[],
            &[],
            &[],
            &[],
        );
    }
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(BYTES_PER_ROW),
                rows_per_image: Some(HEIGHT),
            },
        },
        wgpu::Extent3d { width: WIDTH, height: HEIGHT, depth_or_array_layers: 1 },
    );
    queue.submit([encoder.finish()]);
    let slice = readback.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely()).expect("poll WARP readback");
    let bytes = slice.get_mapped_range().expect("mapped WARP readback");

    assert_eq!(&bytes[35 * BYTES_PER_ROW as usize..35 * BYTES_PER_ROW as usize + 3], &[0, 0, 0]);
}

/// The first retained frame writes background alpha once at every supported opacity.
#[test]
fn retained_first_frame_does_not_blend_a_second_background_reset() {
    let mut fixture = RetainedPixelFixture::new();
    let mut failures = Vec::new();
    for opacity in [0.0, 0.5, 1.0] {
        let background = reset_background(opacity);
        fixture.draw(true, full_surface_rect(4, 2), background, SubpixelAaMode::Off, &[]);
        let actual = fixture.pixels()[0];
        let expected = clear_bgra(background);
        if !pixels_close(actual, expected) {
            failures.push((opacity, actual, expected));
        }
    }
    assert!(failures.is_empty(), "first-frame background mismatch: {failures:?}");
}

// A retained scissor can exclude an entire sibling. Keep the crossing primitive
// even though its origin is outside damage; compare against a full fresh render.
#[test]
fn retained_vertex_work_omits_disjoint_geometry_but_keeps_overhang() {
    let mut fixture = RetainedPixelFixture::sized(32, 8);
    let mut oracle = RetainedPixelFixture::sized(32, 8);
    let full = full_surface_rect(32, 8);
    let damage = PixelRect { x: 16, y: 2, w: 16, h: 4 };
    let red = [1.0, 0.0, 0.0, 1.0];
    let peer = QuadInstance::sharp(px_to_ndc(0.0, 0.0, 8.0, 8.0, 32.0, 8.0), red);
    let crossing = QuadInstance::sharp(px_to_ndc(14.0, 2.0, 6.0, 4.0, 32.0, 8.0), red);
    let mut edit = QuadInstance::sharp(px_to_ndc(22.0, 2.0, 6.0, 4.0, 32.0, 8.0), red);
    let mode = SubpixelAaMode::Off;
    fixture.draw(true, full, wgpu::Color::BLACK, mode, &[peer, crossing, edit]);
    edit.color = [0.0, 1.0, 0.0, 1.0];
    let sink = crate::frame_stats::FrameStatsSink::default();
    {
        let _guard = crate::frame_stats::CollectGuard::enter(Some(&sink));
        fixture.draw(false, damage, wgpu::Color::BLACK, mode, &[peer, crossing, edit]);
    }
    oracle.draw(true, full, wgpu::Color::BLACK, mode, &[peer, crossing, edit]);
    assert_eq!(fixture.pixels(), oracle.pixels());
    let quad_bytes = 4 * std::mem::size_of::<crate::wezterm_pipeline::Vertex>() as u64;
    assert!(sink.snapshot().vertex_bytes <= 3 * quad_bytes, "only reset and intersecting geometry");
    assert_eq!(sink.snapshot().index_bytes, 0, "no growth for a hidden sibling");
}

/// Partial resets erase old ink once, preserve peer pixels, and cannot rely on later redraws to decay.
#[test]
fn retained_partial_resets_replace_pixels_and_remain_idempotent() {
    let mut fixture = RetainedPixelFixture::new();
    let damage = PixelRect { x: 0, y: 0, w: 2, h: 2 };
    let ink = [QuadInstance::sharp(px_to_ndc(0.0, 0.0, 2.0, 2.0, 4.0, 2.0), [1.0, 0.0, 0.0, 1.0])];
    let mut modes = vec![SubpixelAaMode::Off];
    if fixture.dual_source {
        modes.extend([SubpixelAaMode::Rgb, SubpixelAaMode::Bgr]);
    }
    let mut failures = Vec::new();
    for mode in modes {
        for opacity in [0.0, 0.5, 1.0] {
            fixture.draw(true, full_surface_rect(4, 2), wgpu::Color::GREEN, mode, &ink);
            let baseline = fixture.pixels();
            assert_eq!(baseline[0], [0, 0, 255, 255], "old ink must be present");
            let background = reset_background(opacity);
            fixture.draw(false, damage, background, mode, &[]);
            let first = fixture.pixels();
            let idle = fixture.pixels();
            fixture.draw(false, damage, background, mode, &[]);
            let repeated = fixture.pixels();
            let expected = clear_bgra(background);
            if !pixels_close(first[0], expected) || !pixels_close(repeated[0], expected) {
                failures.push((mode, opacity, first[0], repeated[0], expected));
            }
            assert_eq!(first[3], baseline[3], "outside damage must remain untouched");
            assert_eq!(repeated[3], baseline[3]);
            assert_eq!(idle, first, "an idle frame submits no correcting draw");
        }
    }
    println!("replacement_reset=EXERCISED dual_source={}", fixture.dual_source);
    assert!(failures.is_empty(), "retained reset mismatch: {failures:?}");
}

/// A later full invalidation clears once while ordinary translucent content still source-overs.
#[test]
fn retained_full_clear_preserves_content_blending_and_replaces_prior_frame() {
    let mut fixture = RetainedPixelFixture::new();
    let full = full_surface_rect(4, 2);
    fixture.draw(true, full, wgpu::Color::RED, SubpixelAaMode::Off, &[]);
    let background = reset_background(0.5);
    let source = [0.0, 0.25, 0.0, 0.5];
    let content = [QuadInstance::sharp(px_to_ndc(0.0, 0.0, 1.0, 1.0, 4.0, 2.0), source)];

    fixture.draw(false, full, background, SubpixelAaMode::Off, &content);

    let pixels = fixture.pixels();
    assert!(pixels_close(pixels[3], clear_bgra(background)), "full clear must discard prior red");
    let expected = wgpu::Color {
        r: background.r * 0.5,
        g: f64::from(source[1]) + background.g * 0.5,
        b: background.b * 0.5,
        a: 0.5 + background.a * 0.5,
    };
    assert!(
        pixels_close(pixels[0], clear_bgra(expected)),
        "content must retain source-over blending"
    );
}

/// At a window opacity of 0.5, a program background set and then reset over the left pane draws
/// through the production producers (the theme clear the renderer keeps, and the pane fill
/// assembly pushes from the pane's colors) and the production retained draw: the pane shows the
/// program color at the configured opacity on a full frame and on a partial frame, never the 0.75
/// a blend over the theme clear would give, its sibling keeps the theme, and after the reset a full
/// and then a partial frame show the theme clear again.
#[test]
fn a_program_background_set_and_reset_keeps_the_window_opacity_across_partial_frames() {
    use sonicterm_types::{ColorOverrides, DynamicColor};
    const OPACITY: f32 = 0.5;
    let theme = Theme::default();
    let mut fixture = RetainedPixelFixture::new();
    let full = full_surface_rect(4, 2);
    let pane_clip = PixelRect { x: 0, y: 0, w: 2, h: 2 };
    let background =
        crate::color::hex_to_wgpu_with_alpha(theme.colors.background.0.as_str(), OPACITY);
    let mut overrides = ColorOverrides::default();
    overrides.set_dynamic(DynamicColor::Background, Some((200, 100, 50)));
    let set = PaneColors::new(&theme, Some(&overrides));
    let fills: Vec<QuadInstance> =
        pane_fill_quad(set, OPACITY, Some(pane_clip), (4.0, 2.0)).into_iter().collect();
    assert_eq!(fills.len(), 1, "a program background fills its pane");
    let lut = crate::color::srgb_u8_to_linear_lut();
    let fill_bgra = clear_bgra(wgpu::Color {
        r: f64::from(lut[200] * OPACITY),
        g: f64::from(lut[100] * OPACITY),
        b: f64::from(lut[50] * OPACITY),
        a: f64::from(OPACITY),
    });
    fixture.draw_filled(true, full, background, &fills);
    let first = fixture.pixels();
    assert!(pixels_close(first[0], fill_bgra), "full frame: {:?} vs {fill_bgra:?}", first[0]);
    assert_eq!(first[0][3], 128, "the pane keeps the window opacity");
    assert!(pixels_close(first[3], clear_bgra(background)), "the sibling keeps the theme");
    // Partial damage over the pane's top row while the program background stays set.
    let top_row = PixelRect { x: 0, y: 0, w: 4, h: 1 };
    fixture.draw_filled(false, top_row, background, &fills);
    let partial = fixture.pixels();
    for (pixel, expected) in [(0, fill_bgra), (4, fill_bgra), (3, clear_bgra(background))] {
        assert!(pixels_close(partial[pixel], expected), "partial frame, pixel {pixel}");
    }
    assert_eq!(partial[0][3], 128, "a partial frame keeps the window opacity");
    // The reset: the pane's colors no longer carry a background, so assembly pushes no fill; the
    // color change repaints in full, and a later partial frame keeps the theme.
    overrides.set_dynamic(DynamicColor::Background, None);
    let reset = PaneColors::new(&theme, Some(&overrides));
    assert!(pane_fill_quad(reset, OPACITY, Some(pane_clip), (4.0, 2.0)).is_none());
    fixture.draw_filled(true, full, background, &[]);
    assert!(pixels_close(fixture.pixels()[0], clear_bgra(background)), "reset full frame");
    fixture.draw_filled(false, top_row, background, &[]);
    let after = fixture.pixels();
    for pixel in [0, 4] {
        assert!(pixels_close(after[pixel], clear_bgra(background)), "reset partial, {pixel}");
    }
}

/// The production planner's plan for a 4x2 window of 1x1 cells split into pane 7 (left, 2x2) and
/// pane 8 (right, 2x2), with `pane_colors` as the frame key's color identity, after `previous`.
fn opacity_plan(
    pane_colors: u64,
    previous: Option<&crate::frame_plan::FrameKey>,
) -> crate::frame_plan::FramePlan {
    use crate::frame_plan::{FrameFacts, FramePlan, PaneMetadata, WindowIdentity};
    let facts = FrameFacts {
        window: WindowIdentity { width: 4, height: 2, pane_colors, ..Default::default() },
        cell_w: 1.0,
        cell_h: 1.0,
        padding: [0.0; 4],
        vertical_ink_pad: 0.0,
        scrollbar_mode: sonicterm_render_model::boundary::cfg::config::ScrollbarMode::Never,
        degraded: false,
        cpu_retained: true,
        tab_bar_top: None,
        status_band: None,
        scale: 1.0,
        previous_recolor: Default::default(),
        previous_preedit: Default::default(),
    };
    let pane = |id: u64, pane_x: i32| PaneMetadata {
        id,
        revision: 1,
        grid_identity: 1,
        screen_epoch: 0,
        size_generation: 0,
        scrollback_evicted: 0,
        dirty_generation: 0,
        rect: PixelRect { x: pane_x, y: 0, w: 2, h: 2 },
        cols: 2,
        rows: 2,
        scrollback_len: 0,
        viewport_top_abs: None,
        is_active: id == 7,
        is_alt: false,
        scrollbar_alpha: 0.0,
        dirty_rows: Vec::new(),
        row_ink: Vec::new(),
        prior_ink: None,
    };
    FramePlan::build(facts, [pane(7, 0), pane(8, 2)], previous)
}

/// The pane fills production assembly pushes come from one walk over a real `FramePlan`: at a
/// window opacity of 0.5 a pane whose program set a background gets exactly one fill over its
/// planned clip, drawn at the window opacity while its sibling keeps the theme, and a reset of that
/// background changes the frame's color identity, so the planner repaints the whole window and
/// the walk pushes no fill, leaving the theme clear.
#[test]
fn the_planned_pane_fill_walk_follows_a_program_background_set_and_reset() {
    use sonicterm_types::{ColorOverrides, DynamicColor};
    const OPACITY: f32 = 0.5;
    let theme = Theme::default();
    let mut overrides = ColorOverrides::default();
    overrides.set_dynamic(DynamicColor::Background, Some((200, 100, 50)));
    overrides.advance_generation();
    let identity = |overrides: &ColorOverrides| {
        crate::core::pane_colors::pane_colors_identity([(7, Some(overrides)), (8, None)])
    };
    let set_plan = opacity_plan(identity(&overrides), None);
    let mut fills = Vec::new();
    push_planned_pane_fills(
        &mut fills,
        &theme,
        OPACITY,
        set_plan.panes.iter().map(|pane| (pane, (pane.id == 7).then_some(&overrides))),
        (4.0, 2.0),
    );
    let pane_clip = set_plan.panes[0].full_clip;
    let expected =
        pane_fill_quad(PaneColors::new(&theme, Some(&overrides)), OPACITY, pane_clip, (4.0, 2.0));
    assert_eq!(fills.len(), 1, "one fill, for the pane whose program set a background");
    assert_eq!(bytemuck::bytes_of(&fills[0]), bytemuck::bytes_of(&expected.unwrap()));
    let background =
        crate::color::hex_to_wgpu_with_alpha(theme.colors.background.0.as_str(), OPACITY);
    let mut fixture = RetainedPixelFixture::new();
    fixture.draw_filled(true, full_surface_rect(4, 2), background, &fills);
    let drawn = fixture.pixels();
    assert_eq!(drawn[0][3], 128, "the pane keeps the window opacity");
    assert!(pixels_close(drawn[3], clear_bgra(background)), "the sibling keeps the theme");
    // The same identity again plans no repaint, so only the reset below can cause one.
    assert_eq!(opacity_plan(identity(&overrides), Some(&set_plan.key)).mode, RenderMode::Noop);
    overrides.set_dynamic(DynamicColor::Background, None);
    overrides.advance_generation();
    let reset_plan = opacity_plan(identity(&overrides), Some(&set_plan.key));
    assert_ne!(reset_plan.key, set_plan.key, "the reset changes the frame's identity");
    assert_eq!(reset_plan.mode, RenderMode::Full, "a color reset repaints the whole window");
    let mut reset_fills = Vec::new();
    push_planned_pane_fills(
        &mut reset_fills,
        &theme,
        OPACITY,
        reset_plan.panes.iter().map(|pane| (pane, (pane.id == 7).then_some(&overrides))),
        (4.0, 2.0),
    );
    assert!(reset_fills.is_empty(), "a reset background pushes no fill");
    fixture.draw_filled(true, full_surface_rect(4, 2), background, &reset_fills);
    assert!(pixels_close(fixture.pixels()[0], clear_bgra(background)), "the theme clear returns");
}

/// One retained selection frame of a 4x3 grid of 10x20 cells: every row holds a striped two-cell
/// glyph with a bearing (a ligature) on cells 0-1 and text glyphs on cells 2 and 3, and `selection`
/// carries a program selection background and foreground. Only the `emitted` rows' glyphs are
/// drawn, as a partial plan emits only its damaged rows; the selected-glyph recolor reads those
/// rows, the pane's own.
fn retained_selection_frame(
    theme: &Theme,
    atlas: &mut GlyphAtlas,
    selection: &Selection,
    emitted: impl IntoIterator<Item = u16>,
) -> (Vec<QuadInstance>, Vec<GlyphInstance>) {
    use sonicterm_types::{ColorOverrides, DynamicColor, GlyphKey};
    let (surface_w, surface_h) = (40.0, 60.0);
    let mut tile = |key: char, width: u32, striped: bool| {
        atlas
            .get_or_insert_lazy_without_eviction(
                GlyphKey::new(key, false, false),
                width,
                20,
                || sonicterm_text::glyph_atlas::RasterTile {
                    width,
                    height: 20,
                    offset_x: 0,
                    offset_y: 0,
                    advance: width as f32,
                    coverage: (0..20 * width)
                        .map(
                            |index| {
                                if striped && (index % width).is_multiple_of(3) {
                                    0
                                } else {
                                    255
                                }
                            },
                        )
                        .collect(),
                    is_color: false,
                    is_subpixel: false,
                },
            )
            .expect("selection tile")
    };
    let (ligature, text) = (tile('L', 18, true), tile('M', 10, false));
    let foreground =
        crate::color::hex_to_premultiplied_rgba(theme.colors.foreground.0.as_str(), 1.0);
    let (mut glyphs, mut rows) = (Vec::new(), Vec::new());
    for row in emitted {
        let top = f32::from(row) * 20.0;
        let start = glyphs.len();
        for (left, width, info) in [(1.0, 18.0, ligature), (20.0, 10.0, text), (30.0, 10.0, text)] {
            glyphs.push(GlyphInstance {
                rect: px_to_ndc(left, top, width, 20.0, surface_w, surface_h),
                uv: info.uv,
                color: foreground,
                flags: [0.0; 4],
            });
        }
        rows.push(RowGlyphSpan::new(&glyphs, start..glyphs.len(), surface_w, surface_h));
    }
    let mut overrides = ColorOverrides::default();
    overrides.set_dynamic(DynamicColor::SelectionBackground, Some((200, 0, 0)));
    overrides.set_dynamic(DynamicColor::SelectionForeground, Some((0, 200, 0)));
    let colors = PaneColors::new(theme, Some(&overrides));
    let geometry = SelectionGeometry {
        view_top_abs: 0,
        grid_size: (3, 4),
        origin: (0.0, 0.0),
        cell_size: (10.0, 20.0),
        clip: (0.0, 0.0, 40.0, 60.0),
        surface: (surface_w, surface_h),
    };
    let theme_highlight =
        crate::color::hex_to_premultiplied_rgba(theme.colors.selection_bg.0.as_str(), 0.5);
    let mut quads = Vec::new();
    push_selection_quads(
        &mut quads,
        selection,
        &geometry,
        &[],
        colors.selection_rgba(theme_highlight),
    );
    let selected = colors.selection_foreground_rgba().expect("the program set one");
    let pane = 0..rows.len();
    recolor_selected_glyphs(&mut glyphs, &mut rows, pane, selection, &geometry, &[], selected);
    (quads, glyphs)
}

/// The production planner's plan for the retained selection fixture's 4x3 pane of 10x20 cells
/// with `selection`, after `previous` presented.
fn selection_plan(
    selection: &Selection,
    previous: Option<&crate::frame_plan::FrameKey>,
) -> crate::frame_plan::FramePlan {
    use crate::frame_plan::{FrameFacts, FramePlan, PaneMetadata, WindowIdentity};
    let facts = FrameFacts {
        window: WindowIdentity {
            width: 40,
            height: 60,
            selection: Some(*selection),
            ..Default::default()
        },
        cell_w: 10.0,
        cell_h: 20.0,
        padding: [0.0; 4],
        vertical_ink_pad: 0.0,
        scrollbar_mode: sonicterm_render_model::boundary::cfg::config::ScrollbarMode::Never,
        degraded: false,
        cpu_retained: true,
        tab_bar_top: None,
        status_band: None,
        scale: 1.0,
        previous_recolor: Default::default(),
        previous_preedit: Default::default(),
    };
    let pane = PaneMetadata {
        id: 7,
        revision: 1,
        grid_identity: 1,
        screen_epoch: 0,
        size_generation: 0,
        scrollback_evicted: 0,
        dirty_generation: 0,
        rect: PixelRect { x: 0, y: 0, w: 40, h: 60 },
        cols: 4,
        rows: 3,
        scrollback_len: 0,
        viewport_top_abs: None,
        is_active: true,
        is_alt: false,
        scrollbar_alpha: 0.0,
        dirty_rows: Vec::new(),
        row_ink: Vec::new(),
        prior_ink: None,
    };
    FramePlan::build(facts, [pane], previous)
}

/// A selection that moves after a full frame is repainted by the frame the production planner
/// plans for the move, and that frame's retained pixels equal a full repaint of the new state: the
/// planner's damage and emitted rows (not hand-picked ones) restore the row the selection left to
/// its own glyph color, the ligature its new range cuts keeps its unselected cell's color, and the
/// untouched row is retained. A planner that skipped the row the selection left would leave it
/// green and fail the comparison.
#[test]
fn a_moved_selection_restores_the_glyph_colors_of_rows_it_left() {
    let theme = Theme::default();
    let mut atlas = GlyphAtlas::new(64, 64);
    let mut fixture = RetainedPixelFixture::sized(40, 60);
    let background = crate::color::hex_to_wgpu_with_alpha(theme.colors.background.0.as_str(), 1.0);
    let full = full_surface_rect(40, 60);
    let mut first = Selection::new(0, 0);
    first.extend(0, 3);
    let presented = selection_plan(&first, None);
    let (quads, glyphs) = retained_selection_frame(&theme, &mut atlas, &first, 0..3);
    fixture.upload_glyphs(&mut atlas);
    fixture.draw_glyphs(true, full, background, &quads, &glyphs);
    let selected_green = fixture.pixels()[10 * 40 + 25];
    assert!(
        pixels_close(selected_green, [0, 200, 0, 255]),
        "row 0 drew selected: {selected_green:?}"
    );
    // The selection moves to cells 1-2 of row 1; the planner decides what repaints.
    let mut moved = Selection::new(1, 1);
    moved.extend(1, 2);
    let plan = selection_plan(&moved, Some(&presented.key));
    assert_ne!(plan.damage, full, "the move plans a partial repaint, not the whole surface");
    let emitted: Vec<u16> = plan.panes[0]
        .emit_rows
        .iter()
        .enumerate()
        .filter(|(_, emit)| **emit)
        .map(|(row, _)| row as u16)
        .collect();
    let (quads, glyphs) = retained_selection_frame(&theme, &mut atlas, &moved, emitted);
    fixture.draw_glyphs(false, plan.damage, background, &quads, &glyphs);
    let narrow = fixture.pixels();
    let (quads, glyphs) = retained_selection_frame(&theme, &mut atlas, &moved, 0..3);
    fixture.draw_glyphs(true, full, background, &quads, &glyphs);
    let repainted = fixture.pixels();
    let differing: Vec<usize> =
        (0..narrow.len()).filter(|&pixel| !pixels_close(narrow[pixel], repainted[pixel])).collect();
    assert!(differing.is_empty(), "the planned frame differs at pixels {differing:?}");
    let foreground =
        clear_bgra(crate::color::hex_to_wgpu_with_alpha(theme.colors.foreground.0.as_str(), 1.0));
    // Row 0 (left) and row 1's ligature half in its unselected cell 0 keep the foreground.
    for pixel in [10 * 40 + 25, 30 * 40 + 5] {
        assert!(pixels_close(narrow[pixel], foreground), "pixel {pixel}: {:?}", narrow[pixel]);
    }
    assert!(pixels_close(narrow[30 * 40 + 14], [0, 200, 0, 255]), "the selected half turns green");
}

#[test]
fn surface_size_budget_accepts_8k_and_minimized_windows() {
    let eight_k =
        validated_surface_size(7680, 4320, MAX_SURFACE_DIMENSION).expect("8K must fit the budget");
    assert_eq!((eight_k.width, eight_k.height), (7680, 4320));
    assert_eq!(eight_k.bytes, 7680 * 4320 * 4);
    let dci_eight_k = validated_surface_size(8192, 4320, MAX_SURFACE_DIMENSION)
        .expect("DCI 8K must fit the budget");
    assert_eq!((dci_eight_k.width, dci_eight_k.height), (8192, 4320));

    let minimized =
        validated_surface_size(0, 0, MAX_SURFACE_DIMENSION).expect("zero clamps to one pixel");
    assert_eq!((minimized.width, minimized.height, minimized.bytes), (1, 1, 4));
}

#[test]
fn surface_size_budget_rejects_multi_gibabyte_frames() {
    assert!(validated_surface_size(8192, 8192, MAX_SURFACE_DIMENSION).is_none());
    assert!(validated_surface_size(u32::MAX, u32::MAX, MAX_SURFACE_DIMENSION).is_none());
    assert!(validated_surface_size(MAX_SURFACE_DIMENSION + 1, 1, MAX_SURFACE_DIMENSION).is_none());
}

#[test]
fn frame_texture_extent_is_one_pixel_under_the_windows_software_presenter() {
    // GDI presents from the CPU frame and never samples the wgpu frame texture, so it holds 1x1; the GPU
    // presenter needs the surface size, never zero.
    assert_eq!(frame_texture_extent(true, 1920, 1080), (1, 1));
    assert_eq!(frame_texture_extent(false, 1920, 1080), (1920, 1080));
    assert_eq!(frame_texture_extent(false, 0, 0), (1, 1));
    assert_eq!(frame_texture_payload_bytes((1, 1)), 4);
    assert_eq!(frame_texture_payload_bytes((1920, 1080)), 1920 * 1080 * 4);
}

#[test]
fn every_frame_texture_comes_from_build_frame_texture() {
    // Construction, resize, recovery prepare and the degrade switch all size the texture through one
    // helper, so none of them can allocate the surface size under GDI. Windows CI checks sources out
    // with CRLF line ends, so the scan runs on a CRLF copy too.
    let lf = [
        crate::core::CORE_SOURCE,
        include_str!("rebind.rs"),
        include_str!("present.rs"),
        include_str!("atlas_lifecycle.rs"),
    ]
    .map(|source| source.replace("\r\n", "\n"));
    let crlf = lf.clone().map(|source| source.replace('\n', "\r\n"));
    for [core, rebind, present, atlas_lifecycle] in [&lf, &crlf] {
        check_frame_texture_inventory(core, rebind, present, atlas_lifecycle);
    }
}

/// A resize to the configured size is `Unchanged`, a new valid size `Changed`, and an
/// unrepresentable one `Rejected`; a zero size clamps to one pixel before it is compared.
#[test]
fn resize_outcome_distinguishes_changed_unchanged_and_rejected() {
    let max = MAX_SURFACE_DIMENSION;
    let same = validated_surface_size(800, 600, max);
    assert_eq!(classify_resize((800, 600), same.as_ref()), ResizeOutcome::Unchanged);
    let wider = validated_surface_size(801, 600, max);
    assert_eq!(classify_resize((800, 600), wider.as_ref()), ResizeOutcome::Changed);
    let unsafe_size = validated_surface_size(u32::MAX, u32::MAX, max);
    assert_eq!(classify_resize((800, 600), unsafe_size.as_ref()), ResizeOutcome::Rejected);
    let zero = validated_surface_size(0, 0, max);
    assert_eq!(classify_resize((1, 1), zero.as_ref()), ResizeOutcome::Unchanged);
}

/// `try_resize_outcome` returns `Unchanged` through `classify_resize` before it reconfigures the
/// surface or clears the retained key, and reports `Changed` only after the new size is applied.
#[test]
fn try_resize_outcome_returns_unchanged_before_any_reconfiguration() {
    let core = crate::core::CORE_SOURCE.replace("\r\n", "\n");
    let body = core.split("pub fn try_resize_outcome(").nth(1).expect("the resize body");
    let body = &body[..body.find("\n    }\n").expect("the body ends")];
    let unchanged =
        body.find("return ResizeOutcome::Unchanged;").expect("an unchanged early return");
    assert!(body[..unchanged].contains("classify_resize("), "{body}");
    let configure = body.find("self.configure_surface(").expect("the surface is configured");
    let key = body.find("self.last_frame_key = None;").expect("the retained key is cleared");
    assert!(unchanged < configure && unchanged < key, "{body}");
    assert!(body.trim_end().ends_with("ResizeOutcome::Changed"), "{body}");
}
