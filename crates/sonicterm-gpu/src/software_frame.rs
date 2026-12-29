//! Platform-neutral CPU frame composition, sampling, and color conversion.
//!
//! The shared color encoder is platform-neutral. Frame composition is compiled for Windows
//! and unit tests; native window handles and GDI presentation stay in `software_windows`.
//! Pixel loops and their sampling, blending and encoding helpers share this codegen module.

#![forbid(unsafe_code)]

use crate::color::{srgb_channel_to_linear, srgb_u8_to_linear_lut};
#[cfg(any(target_os = "windows", test))]
use crate::{
    core::{validated_surface_size, MAX_SURFACE_DIMENSION},
    quad::QuadInstance,
    wezterm_pipeline::{ndc_rect_to_pixels, ImageInstance},
};
#[cfg(any(target_os = "windows", test))]
use sonicterm_render_model::{boundary::cfg::config::SubpixelAaMode, geometry::PixelRect};
#[cfg(any(target_os = "windows", test))]
use sonicterm_text::{glyph_atlas::GlyphAtlas, GlyphInstance};

/// Conservative bounded area that amortizes one constant-source blend table.
#[cfg(any(target_os = "windows", test))]
const LINEAR_BLEND_LUT_MIN_PIXELS: usize = 32 * 32;

/// Platform-neutral CPU compositor with a bounded, retained BGRA pixel buffer.
#[cfg(any(target_os = "windows", test))]
pub(crate) struct SoftwareFrame {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    // Destination area only: all geometry and sampling remain relative to the whole frame.
    write_rows: std::ops::Range<u32>,
    write_cols: std::ops::Range<u32>,
}

/// Borrowed native-blit view whose extent and initialized storage share one frame owner.
#[cfg(target_os = "windows")]
pub(crate) struct BgraFrame<'a> {
    frame: &'a SoftwareFrame,
}

#[cfg(target_os = "windows")]
impl BgraFrame<'_> {
    /// Width of the borrowed frame in pixels.
    pub(crate) fn width(&self) -> u32 {
        self.frame.width
    }

    /// Height of the borrowed frame in pixels.
    pub(crate) fn height(&self) -> u32 {
        self.frame.height
    }

    /// Initialized BGRA bytes covering exactly the borrowed frame's extent.
    pub(crate) fn pixels(&self) -> &[u8] {
        &self.frame.pixels
    }
}

#[cfg(any(target_os = "windows", test))]
impl SoftwareFrame {
    /// Allocate a validated CPU frame and paint its initial background.
    pub(crate) fn new(width: u32, height: u32, clear: [f32; 4]) -> anyhow::Result<Self> {
        let size = validated_surface_size(width, height, MAX_SURFACE_DIMENSION)
            .ok_or_else(|| anyhow::anyhow!("unsafe software frame size {width}x{height}"))?;
        let mut frame = Self {
            width: size.width,
            height: size.height,
            pixels: vec![0; size.bytes],
            write_rows: 0..size.height,
            write_cols: 0..size.width,
        };
        frame.clear(clear);
        Ok(frame)
    }

    /// Whether this buffer holds a frame of `width` by `height`, so an area of it can be rewritten.
    pub(crate) fn fits(&self, width: u32, height: u32) -> bool {
        self.width == width && self.height == height
    }

    /// Clear a proven area, and clip the layers to it, only when its coordinates still describe this
    /// allocation.
    pub(crate) fn prepare_area(
        &mut self,
        width: u32,
        height: u32,
        clear: [f32; 4],
        area: Option<PixelRect>,
    ) -> anyhow::Result<()> {
        let inside = |area: &PixelRect| {
            let whole = PixelRect { x: 0, y: 0, w: width, h: height };
            self.fits(width, height) && !area.is_empty() && area.intersect(whole) == Some(*area)
        };
        if let Some(area) = area.filter(inside) {
            self.write_rows = area.y as u32..area.bottom() as u32;
            self.write_cols = area.x as u32..area.right() as u32;
            self.clear(clear);
            Ok(())
        } else {
            // When: `area` is absent or not `inside`, rebuild every pixel before presentation.
            self.prepare(width, height, clear)
        }
    }

    /// Validate a resize, retain or shrink storage, and repaint the whole background.
    pub(crate) fn prepare(
        &mut self,
        width: u32,
        height: u32,
        clear: [f32; 4],
    ) -> anyhow::Result<()> {
        let size = validated_surface_size(width, height, MAX_SURFACE_DIMENSION)
            .ok_or_else(|| anyhow::anyhow!("unsafe software frame size {width}x{height}"))?;
        self.write_rows = 0..size.height;
        self.write_cols = 0..size.width;
        if self.width != size.width || self.height != size.height {
            let old_capacity = self.pixels.capacity();
            self.width = size.width;
            self.height = size.height;
            if size.bytes > self.pixels.capacity() || size.bytes < self.pixels.capacity() / 2 {
                self.pixels = vec![0; size.bytes];
            } else {
                // When: the request still fits capacity and is at least half of it, resize
                // reuses the allocation so a window drag does not reallocate every frame.
                self.pixels.resize(size.bytes, 0);
            }
            tracing::debug!(
                target: "memory",
                width = size.width,
                height = size.height,
                bytes = size.bytes,
                old_capacity,
                new_capacity = self.pixels.capacity(),
                "Windows software frame resized"
            );
        }
        self.clear(clear);
        Ok(())
    }

