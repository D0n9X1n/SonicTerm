use super::*;

/// Render one synthetic atlas glyph through either standard or dual-source presentation.
#[cfg(target_os = "windows")]
pub(super) fn render_warp_glyph(
    coverage: [u8; 4],
    is_subpixel: bool,
    mode: SubpixelAaMode,
    foreground: [f32; 4],
    background: wgpu::Color,
) -> Option<[u8; 4]> {
    const BYTES_PER_ROW: u32 = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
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
    .ok()?;
    let optional = crate::core::selected_optional_device_features(adapter.features(), true);
    if mode != SubpixelAaMode::Off && !optional.contains(wgpu::Features::DUAL_SOURCE_BLENDING) {
        return None;
    }
    let (device, queue) = pollster::block_on(
        adapter.request_device(&crate::core::device_descriptor_for(true, optional)),
    )
    .ok()?;
    let mut pipeline = WeztermPipeline::new(&device, wgpu::TextureFormat::Bgra8UnormSrgb, 1);
    let mut atlas = sonicterm_text::glyph_atlas::GlyphAtlas::new(1, 1);
    let info = atlas.get_or_insert(
        sonicterm_types::GlyphKey::new('L', false, false),
        &mut CapabilityGlyph {
            tile: sonicterm_text::glyph_atlas::RasterTile {
                width: 1,
                height: 1,
                offset_x: 0,
                offset_y: 0,
                advance: 1.0,
                coverage: coverage.to_vec(),
                is_color: false,
                is_subpixel,
            },
        },
    )?;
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
        label: Some("LCD capability target"),
        size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("LCD capability readback"),
        size: u64::from(BYTES_PER_ROW),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let glyph = GlyphInstance {
        rect: crate::quad::px_to_ndc(0.0, 0.0, 1.0, 1.0, 1.0, 1.0),
        uv: info.uv,
        color: foreground,
        flags: [0.0, f32::from(is_subpixel), 0.0, 0.0],
    };
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("LCD capability pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(background),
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
            1.0,
            1.0,
            mode,
            None,
            &[],
            &[],
            &[],
            &[glyph],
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
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
    );
    queue.submit([encoder.finish()]);
    let slice = readback.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
    let mapped = slice.get_mapped_range().ok()?;
    let pixel = [mapped[0], mapped[1], mapped[2], mapped[3]];
    drop(mapped);
    readback.unmap();
    Some(pixel)
}

/// Render one synthetic atlas glyph through the Windows software presenter.
#[cfg(target_os = "windows")]
pub(super) fn render_software_glyph(
    coverage: [u8; 4],
    is_subpixel: bool,
    mode: SubpixelAaMode,
    foreground: [f32; 4],
    background: [f32; 4],
) -> [u8; 4] {
    let mut atlas = sonicterm_text::glyph_atlas::GlyphAtlas::new(1, 1);
    let info = atlas
        .get_or_insert(
            sonicterm_types::GlyphKey::new('L', false, false),
            &mut CapabilityGlyph {
                tile: sonicterm_text::glyph_atlas::RasterTile {
                    width: 1,
                    height: 1,
                    offset_x: 0,
                    offset_y: 0,
                    advance: 1.0,
                    coverage: coverage.to_vec(),
                    is_color: false,
                    is_subpixel,
                },
            },
        )
        .expect("software capability glyph");
    let glyph = GlyphInstance {
        rect: crate::quad::px_to_ndc(0.0, 0.0, 1.0, 1.0, 1.0, 1.0),
        uv: info.uv,
        color: foreground,
        flags: [0.0, f32::from(is_subpixel), 0.0, 0.0],
    };
    let mut frame = crate::software_frame::SoftwareFrame::new(1, 1, background)
        .expect("software capability frame");
    frame.draw_layers_with_subpixel_aa(&atlas, &atlas, mode, &[], &[], &[glyph], &[], &[]);
    frame.pixel_bgra_at(0, 0).expect("software capability pixel")
}

#[cfg(target_os = "windows")]
pub(super) struct CapabilityGlyph {
    tile: sonicterm_text::glyph_atlas::RasterTile,
}

#[cfg(target_os = "windows")]
impl sonicterm_text::glyph_atlas::Rasterizer for CapabilityGlyph {
    fn rasterize(
        &mut self,
        _key: sonicterm_types::GlyphKey,
    ) -> Option<sonicterm_text::glyph_atlas::RasterTile> {
        Some(self.tile.clone())
    }
}

