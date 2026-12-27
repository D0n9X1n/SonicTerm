//! The frame harness: one pipeline drawing solid quads into a small target that is read back.

use super::wezterm_pipeline_tests::headless_device_and_queue;
use super::*;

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
        Self::on(headless_device_and_queue(), &ERRORS, initial_quads)
    }

    /// The same harness on the device production draws from with mapped uploads, where there is one.
    pub(super) fn mapped(initial_quads: u64) -> Option<Self> {
        use std::sync::{Arc, OnceLock};
        static ERRORS: OnceLock<Arc<crate::device_errors::DeviceErrorState>> = OnceLock::new();
        let (device, queue) = crate::lib_tests::shared_featured_device();
        crate::mapped_upload::supported(&device)
            .then(|| Self::on((device, queue), &ERRORS, initial_quads))
    }

    fn on(
        (device, queue): (wgpu::Device, wgpu::Queue),
        errors: &'static std::sync::OnceLock<
            std::sync::Arc<crate::device_errors::DeviceErrorState>,
        >,
        initial_quads: u64,
    ) -> Self {
        use std::sync::Arc;
        let errors = errors.get_or_init(|| {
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
        self.pipeline.submitted();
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
