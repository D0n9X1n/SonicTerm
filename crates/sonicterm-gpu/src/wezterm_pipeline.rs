//! WezTerm-style WebGPU presentation pipeline.
//!
//! Upstream WezTerm's GUI renderer is not exposed as a library, but its
//! WebGPU backend uses a single vertex format + shader branch model for
//! glyphs, color glyphs, and solid UI quads. This module adapts that final
//! presentation model to SonicTerm's wgpu 29 surface while keeping the
//! already-WezTerm-backed shaping/rasterization/atlas path intact.

use crate::quad::QuadInstance;
use sonicterm_render_model::boundary::cfg::config::SubpixelAaMode;
use sonicterm_text::GlyphInstance;
use sonicterm_types::ResourceAmount;

const VERTICES_PER_QUAD: usize = 4;
const INDICES_PER_QUAD: usize = 6;

/// Index-buffer usage. Unit tests also read the buffer back to check its pattern.
#[cfg(not(test))]
const INDEX_BUFFER_USAGE: wgpu::BufferUsages =
    wgpu::BufferUsages::INDEX.union(wgpu::BufferUsages::COPY_DST);
#[cfg(test)]
const INDEX_BUFFER_USAGE: wgpu::BufferUsages = wgpu::BufferUsages::INDEX
    .union(wgpu::BufferUsages::COPY_DST)
    .union(wgpu::BufferUsages::COPY_SRC);

const V_TOP_LEFT: u32 = 0;
const V_TOP_RIGHT: u32 = 1;
const V_BOT_LEFT: u32 = 2;
const V_BOT_RIGHT: u32 = 3;

const IS_GLYPH: f32 = 0.0;
const IS_COLOR_EMOJI: f32 = 1.0;
const IS_IMAGE: f32 = 2.0;
const IS_SOLID_COLOR: f32 = 3.0;
const IS_ROUNDED_RECT: f32 = 5.0;
const IS_LINE: f32 = 6.0;
const IS_SUBPIXEL_RGB: f32 = 7.0;
const IS_SUBPIXEL_BGR: f32 = 8.0;

#[repr(C)]
#[derive(Copy, Clone, Default, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct Vertex {
    position: [f32; 2],
    tex: [f32; 2],
    fg_color: [f32; 4],
    alt_color: [f32; 4],
    hsv: [f32; 3],
    has_color: f32,
    mix_value: f32,
}

impl Vertex {
    const ATTRIBS: [wgpu::VertexAttribute; 7] = wgpu::vertex_attr_array![
        0 => Float32x2,
        1 => Float32x2,
        2 => Float32x4,
        3 => Float32x4,
        4 => Float32x3,
        5 => Float32,
        6 => Float32,
    ];

    fn desc() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBS,
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Default, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct ShaderUniform {
    foreground_text_hsb: [f32; 3],
    milliseconds: u32,
    projection: [[f32; 4]; 4],
}

/// The primitive layers of one frame, in painter order after the optional reset.
pub(crate) struct PipelineLayers<'frame> {
    /// Opaque terminal and chrome quads.
    pub quads: &'frame [QuadInstance],
    /// Inline images.
    pub images: &'frame [ImageInstance],
    /// Terminal and chrome glyphs.
    pub glyphs: &'frame [GlyphInstance],
    /// Modal backdrop quads.
    pub overlay_quads: &'frame [QuadInstance],
    /// Modal text glyphs.
    pub overlay_glyphs: &'frame [GlyphInstance],
}

/// Scratch capacity, in bytes, below which the vertex scratch is never shrunk.
const SCRATCH_RELEASE_FLOOR_BYTES: usize = 1024 * 1024;

/// Draw calls in one present-buffer observation window; windows do not overlap.
pub(crate) const SHRINK_WINDOW_CALLS: u32 = 600;

/// The present buffers' hysteresis: over each window of [`SHRINK_WINDOW_CALLS`] draws it records
/// the peak quads drawn, and at the window's end asks for a shrink when the capacity exceeds four
/// times that peak and the initial size. Device-free, so the policy is testable without a GPU.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ShrinkWindow {
    /// Draws observed in the current window.
    calls: u32,
    /// The most quads any draw in the current window used.
    peak_quads: u64,
}

