//! Presentation vertex geometry and glyph color flag contracts.

use super::*;

/// Line geometry must not overwrite the color transform carried by each vertex.
#[test]
pub(super) fn line_vertices_keep_geometry_out_of_hsv() {
    let color = [0.0, 1.0, 1.0, 1.0];
    let line_a = [-5.0, -2.0];
    let line_b = [7.0, 3.0];
    let thickness = 2.5;
    let line = QuadInstance::line(
        crate::quad::px_to_ndc(2.0, 3.0, 16.0, 10.0, 32.0, 24.0),
        color,
        [16.0, 10.0],
        line_a,
        line_b,
        thickness,
    );
    let mut batch = VertexBatch::default();

    push_quad_instances(&mut batch, &[line], 32.0, 24.0);

    let vertices = batch.vertices;
    assert_eq!(vertices.len(), VERTICES_PER_QUAD);
    for vertex in vertices {
        assert_eq!(vertex.has_color, IS_LINE);
        assert_eq!(vertex.alt_color, [line_a[0], line_a[1], line_b[0], line_b[1]]);
        assert_eq!(vertex.mix_value, thickness);
        assert_eq!(vertex.hsv, [1.0, 1.0, 1.0]);
        assert_eq!(vertex.fg_color, color);
    }
}

/// Moving line geometry out of HSV must leave the ordinary glyph transform contract intact.
#[test]
pub(super) fn glyph_vertices_retain_foreground_hsv_contract() {
    let color = [0.2, 0.3, 0.4, 1.0];
    let glyph = GlyphInstance {
        rect: crate::quad::px_to_ndc(1.0, 2.0, 4.0, 6.0, 16.0, 12.0),
        uv: [0.0, 0.0, 1.0, 1.0],
        color,
        flags: [0.0; 4],
    };
    let mut batch = VertexBatch::default();

    push_glyph_instances(
        &mut batch,
        &[glyph],
        16.0,
        12.0,
        sonicterm_render_model::boundary::cfg::config::SubpixelAaMode::Off,
    );

    let vertices = batch.vertices;
    assert_eq!(vertices.len(), VERTICES_PER_QUAD);
    for vertex in vertices {
        assert_eq!(vertex.has_color, IS_GLYPH);
        assert_eq!(vertex.hsv, [1.0, 1.0, 1.0]);
        assert_eq!(vertex.fg_color, color);
    }
    assert!(SHADER.contains("hsv *= uniforms.foreground_text_hsb;"));
}

/// LCD policy reclassifies only ordinary subpixel glyphs and preserves higher-priority kinds.
#[test]
pub(super) fn subpixel_vertex_kind_respects_mode_and_primitive_precedence() {
    use sonicterm_render_model::boundary::cfg::config::SubpixelAaMode::{Bgr, Off, Rgb};

    let instance = |flags| GlyphInstance {
        rect: crate::quad::px_to_ndc(1.0, 2.0, 4.0, 6.0, 16.0, 12.0),
        uv: [0.0, 0.0, 1.0, 1.0],
        color: [0.2, 0.3, 0.4, 1.0],
        flags,
    };
    let kind = |glyph: GlyphInstance, mode| {
        let mut batch = VertexBatch::default();
        push_glyph_instances(&mut batch, &[glyph], 16.0, 12.0, mode);
        batch.vertices[0].has_color
    };

    assert_eq!(kind(instance([0.0, 1.0, 0.0, 0.0]), Off), IS_GLYPH);
    assert_eq!(kind(instance([0.0, 1.0, 0.0, 0.0]), Rgb), IS_SUBPIXEL_RGB);
    assert_eq!(kind(instance([0.0, 1.0, 0.0, 0.0]), Bgr), IS_SUBPIXEL_BGR);
    assert_eq!(kind(instance([1.0, 1.0, 0.0, 0.0]), Rgb), IS_COLOR_EMOJI);
    let image = ImageInstance {
        rect_px: [1.0, 2.0, 4.0, 6.0],
        uv: [0.25, 0.25, 0.5, 0.75],
        sample_uv: [0.0, 0.0, 1.0, 1.0],
    };
    let mut batch = VertexBatch::default();
    push_image_instances(&mut batch, &[image], 16.0, 12.0);
    let vertices = batch.vertices;
    assert!(vertices.iter().all(|vertex| vertex.has_color == IS_IMAGE));
    assert!(vertices.iter().all(|vertex| vertex.alt_color == image.sample_uv));
    assert_eq!(vertices[0].tex, [0.25, 0.25]);
    assert_eq!(vertices[3].tex, [0.5, 0.75]);
}

// A scrolling glyph and an atlas remap change the upload but not the shared material.
// Signed zero in the foreground makes a bitwise material change without changing its value.
#[test]
fn present_work_patches_only_coordinates_for_matching_material() {
    let glyph = GlyphInstance {
        rect: crate::quad::px_to_ndc(1.0, 1.0, 6.0, 6.0, 16.0, 16.0),
        uv: [0.0, 0.0, 0.5, 0.5],
        color: [0.0, 1.0, 1.0, 1.0],
        flags: [0.0; 4],
    };
    let build = |prior, glyphs: &[GlyphInstance]| {
        let mut batch = VertexBatch::new(prior);
        MATERIAL_QUADS.set(0);
        push_glyph_instances(&mut batch, glyphs, 16.0, 16.0, SubpixelAaMode::Off);
        (batch, MATERIAL_QUADS.get())
    };
    let (before, cold_count) = build(Vec::new(), &[glyph; 4]);
    assert_eq!(cold_count, 4);
    let mut changed = [glyph; 4];
    changed[0].rect[1] += 0.25;
    changed[1].uv[2] = 0.75;
    changed[2].color[0] = -0.0;
    let (warm, material_count) = build(before.vertices, &changed);
    let (fresh, _) = build(Vec::new(), &changed);
    assert_eq!(
        bytemuck::cast_slice::<_, u8>(&warm.vertices),
        bytemuck::cast_slice::<_, u8>(&fresh.vertices)
    );
    assert_eq!(warm.writes.len(), 1);
    assert_eq!(warm.writes[0], 0..3 * VERTICES_PER_QUAD);
    assert_eq!(material_count, 1);
}