    /// Bytes this frame is holding, counting reserved capacity.
    ///
    /// Capacity rather than length: `prepare` keeps the allocation across
    /// resizes that shrink by less than half, so a frame that was once large
    /// still owns the larger buffer.
    pub(crate) fn retained_bytes(&self) -> usize {
        self.pixels.capacity()
    }

    /// Compose the five frame layers with grayscale text coverage for pixel tests.
    #[allow(clippy::too_many_arguments)]
    #[cfg(test)]
    pub(crate) fn draw_layers(
        &mut self,
        glyph_atlas: &GlyphAtlas,
        image_atlas: &GlyphAtlas,
        quads: &[QuadInstance],
        images: &[ImageInstance],
        glyphs: &[GlyphInstance],
        overlay_quads: &[QuadInstance],
        overlay_glyphs: &[GlyphInstance],
    ) {
        self.draw_layers_with_subpixel_aa(
            glyph_atlas,
            image_atlas,
            SubpixelAaMode::Off,
            quads,
            images,
            glyphs,
            overlay_quads,
            overlay_glyphs,
        );
    }

    /// Compose base quads, images, glyphs, then overlays with the resolved text AA policy.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_layers_with_subpixel_aa(
        &mut self,
        glyph_atlas: &GlyphAtlas,
        image_atlas: &GlyphAtlas,
        subpixel_aa: SubpixelAaMode,
        quads: &[QuadInstance],
        images: &[ImageInstance],
        glyphs: &[GlyphInstance],
        overlay_quads: &[QuadInstance],
        overlay_glyphs: &[GlyphInstance],
    ) {
        self.draw_quads(quads);
        self.draw_images(image_atlas, images);
        self.draw_glyphs_with_subpixel_aa(glyph_atlas, glyphs, subpixel_aa);
        self.draw_quads(overlay_quads);
        self.draw_glyphs_with_subpixel_aa(glyph_atlas, overlay_glyphs, subpixel_aa);
        let (cols, rows) = (self.write_cols.len() as u32, self.write_rows.len() as u32);
        let clipped = rows < self.height || cols < self.width;
        crate::frame_stats::note_software_composition(cols, rows, clipped);
    }

    /// Width in pixels.
    pub(crate) fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub(crate) fn height(&self) -> u32 {
        self.height
    }

    /// The rows that the last composition may have changed: all of them after a rebuild.
    pub(crate) fn written_rows(&self) -> std::ops::Range<u32> {
        self.write_rows.clone()
    }

    /// The top-down BGRA pixels of whole `rows`, which must lie inside the frame.
    pub(crate) fn row_bytes(&self, rows: std::ops::Range<u32>) -> &[u8] {
        let row_len = self.width as usize * 4;
        &self.pixels[rows.start as usize * row_len..rows.end as usize * row_len]
    }

    /// Borrow the validated extent and initialized top-down BGRA storage as one native-blit view.
    #[cfg(target_os = "windows")]
    pub(crate) fn bgra_frame(&self) -> BgraFrame<'_> {
        BgraFrame { frame: self }
    }

    /// Return one composed BGRA pixel, rejecting coordinates outside the frame.
    pub(crate) fn pixel_bgra_at(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            // When: x or y exceeds width or height the flat offset would silently land on
            // the next row's pixel rather than fail, so the probe reports no pixel.
            return None;
        }
        let off = ((y * self.width + x) * 4) as usize;
        Some([self.pixels[off], self.pixels[off + 1], self.pixels[off + 2], self.pixels[off + 3]])
    }

    #[cfg(test)]
    fn pixel_bgra(&self, x: u32, y: u32) -> [u8; 4] {
        self.pixel_bgra_at(x, y).expect("test pixel in bounds")
    }

    /// The columns `start..end` of a span that may be written.
    fn clip_cols(&self, start: i32, end: i32) -> (i32, i32) {
        (start.max(self.write_cols.start as i32), end.min(self.write_cols.end as i32))
    }

    fn clear(&mut self, color: [f32; 4]) {
        let px = linear_rgba_to_bgra(color);
        // A fixed-size store keeps clearing vectorizable without a cross-codegen-unit slice-copy helper.
        let stride = self.width as usize * 4;
        let bytes = self.write_rows.start as usize * stride..self.write_rows.end as usize * stride;
        let cols = self.write_cols.start as usize * 4..self.write_cols.end as usize * 4;
        for row in self.pixels[bytes].chunks_exact_mut(stride) {
            for pixel in row[cols.clone()].as_chunks_mut::<4>().0 {
                *pixel = px;
            }
        }
        crate::frame_stats::note_software_clear(
            self.write_cols.len() as u32,
            self.write_rows.len() as u32,
        );
    }

    /// Write each pane fill's color over the pixels it covers, replacing rather than blending, as
    /// the wgpu replacing draw does, so a translucent pane shows its fill at the fill's opacity.
    pub(crate) fn replace_quads(&mut self, fills: &[QuadInstance]) {
        let (width_px, height_px) = (self.width as f32, self.height as f32);
        for fill in fills {
            let Some((left, top, width, height)) =
                ndc_rect_to_pixels(fill.rect, width_px, height_px)
            else {
                // When: `ndc_rect_to_pixels` returns None, the frame has zero extent and no pixel
                // can be replaced.
                continue;
            };
            // The covered span uses fill_rect's pixel-centre rule, so both write the same pixels.
            let first_col = (left - 0.5).ceil().max(0.0) as usize;
            let first_row = (top - 0.5).ceil().max(0.0) as usize;
            let end_col = (left + width - 0.5).ceil().clamp(0.0, width_px) as usize;
            let end_row = (top + height - 0.5).ceil().clamp(0.0, height_px) as usize;
            let encoded = linear_rgba_to_bgra(fill.color);
            for row in first_row.max(self.write_rows.start as usize)
                ..end_row.min(self.write_rows.end as usize)
            {
                let row_start = row * self.width as usize;
                for col in first_col.max(self.write_cols.start as usize)
                    ..end_col.min(self.write_cols.end as usize)
                {
                    let offset = (row_start + col) * 4;
                    self.pixels[offset..offset + 4].copy_from_slice(&encoded);
                }
            }
        }
    }

    fn draw_quads(&mut self, quads: &[QuadInstance]) {
        let sw = self.width as f32;
        let sh = self.height as f32;
        for q in quads {
            let Some((x, y, w, h)) = ndc_rect_to_pixels(q.rect, sw, sh) else {
                // When: ndc_rect_to_pixels returns None the frame has zero extent, so this
                // quad is dropped rather than scaled against a zero-sized surface.
                continue;
            };
            if q.line_thickness_px > 0.0 {
                self.draw_line_quad(q, x, y, w, h);
            } else if q.radius_px > 0.0 {
                // When: radius_px is positive the fill derives per-pixel coverage from a
                // corner distance field, which a rectangular span cannot express.
                self.fill_rounded_rect(x, y, w, h, q.color, q.radius_px);
            } else {
                // When: neither line_thickness_px nor radius_px is set the quad is a plain
                // rectangle, so the span is written directly with no coverage term.
                self.fill_rect(x, y, w, h, q.color);
            }
        }
    }

    #[cfg(test)]
    fn draw_glyphs(&mut self, atlas: &GlyphAtlas, glyphs: &[GlyphInstance]) {
        self.draw_glyphs_with_subpixel_aa(atlas, glyphs, SubpixelAaMode::Off);
    }

    fn draw_images(&mut self, atlas: &GlyphAtlas, images: &[ImageInstance]) {
        let aw = atlas.width();
        let ah = atlas.height();
        for image in images {
            let [x, y, w, h] = image.rect_px;
            if w <= 0.0 || h <= 0.0 {
                // When: `w` or `h` is empty, interpolation has no drawable destination span.
                continue;
            }
            let x0 = (x - 0.5).ceil().max(0.0) as u32;
            let y0 = (y - 0.5).ceil().max(0.0) as u32;
            let x1 = (x + w - 0.5).ceil().clamp(0.0, self.width as f32) as u32;
            let y1 = (y + h - 0.5).ceil().clamp(0.0, self.height as f32) as u32;
            let [u0, v0, u1, v1] = image.uv;
            let [su0, sv0, su1, sv1] = image.sample_uv;
            let bounds = (
                (su0 * aw as f32).round() as u32,
                (sv0 * ah as f32).round() as u32,
                (su1 * aw as f32).round() as u32,
                (sv1 * ah as f32).round() as u32,
            );
            for yy in y0.max(self.write_rows.start)..y1.min(self.write_rows.end) {
                let v = v0 + (v1 - v0) * ((yy as f32 + 0.5 - y) / h);
                for xx in x0.max(self.write_cols.start)..x1.min(self.write_cols.end) {
                    let u = u0 + (u1 - u0) * ((xx as f32 + 0.5 - x) / w);
                    let sample = sample_color_atlas_bilinear_in_rect(
                        atlas.pixels_bgra(),
                        aw,
                        ah,
                        u * aw as f32,
                        v * ah as f32,
                        bounds,
                    );
                    let offset = (yy as usize * self.width as usize + xx as usize) * 4;
                    blend_premul_linear_over_srgb_bgra(
                        &mut self.pixels[offset..offset + 4],
                        sample,
                    );
                }
            }
        }
    }

    fn draw_glyphs_with_subpixel_aa(
        &mut self,
        atlas: &GlyphAtlas,
        glyphs: &[GlyphInstance],
        subpixel_aa: SubpixelAaMode,
    ) {
        let sw = self.width as f32;
        let sh = self.height as f32;
        for g in glyphs {
            let Some((x, y, w, h)) = ndc_rect_to_pixels(g.rect, sw, sh) else {
                // When: ndc_rect_to_pixels returns None the frame has zero extent, so this
                // glyph is dropped rather than scaled against a zero-sized surface.
                continue;
            };
            if w <= 0.0 || h <= 0.0 {
                // When: w or h is not positive the glyph covers no pixels, and blit_glyph
                // divides by both to build its atlas sample coordinates.
                continue;
            }
            self.blit_glyph(atlas, g, (x, y, w, h), subpixel_aa);
        }
    }

    fn fill_rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: [f32; 4]) {
        let x0 = (x - 0.5).ceil().max(0.0) as i32;
        let y0 = (y - 0.5).ceil().max(0.0) as i32;
        let x1 = (x + w - 0.5).ceil().min(self.width as f32) as i32;
        let y1 = (y + h - 0.5).ceil().min(self.height as f32) as i32;
        let (x0, x1) = self.clip_cols(x0, x1);
        let y0 = y0.max(self.write_rows.start as i32);
        let y1 = y1.min(self.write_rows.end as i32);
        if x1 <= x0 || y1 <= y0 {
            // When: x1 or y1 collapsed past its origin the clamp to frame bounds left an
            // empty span, so an off-surface quad is a no-op rather than a stray write.
            return;
        }
        let pixel_count = (x1 - x0) as usize * (y1 - y0) as usize;
        if pixel_count >= LINEAR_BLEND_LUT_MIN_PIXELS {
            // Table lookup amortizes construction while preserving the direct blend's bytes.
            let blend = LinearOverSrgbBgraLut::new(color);
            for yy in y0..y1 {
                let row = yy as usize * self.width as usize * 4;
                for xx in x0..x1 {
                    let off = row + xx as usize * 4;
                    blend.blend(&mut self.pixels[off..off + 4]);
                }
            }
        } else {
            // When: `pixel_count < LINEAR_BLEND_LUT_MIN_PIXELS`, direct blending costs less
            // than constructing four complete byte lookup tables for this source.
            for yy in y0..y1 {
                let row = yy as usize * self.width as usize * 4;
                for xx in x0..x1 {
                    let off = row + xx as usize * 4;
                    blend_premul_linear_over_srgb_bgra(&mut self.pixels[off..off + 4], color);
                }
            }
        }
    }

    fn fill_rounded_rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: [f32; 4], radius: f32) {
        let x0 = x.floor().max(0.0) as i32;
        let y0 = y.floor().max(0.0) as i32;
        let x1 = (x + w).ceil().min(self.width as f32) as i32;
        let y1 = (y + h).ceil().min(self.height as f32) as i32;
        let (x0, x1) = self.clip_cols(x0, x1);
        let y0 = y0.max(self.write_rows.start as i32);
        let y1 = y1.min(self.write_rows.end as i32);
        if x1 <= x0 || y1 <= y0 {
            // When: x1 or y1 collapsed past its origin the rounded rect is entirely
            // off-surface, so no pixel can receive a corner coverage term.
            return;
        }
        let pixel_count = (x1 - x0) as usize * (y1 - y0) as usize;
        let full_coverage_blend = if pixel_count >= LINEAR_BLEND_LUT_MIN_PIXELS {
            Some(LinearOverSrgbBgraLut::new(color))
        } else {
            // When: `pixel_count < LINEAR_BLEND_LUT_MIN_PIXELS`, rounded bounds cannot
            // amortize table construction, so all pixels use direct blending.
            None
        };
        let half_w = w * 0.5;
        let half_h = h * 0.5;
        let r = radius.min(half_w).min(half_h).max(0.0);
        for yy in y0..y1 {
            let row = yy as usize * self.width as usize * 4;
            for xx in x0..x1 {
                let local_x = (xx as f32 + 0.5) - (x + half_w);
                let local_y = (yy as f32 + 0.5) - (y + half_h);
                let qx = local_x.abs() - (half_w - r);
                let qy = local_y.abs() - (half_h - r);
                let outside_x = qx.max(0.0);
                let outside_y = qy.max(0.0);
                let outside = (outside_x * outside_x + outside_y * outside_y).sqrt();
                let inside = qx.max(qy).min(0.0);
                let d = outside + inside - r;
                let coverage = (0.5 - d).clamp(0.0, 1.0);
                if coverage <= 0.0 {
                    // When: coverage is zero the pixel lies outside the corner radius, so
                    // blending would square off the corner this path exists to round.
                    continue;
                }
                let off = row + xx as usize * 4;
                if coverage >= 1.0 {
                    if let Some(blend) = &full_coverage_blend {
                        blend.blend(&mut self.pixels[off..off + 4]);
                    } else {
                        // When: `full_coverage_blend` is `None`, these small rounded bounds
                        // use the exact direct operation for fully covered pixels too.
                        blend_premul_linear_over_srgb_bgra(&mut self.pixels[off..off + 4], color);
                    }
                } else {
                    // When: partial coverage changes all premultiplied source components, blend that edge directly.
                    let src = [
                        color[0] * coverage,
                        color[1] * coverage,
                        color[2] * coverage,
                        color[3] * coverage,
                    ];
                    blend_premul_linear_over_srgb_bgra(&mut self.pixels[off..off + 4], src);
                }
            }
        }
    }

    fn draw_line_quad(&mut self, q: &QuadInstance, x: f32, y: f32, w: f32, h: f32) {
        let size = if q.size_px[0] > 0.0 && q.size_px[1] > 0.0 {
            q.size_px
        } else {
            // When: size_px is unset the pixel extent w and h stand in, keeping the segment
            // distance in the same units the endpoints were offset in.
            [w, h]
        };
        let center_x = x + w * 0.5;
        let center_y = y + h * 0.5;
        let ax = center_x + q.line_a[0];
        let ay = center_y + q.line_a[1];
        let bx = center_x + q.line_b[0];
        let by = center_y + q.line_b[1];
        let x0 = x.floor().max(0.0) as i32;
        let y0 = y.floor().max(0.0) as i32;
        let x1 = (x + size[0].max(w)).ceil().min(self.width as f32) as i32;
        let y1 = (y + size[1].max(h)).ceil().min(self.height as f32) as i32;
        let (x0, x1) = self.clip_cols(x0, x1);
        let y0 = y0.max(self.write_rows.start as i32);
        let y1 = y1.min(self.write_rows.end as i32);
        if x1 <= x0 || y1 <= y0 {
            // When: x1 or y1 collapsed past its origin the line's padded bounds fell
            // outside the frame, so no pixel is near enough the segment to shade.
            return;
        }
        let pixel_count = (x1 - x0) as usize * (y1 - y0) as usize;
        let full_coverage_blend = if pixel_count >= LINEAR_BLEND_LUT_MIN_PIXELS {
            Some(LinearOverSrgbBgraLut::new(q.color))
        } else {
            // When: `pixel_count < LINEAR_BLEND_LUT_MIN_PIXELS`, padded line bounds cannot
            // amortize table construction, so all stroke pixels use direct blending.
            None
        };
        let half = (q.line_thickness_px * 0.5).max(0.5);
        for yy in y0..y1 {
            let row = yy as usize * self.width as usize * 4;
            for xx in x0..x1 {
                let px = xx as f32 + 0.5;
                let py = yy as f32 + 0.5;
                let d = distance_to_segment(px, py, ax, ay, bx, by) - half;
                let coverage = (1.0 - d.clamp(0.0, 1.0)).clamp(0.0, 1.0);
                if coverage <= 0.0 {
                    // When: coverage is zero the pixel sits farther than half the stroke
                    // from the segment, so blending would widen the drawn line.
                    continue;
                }
                let off = row + xx as usize * 4;
                if coverage >= 1.0 {
                    if let Some(blend) = &full_coverage_blend {
                        blend.blend(&mut self.pixels[off..off + 4]);
                    } else {
                        // When: `full_coverage_blend` is `None`, these small line bounds use
                        // the exact direct operation for fully covered stroke pixels too.
                        blend_premul_linear_over_srgb_bgra(&mut self.pixels[off..off + 4], q.color);
                    }
                } else {
                    // When: partial coverage changes all premultiplied source components, blend that edge directly.
                    let src = [
                        q.color[0] * coverage,
                        q.color[1] * coverage,
                        q.color[2] * coverage,
                        q.color[3] * coverage,
                    ];
                    blend_premul_linear_over_srgb_bgra(&mut self.pixels[off..off + 4], src);
                }
            }
        }
    }

    fn blit_glyph(
        &mut self,
        atlas: &GlyphAtlas,
        glyph: &GlyphInstance,
        rect: (f32, f32, f32, f32),
        subpixel_aa: SubpixelAaMode,
    ) {
        let (x, y, w, h) = rect;
        let [u0, v0, u1, v1] = glyph.uv;
        if u1 <= u0 || v1 <= v0 {
            // When: u1 or v1 does not exceed its origin the glyph has no atlas rectangle
            // to sample, so drawing it would read a zero-width region and blend nothing.
            return;
        }
        let atlas_w = atlas.width().max(1);
        let atlas_h = atlas.height().max(1);
        // The instance's texel edges stay fractional: a part cut from a scaled glyph starts and ends
        // inside texels, and only its exact edges map its pixels onto the original tile's texels.
        let (src_left, src_right) = (u0 * atlas_w as f32, u1 * atlas_w as f32);
        let (src_top, src_bottom) = (v0 * atlas_h as f32, v1 * atlas_h as f32);
        // The texels the instance covers, so a part narrower than a texel still samples one.
        let ax0 = texel_floor(src_left).clamp(0.0, atlas_w as f32) as u32;
        let ay0 = texel_floor(src_top).clamp(0.0, atlas_h as f32) as u32;
        let ax1 = (src_right - TEXEL_EDGE_SNAP).ceil().clamp(0.0, atlas_w as f32) as u32;
        let ay1 = (src_bottom - TEXEL_EDGE_SNAP).ceil().clamp(0.0, atlas_h as f32) as u32;
        if ax1 <= ax0 || ay1 <= ay0 {
            // When: ax1 or ay1 does not pass its origin the tile spans no atlas texel, and
            // the later (ax1 - 1) clamp would underflow on unsigned atlas coordinates.
            return;
        }
        let src_w = src_right - src_left;
        let src_h = src_bottom - src_top;
        let one_to_one_x = (w - src_w).abs() < 0.01;
        let one_to_one_y = (h - src_h).abs() < 0.01;
        let one_to_one = one_to_one_x && one_to_one_y;
        let draw_x = stabilize_half_pixel_origin(x).round();
        let draw_y = stabilize_half_pixel_origin(y).round();
        // Keep the unclipped bounds: native sampling must advance past source texels hidden above
        // or left of the frame rather than restarting from the tile's first row or column.
        let unclipped_x0 = (draw_x - 0.5).ceil() as i32;
        let unclipped_y0 = (draw_y - 0.5).ceil() as i32;
        let x0 = unclipped_x0.max(0);
        let y0 = unclipped_y0.max(0);
        let x1 = (draw_x + w - 0.5).ceil().min(self.width as f32) as i32;
        let y1 = (draw_y + h - 0.5).ceil().min(self.height as f32) as i32;
        let (x0, x1) = self.clip_cols(x0, x1);
        let y0 = y0.max(self.write_rows.start as i32);
        let y1 = y1.min(self.write_rows.end as i32);
        if x1 <= x0 || y1 <= y0 {
            // When: x1 or y1 collapsed past its origin the glyph's destination span is
            // empty, so the atlas is never sampled for a row that cannot appear.
            return;
        }
        let atlas_pixels = atlas.pixels_bgra();
        let self_colored = glyph.flags[0] >= 0.5;
        let subpixel_glyph = glyph.flags[1] >= 0.5;
        for yy in y0..y1 {
            let ty = ((yy as f32 + 0.5 - draw_y) / h).clamp(0.0, 0.999_999);
            let sy = src_top + src_h * ty;
            let row = yy as usize * self.width as usize * 4;
            for xx in x0..x1 {
                let tx = ((xx as f32 + 0.5 - draw_x) / w).clamp(0.0, 0.999_999);
                let sx = src_left + src_w * tx;
                // Match the GPU pipeline: glyphs use nearest sampling while
                // inline images retain intentional bilinear scaling.
                let sample = if one_to_one {
                    let sx = ax0 + (xx - unclipped_x0) as u32;
                    let sy = ay0 + (yy - unclipped_y0) as u32;
                    let pixel = bgra_pixel_at(
                        atlas_pixels,
                        atlas_w,
                        sx.min(atlas_w - 1),
                        sy.min(atlas_h - 1),
                    );
                    if self_colored {
                        premultiplied_srgb_bgra_to_linear_rgba(pixel)
                    } else {
                        // When: self_colored is false, preserve the coverage mask's linear channel values.
                        bgra8_to_unorm(pixel)
                    }
                } else {
                    // When: `one_to_one` is false, scaled text still uses nearest sampling within its own tile.

                    // Nearest, clamped to this glyph's own tile. The clamp is
                    // what makes neighbour bleed impossible rather than
                    // merely unlikely.
                    let sx = texel_floor(sx).clamp(ax0 as f32, (ax1 - 1) as f32) as u32;
                    let sy = texel_floor(sy).clamp(ay0 as f32, (ay1 - 1) as f32) as u32;
                    let pixel = bgra_pixel_at(atlas_pixels, atlas_w, sx, sy);
                    if self_colored {
                        premultiplied_srgb_bgra_to_linear_rgba(pixel)
                    } else {
                        // When: self_colored is false, preserve the coverage mask's linear channel values.
                        bgra8_to_unorm(pixel)
                    }
                };
                let dst_off = row + xx as usize * 4;
                if self_colored {
                    // When: self_colored is set, sample is the atlas color decoded to
                    // premultiplied linear RGBA and glyph.color cannot tint it.
                    if sample[3] <= 0.0 {
                        // When: sample alpha is zero the texel is fully transparent, so
                        // blending would cost work and leave the destination unchanged.
                        continue;
                    }
                    blend_premul_linear_over_srgb_bgra(
                        &mut self.pixels[dst_off..dst_off + 4],
                        sample,
                    );
                } else if subpixel_glyph && subpixel_aa != SubpixelAaMode::Off {
                    // When: `subpixel_glyph` is set and `subpixel_aa` is not `Off`, sample RGB is per-channel coverage.
                    if sample[3] <= 0.0 {
                        // When: sample alpha is zero no channel of this texel is covered.
                        continue;
                    }
                    let coverage = if subpixel_aa == SubpixelAaMode::Bgr {
                        sample
                    } else {
                        // When: `subpixel_aa` is not `Bgr`, reorder atlas BGRA bytes into logical RGB coverage.
                        [sample[2], sample[1], sample[0], sample[3]]
                    };
                    blend_subpixel_bgra(
                        &mut self.pixels[dst_off..dst_off + 4],
                        coverage,
                        glyph.color,
                    );
                } else {
                    // When: `self_colored` is false and LCD presentation is inactive, use one scalar coverage value.
                    let cov = if subpixel_glyph {
                        sample[3]
                    } else {
                        // When: `subpixel_glyph` is clear, the atlas sample contains an ordinary scalar mask.
                        grayscale_coverage(sample)
                    };
                    if cov <= 0.0 {
                        // When: cov is zero the texel contributes nothing, so the
                        // premultiplied source would be fully transparent.
                        continue;
                    }
                    let src = [
                        glyph.color[0] * cov,
                        glyph.color[1] * cov,
                        glyph.color[2] * cov,
                        glyph.color[3] * cov,
                    ];
                    blend_premul_linear_over_srgb_bgra(&mut self.pixels[dst_off..dst_off + 4], src);
                }
            }
        }
    }
}