/// One clipped image draw with its original packed-atlas sampling boundary.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageInstance {
    /// Visible `[x, y, width, height]` in physical surface pixels.
    pub rect_px: [f32; 4],
    /// Visible normalized UV endpoints, interpolated across `rect_px`.
    pub uv: [f32; 4],
    /// Original packed tile UV endpoints, independent of destination clipping.
    pub sample_uv: [f32; 4],
}

/// Immutable device programs for a single target format. They contain no window bindings,
/// retained pixels, buffer contents, upload leases or ledger ownership.
pub(crate) struct PresentPrograms {
    #[cfg(debug_assertions)]
    device: wgpu::Device,
    #[cfg(debug_assertions)]
    format: wgpu::TextureFormat,
    pipeline: wgpu::RenderPipeline,
    reset_pipeline: wgpu::RenderPipeline,
    dual_source_pipeline: Option<wgpu::RenderPipeline>,
    image_bind_group_layout: wgpu::BindGroupLayout,
    glyph_bind_group_layout: wgpu::BindGroupLayout,
    uniform_bind_group_layout: wgpu::BindGroupLayout,
}

/// Per-window presentation state for all atlas glyphs and colored geometry.
pub struct WeztermPipeline {
    programs: std::sync::Arc<PresentPrograms>,
    uniform_buf: wgpu::Buffer,
    uniform_bind_group: wgpu::BindGroup,
    /// Exact surface inputs last written to this uniform buffer, independent of vertex/index storage.
    uniform_surface_bits: Option<[u32; 2]>,
    /// Queue calls and bytes for this pipeline's uniform, isolated from concurrent headless tests.
    #[cfg(test)]
    uniform_writes: (usize, usize),
    vertex_buf: wgpu::Buffer,
    /// Only counting runs try disjoint vertex slices. The presenter takes the lease before submit.
    upload_slots: buffers::UploadSlots,
    pub(crate) pending_upload: Option<buffers::UploadLease>,
    /// The vertex buffers a device with mapped uploads draws from, instead of `vertex_buf`.
    mapped_vertices: Option<crate::mapped_upload::VertexRing>,
    /// The bytes and buffers of `mapped_vertices` the graphics ledger last heard of.
    recorded_ring: RecordedRing,
    index_buf: wgpu::Buffer,
    /// Vertices the vertex buffer holds.
    vertex_capacity: u64,
    /// Indices the index buffer holds; its quad capacity is this over `INDICES_PER_QUAD`.
    index_capacity: u64,
    /// Quads whose index pattern the current index buffer holds: 0 after creation, growth,
    /// shrink and reset.
    index_pattern_quads: u64,
    /// Exact CPU mirror of the last queued range, not evidence that pixels were presented.
    vertex_scratch: Vec<Vertex>,
    /// Byte offset of the mirrored range in this buffer. Only this destination can reuse gaps.
    vertex_offset: u64,
    /// Buffer replacement invalidates the mirror even if all visible geometry matches.
    vertex_initialized: bool,
    /// The quads both buffers hold at creation; a shrink or reset never goes below it.
    initial_quads: u64,
    /// The current 600-draw window of the shrink policy.
    shrink_window: ShrinkWindow,
    /// The owning renderer's graphics ledger, once attached; every buffer recreation records here.
    graphics_ledger: Option<crate::graphics_ledger::GraphicsLedgerHandle>,
}

