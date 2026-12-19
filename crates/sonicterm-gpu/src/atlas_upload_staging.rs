//! Reusable dirty-rectangle staging, coalescing and upload scratch accounting.

use super::*;

impl UploadLists {
    /// Drain `atlas`'s dirty rects, coalesce same-kind neighbours, and hand each tight payload
    /// to `write`. Count all submitted bytes, but trim scratch by the largest staged write only.
    /// The queue copies each slice before returning, so scratch can be reused for the next rect.
    pub(crate) fn sync_with(
        &mut self,
        atlas: &mut GlyphAtlas,
        mut write: impl FnMut(DirtyRect, &[u8]),
    ) -> AtlasUploadStats {
        atlas.drain_dirty_rects_into(&mut self.dirty_rects);
        let dirty_rects = self.dirty_rects.len();
        if dirty_rects == 0 {
            // When: `dirty_rects` is zero, skip queue writes, release any oversized list and
            // staging buffer, and report an idle synchronization.
            self.release_rect_list();
            self.release_staging(0);
            return AtlasUploadStats::default();
        }
        // Keep the raw drain count above: filtering and merging leave only queue writes in the list.
        coalesce_dirty_rects(&mut self.dirty_rects);
        let atlas_w = atlas.width();
        let pixels = atlas.pixels();
        let mut uploaded_bytes = 0usize;
        let mut largest_staged = 0usize;
        for &rect in &self.dirty_rects {
            let payload = if rect.kind == AtlasPixelKind::Coverage
                && (rect.h == 1 || (rect.x == 0 && rect.w == atlas_w))
            {
                // One row or a full-width band has no stride gaps, and coverage needs no conversion.
                let start = (rect.y * atlas_w + rect.x) as usize * BYTES_PER_PIXEL as usize;
                let len = rect.w as usize * rect.h as usize * BYTES_PER_PIXEL as usize;
                &pixels[start..start + len]
            } else {
                // When: rect needs packing or color conversion, only its staged bytes count toward scratch retention.
                copy_rect_into_scratch(pixels, atlas_w, rect, &mut self.scratch);
                largest_staged = largest_staged.max(self.scratch.len());
                self.scratch.as_slice()
            };
            uploaded_bytes = uploaded_bytes.saturating_add(payload.len());
            write(rect, payload);
        }
        let stats =
            AtlasUploadStats { dirty_rects, upload_calls: self.dirty_rects.len(), uploaded_bytes };
        self.release_rect_list();
        self.release_staging(largest_staged);
        stats
    }
}

impl UploadLists {
    /// Release excess capacity against `largest`, the biggest staged write, or zero when all
    /// writes borrowed atlas pixels. Clear first because shrinking cannot go below the length.
    pub(super) fn release_staging(&mut self, largest: usize) {
        self.scratch.clear();
        crate::wezterm_pipeline::release_excess(&mut self.scratch, largest);
    }
}

impl UploadLists {
    /// Release the staging buffer and rect list entirely on a covered-window trim.
    pub(crate) fn release_scratch(&mut self) {
        self.scratch = Vec::new();
        self.dirty_rects = Vec::new();
    }
}

impl UploadLists {
    /// Clear the rect list and shrink capacities over 1,024 rects back to 64.
    fn release_rect_list(&mut self) {
        self.dirty_rects.clear();
        if self.dirty_rects.capacity() > UPLOAD_LIST_SHRINK_ABOVE {
            self.dirty_rects.shrink_to(UPLOAD_LIST_RETAINED);
        }
    }
}

impl UploadLists {
    /// Bytes reserved by the rect list, including unused capacity.
    pub(crate) fn retained_list_bytes(&self) -> usize {
        self.dirty_rects.capacity() * std::mem::size_of::<DirtyRect>()
    }
}

impl UploadLists {
    /// Bytes this storage keeps between syncs, reported under `UploadStaging` with the vertex
    /// scratch: the rect list plus the buffer for packed or converted writes, bounded by one atlas.
    pub(crate) fn retained_bytes(&self) -> usize {
        self.retained_list_bytes() + self.scratch.capacity()
    }
}

