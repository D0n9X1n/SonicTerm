//! Ordered quad, glyph and image vertex emission for the presentation pipeline.

use super::*;

#[cfg(test)]
thread_local! {
    // Count full material initializations separately from changes to vertex coordinates.
    static MATERIAL_QUADS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    // Count changed slots, not the number of input instances.
    pub(super) static ENCODED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

// The CPU scratch mirrors the vertex buffer at identical painter offsets. Track a
// bounded number of changed runs; fragmented tails share one write instead of one per cell.
#[derive(Default)]
pub(super) struct VertexBatch {
    pub(super) vertices: Vec<Vertex>,
    used: usize,
    pub(super) writes: smallvec::SmallVec<[std::ops::Range<usize>; 4]>,
    pub(super) scissor: Option<sonicterm_render_model::PixelRect>,
}

impl VertexBatch {
    pub(super) fn new(vertices: Vec<Vertex>) -> Self {
        Self { vertices, ..Self::default() }
    }

    fn changed(&mut self, start: usize) {
        #[cfg(test)]
        ENCODED.set(ENCODED.get() + 1);
        let full = self.writes.len() == self.writes.inline_size();
        if let Some(last) = self.writes.last_mut().filter(|last| full || last.end == start) {
            last.end = self.used;
        } else {
            // When: writes still has room, keep unchanged gaps out of the upload.
            self.writes.push(start..self.used);
        }
    }
}

/// Count only emitted vertices for the replacement and blended draws. Degenerate
/// primitives and geometry outside a retained scissor consume no slots.
pub(super) fn assemble_vertices(
    out: &mut VertexBatch,
    reset: Option<&QuadInstance>,
    pane_fills: &[QuadInstance],
    layers: &PipelineLayers<'_>,
    surface_w: f32,
    surface_h: f32,
    subpixel_aa: SubpixelAaMode,
) -> usize {
    push_quad_instances(out, reset.map(std::slice::from_ref).unwrap_or(&[]), surface_w, surface_h);
    push_quad_instances(out, pane_fills, surface_w, surface_h);
    let reset_vertices = out.used;
    push_quad_instances(out, layers.quads, surface_w, surface_h);
    push_image_instances(out, layers.images, surface_w, surface_h);
    push_glyph_instances(out, layers.glyphs, surface_w, surface_h, subpixel_aa);
    push_quad_instances(out, layers.overlay_quads, surface_w, surface_h);
    push_glyph_instances(out, layers.overlay_glyphs, surface_w, surface_h, subpixel_aa);
    out.vertices.truncate(out.used);
    reset_vertices
}

/// Index ranges for the reset draw and the main draw, from emitted vertex counts only.
pub(crate) fn draw_index_ranges(
    reset_vertices: usize,
    total_vertices: usize,
) -> (std::ops::Range<u32>, std::ops::Range<u32>) {
    let reset_indices = (reset_vertices / VERTICES_PER_QUAD * INDICES_PER_QUAD) as u32;
    let total_indices = (total_vertices / VERTICES_PER_QUAD * INDICES_PER_QUAD) as u32;
    (0..reset_indices, reset_indices..total_indices)
}

pub(super) fn push_image_instances(
    out: &mut VertexBatch,
    images: &[ImageInstance],
    sw: f32,
    sh: f32,
) {
    for image in images {
        let [x, y, w, h] = image.rect_px;
        if w <= 0.0 || h <= 0.0 {
            // When: `w` or `h` is empty, no image fragments can be produced.
            continue;
        }
        push_rect_vertices(
            out,
            x,
            y,
            w,
            h,
            sw,
            sh,
            [1.0; 4],
            IS_IMAGE,
            image.uv,
            image.sample_uv,
            0.0,
        );
    }
}

pub(super) fn push_glyph_instances(
    out: &mut VertexBatch,
    glyphs: &[GlyphInstance],
    sw: f32,
    sh: f32,
    subpixel_aa: SubpixelAaMode,
) {
    for g in glyphs {
        let Some((x, y, w, h)) = ndc_rect_to_pixels(g.rect, sw, sh) else {
            // When: ndc_rect_to_pixels returns None the surface has zero extent, so this
            // glyph is dropped instead of scaled against a zero-sized frame.
            continue;
        };
        if w <= 0.0 || h <= 0.0 {
            // When: w or h is not positive the quad is degenerate or inverted, adding no
            // fragments while still consuming vertices and indices in the batch.
            continue;
        }
        let color = g.color;
        let has_color = if g.flags[0] >= 0.5 {
            IS_COLOR_EMOJI
        } else if g.flags[1] >= 0.5 {
            // When: `g.flags[1]` marks a subpixel mask, `subpixel_aa` selects its presentation classification.
            match subpixel_aa {
                SubpixelAaMode::Off => IS_GLYPH,
                SubpixelAaMode::Rgb => IS_SUBPIXEL_RGB,
                SubpixelAaMode::Bgr => IS_SUBPIXEL_BGR,
            }
        } else {
            // When: no flags bit is set, so the glyph is monochrome: atlas alpha is coverage
            // and the shader scales fg_color by it, then applies foreground_text_hsb.
            IS_GLYPH
        };
        push_rect_vertices(out, x, y, w, h, sw, sh, color, has_color, g.uv, [0.0; 4], 0.0);
    }
}

pub(super) fn push_quad_instances(out: &mut VertexBatch, quads: &[QuadInstance], sw: f32, sh: f32) {
    for q in quads {
        let Some((x, y, w, h)) = ndc_rect_to_pixels(q.rect, sw, sh) else {
            // When: ndc_rect_to_pixels returns None the surface has zero extent, so this
            // quad is dropped instead of scaled against a zero-sized frame.
            continue;
        };
        if w <= 0.0 || h <= 0.0 {
            // When: w or h is not positive the quad is degenerate or inverted, adding no
            // fragments while still consuming vertices and indices in the batch.
            continue;
        }
        let kind = if q.line_thickness_px > 0.0 {
            IS_LINE
        } else if q.radius_px > 0.0 {
            // When: radius_px is positive the shader evaluates a rounded-rect distance
            // field, so the corners stay antialiased instead of squared off.
            IS_ROUNDED_RECT
        } else {
            // When: neither line_thickness_px nor radius_px is set the quad is a plain
            // fill, so the shader emits fg_color with no distance-field pass.
            IS_SOLID_COLOR
        };
        let size = if q.size_px[0] > 0.0 && q.size_px[1] > 0.0 {
            q.size_px
        } else {
            // When: size_px is unset the pixel extent w and h stand in, keeping the
            // distance field in the same units the vertices were built from.
            [w, h]
        };
        let local = [-size[0] * 0.5, -size[1] * 0.5, size[0] * 0.5, size[1] * 0.5];
        let (params, mix_value) = if kind == IS_LINE {
            ([q.line_a[0], q.line_a[1], q.line_b[0], q.line_b[1]], q.line_thickness_px)
        } else {
            // When: kind is not a line, the shader takes SDF dimensions rather than endpoints.
            ([size[0], size[1], q.radius_px, q.line_thickness_px], 0.0)
        };
        push_rect_vertices(out, x, y, w, h, sw, sh, q.color, kind, local, params, mix_value);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn push_rect_vertices(
    out: &mut VertexBatch,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    sw: f32,
    sh: f32,
    color: [f32; 4],
    has_color: f32,
    [tex_left, tex_top, tex_right, tex_bottom]: [f32; 4],
    params: [f32; 4],
    mix_value: f32,
) {
    if let Some(clip) = out.scissor {
        // When: scissor is known, allow a pixel for projection rounding and test the
        // primitive, not its pane: ink and decorations can reach across a split.
        if x + w < clip.x as f32 - 1.0
            || x > clip.right() as f32 + 1.0
            || y + h < clip.y as f32 - 1.0
            || y > clip.bottom() as f32 + 1.0
        {
            // When: the entire rectangle misses clip, the scissor would discard every fragment.
            return;
        }
    }
    let left = x - sw * 0.5;
    let right = x + w - sw * 0.5;
    let top = y - sh * 0.5;
    let bottom = y + h - sh * 0.5;
    let start = out.used;
    out.used += VERTICES_PER_QUAD;
    let positions = [[left, top], [right, top], [left, bottom], [right, bottom]];
    let tex = [
        [tex_left, tex_top],
        [tex_right, tex_top],
        [tex_left, tex_bottom],
        [tex_right, tex_bottom],
    ];
    // All four corners share material and constant HSV. Opposite corners determine
    // the other two positions and UVs exactly; compare bits, not hashes or tolerances.
    if let Some(prior) = out.vertices.get_mut(start..out.used) {
        // When: prior covers the complete slot, reuse any identical material in place.
        let first = &prior[0];
        let last = &prior[3];
        if first.fg_color.map(f32::to_bits) == color.map(f32::to_bits)
            && first.alt_color.map(f32::to_bits) == params.map(f32::to_bits)
            && first.has_color.to_bits() == has_color.to_bits()
            && first.mix_value.to_bits() == mix_value.to_bits()
        {
            // When: first matches all material fields, only the coordinates can differ.
            if first.position.map(f32::to_bits) == positions[0].map(f32::to_bits)
                && last.position.map(f32::to_bits) == positions[3].map(f32::to_bits)
                && first.tex.map(f32::to_bits) == tex[0].map(f32::to_bits)
                && last.tex.map(f32::to_bits) == tex[3].map(f32::to_bits)
            {
                // When: first and last also match in position and tex, no upload is needed.
                return;
            }
            for (index, vertex) in prior.iter_mut().enumerate() {
                vertex.position = positions[index];
                vertex.tex = tex[index];
            }
            // The GPU still needs the entire changed slot, including its retained material.
            out.changed(start);
            return;
        }
    }
    out.changed(start);
    #[cfg(test)]
    MATERIAL_QUADS.set(MATERIAL_QUADS.get() + 1);
    let encoded: [Vertex; VERTICES_PER_QUAD] = std::array::from_fn(|index| Vertex {
        position: positions[index],
        tex: tex[index],
        fg_color: color,
        alt_color: params,
        hsv: [1.0; 3],
        has_color,
        mix_value,
    });
    if start == out.vertices.len() {
        out.vertices.extend_from_slice(&encoded);
    } else {
        // When: start names an existing quad, overwrite only its four vertices in place.
        out.vertices[start..out.used].copy_from_slice(&encoded);
    }
}

pub(crate) fn ndc_rect_to_pixels(rect: [f32; 4], sw: f32, sh: f32) -> Option<(f32, f32, f32, f32)> {
    if sw <= 0.0 || sh <= 0.0 {
        // When: sw or sh is not positive the surface has no pixel extent and no NDC
        // mapping exists, so every caller skips the primitive instead of scaling by zero.
        return None;
    }
    let x = (rect[0] + 1.0) * 0.5 * sw;
    let w = rect[2] * 0.5 * sw;
    let h = rect[3] * 0.5 * sh;
    let top_ndc = rect[1] + rect[3];
    let y = (1.0 - top_ndc) * 0.5 * sh;
    Some((x, y, w, h))
}

pub(super) fn build_indices(quad_count: usize) -> Vec<u32> {
    let mut out = Vec::with_capacity(quad_count * INDICES_PER_QUAD);
    for q in 0..quad_count {
        let base = (q * VERTICES_PER_QUAD) as u32;
        out.extend_from_slice(&[
            base + V_TOP_LEFT,
            base + V_TOP_RIGHT,
            base + V_BOT_LEFT,
            base + V_TOP_RIGHT,
            base + V_BOT_LEFT,
            base + V_BOT_RIGHT,
        ]);
    }
    out
}

pub(super) fn orthographic_projection(sw: f32, sh: f32) -> [[f32; 4]; 4] {
    // Matches WezTerm's pixel-space projection:
    // left=-w/2, right=w/2, bottom=h/2, top=-h/2.
    [
        [2.0 / sw, 0.0, 0.0, 0.0],
        [0.0, -2.0 / sh, 0.0, 0.0],
        [0.0, 0.0, -1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

#[cfg(test)]
#[path = "wezterm_pipeline_vertices_tests.rs"]
mod wezterm_pipeline_vertices_tests;