#[cfg(any(target_os = "windows", test))]
fn linear_rgba_to_bgra(color: [f32; 4]) -> [u8; 4] {
    let a = color[3].clamp(0.0, 1.0);
    [
        to_u8(linear_to_srgb(color[2].clamp(0.0, 1.0))),
        to_u8(linear_to_srgb(color[1].clamp(0.0, 1.0))),
        to_u8(linear_to_srgb(color[0].clamp(0.0, 1.0))),
        to_u8(a),
    ]
}

#[cfg(any(target_os = "windows", test))]
fn bgra8_to_unorm(px: [u8; 4]) -> [f32; 4] {
    [px[0] as f32 / 255.0, px[1] as f32 / 255.0, px[2] as f32 / 255.0, px[3] as f32 / 255.0]
}

#[cfg(any(target_os = "windows", test))]
fn premultiplied_srgb_bgra_to_linear_rgba(px: [u8; 4]) -> [f32; 4] {
    let alpha = px[3];
    if alpha == 0 {
        // When: alpha is zero, match GPU upload by discarding invalid encoded RGB before filtering.
        return [0.0; 4];
    }

    [
        premultiplied_srgb_channel_to_linear(px[2], alpha),
        premultiplied_srgb_channel_to_linear(px[1], alpha),
        premultiplied_srgb_channel_to_linear(px[0], alpha),
        alpha as f32 / 255.0,
    ]
}

