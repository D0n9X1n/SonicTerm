//! Mapped uploads: tiles painted byte for byte, and vertex buffers reused only when the GPU is done.

use super::*;
use sonicterm_text::glyph_atlas::AtlasPixelKind;

/// The shared device with the features production selects, or `None` where mapped uploads are not
/// one of them and the queue writes instead.
fn mapped_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    Some(crate::lib_tests::shared_featured_device()).filter(|(device, _)| supported(device))
}

/// The BGRA bytes of `texture`, `edge` pixels wide and high.
fn read_square(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    edge: u32,
) -> Vec<[u8; 4]> {
    let stride = (edge * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("tile readback"),
        size: u64::from(stride * edge),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: Some(edge),
            },
        },
        wgpu::Extent3d { width: edge, height: edge, depth_or_array_layers: 1 },
    );
    queue.submit([encoder.finish()]);
    let slice = readback.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely()).expect("poll tile readback");
    let mapped = slice.get_mapped_range().expect("mapped tile readback");
    let rows = mapped.chunks_exact(stride as usize);
    rows.flat_map(|row| row[..(edge * 4) as usize].as_chunks::<4>().0.to_vec()).collect()
}

fn tile(x: u32, y: u32, w: u32, h: u32) -> DirtyRect {
    DirtyRect { x, y, w, h, kind: AtlasPixelKind::Color }
}

/// A painted tile must equal a copied one: every byte value in every channel arrives unchanged, at
/// its own pixels, in one batch or a later one, and the pixels around it keep what they held.
#[test]
fn painted_tiles_hold_exactly_the_bytes_given_and_spare_their_neighbours() {
    let Some((device, queue)) = mapped_device() else {
        return;
    };
    const EDGE: u32 = 64;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tile target"),
        size: wgpu::Extent3d { width: EDGE, height: EDGE, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let painter = TilePainter::new(&device, texture.format());
    let mut expected = vec![[0_u8; 4]; (EDGE * EDGE) as usize];
    // Tiles touch each other and the edges; the last one lies over an earlier one.
    let batches = [
        vec![tile(0, 0, 16, 16), tile(16, 0, 1, 16), tile(17, 3, 7, 1), tile(48, 48, 16, 16)],
        vec![tile(8, 8, 16, 16)],
    ];
    for (batch_index, rects) in batches.into_iter().enumerate() {
        let mut tiles = TileBatch::new(EDGE, EDGE);
        for (rect_index, rect) in rects.into_iter().enumerate() {
            let pixels: Vec<[u8; 4]> = (0..rect.w * rect.h)
                .map(|pixel| {
                    let value = pixel as u8;
                    [value, !value, value.rotate_left(3), value ^ (31 * rect_index as u8)]
                        .map(|byte| byte.wrapping_add(batch_index as u8))
                })
                .collect();
            for (index, pixel) in pixels.iter().enumerate() {
                let (column, row) = (index as u32 % rect.w, index as u32 / rect.w);
                expected[((rect.y + row) * EDGE + rect.x + column) as usize] = *pixel;
            }
            tiles.push(rect, pixels.as_flattened());
        }
        painter.paint(&device, &queue, &view, &tiles);
    }
    assert!(read_square(&device, &queue, &texture, EDGE) == expected);
}

/// A frame must never write a buffer the GPU may still read, and a finished one is reused rather
/// than replaced. The ring keeps a bounded number however many frames are in flight.
#[test]
fn a_vertex_buffer_is_reused_only_after_its_frame_completes() {
    let Some((device, queue)) = mapped_device() else {
        return;
    };
    let mut ring = VertexRing::default();
    let bytes = vec![7_u8; 1000];
    let first = ring.write(&device, &bytes).clone();
    ring.submitted();
    // The device is not polled, so the first buffer has not come back.
    let second = ring.write(&device, &bytes).clone();
    assert!(first != second);
    ring.submitted();
    queue.submit([]);
    device.poll(wgpu::PollType::wait_indefinitely()).expect("poll finished frames");
    let third = ring.write(&device, &bytes).clone();
    assert!(third == first || third == second);
    ring.submitted();
    for _ in 0..8 {
        ring.write(&device, &bytes);
        ring.submitted();
    }
    assert_eq!(ring.slots.len(), VertexRing::KEPT_SLOTS);
    let each = VertexRing::buffer_bytes(bytes.len() as u64);
    let kept = VertexRing::KEPT_SLOTS as u64;
    assert_eq!(ring.allocated(), ResourceSum { bytes: kept * each, resources: kept });
    ring.clear();
    assert_eq!(ring.allocated(), ResourceSum::default());
}

/// A full screen's buffers must not outlive it: a frame that needs far less gives them up, while
/// frames of nearly the same size share theirs.
#[test]
fn a_much_smaller_frame_gives_up_large_vertex_buffers() {
    let Some((device, _)) = mapped_device() else {
        return;
    };
    let mut ring = VertexRing::default();
    ring.write(&device, &vec![1; 4 << 20]);
    ring.submitted();
    assert!(ring.allocated().bytes >= 4 << 20);
    ring.write(&device, &[1; 64]);
    ring.submitted();
    assert_eq!(ring.allocated(), ResourceSum::default().with(VertexRing::SIZE_STEP_BYTES));
    let grown = VertexRing::buffer_bytes(1 << 20);
    for byte_count in [1 << 20, (1 << 20) + 200, (1 << 20) - 200, grown] {
        assert!(VertexRing::suits(grown, byte_count), "{byte_count}");
    }
    assert!(!VertexRing::suits(grown, grown + 1), "too small to hold the frame");
}
