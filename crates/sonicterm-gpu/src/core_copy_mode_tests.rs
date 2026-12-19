//! Renderer copy mode contracts, sharing one root fixture owner.

use super::super::core_tests::*;
use super::*;

#[test]
fn selection_quads_follow_absolute_text_through_viewport_scroll() {
    let selection = selection_for_rows(10, 11);
    let at_ten = selection_quad_rects(&selection, 10, 4, 8, 0.0, 0.0, 10.0, 20.0, &[]);
    let at_nine = selection_quad_rects(&selection, 9, 4, 8, 0.0, 0.0, 10.0, 20.0, &[]);

    assert_eq!(at_ten.len(), 2);
    assert_eq!(at_nine.len(), 2);
    assert_eq!(at_nine[0].1 - at_ten[0].1, 20.0);
    assert_eq!(at_nine[1].1 - at_ten[1].1, 20.0);
}

#[test]
fn selection_quads_are_absent_when_the_range_is_outside_the_viewport() {
    let above = selection_for_rows(2, 4);
    let below = selection_for_rows(20, 22);

    assert!(selection_quad_rects(&above, 10, 4, 8, 0.0, 0.0, 10.0, 20.0, &[]).is_empty());
    assert!(selection_quad_rects(&below, 10, 4, 8, 0.0, 0.0, 10.0, 20.0, &[]).is_empty());
}

#[test]
fn selection_quad_walk_is_bounded_by_viewport_rows() {
    let huge = selection_for_rows(0, u64::MAX);
    let rects = selection_quad_rects(&huge, 1_000_000, 12, 8, 0.0, 0.0, 10.0, 20.0, &[]);
    assert_eq!(rects.len(), 12);
}

/// The public helper owns unclipped rectangles. Drawing into reserved storage must not build
/// that list. Supply explicit pixel edges so a fractional pitch distinguishes cache and fallback.
#[test]
fn selection_storage_emits_clipped_quads_without_scratch() {
    let geometry = SelectionGeometry {
        view_top_abs: 10,
        grid_size: (4, 5),
        origin: (10.25, 4.0),
        cell_size: (7.5, 10.0),
        clip: (12.0, 16.0, 31.0, 24.0),
        surface: (128.0, 64.0),
    };
    let selection = selection_for_rows(11, 13);
    let color = [0.25, 0.0, 0.5, 0.5];
    let mut quads = Vec::with_capacity(4);
    let snapped = [10.0, 18.0, 25.0, 33.0, 40.0, 48.0];
    let cases = [(&snapped[..], 10.0, 18.0, 33.0, 48.0), (&[][..], 10.25, 17.75, 32.75, 47.75)];
    let allocations = cases.map(|(edges, left, first_left, last_right, right)| {
        let (rects, cold): (Vec<_>, _) = crate::lib_tests::allocations_of(|| {
            selection_quad_rects(&selection, 10, 4, 5, 10.25, 4.0, 7.5, 10.0, edges)
        });
        assert!(cold > 0, "the counter observes the owned rectangle list");
        assert_eq!(
            rects,
            [
                (first_left, 14.0, right - first_left, 10.0),
                (left, 24.0, right - left, 10.0),
                (left, 34.0, last_right - left, 10.0),
            ]
        );
        quads.clear();
        let ((), calls) = crate::lib_tests::allocations_of(|| {
            push_selection_quads(&mut quads, &selection, &geometry, edges, color);
        });
        // Slots 1..=3 cross the top, both sides and bottom of the pane clip.
        let clipped = [
            (first_left, 16.0, 43.0 - first_left, 8.0),
            (12.0, 24.0, 31.0, 10.0),
            (12.0, 34.0, last_right - 12.0, 6.0),
        ];
        assert_eq!(quads.len(), clipped.len());
        for (quad, (left, top, width, height)) in quads.iter().zip(clipped) {
            assert_eq!(quad.rect, px_to_ndc(left, top, width, height, 128.0, 64.0));
            assert_eq!(quad.color, color);
        }
        calls
    });
    assert_eq!(allocations, [0, 0], "snapped and raw selection draws");
}

/// A nonempty selection outside the viewport emits nothing and needs no row scratch.
#[test]
fn selection_storage_offscreen_draws_allocate_nothing() {
    let geometry = SelectionGeometry {
        view_top_abs: 10,
        grid_size: (4, 5),
        origin: (0.0, 0.0),
        cell_size: (8.0, 16.0),
        clip: (0.0, 0.0, 40.0, 64.0),
        surface: (40.0, 64.0),
    };
    let mut quads = Vec::with_capacity(4);
    let allocations = [selection_for_rows(2, 9), selection_for_rows(14, 20)].map(|selection| {
        let ((), calls) = crate::lib_tests::allocations_of(|| {
            push_selection_quads(&mut quads, &selection, &geometry, &[], [1.0; 4]);
        });
        assert!(quads.is_empty());
        calls
    });
    assert_eq!(allocations, [0, 0]);
}

#[test]
fn copy_mode_rows_use_the_transposed_coordinate_slot() {
    let mut copy = CopyModeState::new_at((7, 11));
    copy.start_select();
    copy.cursor = (9, 13);
    let (start, end) = copy.selected_range().expect("mutable copy selection");

    assert_eq!((start.1, end.1), (11, 13), "copy-mode rows live in tuple slot one");
    assert_eq!(GpuRenderer::viewport_relative_row(start.1, 10, 8), Some(1));
    assert_eq!(GpuRenderer::viewport_relative_row(start.0, 10, 8), None);
}