#[cfg(any(target_os = "windows", test))]
fn premultiplied_srgb_channel_to_linear(encoded_premul: u8, alpha: u8) -> f32 {
    // The fixed 64 KiB table avoids transfer-curve evaluation for every bilinear tap.
    static STAGED_CHANNELS: std::sync::OnceLock<[u8; 256 * 256]> = std::sync::OnceLock::new();
    let staged = STAGED_CHANNELS.get_or_init(|| {
        std::array::from_fn(|index| {
            let alpha = (index >> 8) as u8;
            if alpha == 0 {
                // When: alpha is zero, the staged channel must use canonical transparent black.
                return 0;
            }
            let encoded_premul = index as u8;
            let straight_srgb = (encoded_premul as f64 / alpha as f64).clamp(0.0, 1.0);
            let alpha_linear = alpha as f64 / 255.0;
            let premul_linear = srgb_channel_to_linear(straight_srgb) * alpha_linear;
            linear_channel_to_srgb_u8(premul_linear as f32)
        })
    })[(usize::from(alpha) << 8) | usize::from(encoded_premul)];
    srgb_u8_to_linear_lut()[staged as usize]
}

/// A texel coordinate this close below a texel edge is read as that edge. A cut part's texel
/// coordinates come from rounded atlas coordinates and pixel rectangles, with float error far below
/// it, and GPU samplers resolve 1/256 texel, so a pixel centre on an edge samples one texel whether
/// its glyph is drawn whole or cut.
#[cfg(any(target_os = "windows", test))]
const TEXEL_EDGE_SNAP: f32 = 1.0 / 256.0;