impl WeztermPipeline {
    /// Build the pipeline against the swapchain format.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, initial_quads: u64) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sonic-wezterm-present-shader"),
            source: wgpu::ShaderSource::Wgsl(shader_source(false).into()),
        });
        let dual_source_shader =
            device.features().contains(wgpu::Features::DUAL_SOURCE_BLENDING).then(|| {
                device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("sonic-wezterm-dual-source-shader"),
                    source: wgpu::ShaderSource::Wgsl(shader_source(true).into()),
                })
            });

        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("sonic-wezterm-uniform-bgl"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });

        let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                multisampled: false,
                view_dimension: wgpu::TextureViewDimension::D2,
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
            },
            count: None,
        };
        let sampler_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let image_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("sonic-wezterm-image-bgl"),
                entries: &[texture_entry(0), sampler_entry(1)],
            });
        let glyph_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("sonic-wezterm-glyph-bgl"),
                entries: &[texture_entry(0), sampler_entry(1), texture_entry(2), sampler_entry(3)],
            });

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sonic-wezterm-present-layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&image_bind_group_layout),
                Some(&glyph_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let create_pipeline = |label, shader: &wgpu::ShaderModule, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(Vertex::desc())],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipeline =
            create_pipeline("sonic-wezterm-present-pipeline", &shader, premultiplied_alpha_blend());
        let reset_pipeline =
            create_pipeline("sonic-retained-reset-pipeline", &shader, wgpu::BlendState::REPLACE);
        let dual_source_pipeline = dual_source_shader.as_ref().map(|shader| {
            create_pipeline("sonic-wezterm-dual-source-pipeline", shader, dual_source_alpha_blend())
        });

        let programs = std::sync::Arc::new(PresentPrograms {
            #[cfg(debug_assertions)]
            device: device.clone(),
            #[cfg(debug_assertions)]
            format,
            pipeline,
            reset_pipeline,
            dual_source_pipeline,
            image_bind_group_layout,
            glyph_bind_group_layout,
            uniform_bind_group_layout,
        });
        Self::from_programs(device, format, programs, initial_quads)
    }

    /// Borrow the compiled programs by shared ownership for another window on this device.
    pub(crate) fn programs(&self) -> std::sync::Arc<PresentPrograms> {
        std::sync::Arc::clone(&self.programs)
    }

    /// Allocate independent projection and draw buffers under the caller's device gate.
    pub(crate) fn from_programs(
        device: &wgpu::Device,
        _format: wgpu::TextureFormat,
        programs: std::sync::Arc<PresentPrograms>,
        initial_quads: u64,
    ) -> Self {
        // Check the actual compile inputs before allocating buffers. The renderer also
        // checks the device generation because wgpu device IDs are local to an instance.
        #[cfg(debug_assertions)]
        {
            debug_assert_eq!(programs.format, _format, "presentation program format mismatch");
            debug_assert_eq!(&programs.device, device, "presentation program device mismatch");
        }
        let initial_quads = initial_quads.max(1);
        let uniform_buf = create_uniform_buffer(
            device,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let uniform_bind_group = uniform_bind_group(device, &programs, &uniform_buf);
        let vertex_capacity = initial_quads * VERTICES_PER_QUAD as u64;
        let index_capacity = initial_quads * INDICES_PER_QUAD as u64;
        let vertex_buf = create_vertex_buffer(device, vertex_capacity);
        let index_buf = create_index_buffer(device, index_capacity, INDEX_BUFFER_USAGE);

        Self {
            programs,
            uniform_buf,
            uniform_bind_group,
            uniform_surface_bits: None,
            #[cfg(test)]
            uniform_writes: (0, 0),
            vertex_buf,
            upload_slots: Default::default(),
            pending_upload: None,
            mapped_vertices: crate::mapped_upload::supported(device).then(Default::default),
            recorded_ring: RecordedRing::default(),
            index_buf,
            vertex_capacity,
            index_capacity,
            index_pattern_quads: 0,
            vertex_scratch: Vec::new(),
            vertex_offset: 0,
            vertex_initialized: false,
            initial_quads,
            shrink_window: ShrinkWindow::default(),
            graphics_ledger: None,
        }
    }

    /// Image-atlas layout: one sRGB view and one linear sampler.
    pub(crate) fn image_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.programs.image_bind_group_layout
    }

    /// Glyph-atlas layout: unorm coverage and sRGB color views with nearest samplers.
    pub(crate) fn glyph_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.programs.glyph_bind_group_layout
    }

    /// Upload one batch, replace optional damage pixels and then `pane_fills` (program pane
    /// backgrounds at the window opacity), then blend layers in final painter order.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_frame<'p>(
        &'p mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'p>,
        image_atlas_bind_group: &'p wgpu::BindGroup,
        glyph_atlas_bind_group: &'p wgpu::BindGroup,
        surface_w: f32,
        surface_h: f32,
        subpixel_aa: SubpixelAaMode,
        reset: Option<QuadInstance>,
        pane_fills: &[QuadInstance],
        quads: &[QuadInstance],
        images: &[ImageInstance],
        glyphs: &[GlyphInstance],
        overlay_quads: &[QuadInstance],
        overlay_glyphs: &[GlyphInstance],
    ) {
        // A caller-supplied reset does not imply a scissor. Only the retained pass
        // supplies its actual damage bounds.
        self.draw_clipped(
            device,
            queue,
            pass,
            image_atlas_bind_group,
            glyph_atlas_bind_group,
            surface_w,
            surface_h,
            subpixel_aa,
            reset,
            pane_fills,
            PipelineLayers { quads, images, glyphs, overlay_quads, overlay_glyphs },
            None,
        );
    }

    /// Draw only primitives that can reach the pass's scissor, preserving painter order.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_clipped<'p>(
        &'p mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'p>,
        image_atlas_bind_group: &'p wgpu::BindGroup,
        glyph_atlas_bind_group: &'p wgpu::BindGroup,
        surface_w: f32,
        surface_h: f32,
        subpixel_aa: SubpixelAaMode,
        reset: Option<QuadInstance>,
        pane_fills: &[QuadInstance],
        layers: PipelineLayers<'_>,
        scissor: Option<sonicterm_render_model::PixelRect>,
    ) {
        // A standalone caller may have abandoned its previous encoding without submitting.
        self.pending_upload = None;
        // A panic while assembling or queueing must not leave an apparently valid mirror.
        let mut batch = vertices::VertexBatch::new(std::mem::take(&mut self.vertex_scratch));
        batch.scissor = scissor;
        let reset_vertices = assemble_vertices(
            &mut batch,
            reset.as_ref(),
            pane_fills,
            &layers,
            surface_w,
            surface_h,
            subpixel_aa,
        );
        let mut vertices = batch.vertices;
        let (reset_range, main_range) = draw_index_ranges(reset_vertices, vertices.len());
        // The release policy runs once per frame, before either exit, so a frame that emits no
        // vertices (empty or all degenerate) still releases a large scratch. Shrinking keeps
        // the assembled vertices, since the target capacity is at least their count.
        let used_vertices = vertices.len();
        release_scratch_excess(&mut vertices, used_vertices);
        if main_range.end == 0 {
            // When: main_range is empty, keep the released scratch and count the empty draw toward buffer shrink.
            self.vertex_scratch = vertices;
            self.shrink_if_oversized(device, 0);
            return;
        }
        self.ensure_capacity(device, used_vertices as u64, u64::from(main_range.end));
        self.shrink_if_oversized(device, (used_vertices / VERTICES_PER_QUAD) as u64);

        let index_bytes = self.upload_index_pattern(device, queue);
        let counting = crate::frame_stats::collecting_uploads();
        let offset = if !counting {
            0
        } else if self.mapped_vertices.is_some()
            || self.vertex_initialized && batch.writes.is_empty()
        {
            // When: mapped_vertices writes a whole buffer, or writes is empty, even a shortened prefix can draw in place without a reservation.
            self.vertex_offset
        } else {
            // When: counting a changed batch, reserve one slice for all its ranges or use the ordered prefix.
            self.pending_upload =
                self.upload_slots.reserve(used_vertices as u64, self.vertex_capacity);
            self.pending_upload
                .as_ref()
                .map_or(0, |slot| slot.offset * std::mem::size_of::<Vertex>() as u64)
        };
        if !self.vertex_initialized || self.vertex_offset != offset {
            // A different destination has no matching mirror. Include the unchanged gaps too.
            batch.writes.clear();
            batch.writes.push(0..used_vertices);
        }
        let mapped = self.mapped_vertices.is_some();
        let mut written = 0;
        let mut glyph_quads = 0;
        let vertex_buf = if let Some(ring) = &mut self.mapped_vertices {
            // Each frame owns its buffer, so it writes every vertex and no earlier frame can see it.
            batch.writes.clear();
            batch.writes.push(0..used_vertices);
            ring.write(device, bytemuck::cast_slice(&vertices)).clone()
        } else {
            // When: the device has no mapped_vertices, the queue copies only what changed.
            self.vertex_buf.clone()
        };
        let vertex_writes = batch.writes.len();
        for range in batch.writes {
            let start = offset + (range.start * std::mem::size_of::<Vertex>()) as u64;
            let changed = &vertices[range];
            let bytes = bytemuck::cast_slice(changed);
            if !mapped {
                queue.write_buffer(&vertex_buf, start, bytes);
            }
            written += bytes.len();
            if counting {
                // Coalescing can include unchanged glyphs, so count the actual queued payload.
                glyph_quads += changed
                    .as_chunks::<VERTICES_PER_QUAD>()
                    .0
                    .iter()
                    .filter(|quad| {
                        matches!(
                            quad[0].has_color,
                            IS_GLYPH | IS_COLOR_EMOJI | IS_SUBPIXEL_RGB | IS_SUBPIXEL_BGR
                        )
                    })
                    .count();
            }
        }
        // Queue order, not presentation success, determines this buffer's contents.
        self.vertex_scratch = vertices;
        self.vertex_offset = offset;
        self.vertex_initialized = true;
        crate::frame_stats::note_buffer_writes(written, index_bytes);
        let mut uniform_written = 0;

        // Only the projection varies. Include HSB or time in the key if either becomes dynamic.
        let surface_bits = [surface_w, surface_h].map(f32::to_bits);
        if self.uniform_surface_bits != Some(surface_bits) {
            let uniform = ShaderUniform {
                foreground_text_hsb: [1.0, 1.0, 1.0],
                milliseconds: 0,
                projection: orthographic_projection(surface_w, surface_h),
            };
            let uniform_bytes = bytemuck::bytes_of(&uniform);
            if self.mapped_vertices.is_some() {
                // The buffer still bound by a frame in flight is replaced, never rewritten.
                self.uniform_buf = crate::mapped_upload::buffer_with(
                    device,
                    "sonic-wezterm-uniform",
                    uniform_bytes,
                    wgpu::BufferUsages::UNIFORM,
                );
                self.uniform_bind_group =
                    uniform_bind_group(device, &self.programs, &self.uniform_buf);
                self.record_uniform_request();
            } else {
                // When: the device has no mapped_vertices, the queue orders the write.
                queue.write_buffer(&self.uniform_buf, 0, uniform_bytes);
            }
            uniform_written = uniform_bytes.len();
            self.uniform_surface_bits = Some(surface_bits);
            #[cfg(test)]
            {
                self.uniform_writes.0 += 1;
                self.uniform_writes.1 += uniform_bytes.len();
            }
        }

        if counting {
            crate::frame_stats::note_upload_batch(
                vertex_writes,
                glyph_quads * VERTICES_PER_QUAD * std::mem::size_of::<Vertex>(),
                index_bytes != 0,
                uniform_written,
                mapped || self.pending_upload.is_some(),
            );
        }
        let pipeline = match subpixel_aa {
            SubpixelAaMode::Off => &self.programs.pipeline,
            SubpixelAaMode::Rgb | SubpixelAaMode::Bgr => self
                .programs
                .dual_source_pipeline
                .as_ref()
                .expect("effective LCD mode requires a dual-source pipeline"),
        };
        pass.set_bind_group(0, &self.uniform_bind_group, &[]);
        pass.set_bind_group(1, image_atlas_bind_group, &[]);
        pass.set_bind_group(2, glyph_atlas_bind_group, &[]);
        pass.set_vertex_buffer(0, vertex_buf.slice(offset..));
        pass.set_index_buffer(self.index_buf.slice(..), wgpu::IndexFormat::Uint32);
        if !reset_range.is_empty() {
            // Retained ink and pane fills replace pixels independently of content alpha and LCD
            // mode.
            pass.set_pipeline(&self.programs.reset_pipeline);
            pass.draw_indexed(reset_range, 0, 0..1);
        }
        pass.set_pipeline(pipeline);
        pass.draw_indexed(main_range, 0, 0..1);
    }
}

