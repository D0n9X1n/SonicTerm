//! Uploads that the GPU reads straight from memory the CPU wrote, with no buffer or texture copy.
//!
//! Metal's driver keeps a large pool of graphics memory for a process whose frames record any copy
//! command, however small. On a unified-memory Mac no copy is needed: vertices and indices can be
//! drawn from a mapped buffer, and new atlas tiles can be painted into the atlas by a render pass
//! that reads them from one. A device without [`REQUIRED_FEATURES`] keeps the ordinary queue
//! writes, and a frame uses either path whole.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

use sonicterm_text::glyph_atlas::DirtyRect;

use crate::graphics_ledger::ResourceSum;

/// What a device must offer for these uploads: buffers that are both mapped and drawn from.
pub(crate) const REQUIRED_FEATURES: wgpu::Features = wgpu::Features::MAPPABLE_PRIMARY_BUFFERS;

/// Whether `device` was created for mapped uploads.
pub(crate) fn supported(device: &wgpu::Device) -> bool {
    device.features().contains(REQUIRED_FEATURES)
}

/// Create a buffer of `size` bytes already mapped for writing. A buffer the device refused reports
/// through its error scope like every other frame resource, and is left unwritten.
fn mapped_buffer(
    device: &wgpu::Device,
    label: &'static str,
    size: u64,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.next_multiple_of(wgpu::MAP_ALIGNMENT),
        usage: usage | wgpu::BufferUsages::MAP_WRITE,
        mapped_at_creation: true,
    })
}

/// Create a buffer holding exactly `contents`, ready to be drawn from.
pub(crate) fn buffer_with(
    device: &wgpu::Device,
    label: &'static str,
    contents: &[u8],
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    let buffer = mapped_buffer(device, label, contents.len() as u64, usage);
    write_mapped(&buffer, contents);
    buffer
}

/// Write `contents` at the start of mapped `buffer` and hand it to the GPU.
fn write_mapped(buffer: &wgpu::Buffer, contents: &[u8]) {
    let padded = (contents.len() as u64).next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT);
    if padded > 0 {
        // An empty range cannot be mapped, and there is nothing to write.
        if let Ok(mut view) = buffer.get_mapped_range_mut(..padded) {
            view.slice(..contents.len()).copy_from_slice(contents);
        }
    }
    buffer.unmap();
}

const IN_FLIGHT: u8 = 0;
const READY: u8 = 1;
const FAILED: u8 = 2;

/// One vertex buffer and whether the GPU has finished with it and the CPU can write it again.
struct VertexSlot {
    buffer: wgpu::Buffer,
    state: Arc<AtomicU8>,
}

/// The vertex buffers of one window. A frame takes one the GPU has finished with, or a new one, so
/// it never waits; the frames in flight bound how many exist.
#[derive(Default)]
pub(crate) struct VertexRing {
    slots: Vec<VertexSlot>,
    /// The buffer the frame being encoded draws from, until its submission.
    current: Option<wgpu::Buffer>,
    /// Every buffer made so far, kept or given up.
    created: ResourceSum,
}

impl VertexRing {
    /// Buffers kept for the next frames; more were needed only by a burst.
    const KEPT_SLOTS: usize = 3;
    /// Buffer sizes are whole steps of this, so frames of nearly the same size share buffers.
    const SIZE_STEP_BYTES: u64 = 64 << 10;

    /// Bytes of a new buffer for a frame that writes `byte_count`, with room for the frame to grow.
    fn buffer_bytes(byte_count: u64) -> u64 {
        (byte_count + byte_count / 4).next_multiple_of(Self::SIZE_STEP_BYTES)
    }

    /// Whether a buffer of `size` bytes suits a frame that writes `byte_count`: one much larger is
    /// given up, so a full screen's buffers do not outlive it.
    fn suits(size: u64, byte_count: u64) -> bool {
        size >= byte_count && size <= Self::buffer_bytes(byte_count) * 4
    }

    /// The buffers the ring holds.
    pub(crate) fn allocated(&self) -> ResourceSum {
        let buffers = self.slots.iter().map(|slot| &slot.buffer).chain(&self.current);
        buffers.fold(ResourceSum::default(), |sum, buffer| sum.with(buffer.size()))
    }

    /// Every buffer the ring made so far.
    pub(crate) fn created(&self) -> ResourceSum {
        self.created
    }

    /// Write `bytes` into a buffer the GPU is not reading and return it for this frame's draw.
    // Ordering: Acquire on `state` pairs with the map callback's Release, so a READY buffer's mapping is visible.
    pub(crate) fn write(&mut self, device: &wgpu::Device, bytes: &[u8]) -> &wgpu::Buffer {
        let byte_count = bytes.len() as u64;
        // A frame abandoned before its submission left its buffer unmapped; it is not worth reviving.
        self.current = None;
        self.slots.retain(|slot| {
            Self::suits(slot.buffer.size(), byte_count)
                && slot.state.load(Ordering::Acquire) != FAILED
        });
        let ready = |slot: &VertexSlot| slot.state.load(Ordering::Acquire) == READY;
        let buffer = match self.slots.iter().position(ready) {
            Some(index) => self.slots.swap_remove(index).buffer,
            None => {
                let buffer = mapped_buffer(
                    device,
                    "sonic-wezterm-present-vertices",
                    Self::buffer_bytes(byte_count),
                    wgpu::BufferUsages::VERTEX,
                );
                self.created = self.created.with(buffer.size());
                buffer
            }
        };
        write_mapped(&buffer, bytes);
        self.current.insert(buffer)
    }