/// The texel holding texel coordinate `coordinate`, reading one within [`TEXEL_EDGE_SNAP`] below an
/// edge as that edge.
#[cfg(any(target_os = "windows", test))]
fn texel_floor(coordinate: f32) -> f32 {
    (coordinate + TEXEL_EDGE_SNAP).floor()
}

/// The glyph origin whose rounding is the pixel a glyph starts on.
pub(crate) fn stabilize_half_pixel_origin(value: f32) -> f32 {
    // NDC reconstruction can place one shared half-pixel edge on opposite sides
    // of `round` for different glyph heights; recover only that numerical noise.
    let nearest_half = (value * 2.0).round() * 0.5;
    if (value - nearest_half).abs() <= 0.001 {
        nearest_half
    } else {
        // When: value differs materially from nearest_half, preserve the intended fraction.
        value
    }
}

#[cfg(test)]
fn sample_atlas_bilinear(pixels: &[u8], width: u32, height: u32, x: f32, y: f32) -> [f32; 4] {
    sample_color_atlas_bilinear_in_rect(pixels, width, height, x, y, (0, 0, width, height))
}

#[cfg(any(target_os = "windows", test))]
fn sample_color_atlas_bilinear_in_rect(
    pixels: &[u8],
    width: u32,
    height: u32,
    x: f32,
    y: f32,
    rect: (u32, u32, u32, u32),
) -> [f32; 4] {
    let (min_x, min_y, max_x, max_y) = rect;
    let max_x = max_x.min(width);
    let max_y = max_y.min(height);
    if width == 0 || height == 0 || pixels.is_empty() || min_x >= max_x || min_y >= max_y {
        // When: the rect collapsed or pixels is empty there is no texel inside this
        // glyph's own tile, and the (max_x - 1) clamp below would underflow.
        return [0.0; 4];
    }
    // Atlas tiles are packed without padding, so both bilinear taps must stay
    // inside this glyph's rectangle instead of borrowing a neighboring tile.
    let x = (x - 0.5).clamp(min_x as f32, (max_x - 1) as f32);
    let y = (y - 0.5).clamp(min_y as f32, (max_y - 1) as f32);
    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1).min(max_x - 1);
    let y1 = (y0 + 1).min(max_y - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let c00 = premultiplied_srgb_bgra_to_linear_rgba(bgra_pixel_at(pixels, width, x0, y0));
    let c10 = premultiplied_srgb_bgra_to_linear_rgba(bgra_pixel_at(pixels, width, x1, y0));
    let c01 = premultiplied_srgb_bgra_to_linear_rgba(bgra_pixel_at(pixels, width, x0, y1));
    let c11 = premultiplied_srgb_bgra_to_linear_rgba(bgra_pixel_at(pixels, width, x1, y1));
    let mut out = [0.0; 4];
    for i in 0..4 {
        let top = c00[i] * (1.0 - fx) + c10[i] * fx;
        let bottom = c01[i] * (1.0 - fx) + c11[i] * fx;
        out[i] = top * (1.0 - fy) + bottom * fy;
    }
    out
}

