//! One window's memo of its last hover detection.
//!
//! A hit checks the frame, settings, row stamps and any OSC 8 lookup without reading a cell
//! or hashing a row. A click always computes a fresh target; the cache never authorizes it.

use sonicterm_render_model::GridRead;
use sonicterm_types::HyperlinkId;

use super::{frame_rows::LinkRead, CellTargetSnapshot, FrameRows};

/// Everything a detection depends on apart from the rows it reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct DetectionContext {
    pub(in crate::app) pane_id: u64,
    /// The pointed cell in displayed coordinates, `(row, col)`.
    pub(in crate::app) pointed: (u16, u16),
    pub(in crate::app) view_top: u64,
    /// Whether a row exists below the frame, which the bottom edge's refusal depends on.
    pub(in crate::app) rows_below: bool,
    pub(in crate::app) scrollback_evicted: u64,
    pub(in crate::app) screen_epoch: u64,
    pub(in crate::app) size_generation: u64,
    pub(in crate::app) alt_screen: bool,
    pub(in crate::app) cwd_revision: u64,
    pub(in crate::app) clickable_local_targets: bool,
    pub(in crate::app) clickable_bare_names: bool,
    pub(in crate::app) clickable_path_max_chars: usize,
}

/// The last detection: its context, the first row of its read span with each row's content
/// stamp in order, and the result.
#[derive(Debug, Clone)]
struct CachedDetection {
    context: DetectionContext,
    grid_identity: u64,
    link: Option<LinkRead>,
    first_row: u64,
    stamps: Vec<Option<u64>>,
    target: Option<CellTargetSnapshot>,
}

/// A window's detection memo; empty until the first detection and after every invalidation.
#[derive(Debug, Clone, Default)]
pub(in crate::app) struct HoverDetectionCache {
    entry: Option<CachedDetection>,
}

impl HoverDetectionCache {
    /// Validate the last scan against the supplied grid and its matching link registry.
    pub(super) fn lookup<'grid>(
        &self,
        context: &DetectionContext,
        grid: impl Into<GridRead<'grid>>,
        resolves: impl FnOnce(HyperlinkId) -> bool,
    ) -> Option<Option<CellTargetSnapshot>> {
        let grid = grid.into();
        let entry = self.entry_for_grid(grid.identity())?;
        if entry.context != *context {
            // When: any part of the context differs, the cached result answers another question.
            return None;
        }
        let unchanged = entry.stamps.iter().enumerate().all(|(offset, stamp)| {
            grid.row_content_seq_at_abs(entry.first_row + offset as u64) == *stamp
        });
        // IDs name immutable destinations. RIS can remove the mapping without touching a
        // history row, so a linked hit must also confirm the presence or absence of that ID.
        (unchanged && entry.link.is_none_or(|link| resolves(link.id) == link.resolved))
            .then(|| entry.target.clone())
    }

    fn entry_for_grid(&self, identity: u64) -> Option<&CachedDetection> {
        self.entry.as_ref().filter(|entry| identity != 0 && entry.grid_identity == identity)
    }

    /// Remember the result and the dependencies recorded by this scan, including a cached miss.
    pub(super) fn store(
        &mut self,
        context: DetectionContext,
        frame: &FrameRows<'_>,
        target: Option<CellTargetSnapshot>,
    ) {
        let grid = frame.grid();
        let grid_identity = grid.identity();
        if grid_identity == 0 {
            // When: grid_identity is exhausted, identical stamps cannot prove the grid is unchanged.
            self.clear();
            return;
        }
        let (first_row, stamps) = match frame.read_span() {
            Some((low, high)) => {
                (low, (low..=high).map(|row| grid.row_content_seq_at_abs(row)).collect())
            }
            None => (0, Vec::new()),
        };
        self.entry = Some(CachedDetection {
            context,
            grid_identity,
            link: frame.link_read(),
            first_row,
            stamps,
            target,
        });
    }

    /// Forget the cached result, so the next lookup detects again.
    pub(in crate::app) fn clear(&mut self) {
        self.entry = None;
    }

    /// Whether a result is cached.
    #[cfg(test)]
    pub(in crate::app) fn is_empty(&self) -> bool {
        self.entry.is_none()
    }
}

#[cfg(test)]
#[path = "hover_cache_tests.rs"]
mod hover_cache_tests;