    /// Map this frame's buffer again once the GPU is done with it. Called after its submission.
    // Ordering: Release stores to `mapped` publish the finished mapping to the next write's Acquire of `state`.
    pub(crate) fn submitted(&mut self) {
        let Some(buffer) = self.current.take() else {
            // When: `current` is empty, the frame drew nothing.
            return;
        };
        if self.slots.len() >= Self::KEPT_SLOTS {
            // When: enough slots wait already, this buffer is freed when its frame completes.
            return;
        }
        let state = Arc::new(AtomicU8::new(IN_FLIGHT));
        let mapped = Arc::clone(&state);
        buffer.map_async(wgpu::MapMode::Write, .., move |result| {
            mapped.store(if result.is_ok() { READY } else { FAILED }, Ordering::Release);
        });
        self.slots.push(VertexSlot { buffer, state });
    }

    /// Drop every buffer, for a covered window's trim.
    pub(crate) fn clear(&mut self) {
        self.slots.clear();
        self.current = None;
    }
}

/// Words of one tile's header: `x, y, width, height, first pixel, unused, atlas width, atlas height`.
const HEADER_WORDS: usize = 8;

/// Tiles gathered for one render pass into an atlas texture of `atlas_size` pixels.
pub(crate) struct TileBatch {
    atlas_size: [u32; 2],
    headers: Vec<[u32; HEADER_WORDS]>,
    pixels: Vec<u8>,
}

impl TileBatch {
    /// An empty batch for an atlas of `width` x `height` pixels.
    pub(crate) fn new(width: u32, height: u32) -> Self {
        Self { atlas_size: [width, height], headers: Vec::new(), pixels: Vec::new() }
    }

    /// Whether the batch holds no tile.
    pub(crate) fn is_empty(&self) -> bool {
        self.headers.is_empty()
    }

    /// Add one tightly packed BGRA tile.
    pub(crate) fn push(&mut self, rect: DirtyRect, pixels: &[u8]) {
        let first_pixel = (self.pixels.len() / 4) as u32;
        let [atlas_w, atlas_h] = self.atlas_size;
        self.headers.push([rect.x, rect.y, rect.w, rect.h, first_pixel, 0, atlas_w, atlas_h]);
        self.pixels.extend_from_slice(pixels);
    }
}

/// The program that paints tiles. Each atlas compiles its own with its first painted tile.
pub(crate) struct TilePainter {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

impl TilePainter {
    /// Compile the program for atlas textures of `format`.
    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let storage_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sonic-atlas-tiles-bgl"),
            entries: &[storage_entry(0), storage_entry(1)],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sonic-atlas-tiles-shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sonic-atlas-tiles-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sonic-atlas-tiles-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(format.into())],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self { pipeline, layout }
    }

    /// Paint `tiles` into `target`, a whole atlas of its own pixel format, as one submission. The
    /// rest of the atlas keeps its pixels.
    pub(crate) fn paint(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        tiles: &TileBatch,
    ) {
        let headers: &[u8] = bytemuck::cast_slice(&tiles.headers);
        let header_buffer =
            buffer_with(device, "sonic-atlas-tile-headers", headers, wgpu::BufferUsages::STORAGE);
        let pixel_buffer =
            buffer_with(device, "sonic-atlas-tiles", &tiles.pixels, wgpu::BufferUsages::STORAGE);
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sonic-atlas-tiles-bg"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: header_buffer.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: pixel_buffer.as_entire_binding() },
            ],
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("sonic-atlas-tiles"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sonic-atlas-tiles-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.draw(0..6, 0..tiles.headers.len() as u32);
        }
        queue.submit(Some(encoder.finish()));
    }
}

/// Each instance is one tile. Its pixels are BGRA bytes, so a little-endian word unpacks to that
/// order, and an eight-bit value survives the round trip through the unorm target unchanged.
const SHADER: &str = r#"
struct Tile {
    origin: vec2<u32>,
    size: vec2<u32>,
    first_pixel: u32,
    unused: u32,
    atlas_size: vec2<u32>,
};
@group(0) @binding(0) var<storage, read> tiles: array<Tile>;
@group(0) @binding(1) var<storage, read> pixels: array<u32>;
struct Corner {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) tile: u32,
};
@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> Corner {
    var corners = array<vec2<u32>, 6>(
        vec2<u32>(0u, 0u), vec2<u32>(1u, 0u), vec2<u32>(0u, 1u),
        vec2<u32>(0u, 1u), vec2<u32>(1u, 0u), vec2<u32>(1u, 1u),
    );
    let tile = tiles[instance];
    let texel = vec2<f32>(tile.origin + corners[vertex] * tile.size);
    var out: Corner;
    let unit = texel / vec2<f32>(tile.atlas_size);
    out.position = vec4<f32>(unit.x * 2.0 - 1.0, 1.0 - unit.y * 2.0, 0.0, 1.0);
    out.tile = instance;
    return out;
}
@fragment
fn fs_main(corner: Corner) -> @location(0) vec4<f32> {
    let tile = tiles[corner.tile];
    let texel = vec2<u32>(corner.position.xy) - tile.origin;
    let bgra = unpack4x8unorm(pixels[tile.first_pixel + texel.y * tile.size.x + texel.x]);
    return bgra.zyxw;
}
"#;

#[cfg(test)]
#[path = "mapped_upload_tests.rs"]
mod mapped_upload_tests;