#[cfg(any(target_os = "windows", test))]
fn bgra_pixel_at(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let off = ((y * width + x) * 4) as usize;
    if off + 4 > pixels.len() {
        // When: off runs past pixels the coordinate lies outside the atlas upload, so a
        // transparent texel is returned rather than panicking on the slice.
        return [0; 4];
    }
    [pixels[off], pixels[off + 1], pixels[off + 2], pixels[off + 3]]
}

#[cfg(any(target_os = "windows", test))]
fn blend_subpixel_bgra(dst: &mut [u8], coverage_rgba: [f32; 4], foreground: [f32; 4]) {
    let alpha = foreground[3].clamp(0.0, 1.0);
    let weights = [
        (coverage_rgba[0] * alpha).clamp(0.0, 1.0),
        (coverage_rgba[1] * alpha).clamp(0.0, 1.0),
        (coverage_rgba[2] * alpha).clamp(0.0, 1.0),
    ];
    let decode = srgb_u8_to_linear_lut();
    let out_r = foreground[0] * coverage_rgba[0] + decode[dst[2] as usize] * (1.0 - weights[0]);
    let out_g = foreground[1] * coverage_rgba[1] + decode[dst[1] as usize] * (1.0 - weights[1]);
    let out_b = foreground[2] * coverage_rgba[2] + decode[dst[0] as usize] * (1.0 - weights[2]);
    dst[0] = linear_channel_to_srgb_u8(out_b);
    dst[1] = linear_channel_to_srgb_u8(out_g);
    dst[2] = linear_channel_to_srgb_u8(out_r);
    let source_alpha = weights.into_iter().fold(0.0_f32, f32::max);
    let destination_alpha = dst[3] as f32 / 255.0;
    dst[3] = to_u8(source_alpha + destination_alpha * (1.0 - source_alpha));
}