/// WARP exercises RGB/BGR dual-source blending when advertised or proves grayscale fallback.
#[cfg(target_os = "windows")]
#[test]
pub(super) fn warp_subpixel_capability_is_explicit_and_ordinary_output_is_stable() {
    let foreground = [1.0, 1.0, 1.0, 1.0];
    let black = wgpu::Color::BLACK;
    let grayscale =
        render_warp_glyph([0, 128, 255, 255], true, SubpixelAaMode::Off, foreground, black)
            .expect("WARP grayscale baseline");
    let rgb = render_warp_glyph([0, 128, 255, 255], true, SubpixelAaMode::Rgb, foreground, black);
    let Some(rgb) = rgb else {
        assert_eq!(grayscale, [255, 255, 255, 255]);
        println!("capability=HOST_INCAPABLE fallback=grayscale");
        return;
    };
    let bgr = render_warp_glyph([0, 128, 255, 255], true, SubpixelAaMode::Bgr, foreground, black)
        .expect("BGR uses the same dual-source capability");
    let ordinary_standard =
        render_warp_glyph([128; 4], false, SubpixelAaMode::Off, foreground, black)
            .expect("ordinary standard output");
    let ordinary_dual = render_warp_glyph([128; 4], false, SubpixelAaMode::Rgb, foreground, black)
        .expect("ordinary dual-source output");
    let colored_background = crate::color::hex_to_wgpu("#204080");
    let translucent_foreground = crate::color::hex_to_premultiplied_rgba("#e0a040", 0.5);
    let translucent = render_warp_glyph(
        [0, 128, 255, 255],
        true,
        SubpixelAaMode::Rgb,
        translucent_foreground,
        colored_background,
    )
    .expect("translucent LCD output");

    assert_eq!(rgb, [0, 188, 255, 255]);
    assert_eq!(bgr, [255, 188, 0, 255]);
    assert_eq!(translucent, [128, 100, 166, 255]);
    assert_eq!(ordinary_dual, ordinary_standard);

    let black_linear = [0.0, 0.0, 0.0, 1.0];
    assert_eq!(
        render_software_glyph(
            [0, 128, 255, 255],
            true,
            SubpixelAaMode::Off,
            foreground,
            black_linear,
        ),
        grayscale,
    );
    assert_eq!(
        render_software_glyph(
            [0, 128, 255, 255],
            true,
            SubpixelAaMode::Rgb,
            foreground,
            black_linear,
        ),
        rgb,
    );
    assert_eq!(
        render_software_glyph(
            [0, 128, 255, 255],
            true,
            SubpixelAaMode::Bgr,
            foreground,
            black_linear,
        ),
        bgr,
    );
    assert_eq!(
        render_software_glyph(
            [0, 128, 255, 255],
            true,
            SubpixelAaMode::Rgb,
            translucent_foreground,
            [
                colored_background.r as f32,
                colored_background.g as f32,
                colored_background.b as f32,
                colored_background.a as f32,
            ],
        ),
        translucent,
    );
    println!("capability=EXERCISED rgb={rgb:?} bgr={bgr:?} translucent={translucent:?}");
}

/// Reconstruct the same padded local geometry used by curly-underline line segments.
#[cfg(target_os = "windows")]
pub(super) fn line_segment(
    surface: [f32; 2],
    start: [f32; 2],
    end: [f32; 2],
    thickness: f32,
    color: [f32; 4],
) -> QuadInstance {
    let pad = thickness * 0.5 + 1.0;
    let x0 = start[0].min(end[0]) - pad;
    let y0 = start[1].min(end[1]) - pad;
    let x1 = start[0].max(end[0]) + pad;
    let y1 = start[1].max(end[1]) + pad;
    let size = [(x1 - x0).max(1.0), (y1 - y0).max(1.0)];
    let center = [x0 + size[0] * 0.5, y0 + size[1] * 0.5];
    QuadInstance::line(
        crate::quad::px_to_ndc(x0, y0, size[0], size[1], surface[0], surface[1]),
        color,
        size,
        [start[0] - center[0], start[1] - center[1]],
        [end[0] - center[0], end[1] - center[1]],
        thickness,
    )
}

