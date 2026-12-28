/// One window's destination preview, displayed without granting navigation authority.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkPreview {
    /// Original URI or resolved local-path display; never used as an activation target.
    pub uri: String,
    /// Pointer anchor in physical window pixels.
    pub pointer: (f32, f32),
    /// Whether URI validation or the current local probe permits the indicated action.
    pub available: bool,
}

/// Maximum number of visible row fragments in one hovered target: enough rows for a 1024-character
/// target at ordinary widths (about 13 rows at 80 columns).
pub const MAX_HOVERED_URL_SPANS: usize = 32;

/// One non-empty half-open hovered-target fragment in viewport coordinates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct HoveredUrlSpan {
    /// Viewport row of this fragment.
    pub row: u16,
    /// Inclusive first column.
    pub start_col: u16,
    /// Exclusive final column.
    pub end_col: u16,
}

/// Bounded visible cell fragments of one hovered target.
///
/// The fixed array keeps this value allocation-free and `Copy` so it can remain
/// part of the renderer's retained-frame and row-cache identities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HoveredUrlCells {
    /// Pane whose grid owns this target.
    pub pane_id: u64,
    spans: [HoveredUrlSpan; MAX_HOVERED_URL_SPANS],
    span_count: u8,
    /// Whether the platform open modifier currently authorizes activation.
    pub active: bool,
}

impl HoveredUrlCells {
    /// Build one canonical ordered, non-empty, bounded fragment set.
    #[must_use]
    pub fn new(
        pane_id: u64,
        spans: impl IntoIterator<Item = HoveredUrlSpan>,
        active: bool,
    ) -> Option<Self> {
        let mut retained = [HoveredUrlSpan::default(); MAX_HOVERED_URL_SPANS];
        let mut span_count = 0usize;
        for span in spans {
            if span_count == MAX_HOVERED_URL_SPANS
                || span.end_col <= span.start_col
                || span_count > 0 && span.row <= retained[span_count - 1].row
            {
                // When: `span_count`, `end_col`, `start_col`, `row`, or `retained` violates bounds/order, reject the whole hover target.
                return None;
            }
            retained[span_count] = span;
            span_count += 1;
        }
        if span_count == 0 {
            // When: `span_count == 0`, no target geometry exists to render.
            return None;
        }
        Some(Self { pane_id, spans: retained, span_count: span_count as u8, active })
    }

    /// Build one single-row fragment using the same canonical checks.
    #[must_use]
    pub fn single(
        pane_id: u64,
        row: u16,
        start_col: u16,
        end_col: u16,
        active: bool,
    ) -> Option<Self> {
        Self::new(pane_id, [HoveredUrlSpan { row, start_col, end_col }], active)
    }

    /// Ordered visible fragments retained by this value.
    #[must_use]
    pub fn spans(&self) -> &[HoveredUrlSpan] {
        &self.spans[..usize::from(self.span_count)]
    }

    /// Fragment intersecting `row`, if one exists.
    #[must_use]
    pub fn span_for_row(&self, row: u16) -> Option<HoveredUrlSpan> {
        self.spans().iter().copied().find(|span| span.row == row)
    }

    /// Whether viewport cell `(row, col)` belongs to any retained fragment.
    #[must_use]
    pub fn contains(&self, row: u16, col: u16) -> bool {
        self.span_for_row(row).is_some_and(|span| col >= span.start_col && col < span.end_col)
    }
}

#[cfg(test)]
#[path = "inputs_tests.rs"]
mod inputs_tests;