#[cfg(any(target_os = "windows", test))]
fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        // When: v is above the linear toe the sRGB transfer curve switches to its gamma
        // segment, which the two pieces are chosen to meet continuously at that value.
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

#[cfg(any(target_os = "windows", test))]
fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(any(target_os = "windows", test))]
fn distance_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let vx = bx - ax;
    let vy = by - ay;
    let wx = px - ax;
    let wy = py - ay;
    let denom = vx * vx + vy * vy;
    let t = if denom <= f32::EPSILON {
        0.0
    } else {
        // When: denom exceeds EPSILON the segment has length, so the projection is
        // clamped to it and the distance measures the segment, not its infinite line.
        ((wx * vx + wy * vy) / denom).clamp(0.0, 1.0)
    };
    let cx = ax + t * vx;
    let cy = ay + t * vy;
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn grayscale_coverage(coverage: [f32; 4]) -> f32 {
    coverage[2] * 0.2126 + coverage[1] * 0.7152 + coverage[0] * 0.0722
}

/// Blend premultiplied linear RGBA over retained BGRA8 framebuffer bytes.
///
/// Destination RGB is sRGB-encoded and destination alpha is linear UNORM. The
/// output decodes RGB, applies source-over once in linear light, re-encodes RGB,
/// and source-overs alpha without applying an sRGB transfer to it.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn blend_premul_linear_over_srgb_bgra(dst: &mut [u8], src: [f32; 4]) {
    let src_alpha = src[3].clamp(0.0, 1.0);
    let inverse_alpha = 1.0 - src_alpha;
    let decode = srgb_u8_to_linear_lut();

    dst[0] = linear_channel_to_srgb_u8(src[2] + decode[dst[0] as usize] * inverse_alpha);
    dst[1] = linear_channel_to_srgb_u8(src[1] + decode[dst[1] as usize] * inverse_alpha);
    dst[2] = linear_channel_to_srgb_u8(src[0] + decode[dst[2] as usize] * inverse_alpha);
    let dst_alpha = dst[3] as f32 / 255.0;
    dst[3] = ((src_alpha + dst_alpha * inverse_alpha) * 255.0).round() as u8;
}