/// GPU and software presentation must agree for horizontal, diagonal, and alternating segments.
#[cfg(target_os = "windows")]
#[test]
pub(super) fn warp_line_colors_match_software_across_segment_shapes() {
    const WIDTH: u32 = 32;
    const HEIGHT: u32 = 20;
    const BYTES_PER_ROW: u32 = 256;
    let surface = [WIDTH as f32, HEIGHT as f32];
    let cyan = [0.0, 1.0, 1.0, 1.0];
    let magenta = [1.0, 0.0, 1.0, 1.0];
    let orange = [1.0, 0.215_860_5, 0.0, 1.0];
    let base_control = QuadInstance::sharp(
        crate::quad::px_to_ndc(28.0, 0.0, 4.0, 4.0, surface[0], surface[1]),
        [0.0, 1.0, 0.0, 1.0],
    );
    let overlay_control = QuadInstance::sharp(
        crate::quad::px_to_ndc(28.0, 6.0, 4.0, 4.0, surface[0], surface[1]),
        [1.0, 1.0, 0.0, 1.0],
    );
    let lines = [
        line_segment(surface, [2.0, 3.0], [10.0, 3.0], 4.0, cyan),
        line_segment(surface, [2.0, 9.0], [8.0, 15.0], 4.0, magenta),
        line_segment(surface, [14.0, 16.0], [20.0, 10.0], 4.0, orange),
        line_segment(surface, [20.0, 10.0], [26.0, 16.0], 4.0, orange),
    ];
    let base_quads = [base_control, lines[0]];
    let overlay_quads = [lines[1], lines[2], lines[3], overlay_control];
    let samples = [
        ([30_u32, 2_u32], [0, 255, 0, 255]),
        ([30, 8], [0, 255, 255, 255]),
        ([6, 3], [255, 255, 0, 255]),
        ([4, 11], [255, 0, 255, 255]),
        ([17, 12], [0, 128, 255, 255]),
        ([23, 13], [0, 128, 255, 255]),
        ([2, 17], [0, 0, 0, 255]),
    ];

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
        adapter.request_device(&crate::core::device_descriptor_for(true, wgpu::Features::empty())),
    )
    .expect("WARP device");
    let mut pipeline = WeztermPipeline::new(&device, wgpu::TextureFormat::Bgra8UnormSrgb, 4);
    let atlas = sonicterm_text::glyph_atlas::GlyphAtlas::new(1, 1);
    let image_upload = crate::atlas_upload::AtlasUpload::new(
        &device,
        &atlas,
        pipeline.image_bind_group_layout(),
        crate::atlas_upload::AtlasBindingKind::Image,
    );
    let glyph_upload = crate::atlas_upload::AtlasUpload::new(
        &device,
        &atlas,
        pipeline.glyph_bind_group_layout(),
        crate::atlas_upload::AtlasBindingKind::Glyph,
    );
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("line color parity target"),
        size: wgpu::Extent3d { width: WIDTH, height: HEIGHT, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("line color parity readback"),
        size: u64::from(BYTES_PER_ROW) * u64::from(HEIGHT),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("line color parity pass"),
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
            surface[0],
            surface[1],
            SubpixelAaMode::Off,
            None,
            &[],
            &base_quads,
            &[],
            &[],
            &overlay_quads,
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
    device.poll(wgpu::PollType::wait_indefinitely()).expect("poll WARP line readback");
    let bytes = slice.get_mapped_range().expect("mapped WARP line readback");

    let mut software =
        crate::software_frame::SoftwareFrame::new(WIDTH, HEIGHT, [0.0, 0.0, 0.0, 1.0])
            .expect("valid software frame");
    software.draw_layers(&atlas, &atlas, &base_quads, &[], &[], &overlay_quads, &[]);

    for (point, expected) in samples {
        let offset = point[1] as usize * BYTES_PER_ROW as usize + point[0] as usize * 4;
        let gpu = [bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3]];
        let cpu = software.pixel_bgra_at(point[0], point[1]).expect("software sample pixel");
        for channel in 0..4 {
            assert!(
                gpu[channel].abs_diff(cpu[channel]) <= 2,
                "sample {point:?} channel {channel} differs: GPU {gpu:?}, software {cpu:?}"
            );
            assert!(
                cpu[channel].abs_diff(expected[channel]) <= 2,
                "sample {point:?} channel {channel} has unexpected color {cpu:?}"
            );
        }
    }
}