/// Bind `uniform_buf` where every present program reads the projection.
fn uniform_bind_group(
    device: &wgpu::Device,
    programs: &PresentPrograms,
    uniform_buf: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("sonic-wezterm-uniform-bg"),
        layout: &programs.uniform_bind_group_layout,
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform_buf.as_entire_binding() }],
    })
}

fn premultiplied_alpha_blend() -> wgpu::BlendState {
    wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
    }
}

fn dual_source_alpha_blend() -> wgpu::BlendState {
    wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrc1,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrc1Alpha,
            operation: wgpu::BlendOperation::Add,
        },
    }
}

const SHADER: &str = r#"
struct VertexInput {
    @location(0) position: vec2<f32>,
    @location(1) tex: vec2<f32>,
    @location(2) fg_color: vec4<f32>,
    @location(3) alt_color: vec4<f32>,
    @location(4) hsv: vec3<f32>,
    @location(5) has_color: f32,
    @location(6) mix_value: f32,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) tex: vec2<f32>,
    @location(1) fg_color: vec4<f32>,
    @location(2) alt_color: vec4<f32>,
    @location(3) hsv: vec3<f32>,
    @location(4) @interpolate(flat) has_color: f32,
    @location(5) mix_value: f32,
};

const IS_GLYPH: f32 = 0.0;
const IS_COLOR_EMOJI: f32 = 1.0;
const IS_IMAGE: f32 = 2.0;
const IS_SOLID_COLOR: f32 = 3.0;
const IS_ROUNDED_RECT: f32 = 5.0;
const IS_LINE: f32 = 6.0;
const IS_SUBPIXEL_RGB: f32 = 7.0;
const IS_SUBPIXEL_BGR: f32 = 8.0;