// Verify each material independently. A match on position and color alone would
// replay obsolete texture samples, LCD masks or a line with different endpoints.
#[test]
fn retained_vertex_work_uses_exact_shader_inputs_for_mixed_layers() {
    let rect = crate::quad::px_to_ndc(1.0, 1.0, 6.0, 6.0, 8.0, 8.0);
    let line = QuadInstance::line(rect, [1.0; 4], [6.0; 2], [-2.0; 2], [2.0; 2], 1.0);
    let image = ImageInstance {
        rect_px: [1.0, 1.0, 6.0, 6.0],
        uv: [0.0, 0.0, 0.5, 0.5],
        sample_uv: [0.0, 0.0, 0.75, 0.75],
    };
    let glyph = GlyphInstance { rect, uv: image.uv, color: [1.0; 4], flags: [0.0, 1.0, 0.0, 0.0] };
    let build = |prior, change| {
        let (mut quad, mut tile, mut text) = (line, image, glyph);
        match change {
            "endpoint" => quad.line_b[1] = 1.0,
            "stroke" => quad.line_thickness_px = 2.0,
            "local" => quad.size_px[1] = 5.0,
            "sample" => tile.sample_uv[2] = 0.625,
            "image" => tile.uv[0] = 0.125,
            "uv" => text.uv[3] = 0.375,
            "kind" => text.flags[0] = 1.0,
            _ => {}
        }
        let mode = if change == "lcd" { SubpixelAaMode::Bgr } else { SubpixelAaMode::Rgb };
        let mut batch = VertexBatch::new(prior);
        push_quad_instances(&mut batch, &[quad], 8.0, 8.0);
        push_image_instances(&mut batch, &[tile], 8.0, 8.0);
        push_glyph_instances(&mut batch, &[text], 8.0, 8.0, mode);
        batch
    };
    let baseline = build(Vec::new(), "same").vertices;
    assert!(build(baseline.clone(), "same").writes.is_empty());
    for (slot, changes) in [
        (0, &["endpoint", "stroke", "local"][..]),
        (1, &["sample", "image"][..]),
        (2, &["uv", "kind", "lcd"][..]),
    ] {
        for &change in changes {
            let warm = build(baseline.clone(), change);
            let fresh = build(Vec::new(), change);
            assert_eq!(warm.writes.len(), 1);
            assert_eq!(warm.writes[0], slot * VERTICES_PER_QUAD..(slot + 1) * VERTICES_PER_QUAD);
            assert_eq!(
                bytemuck::cast_slice::<_, u8>(&warm.vertices),
                bytemuck::cast_slice::<_, u8>(&fresh.vertices),
                "{change}"
            );
        }
    }
}

// More disjoint changes than inline ranges must still cover the last edit. The
// unchanged slots in the merged tail retain their original byte representation.
#[test]
fn retained_vertex_work_bounds_fragmented_uploads_without_dropping_edits() {
    let mut quads = [QuadInstance::sharp([-1.0, -1.0, 1.0, 1.0], [1.0; 4]); 12];
    let mut before = VertexBatch::default();
    push_quad_instances(&mut before, &quads, 8.0, 8.0);
    for quad in quads.iter_mut().step_by(2) {
        quad.color[1] = 0.0;
    }
    let mut warm = VertexBatch::new(before.vertices.clone());
    push_quad_instances(&mut warm, &quads, 8.0, 8.0);
    assert!(!warm.writes.spilled());
    assert_eq!(&warm.writes[..], &[0..4, 8..12, 16..20, 24..44]);
    for range in warm.writes {
        before.vertices[range.clone()].copy_from_slice(&warm.vertices[range]);
    }
    let mut fresh = VertexBatch::default();
    push_quad_instances(&mut fresh, &quads, 8.0, 8.0);
    assert_eq!(
        bytemuck::cast_slice::<_, u8>(&before.vertices),
        bytemuck::cast_slice::<_, u8>(&fresh.vertices)
    );
}

/// The dual-source shader carries independent source color and destination attenuation factors.
#[test]
pub(super) fn dual_source_shader_declares_two_blend_sources_and_subpixel_weights() {
    let shader = shader_source(true);

    assert!(shader.contains("enable dual_source_blending;"));
    assert!(shader.contains("@location(0) @blend_src(0) color"));
    assert!(shader.contains("@location(0) @blend_src(1) factor"));
    assert!(shader.contains("coverage * transformed_foreground.a"));
    assert!(shader.contains("transformed_foreground.rgb * coverage"));
}

/// Primitive kind is categorical state and must never be perspective-interpolated.
#[test]
pub(super) fn primitive_kind_uses_flat_interpolation() {
    assert!(SHADER.contains("@location(4) @interpolate(flat) has_color: f32,"));
}

/// Line antialiasing must keep smoothstep edges ordered when derivatives are zero.
#[test]
pub(super) fn line_antialiasing_has_a_positive_derivative_floor() {
    assert!(SHADER.contains("let w = max(fwidth(d), 1.0e-4);"));
}