/// WARP and software encode every named translucent quad producer identically.
#[cfg(target_os = "windows")]
#[test]
pub(super) fn warp_named_quad_producers_match_software_linear_blend() {
    const WIDTH: u32 = 32;
    const HEIGHT: u32 = 12;
    const BYTES_PER_ROW: u32 = 256;
    let surface = [WIDTH as f32, HEIGHT as f32];
    let background = crate::color::hex_to_premultiplied_rgba("#123456", 1.0);
    let opaque = crate::color::hex_to_premultiplied_rgba("#e04020", 1.0);
    let selection = crate::color::hex_to_premultiplied_rgba("#e04020", 0.5);
    let quads = [
        QuadInstance::sharp(
            crate::quad::px_to_ndc(0.0, 0.0, 4.0, 4.0, surface[0], surface[1]),
            selection,
        ),
        QuadInstance::rounded(
            crate::quad::px_to_ndc(5.0, 0.0, 6.0, 6.0, surface[0], surface[1]),
            selection,
            [6.0, 6.0],
            2.0,
        ),
        line_segment(surface, [4.0, 9.0], [12.0, 9.0], 4.0, selection),
        QuadInstance::sharp(
            crate::quad::px_to_ndc(13.0, 0.0, 3.0, 4.0, surface[0], surface[1]),
            crate::color::hex_to_premultiplied_rgba("#e04020", 0.9),
        ),
        QuadInstance::sharp(
            crate::quad::px_to_ndc(17.0, 0.0, 3.0, 4.0, surface[0], surface[1]),
            crate::quad::with_premultiplied_alpha(opaque, 0.55),
        ),
        QuadInstance::sharp(
            crate::quad::px_to_ndc(21.0, 0.0, 3.0, 4.0, surface[0], surface[1]),
            crate::quad::with_premultiplied_alpha(opaque, 0.18),
        ),
        QuadInstance::sharp(
            crate::quad::px_to_ndc(25.0, 0.0, 3.0, 4.0, surface[0], surface[1]),
            crate::quad::with_premultiplied_alpha(opaque, 0.5),
        ),
    ];
    let samples = [
        ("selection sharp", [1_u32, 1_u32], [66, 58, 165, 255]),
        ("selection rounded", [8, 3], [66, 58, 165, 255]),
        ("selection line", [8, 9], [66, 58, 165, 255]),
        ("URL hover", [14, 1], [41, 63, 214, 255]),
        ("tofu", [18, 1], [63, 59, 172, 255]),
        ("tab dimming", [22, 1], [79, 54, 104, 255]),
        ("drag-chip body", [26, 1], [66, 58, 165, 255]),
    ];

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
        adapter.request_device(&crate::core::device_descriptor_for(true, wgpu::Features::empty())),
    )
    .expect("WARP device");
    let mut pipeline = WeztermPipeline::new(&device, wgpu::TextureFormat::Bgra8UnormSrgb, 1);
    let atlas = sonicterm_text::glyph_atlas::GlyphAtlas::new(1, 1);
    let image_upload = crate::atlas_upload::AtlasUpload::new(
        &device,
        &atlas,
        pipeline.image_bind_group_layout(),
        crate::atlas_upload::AtlasBindingKind::Image,
    );
    let glyph_upload = crate::atlas_upload::AtlasUpload::new(
        &device,
        &atlas,
        pipeline.glyph_bind_group_layout(),
        crate::atlas_upload::AtlasBindingKind::Glyph,
    );
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("named quad producer parity target"),
        size: wgpu::Extent3d { width: WIDTH, height: HEIGHT, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("named quad producer parity readback"),
        size: u64::from(BYTES_PER_ROW) * u64::from(HEIGHT),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("named quad producer parity pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: f64::from(background[0]),
                        g: f64::from(background[1]),
                        b: f64::from(background[2]),
                        a: f64::from(background[3]),
                    }),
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
            surface[0],
            surface[1],
            SubpixelAaMode::Off,
            None,
            &[],
            &quads,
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
    device.poll(wgpu::PollType::wait_indefinitely()).expect("poll named-producer WARP readback");
    let bytes = slice.get_mapped_range().expect("mapped named-producer WARP readback");
    let mut software = crate::software_frame::SoftwareFrame::new(
        WIDTH,
        HEIGHT,
        [background[0], background[1], background[2], background[3]],
    )
    .expect("valid software frame");
    software.draw_layers(&atlas, &atlas, &quads, &[], &[], &[], &[]);

    for (name, point, expected) in samples {
        let offset = point[1] as usize * BYTES_PER_ROW as usize + point[0] as usize * 4;
        let gpu = [bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3]];
        let cpu = software.pixel_bgra_at(point[0], point[1]).expect("software sample pixel");
        assert_eq!(cpu, expected, "{name}");
        for channel in 0..4 {
            assert!(
                gpu[channel].abs_diff(cpu[channel]) <= 1,
                "{name} channel {channel} differs: GPU {gpu:?}, software {cpu:?}"
            );
        }
    }
}

