//! Quad instances: axis-aligned colored rectangles for the cursor, selection
//! highlight and chrome, in normalized device coordinates. The presentation
//! pipeline draws them with the glyphs.
//!
//! Each instance is a `rect` in NDC plus an RGBA color. The pipeline also
//! supports a per-instance SDF rounded-rect cutoff: when `radius_px > 0`
//! the fragment shader computes a signed distance against the rounded
//! interior and smoothsteps the edge for 1 px of AA. `size_px` is the
//! rectangle's size in **physical pixels** (needed because NDC alone has
//! no notion of "1 pixel"). For sharp rectangles set `radius_px = 0` and
//! `size_px = [0, 0]` and the shader skips the SDF math.

use bytemuck::{Pod, Zeroable};

/// One quad instance — what the vertex stage reads per draw — packing a
/// rectangle, color, and optional rounded-rect / line-segment SDF parameters
/// into the layout the WGSL shader expects.
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable, Debug)]
pub struct QuadInstance {
    /// Rectangle as `[x, y, w, h]` in NDC ([-1, 1]).
    pub rect: [f32; 4],
    /// Premultiplied-alpha RGBA fill color in linear space.
    pub color: [f32; 4],
    /// Rectangle width/height in physical pixels (used by the SDF path).
    /// `[0.0, 0.0]` (the default) keeps the sharp-rect path.
    pub size_px: [f32; 2],
    /// Corner radius in physical pixels. `0.0` (default) skips the SDF
    /// rounded-rect path and the quad renders sharp like before.
    pub radius_px: f32,
    /// Line-segment stroke thickness in physical pixels. When `> 0` the
    /// fragment shader takes the line-SDF path and renders an
    /// anti-aliased capsule between [`Self::line_a`] and [`Self::line_b`]
    /// instead of the rounded-rect path. `0.0` (default) keeps the
    /// legacy behaviour.
    pub line_thickness_px: f32,
    /// Line segment endpoint A, in local pixel coordinates **relative to
    /// the rect center** (same frame as the shader's `local` varying).
    /// Only consulted when `line_thickness_px > 0`.
    pub line_a: [f32; 2],
    /// Line segment endpoint B, in local pixel coordinates **relative to
    /// the rect center**. Only consulted when `line_thickness_px > 0`.
    pub line_b: [f32; 2],
}

impl Default for QuadInstance {
    fn default() -> Self {
        Self {
            rect: [0.0; 4],
            color: [0.0; 4],
            size_px: [0.0; 2],
            radius_px: 0.0,
            line_thickness_px: 0.0,
            line_a: [0.0; 2],
            line_b: [0.0; 2],
        }
    }
}

impl QuadInstance {
    /// Sharp-edged rectangle (the legacy default).
    #[must_use]
    pub fn sharp(rect: [f32; 4], color: [f32; 4]) -> Self {
        debug_assert!(
            is_premultiplied_linear_rgba(color),
            "sharp quad color must be finite premultiplied linear RGBA: {color:?}"
        );
        Self { rect, color, ..Default::default() }
    }

    /// Rounded rectangle in physical pixels. `size_px` is the rect's size
    /// in physical pixels (must match the NDC `rect` size).
    #[must_use]
    pub fn rounded(rect: [f32; 4], color: [f32; 4], size_px: [f32; 2], radius_px: f32) -> Self {
        debug_assert!(
            is_premultiplied_linear_rgba(color),
            "rounded quad color must be finite premultiplied linear RGBA: {color:?}"
        );
        Self { rect, color, size_px, radius_px, ..Default::default() }
    }