/// Precomputed exact source-over results for one constant premultiplied linear source.
#[cfg(any(target_os = "windows", test))]
pub(crate) struct LinearOverSrgbBgraLut {
    channels: [[u8; 256]; 4],
}

#[cfg(any(target_os = "windows", test))]
impl LinearOverSrgbBgraLut {
    pub(crate) fn new(src: [f32; 4]) -> Self {
        let mut channels = [[0; 256]; 4];
        for value in 0..=u8::MAX {
            let mut dst = [value; 4];
            blend_premul_linear_over_srgb_bgra(&mut dst, src);
            for channel in 0..4 {
                channels[channel][value as usize] = dst[channel];
            }
        }
        Self { channels }
    }

    pub(crate) fn blend(&self, dst: &mut [u8]) {
        dst[0] = self.channels[0][dst[0] as usize];
        dst[1] = self.channels[1][dst[1] as usize];
        dst[2] = self.channels[2][dst[2] as usize];
        dst[3] = self.channels[3][dst[3] as usize];
    }
}

pub(crate) fn linear_channel_to_srgb_u8(channel: f32) -> u8 {
    static THRESHOLDS: std::sync::OnceLock<[f32; 255]> = std::sync::OnceLock::new();
    let thresholds = THRESHOLDS.get_or_init(|| {
        std::array::from_fn(|index| srgb_channel_to_linear((index as f64 + 0.5) / 255.0) as f32)
    });
    // Keep this fixed-table search in the pixel module: a shared slice generic can become a per-channel call without LTO.
    let channel = channel.clamp(0.0, 1.0);
    let mut span = thresholds.len();
    let mut base = 0;
    while span > 1 {
        let half = span / 2;
        let middle = base + half;
        // A fixed number of probes keeps the color-dependent choice selectable rather than changing loop length.
        base = if channel >= thresholds[middle] { middle } else { base };
        span -= half;
    }
    (base + usize::from(channel >= thresholds[base])) as u8
}

#[cfg(test)]
#[path = "software_frame_tests.rs"]
mod software_frame_tests;

#[cfg(test)]
#[path = "software_frame_pixels_tests.rs"]
mod software_frame_pixels_tests;

#[cfg(test)]
#[path = "software_frame_damage_tests.rs"]
mod software_frame_damage_tests;
