use super::*;

// The public preflight must agree with the renderer at both sides of the dimension,
// BGRA-byte and lower device ceilings, without configuring or allocating a surface.
#[test]
fn mcp_input_surface_preflight_matches_renderer_limits() {
    let axis = MAX_SURFACE_DIMENSION;
    let height = (MAX_SURFACE_BYTES / (4 * u64::from(axis))) as u32;
    for (width_px, height_px, device_limit, accepted) in [
        (axis, height, u32::MAX, true),
        (height, axis, u32::MAX, true),
        (axis + 1, 100, u32::MAX, false),
        (200, axis + 1, u32::MAX, false),
        (axis, height + 1, axis, false),
        (2048, 2048, 2048, true),
        (2049, 100, 2048, false),
        (200, 2049, 2048, false),
        (u32::MAX, u32::MAX, u32::MAX, false),
    ] {
        let actual = crate::core::surface_size_supported(width_px, height_px, device_limit);
        assert_eq!(actual, accepted, "{width_px}x{height_px} on {device_limit}");
        assert_eq!(actual, validated_surface_size(width_px, height_px, device_limit).is_some());
    }
}