/// The process's shared headless device and queue on the host's default adapter (WARP on Windows).
pub(super) fn headless_device_and_queue() -> (wgpu::Device, wgpu::Queue) {
    crate::lib_tests::shared_headless_device()
}

pub(super) fn uniform_test_device() -> wgpu::Device {
    headless_device_and_queue().0
}

/// Width of the frame-harness target in pixels; one quad covers one column.
pub(super) const HARNESS_WIDTH: u32 = 8;
/// Height of the frame-harness target in pixels.
pub(super) const HARNESS_HEIGHT: u32 = 2;
/// Padded readback row stride for the harness target.
pub(super) const HARNESS_STRIDE: u32 = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
/// Opaque red in linear space, drawn by every harness quad.
pub(super) const HARNESS_RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

/// One pipeline on a headless device, drawing solid quads into a small cleared target.
pub(super) struct FrameHarness {
    errors: &'static crate::device_errors::DeviceErrorState,
    pub(super) device: wgpu::Device,
    queue: wgpu::Queue,
    pub(super) pipeline: WeztermPipeline,
    image_upload: crate::atlas_upload::AtlasUpload,
    glyph_upload: crate::atlas_upload::AtlasUpload,
}

/// Readback and buffer writes for one draw. Padding is not part of the BGRA pixels.
pub(super) struct HarnessFrame {
    /// Lease offsets in vertices before submission; None is the ordered prefix path.
    pub(super) upload_offsets: Vec<Option<u64>>,
    pub(super) red_columns: Vec<u32>,
    pub(super) pixels: Vec<u8>,
    pub(super) uniform_writes: (usize, usize),
    pub(super) stats: crate::frame_stats::FrameStats,
}

impl FrameHarness {
    /// Build a harness whose pipeline starts with room for `initial_quads` quads.
    pub(super) fn new(initial_quads: u64) -> Self {
        // All harnesses use the same plain device. Install its loss gate once without replacing
        // the test device's fail-fast uncaptured error handler with a logging handler.
        use std::sync::{Arc, OnceLock};
        static ERRORS: OnceLock<Arc<crate::device_errors::DeviceErrorState>> = OnceLock::new();
        let (device, queue) = headless_device_and_queue();
        let errors = ERRORS.get_or_init(|| {
            let state = Arc::new(crate::device_errors::DeviceErrorState::new());
            let lost = Arc::clone(&state);
            device.set_device_lost_callback(move |reason, message| {
                lost.record_lost(reason, &message)
            });
            state
        });
        let _scope = errors.enter_gpu_work("harness.init").expect("usable test device");
        let pipeline =
            WeztermPipeline::new(&device, wgpu::TextureFormat::Bgra8Unorm, initial_quads);
        let atlas = sonicterm_text::glyph_atlas::GlyphAtlas::new(1, 1);
        let image_upload = crate::atlas_upload::AtlasUpload::new(
            &device,
            &atlas,
            pipeline.image_bind_group_layout(),
            crate::atlas_upload::AtlasBindingKind::Image,
        );
        let glyph_upload = crate::atlas_upload::AtlasUpload::new(
            &device,
            &atlas,
            pipeline.glyph_bind_group_layout(),
            crate::atlas_upload::AtlasBindingKind::Glyph,
        );
        Self { errors, device, queue, pipeline, image_upload, glyph_upload }
    }

    /// Draw one frame on a black target under a counting scope and read it back.
    pub(super) fn draw(
        &mut self,
        reset: Option<QuadInstance>,
        quads: &[QuadInstance],
        overlay_quads: &[QuadInstance],
    ) -> HarnessFrame {
        self.draw_sized([HARNESS_WIDTH, HARNESS_HEIGHT], reset, quads, overlay_quads)
    }

