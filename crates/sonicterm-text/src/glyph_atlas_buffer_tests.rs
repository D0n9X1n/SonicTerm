use super::*;

/// A buffer reads back zero at every length, holds exactly what was asked for, and keeps what is
/// written through it; on macOS a large one is a mapping and a small one stays on the heap.
#[test]
fn a_buffer_is_zeroed_writable_and_sized_as_asked() {
    for len in [16, 4096, 1024 * 1024, 16 * 1024 * 1024] {
        let mut pixels = AtlasPixels::zeroed(len);
        pixels.cover(len);
        assert_eq!((pixels.len(), pixels.capacity()), (len, len), "{len}");
        assert!(pixels.iter().all(|byte| *byte == 0), "{len} reads zero");
        pixels[len - 1] = 7;
        pixels[0] = 9;
        assert_eq!((pixels[0], pixels[len - 1]), (9, 7), "{len} keeps writes");
        assert_eq!(pixels.is_mapped(), cfg!(target_os = "macos") && len >= 1024 * 1024, "{len}");
    }
}

/// A large heap buffer starts one step long, gets longer only when a write needs it, keeps what was
/// written, reads zero in the new part, and never passes the atlas's own size.
#[test]
fn a_heap_buffer_gets_longer_only_as_far_as_it_is_written() {
    let full = 2 * HEAP_STEP_BYTES + 4096;
    let mut pixels = AtlasPixels::heap(full);
    assert_eq!((pixels.len(), pixels.capacity()), (HEAP_STEP_BYTES, HEAP_STEP_BYTES));
    pixels[HEAP_STEP_BYTES - 1] = 7;
    pixels.cover(HEAP_STEP_BYTES);
    assert_eq!(pixels.len(), HEAP_STEP_BYTES, "bytes already present add nothing");
    pixels.cover(HEAP_STEP_BYTES + 1);
    assert_eq!((pixels.len(), pixels.capacity()), (2 * HEAP_STEP_BYTES, 2 * HEAP_STEP_BYTES));
    assert_eq!((pixels[HEAP_STEP_BYTES - 1], pixels[HEAP_STEP_BYTES]), (7, 0));
    pixels.cover(full);
    assert_eq!((pixels.len(), pixels.capacity()), (full, full), "the last step stops at the end");
}