    /// Anti-aliased line segment (rounded-cap capsule) inside the given
    /// bounding-box quad. `rect`/`size_px` describe a bounding box that
    /// fully contains the stroked segment (endpoints +/- thickness/2 +
    /// 1 px AA padding). `line_a` and `line_b` are pixel offsets from the
    /// rect's center. `thickness_px` is the stroke width.
    ///
    /// The fragment shader computes the signed distance to the segment
    /// and smoothsteps a 1-pixel AA band, so diagonals render smooth on
    /// HiDPI without the staircase artifacts a binary 8x8 mask produces.
    #[must_use]
    pub fn line(
        rect: [f32; 4],
        color: [f32; 4],
        size_px: [f32; 2],
        line_a: [f32; 2],
        line_b: [f32; 2],
        thickness_px: f32,
    ) -> Self {
        debug_assert!(
            is_premultiplied_linear_rgba(color),
            "line quad color must be finite premultiplied linear RGBA: {color:?}"
        );
        Self {
            rect,
            color,
            size_px,
            radius_px: 0.0,
            line_thickness_px: thickness_px,
            line_a,
            line_b,
        }
    }
}

/// Replace a premultiplied color's opacity while preserving its straight hue.
#[must_use]
pub(crate) fn with_premultiplied_alpha(color: [f32; 4], alpha: f32) -> [f32; 4] {
    let alpha = alpha.clamp(0.0, 1.0);
    let old_alpha = color[3];
    if old_alpha <= 0.0 {
        // When: `old_alpha <= 0.0`, no straight hue can be recovered from the source.
        return [0.0, 0.0, 0.0, alpha];
    }
    let scale = alpha / old_alpha;
    [color[0] * scale, color[1] * scale, color[2] * scale, alpha]
}

/// Multiply a premultiplied color's RGBA components by a clamped opacity factor.
#[must_use]
pub(crate) fn scale_premultiplied_alpha(color: [f32; 4], factor: f32) -> [f32; 4] {
    let factor = factor.clamp(0.0, 1.0);
    [color[0] * factor, color[1] * factor, color[2] * factor, color[3] * factor]
}

/// Return whether all channels form finite premultiplied linear RGBA.
#[must_use]
pub(crate) fn is_premultiplied_linear_rgba(color: [f32; 4]) -> bool {
    const TOLERANCE: f32 = 1.0e-6;
    let alpha = color[3];
    color.into_iter().all(f32::is_finite)
        && (0.0..=1.0).contains(&alpha)
        && color[..3].iter().all(|channel| *channel >= -TOLERANCE && *channel <= alpha + TOLERANCE)
}

/// Assert that every authored quad in one render layer satisfies the blend contract.
#[cfg(debug_assertions)]
pub(crate) fn debug_assert_premultiplied_quads(layer: &str, quads: &[QuadInstance]) {
    for (index, quad) in quads.iter().enumerate() {
        debug_assert!(
            is_premultiplied_linear_rgba(quad.color),
            "{layer} quad {index} must be finite premultiplied linear RGBA: {:?}",
            quad.color
        );
    }
}

/// Convert a straight-alpha `[r, g, b, a]` color into premultiplied form
/// (`[r*a, g*a, b*a, a]`).
///
/// [`QuadInstance::color`] is documented as premultiplied and the
/// pipeline blends with `src=One, dst=OneMinusSrcAlpha`. Local
/// straight-linear arrays such as the pane-focus flash must pass through this helper before reaching a
/// `QuadInstance`; hex colors use the premultiplied converter instead.
///
/// Opaque colors (`a == 1.0`) pass through unchanged — premultiplying
/// by 1.0 is the identity, so it's safe (and a no-op) to wrap every
/// call site if in doubt.
#[must_use]
#[inline]
pub fn premultiply(rgba: [f32; 4]) -> [f32; 4] {
    let a = rgba[3];
    [rgba[0] * a, rgba[1] * a, rgba[2] * a, a]
}

/// Convert a pixel rect to NDC (Y-flipped: pixel y=0 is top, NDC y=1 is top).
pub fn px_to_ndc(x: f32, y: f32, w: f32, h: f32, sw: f32, sh: f32) -> [f32; 4] {
    let nx = (x / sw) * 2.0 - 1.0;
    let ny = 1.0 - (y / sh) * 2.0 - (h / sh) * 2.0;
    let nw = (w / sw) * 2.0;
    let nh = (h / sh) * 2.0;
    [nx, ny, nw, nh]
}

#[cfg(test)]
#[path = "quad_tests.rs"]
mod quad_tests;