    /// Resize the target and projection together while keeping the same pipeline and bindings.
    pub(super) fn draw_sized(
        &mut self,
        size: [u32; 2],
        reset: Option<QuadInstance>,
        quads: &[QuadInstance],
        overlay_quads: &[QuadInstance],
    ) -> HarnessFrame {
        let sink = crate::frame_stats::FrameStatsSink::default();
        let counting = crate::frame_stats::CollectGuard::enter(Some(&sink));
        let mut frame = self.submit_draws(size, reset, &[quads], overlay_quads);
        drop(counting);
        frame.stats = sink.snapshot();
        frame
    }

    /// Leave the caller's collection scope untouched, including when there is no scope at all.
    pub(super) fn draw_in_scope(&mut self, batches: &[&[QuadInstance]]) -> HarnessFrame {
        self.submit_draws([HARNESS_WIDTH, HARNESS_HEIGHT], None, batches, &[])
    }

    fn submit_draws(
        &mut self,
        [width, height]: [u32; 2],
        reset: Option<QuadInstance>,
        batches: &[&[QuadInstance]],
        overlay_quads: &[QuadInstance],
    ) -> HarnessFrame {
        let _scope = self.errors.enter_gpu_work("harness.draw").expect("usable test device");
        // The fixed readback stride limits each fixture row to one alignment unit.
        assert!(width <= HARNESS_STRIDE / 4, "one aligned row must hold the target width");
        let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
        let target = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("frame harness target"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bgra8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("frame harness readback"),
            size: u64::from(HARNESS_STRIDE) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let mut leases = Vec::new();
        let mut upload_offsets = Vec::new();
        for (index, &quads) in batches.iter().enumerate() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("frame harness pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: if index == 0 {
                            wgpu::LoadOp::Clear(wgpu::Color::BLACK)
                        } else {
                            wgpu::LoadOp::Load
                        },
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            self.pipeline.draw_frame(
                &self.device,
                &self.queue,
                &mut pass,
                self.image_upload.image_bind_group(),
                self.glyph_upload.glyph_bind_group(),
                width as f32,
                height as f32,
                SubpixelAaMode::Off,
                reset,
                &[],
                quads,
                &[],
                &[],
                overlay_quads,
                &[],
            );
            drop(pass);
            let lease = self.pipeline.pending_upload.take();
            upload_offsets.push(lease.as_ref().map(|lease| lease.offset));
            leases.extend(lease);
        }
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(HARNESS_STRIDE),
                    rows_per_image: Some(height),
                },
            },
            size,
        );
        self.queue.submit([encoder.finish()]);
        assert!(self.errors.accepts_gpu_work(), "device stopped at submit");
        // Another thread may drive this shared queue. Observe callback execution, not just
        // lease disposal, before inspecting the occupancy mask on the test thread.
        let (done, completed) = std::sync::mpsc::channel();
        let reserved = leases.len();
        for lease in leases {
            let done = done.clone();
            self.queue.on_submitted_work_done(move || {
                drop(lease);
                // A timed-out test may already have dropped the receiver on another thread.
                let _ = done.send(());
            });
        }
        drop(done);
        self.map_readback(&readback);
        for _ in 0..reserved {
            completed.recv_timeout(Self::TIMEOUT).expect("upload callback ran");
        }
        let mapped = readback.slice(..).get_mapped_range().expect("mapped harness readback");
        // BGRA: a red pixel has its red byte at offset 2 and no green or blue.
        let red_columns = (0..width)
            .filter(|column| {
                let offset = *column as usize * 4;
                mapped[offset + 2] > 200 && mapped[offset] < 50 && mapped[offset + 1] < 50
            })
            .collect();
        let (rows, remainder) = mapped.as_chunks::<{ HARNESS_STRIDE as usize }>();
        assert!(remainder.is_empty(), "readback must contain whole padded rows");
        let pixels = rows.iter().flat_map(|row| &row[..width as usize * 4]).copied().collect();
        drop(mapped);
        readback.unmap();
        let uniform_writes = std::mem::take(&mut self.pipeline.uniform_writes);
        HarnessFrame {
            upload_offsets,
            red_columns,
            pixels,
            uniform_writes,
            stats: Default::default(),
        }
    }

    /// Four single-quad quarters. Only this fixture needs vertex COPY_SRC for physical offsets.
    pub(super) fn with_readable_vertices() -> Self {
        let mut harness = Self::new(4);
        let _scope = harness.errors.enter_gpu_work("harness.vertices").expect("usable test device");
        let buffer = &harness.pipeline.vertex_buf;
        harness.pipeline.vertex_buf = harness.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readable harness vertices"),
            size: buffer.size(),
            usage: buffer.usage() | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        harness
    }

    /// The first vertex of each quad gives its left edge relative to the target center.
    pub(super) fn vertex_columns(&self) -> Vec<f32> {
        self.read_buffer::<Vertex>(&self.pipeline.vertex_buf)
            .iter()
            .step_by(VERTICES_PER_QUAD)
            .map(|vertex| vertex.position[0] + HARNESS_WIDTH as f32 * 0.5)
            .collect()
    }

    pub(super) fn index_buffer(&self) -> Vec<u32> {
        self.read_buffer(&self.pipeline.index_buf)
    }

    fn read_buffer<Element: bytemuck::Pod>(&self, buffer: &wgpu::Buffer) -> Vec<Element> {
        let _scope = self.errors.enter_gpu_work("harness.readback").expect("usable test device");
        let size = buffer.size();
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("harness buffer readback"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(buffer, 0, &readback, 0, size);
        self.queue.submit([encoder.finish()]);
        assert!(self.errors.accepts_gpu_work(), "device stopped at submit");
        self.map_readback(&readback);
        let mapped = readback.slice(..).get_mapped_range().expect("mapped buffer readback");
        let elements = bytemuck::cast_slice::<u8, Element>(&mapped).to_vec();
        drop(mapped);
        readback.unmap();
        elements
    }

    const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

    /// Only the gated test readback drives progress; queue callbacks never wait on the device.
    fn map_readback(&self, readback: &wgpu::Buffer) {
        readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        self.device
            .poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(Self::TIMEOUT) })
            .expect("poll harness readback");
        assert!(self.errors.accepts_gpu_work(), "device stopped during readback");
    }
}