struct ShaderUniform {
    foreground_text_hsb: vec3<f32>,
    milliseconds: u32,
    projection: mat4x4<f32>,
};
@group(0) @binding(0) var<uniform> uniforms: ShaderUniform;

@group(1) @binding(0) var atlas_linear_tex: texture_2d<f32>;
@group(1) @binding(1) var atlas_linear_sampler: sampler;

@group(2) @binding(0) var glyph_coverage_tex: texture_2d<f32>;
@group(2) @binding(1) var glyph_coverage_sampler: sampler;
@group(2) @binding(2) var glyph_color_tex: texture_2d<f32>;
@group(2) @binding(3) var glyph_color_sampler: sampler;

fn rgb2hsv(c: vec3<f32>) -> vec3<f32> {
    let K = vec4<f32>(0.0, -1.0 / 3.0, 2.0 / 3.0, -1.0);
    let p = mix(vec4<f32>(c.bg, K.wz), vec4<f32>(c.gb, K.xy), step(c.b, c.g));
    let q = mix(vec4<f32>(p.xyw, c.r), vec4<f32>(c.r, p.yzx), step(p.x, c.r));
    let d = q.x - min(q.w, q.y);
    let e = 1.0e-10;
    return vec3<f32>(abs(q.z + (q.w - q.y) / (6.0 * d + e)), d / (q.x + e), q.x);
}

