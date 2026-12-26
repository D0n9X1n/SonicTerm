//! Pixels copied out of one presented frame, passed from the renderer to whoever encodes them.

/// Owned, tightly packed, top-down pixels from one presented frame or pane, still in the renderer's
/// BGRA order: a capture is taken on the event loop, and the caller's worker converts it.
#[derive(Debug, PartialEq, Eq)]
pub struct CapturedFrame {
    /// Physical width in pixels.
    pub width: u32,
    /// Physical height in pixels.
    pub height: u32,
    /// Four bytes per pixel, with no row padding.
    pub bgra: Vec<u8>,
}

impl CapturedFrame {
    /// The same pixels as RGBA, reordered in place.
    #[must_use]
    pub fn into_rgba(mut self) -> Vec<u8> {
        for pixel in self.bgra.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        self.bgra
    }
}