/// Merge horizontal runs before vertical bands, keeping pixel kinds separate in both passes.
fn coalesce_dirty_rects(rects: &mut Vec<DirtyRect>) {
    rects.retain(|rect| rect.w > 0 && rect.h > 0);
    rects.sort_unstable_by_key(|rect| (rect.kind, rect.y, rect.h, rect.x, rect.w));
    merge_sorted_rects(
        rects,
        |left, right| {
            left.kind == right.kind
                && left.y == right.y
                && left.h == right.h
                && right.x <= left.x.saturating_add(left.w)
        },
        |left, right| {
            left.w = left.x.saturating_add(left.w).max(right.x.saturating_add(right.w)) - left.x;
        },
    );
    rects.sort_unstable_by_key(|rect| (rect.kind, rect.x, rect.w, rect.y, rect.h));
    merge_sorted_rects(
        rects,
        |top, bottom| {
            top.kind == bottom.kind
                && top.x == bottom.x
                && top.w == bottom.w
                && bottom.y <= top.y.saturating_add(top.h)
        },
        |top, bottom| {
            top.h = top.y.saturating_add(top.h).max(bottom.y.saturating_add(bottom.h)) - top.y;
        },
    );
}

pub(super) fn merge_sorted_rects(
    rects: &mut Vec<DirtyRect>,
    compatible: impl Fn(DirtyRect, DirtyRect) -> bool,
    merge: impl Fn(&mut DirtyRect, DirtyRect),
) {
    let mut write = 0usize;
    for read in 0..rects.len() {
        let next = rects[read];
        if write > 0 && compatible(rects[write - 1], next) {
            merge(&mut rects[write - 1], next);
        } else {
            // When: `next` is incompatible with the previous output rectangle, retain it as a new merge run.
            rects[write] = next;
            write += 1;
        }
    }
    rects.truncate(write);
}

#[cfg(test)]
thread_local! {
    // Count actual channel transfers on the staging thread, not pixels classified by alpha.
    static CHANNEL_TRANSFERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn copy_rect_into_scratch(
    pixels: &[u8],
    atlas_width: u32,
    rect: DirtyRect,
    scratch: &mut Vec<u8>,
) {
    let bpp = BYTES_PER_PIXEL as usize;
    let row_bytes = rect.w as usize * bpp;
    let required = rect.h as usize * row_bytes;
    scratch.clear();
    // Exact growth prevents a larger dirty rect from retaining Vec's geometric
    // spare capacity beyond one full-atlas staging payload.
    if required > scratch.capacity() {
        scratch.reserve_exact(required);
    }
    for row in 0..rect.h {
        let offset = ((rect.y + row) * atlas_width + rect.x) as usize * bpp;
        let source = &pixels[offset..offset + row_bytes];
        match rect.kind {
            AtlasPixelKind::Coverage => scratch.extend_from_slice(source),
            AtlasPixelKind::Color => {
                // When: Color is selected, decoded linear RGB must be premultiplied before sRGB texture storage.
                for pixel in source.as_chunks::<4>().0 {
                    let alpha = pixel[3];
                    if alpha == 0 {
                        // When: alpha is zero, canonicalize arbitrary encoded RGB to the unique transparent premultiplied value.
                        scratch.extend_from_slice(&[0, 0, 0, 0]);
                        continue;
                    }
                    if alpha == u8::MAX {
                        // When: `alpha == u8::MAX`, premultiplication leaves RGB unchanged in either color space.
                        scratch.extend_from_slice(pixel);
                        continue;
                    }
                    let alpha_linear = alpha as f64 / 255.0;
                    for &encoded_premul in &pixel[..3] {
                        let straight_srgb = (encoded_premul as f64 / alpha as f64).clamp(0.0, 1.0);
                        #[cfg(test)]
                        CHANNEL_TRANSFERS.set(CHANNEL_TRANSFERS.get().wrapping_add(1));
                        let premul_linear =
                            crate::color::srgb_channel_to_linear(straight_srgb) * alpha_linear;
                        scratch.push(crate::color::linear_channel_to_srgb_u8(premul_linear as f32));
                    }
                    scratch.push(alpha);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "atlas_upload_staging_tests.rs"]
mod atlas_upload_staging_tests;