fn hsv2rgb(c: vec3<f32>) -> vec3<f32> {
    let K = vec4<f32>(1.0, 2.0 / 3.0, 1.0 / 3.0, 3.0);
    let p = abs(fract(c.xxx + K.xyz) * 6.0 - K.www);
    return c.z * mix(K.xxx, clamp(p - K.xxx, vec3(0.0), vec3(1.0)), c.y);
}

fn apply_hsv(c: vec4<f32>, transform: vec3<f32>) -> vec4<f32> {
    let hsv = rgb2hsv(c.rgb) * transform;
    return vec4<f32>(hsv2rgb(hsv).rgb, c.a);
}

fn sd_segment(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-6), 0.0, 1.0);
    return length(pa - ba * h);
}

@vertex
fn vs_main(model: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.tex = model.tex;
    out.fg_color = model.fg_color;
    out.alt_color = model.alt_color;
    out.hsv = model.hsv;
    out.has_color = model.has_color;
    out.mix_value = model.mix_value;
    out.clip_position = uniforms.projection * vec4<f32>(model.position, 0.0, 1.0);
    return out;
}

struct ShadeResult {
    color: vec4<f32>,
    factor: vec4<f32>,
};

fn shade(in: VertexOutput) -> ShadeResult {
    var color: vec4<f32>;
    var hsv = in.hsv;

    if (in.has_color == IS_SOLID_COLOR) {
        color = in.fg_color;
    } else if (in.has_color == IS_ROUNDED_RECT) {
        let size = in.alt_color.xy;
        let radius = in.alt_color.z;
        let half_size = size * 0.5;
        let q = abs(in.tex) - (half_size - vec2<f32>(radius, radius));
        let d = length(max(q, vec2<f32>(0.0, 0.0))) + min(max(q.x, q.y), 0.0) - radius;
        let w = fwidth(d);
        let aa = 1.0 - smoothstep(-w, w, d);
        color = in.fg_color * aa;
    } else if (in.has_color == IS_LINE) {
        let a = in.alt_color.xy;
        let b = in.alt_color.zw;
        let thickness = in.mix_value;
        let d = sd_segment(in.tex, a, b) - thickness * 0.5;
        let w = max(fwidth(d), 1.0e-4);
        let aa = 1.0 - smoothstep(-w, w, d);
        color = in.fg_color * aa;
    } else if (in.has_color == IS_IMAGE) {
        let atlas_size = vec2<f32>(textureDimensions(atlas_linear_tex));
        let half_texel = 0.5 / atlas_size;
        let tile_center = (in.alt_color.xy + in.alt_color.zw) * 0.5;
        let tile_half_extent = max(
            (in.alt_color.zw - in.alt_color.xy) * 0.5 - half_texel,
            vec2<f32>(0.0),
        );
        let sample_uv = clamp(
            in.tex,
            tile_center - tile_half_extent,
            tile_center + tile_half_extent,
        );
        color = textureSample(atlas_linear_tex, atlas_linear_sampler, sample_uv);
    } else if (in.has_color == IS_COLOR_EMOJI) {
        color = textureSample(glyph_color_tex, glyph_color_sampler, in.tex);
    } else if (in.has_color == IS_SUBPIXEL_RGB || in.has_color == IS_SUBPIXEL_BGR) {
        let sample = textureSample(glyph_coverage_tex, glyph_coverage_sampler, in.tex);
        let coverage = select(sample.rgb, sample.bgr, in.has_color == IS_SUBPIXEL_BGR);
        let transformed_foreground = apply_hsv(in.fg_color, uniforms.foreground_text_hsb);
        let weights = coverage * transformed_foreground.a;
        let source_alpha = max(weights.r, max(weights.g, weights.b));
        color = vec4<f32>(transformed_foreground.rgb * coverage, source_alpha);
        return ShadeResult(color, vec4<f32>(weights, source_alpha));
    } else if (in.has_color == IS_GLYPH) {
        let sample = textureSample(glyph_coverage_tex, glyph_coverage_sampler, in.tex);
        let cov = sample.a;
        color = vec4<f32>(in.fg_color.rgb * cov, in.fg_color.a * cov);
        hsv *= uniforms.foreground_text_hsb;
    }

    color = apply_hsv(color, hsv);
    return ShadeResult(color, vec4<f32>(color.a));
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    return shade(in).color;
}
"#;

