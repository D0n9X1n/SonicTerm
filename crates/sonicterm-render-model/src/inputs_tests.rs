use super::{HoveredUrlCells, HoveredUrlSpan, MAX_HOVERED_URL_SPANS};

/// Multi-row hover containment covers every ordered fragment with half-open columns.
#[test]
fn hovered_url_cells_contains_first_middle_and_final_spans() {
    for active in [false, true] {
        let hovered = HoveredUrlCells::new(
            7,
            [
                HoveredUrlSpan { row: 3, start_col: 5, end_col: 10 },
                HoveredUrlSpan { row: 4, start_col: 0, end_col: 12 },
                HoveredUrlSpan { row: 5, start_col: 0, end_col: 4 },
            ],
            active,
        )
        .expect("ordered non-empty spans");

        assert!(hovered.contains(3, 5), "first start is inclusive");
        assert!(hovered.contains(4, 11), "middle end predecessor is included");
        assert!(hovered.contains(5, 3), "final fragment is included");
        assert!(!hovered.contains(3, 10), "first end is exclusive");
        assert!(!hovered.contains(5, 4), "final end is exclusive");
        assert!(!hovered.contains(2, 7), "row before the chain is excluded");
    }
}

/// Invalid, duplicate, out-of-order, and ninth fragments fail closed at construction.
#[test]
fn hovered_url_cells_rejects_noncanonical_or_overlong_span_sets() {
    for spans in [
        vec![HoveredUrlSpan { row: 0, start_col: 8, end_col: 8 }],
        vec![HoveredUrlSpan { row: 0, start_col: 9, end_col: 4 }],
        vec![
            HoveredUrlSpan { row: 1, start_col: 0, end_col: 4 },
            HoveredUrlSpan { row: 1, start_col: 4, end_col: 8 },
        ],
        vec![
            HoveredUrlSpan { row: 2, start_col: 0, end_col: 4 },
            HoveredUrlSpan { row: 1, start_col: 0, end_col: 4 },
        ],
        // One fragment more than the cap is rejected whole.
        (0..=MAX_HOVERED_URL_SPANS as u16)
            .map(|row| HoveredUrlSpan { row, start_col: 0, end_col: 1 })
            .collect(),
    ] {
        assert!(HoveredUrlCells::new(7, spans, true).is_none());
    }
}
