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

/// A block highlights the same columns in every visible row, whichever corners the drag ran
/// between, and a wide character on an edge is highlighted whole, as it is copied.
#[test]
fn block_quads_cover_the_same_columns_and_whole_wide_characters() {
    let selection = Selection::block((13, 4), (11, 2));
    let rects = selection_quad_rects(&selection, 10, 3, 8, 0.0, 0.0, 10.0, 20.0, &[]);
    assert_eq!(rects, [(20.0, 20.0, 30.0, 20.0), (20.0, 40.0, 30.0, 20.0)]);

    let mut grid = Grid::new(8, 2);
    for (row, text) in ["a\u{4f60}\u{597d}b", "1234567"].into_iter().enumerate() {
        grid.goto(row as u16, 0);
        for character in text.chars() {
            let color = sonicterm_render_model::boundary::grid::grid::Color::Default;
            grid.put_char(character, color, color, CellFlags::empty());
        }
    }
    let geometry = SelectionGeometry {
        view_top_abs: 0,
        grid_size: (2, 8),
        origin: (0.0, 0.0),
        cell_size: (10.0, 10.0),
        clip: (0.0, 0.0, 80.0, 20.0),
        surface: (80.0, 20.0),
    };
    let mut quads = Vec::new();
    let block = Selection::block((0, 2), (1, 3));
    let cells = SelectedCells { selection: &block, grid: Some(GridRead::from(&grid)) };
    push_selection_quads(&mut quads, cells, &geometry, &[], [1.0; 4]);
    let spans = [(10.0, 0.0, 40.0, 10.0), (20.0, 10.0, 20.0, 10.0)];
    let expected = spans.map(|(x, y, w, h)| px_to_ndc(x, y, w, h, 80.0, 20.0));
    assert_eq!(quads.iter().map(|quad| quad.rect).collect::<Vec<_>>(), expected);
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

thread_local! {
    // Count candidate rows before visibility filtering, not the number of rectangles emitted.
    pub(super) static ROW_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

const HIGHLIGHT: [f32; 4] = [0.25, 0.0, 0.5, 0.5];
const CARET: [f32; 4] = [0.0, 0.5, 0.0, 1.0];
const SNAPPED: [f32; 6] = [10.0, 18.0, 25.0, 33.0, 40.0, 48.0];

fn copy_range(anchor: (usize, usize), cursor: (usize, usize)) -> CopyModeState {
    let mut copy = CopyModeState::new_at(anchor);
    copy.start_select();
    copy.cursor = cursor;
    copy
}

fn draw_copy(
    copy: &CopyModeState,
    grid: GridRead<'_>,
    top: u64,
    edges: &[f32],
    quads: &mut Vec<QuadInstance>,
) -> (Option<(f32, f32)>, usize) {
    quads.clear();
    ROW_VISITS.set(0);
    crate::lib_tests::allocations_of(|| {
        GpuRenderer::emit_copy_mode_quads(
            copy, grid, top, 10.25, 4.0, 7.5, 10.0, 128.0, 64.0, HIGHLIGHT, CARET, quads, edges,
        )
    })
}

/// Both grid sources draw inclusive absolute endpoints and then the moving cursor. At a
/// fractional pitch the raw fallback and the snapped cell edges give different rectangles.
#[test]
fn copy_visible_highlights_and_cursor_use_reserved_output() {
    type Span = (usize, usize, f32);
    let mut grid = Grid::new(5, 4);
    for _ in 0..4 {
        grid.scroll_up(4);
    }
    let frozen = grid.freeze_view(Some(10));
    assert_eq!(frozen.view_top_abs(), 10);
    let raw = [10.25, 17.75, 25.25, 32.75, 40.25, 47.75];
    let mut quads = Vec::with_capacity(5);
    let mut allocations = 0;
    for read in [GridRead::Live(&grid), GridRead::Frozen(&frozen)] {
        for (edges, expected) in [(&SNAPPED[..], SNAPPED), (&[][..], raw)] {
            // Each span is (left edge, right edge exclusive, surface top). Crossing a viewport
            // boundary must not transfer an offscreen endpoint's column to the clipped row.
            let middle = [(1, 5, 14.0), (0, 5, 24.0), (0, 3, 34.0)];
            let cases: [(_, &[Span], _); 7] = [
                (copy_range((1, 11), (2, 13)), &middle, Some((2usize, 34.0))),
                (copy_range((2, 13), (1, 11)), &middle, Some((1, 14.0))),
                (copy_range((3, 10), (1, 10)), &[(1, 4, 4.0)], Some((1, 4.0))),
                (copy_range((4, 12), (4, 12)), &[(4, 5, 24.0)], Some((4, 24.0))),
                (copy_range((4, 9), (1, 11)), &[(0, 5, 4.0), (0, 2, 14.0)], Some((1, 14.0))),
                (copy_range((3, 12), (0, 14)), &[(3, 5, 24.0), (0, 5, 34.0)], None),
                (copy_range((2, 11), (9, 11)), &[(2, 5, 14.0)], Some((4, 14.0))),
            ];
            for (copy, spans, cursor) in cases {
                let (position, calls) = draw_copy(&copy, read, 10, edges, &mut quads);
                allocations += calls;
                assert_eq!(quads.len(), spans.len() + usize::from(cursor.is_some()));
                for (quad, &(left, right, top)) in quads.iter().zip(spans) {
                    let width = expected[right] - expected[left];
                    assert_eq!(quad.rect, px_to_ndc(expected[left], top, width, 10.0, 128.0, 64.0));
                    assert_eq!(quad.color, HIGHLIGHT);
                }
                assert_eq!(position, cursor.map(|(col, top)| (expected[col], top)));
                if let Some((col, top)) = cursor {
                    let quad = quads.last().unwrap();
                    let width = expected[col + 1] - expected[col];
                    assert_eq!(quad.rect, px_to_ndc(expected[col], top, width, 10.0, 128.0, 64.0));
                    assert_eq!(quad.color, CARET);
                }
            }
        }
    }
    assert_eq!(allocations, 0, "copy highlights must not allocate a rectangle list");
}

/// A visible unanchored cursor still draws. A stale anchor cannot enable selection or a
/// cursor in read-only mode, and ranges just beyond either viewport edge draw nothing.
#[test]
fn copy_visible_omits_unselected_and_offscreen_highlights() {
    let mut grid = Grid::new(5, 4);
    for _ in 0..4 {
        grid.scroll_up(4);
    }
    let frozen = grid.freeze_view(Some(10));
    let mut readonly = CopyModeState::read_only_at((2, 11));
    readonly.anchor = Some((1, 10));
    let mut quads = Vec::with_capacity(5);
    for read in [GridRead::Live(&grid), GridRead::Frozen(&frozen)] {
        let plain = CopyModeState::new_at((1, 12));
        let (cursor, calls) = draw_copy(&plain, read, 10, &SNAPPED, &mut quads);
        assert_eq!((cursor, calls, quads.len()), (Some((18.0, 24.0)), 0, 1));
        assert_eq!(quads[0].color, CARET);
        assert_eq!(quads[0].rect, px_to_ndc(18.0, 24.0, 7.0, 10.0, 128.0, 64.0));
        for copy in [readonly.clone(), copy_range((1, 9), (0, 0)), copy_range((0, 14), (4, 18))] {
            assert_eq!(draw_copy(&copy, read, 10, &SNAPPED, &mut quads), (None, 0));
            assert!(quads.is_empty());
        }
    }
}

/// Four visible interior rows of a deep reversed selection need four visits, not a scan of
/// history. Counting before filtering also catches an emitter that discards offscreen quads.
#[test]
fn copy_visible_walk_is_bounded_by_the_viewport() {
    let mut grid = Grid::new(5, 4);
    grid.set_scrollback_limit(10_000);
    for _ in 0..2_500 {
        grid.scroll_up(4);
    }
    assert_eq!(grid.scrollback_len(), 10_000);
    let frozen = grid.freeze_view(Some(5_000));
    let copy = copy_range((1, 9_999), (3, 0));
    let mut quads = Vec::with_capacity(5);
    for read in [GridRead::Live(&grid), GridRead::Frozen(&frozen)] {
        let (cursor, _) = draw_copy(&copy, read, 5_000, &SNAPPED, &mut quads);
        assert_eq!(cursor, None);
        assert_eq!(quads.len(), 4);
        for (quad, top) in quads.iter().zip([4.0, 14.0, 24.0, 34.0]) {
            assert_eq!(quad.rect, px_to_ndc(10.0, top, 38.0, 10.0, 128.0, 64.0));
            assert_eq!(quad.color, HIGHLIGHT);
        }
        assert_eq!(ROW_VISITS.get(), 4);
    }
}

/// Whole glyphs on either side of the selected endpoints need no split storage. This isolates
/// rectangle scratch in the second consumer without forbidding allocations for actual cuts.
#[test]
fn copy_visible_recolor_uses_the_same_inclusive_cells_without_rectangle_scratch() {
    let mut grid = Grid::new(5, 4);
    grid.scroll_up(4);
    let frozen = grid.freeze_view(Some(2));
    let copy = copy_range((2, 3), (1, 3));
    let geometry = SelectionGeometry {
        view_top_abs: 2,
        grid_size: (4, 5),
        origin: (10.25, 4.0),
        cell_size: (7.5, 10.0),
        clip: (10.0, 4.0, 38.0, 40.0),
        surface: (128.0, 64.0),
    };
    let ink = [1.0; 4];
    for read in [GridRead::Live(&grid), GridRead::Frozen(&frozen)] {
        let mut glyphs: Vec<_> = [12.0, 20.0, 27.0, 35.0]
            .map(|left| GlyphInstance {
                rect: px_to_ndc(left, 16.0, 3.0, 5.0, 128.0, 64.0),
                uv: [0.0, 0.0, 1.0, 1.0],
                color: ink,
                flags: [0.0; 4],
            })
            .into();
        let mut rows = [RowGlyphSpan::new(&glyphs, 0..4, 128.0, 64.0)];
        let ((), calls) = crate::lib_tests::allocations_of(|| {
            recolor_copy_mode_glyphs(
                &mut glyphs,
                &mut rows,
                0..1,
                &copy,
                read,
                &geometry,
                &SNAPPED,
                HIGHLIGHT,
            );
        });
        assert_eq!(glyphs.len(), 4);
        assert_eq!(glyphs[0].color, ink);
        assert_eq!(glyphs[1].color, HIGHLIGHT);
        assert_eq!(glyphs[2].color, HIGHLIGHT);
        assert_eq!(glyphs[3].color, ink);
        assert_eq!(calls, 0);
    }
}