/// A red quad covering pixel column `column` of the harness target.
pub(super) fn red_column(column: u32) -> QuadInstance {
    QuadInstance::sharp(
        crate::quad::px_to_ndc(
            column as f32,
            0.0,
            1.0,
            HARNESS_HEIGHT as f32,
            HARNESS_WIDTH as f32,
            HARNESS_HEIGHT as f32,
        ),
        HARNESS_RED,
    )
}

/// A zero-width quad, which emits no vertices.
pub(super) fn degenerate_quad() -> QuadInstance {
    QuadInstance::sharp(
        crate::quad::px_to_ndc(0.0, 0.0, 0.0, 1.0, HARNESS_WIDTH as f32, HARNESS_HEIGHT as f32),
        HARNESS_RED,
    )
}

/// A black quad over the whole target, drawn through the replace-blend reset pipeline.
pub(super) fn black_reset() -> QuadInstance {
    QuadInstance::sharp(
        crate::quad::px_to_ndc(
            0.0,
            0.0,
            HARNESS_WIDTH as f32,
            HARNESS_HEIGHT as f32,
            HARNESS_WIDTH as f32,
            HARNESS_HEIGHT as f32,
        ),
        [0.0, 0.0, 0.0, 1.0],
    )
}

/// Bytes of the index pattern for the pipeline's whole index capacity.
pub(super) fn pattern_bytes(index_capacity: u64) -> u64 {
    index_capacity * std::mem::size_of::<u32>() as u64
}

/// Feed `calls` draws of `quads` quads each to `window` against `capacity` quads; return the call
/// number (1-based) and target of every shrink requested.
pub(super) fn feed(
    window: &mut ShrinkWindow,
    capacity: &mut u64,
    calls: u32,
    quads: u64,
    offset: u32,
) -> Vec<(u32, u64)> {
    let mut shrinks = Vec::new();
    for call in 1..=calls {
        *capacity = (*capacity).max(quads.next_power_of_two());
        if let Some(target) = window.observe(quads, *capacity, 4096) {
            shrinks.push((offset + call, target));
            *capacity = target;
        }
    }
    shrinks
}