fn shader_source(dual_source: bool) -> String {
    if !dual_source {
        // When: `dual_source` is false, use the standard fragment wrapper without the optional WGSL extension.
        return SHADER.to_string();
    }
    let body = SHADER
        .strip_suffix(
            "\n@fragment\nfn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {\n    return shade(in).color;\n}\n",
        )
        .expect("standard shader wrapper remains canonical");
    format!(
        "enable dual_source_blending;\n{body}\n\nstruct FragmentOutput {{\n    @location(0) @blend_src(0) color: vec4<f32>,\n    @location(0) @blend_src(1) factor: vec4<f32>,\n}};\n\n@fragment\nfn fs_main(in: VertexOutput) -> FragmentOutput {{\n    let shaded = shade(in);\n    return FragmentOutput(shaded.color, shaded.factor);\n}}\n"
    )
}

#[cfg(test)]
#[path = "wezterm_pipeline_tests.rs"]
mod wezterm_pipeline_tests;

#[cfg(test)]
#[path = "wezterm_pipeline_harness_tests.rs"]
mod wezterm_pipeline_harness_tests;

#[cfg(test)]
#[path = "wezterm_pipeline_pane_colors_tests.rs"]
mod wezterm_pipeline_pane_colors_tests;

#[path = "wezterm_pipeline_vertices.rs"]
mod vertices;
use vertices::{assemble_vertices, draw_index_ranges};
use vertices::{build_indices, orthographic_projection};
#[path = "wezterm_pipeline_buffers.rs"]
mod buffers;
use buffers::{create_index_buffer, create_uniform_buffer, create_vertex_buffer, RecordedRing};
pub(crate) use buffers::{release_excess, release_scratch_excess};

#[cfg(any(target_os = "windows", test))]
pub(crate) use vertices::ndc_rect_to_pixels;
