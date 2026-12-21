//! Per-pane render input bundle.
//!
//! Both legacy and snapshot sources lend immutable frame panes for CPU assembly. Only the
//! legacy compatibility caller needs mutable grids to apply receipts after presentation.

use crate::geometry::PixelRect;
use sonicterm_grid::grid::{Grid, GridView, Pos, Row};
use std::sync::Arc;

/// Identifier for a pane within a tab. Kept as a bare `u64` so the render
/// model stays free of a cross-crate dependency for an id it only carries.
pub type PaneId = u64;

/// Decoded inline image ready for the GPU atlas.
#[derive(Clone, Debug)]
pub struct InlineImage {
    /// Stable image id used as the renderer cache key.
    pub id: u64,
    /// Grid row where the image's top-left corner anchors.
    pub row: u16,
    /// Grid column where the image's top-left corner anchors.
    pub col: u16,
    /// The grid's `lines_scrolled` when the image was anchored; the renderer moves the image up by
    /// the rows scrolled since, so it stays beside the text it was drawn with.
    pub scroll_mark: u64,
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Premultiplied sRGB-encoded BGRA8 pixels, row-major.
    pub bgra: Arc<[u8]>,
    /// The kitty graphics identity of this entry; `None` for Sixel, iTerm2 and untagged images.
    ///
    /// Several entries may share one `id` and one pixel buffer when a kitty image has more than
    /// one placement; retention counts each pixel buffer once.
    pub kitty: Option<KittyTag>,
}

/// How a kitty graphics image entry is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KittyShow {
    /// Stored by `a=t` (or left after its placements were deleted) and not drawn.
    Upload,
    /// Drawn at its `row`/`col` anchor in a box of `cols` x `rows` cells; 0 means the side is not
    /// given and comes from the image's pixels, as kitty sizes it.
    Anchored {
        /// Placement box width in cells.
        cols: u32,
        /// Placement box height in cells.
        rows: u32,
    },
    /// Drawn only through Unicode placeholder cells, in a box of `cols` x `rows` cells;
    /// 0 means the image's natural size on that axis.
    Virtual {
        /// Placement box width in cells.
        cols: u32,
        /// Placement box height in cells.
        rows: u32,
    },
}

/// A kitty graphics image entry's client ids and how it is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KittyTag {
    /// The client image id (`i=`); 0 for an anonymous image.
    pub image_id: u32,
    /// Client number shared by successive transmissions, or zero when unnamed.
    pub image_number: u32,
    /// The placement id (`p=`); 0 for an anonymous placement.
    pub placement_id: u32,
    /// How this entry is shown.
    pub show: KittyShow,
    /// The image's pixel size as transmitted, before any downscale to the rendered cap; a
    /// placeholder box without `c`/`r` is sized from it, as kitty sizes it.
    pub source_px: (u32, u32),
    /// Clamped `[x, y, width, height]` in transmitted pixels, independent of atlas resolution.
    pub source_rect: [u32; 4],
}

impl KittyTag {
    /// Clamp a requested crop to the transmitted image. Zero extents reach the far edge.
    #[must_use]
    pub fn with_source_rect(mut self, [left, top, width, height]: [u32; 4]) -> Self {
        let left = left.min(self.source_px.0);
        let top = top.min(self.source_px.1);
        let extent = |requested: u32, available: u32| {
            if requested == 0 {
                available
            } else {
                // When: requested is nonzero, limit it to the pixels remaining after the offset.
                requested.min(available)
            }
        };
        self.source_rect = [
            left,
            top,
            extent(width, self.source_px.0 - left),
            extent(height, self.source_px.1 - top),
        ];
        self
    }
}

impl InlineImage {
    /// Whether the renderer draws this entry at its `row`/`col` anchor.
    #[must_use]
    pub fn draws_at_anchor(&self) -> bool {
        matches!(self.kitty, None | Some(KittyTag { show: KittyShow::Anchored { .. }, .. }))
    }
}

/// One pane's contribution to a frame. The renderer owns the iteration; the
/// caller (the winit app loop) is responsible for collecting the per-pane
/// `MutexGuard<Parser>` and exposing each `&mut Grid` for the duration of the
/// frame.
///
/// Lifetimes:
/// - `'a` — borrow of the parser's grid; lives as long as the parser guard
///   the caller holds.
pub struct PaneRender<'a> {
    /// Stable id used to look this pane up in the app's pane registry.
    pub id: PaneId,
    /// Pixel rect of this pane within the window content area, already
    /// adjusted for `top_inset()` / tab bar / titlebar.
    pub rect_px: PixelRect,
    /// Per-frame view of the pane's Sonic grid. Terminal state remains owned
    /// by `sonicterm-vt` + `sonicterm-grid`; WezTerm behavior is converted
    /// into those crates instead of inserting an upstream terminal facade here.
    pub grid: &'a mut sonicterm_grid::grid::Grid,
    /// Optional scrollback-absolute row at the top of this pane's viewport.
    /// `None` means follow the live tail.
    pub viewport_top_abs: Option<u64>,
    /// True for the pane that owns the focus ring, IME caret, selection
    /// overlay, search highlight ribbon, and hyperlink hover popup. Exactly
    /// one pane per frame should have this set.
    pub is_active: bool,
    /// Cursor presentation style for this pane (block / bar / underline +
    /// blink). The renderer paints the cursor only on the active pane.
    pub cursor_style: CursorStyle,
    /// True for the fixed broadcast source and each eligible receiver that needs safety chrome.
    pub is_broadcast_participant: bool,
    /// Per-pane scrollbar alpha. `1.0` = fully visible,
    /// `0.0` = hidden. The renderer multiplies the scrollbar tint
    /// alphas by this and skips the emit entirely below the floor.
    pub scrollbar_alpha: f32,
    /// Decoded inline media images anchored to this pane's grid, shared with the pane's store: a
    /// frame of an unchanged pane holds the same list the previous frame did, copying nothing.
    pub inline_images: Arc<Vec<InlineImage>>,
    /// The revision `inline_images` was read at: the store draws a new one at every change, and no
    /// two lists share one, so a renderer may reuse what it derived from a revision it has seen.
    /// 0 means untracked, and the renderer recomputes.
    pub inline_media_revision: u64,
    /// The colors the pane's program set (OSC 4/10/11/12/21), borrowed from its parser for the
    /// frame; `None` while it set none, so the pane draws with the theme alone.
    pub colors: Option<&'a sonicterm_types::ColorOverrides>,
}

/// A read-only grid for one assembly. Frozen views expose only the captured viewport.
#[derive(Clone, Copy)]
pub enum GridRead<'a> {
    /// A grid kept stable by the caller's borrow.
    Live(&'a Grid),
    /// A viewport with shared immutable rows and captured live dirty metadata.
    Frozen(&'a GridView),
}

impl<'a> From<&'a Grid> for GridRead<'a> {
    fn from(grid: &'a Grid) -> Self {
        Self::Live(grid)
    }
}

impl<'a> GridRead<'a> {
    /// Grid incarnation shared by live and frozen reads. Zero cannot authorize reuse.
    pub fn identity(self) -> u64 {
        match self {
            Self::Live(grid) => grid.identity(),
            Self::Frozen(view) => view.identity(),
        }
    }

    /// Use the captured projection even if a caller's scroll request has moved since collection.
    pub fn viewport_top_abs(self, requested: Option<u64>) -> Option<u64> {
        match self {
            Self::Live(_) => requested,
            Self::Frozen(view) => {
                let live = view.scrollback_len() as u64;
                if requested.unwrap_or(live).min(live) == view.view_top_abs() {
                    requested
                } else {
                    // When: requested no longer describes this view, only the captured rows are available.
                    Some(view.view_top_abs())
                }
            }
        }
    }

    /// Number of columns per row.
    pub fn cols(self) -> u16 {
        match self {
            Self::Live(grid) => grid.cols,
            Self::Frozen(view) => view.cols(),
        }
    }

    /// Number of viewport slots.
    pub fn rows(self) -> u16 {
        match self {
            Self::Live(grid) => grid.rows,
            Self::Frozen(view) => view.rows(),
        }
    }

    /// Terminal cursor in live screen coordinates.
    pub fn cursor(self) -> Pos {
        match self {
            Self::Live(grid) => grid.cursor,
            Self::Frozen(view) => view.cursor(),
        }
    }

    /// History rows preceding the live screen.
    pub fn scrollback_len(self) -> usize {
        match self {
            Self::Live(grid) => grid.scrollback_len(),
            Self::Frozen(view) => view.scrollback_len(),
        }
    }

    /// Eviction baseline for absolute row coordinates.
    pub fn scrollback_evicted(self) -> u64 {
        match self {
            Self::Live(grid) => grid.scrollback_evicted(),
            Self::Frozen(view) => view.scrollback_evicted(),
        }
    }

    /// Scroll count used for inline image placement.
    pub fn lines_scrolled(self) -> u64 {
        match self {
            Self::Live(grid) => grid.lines_scrolled(),
            Self::Frozen(view) => view.lines_scrolled(),
        }
    }

    /// Whether the alternate screen is active.
    pub fn is_alt(self) -> bool {
        match self {
            Self::Live(grid) => grid.is_alt(),
            Self::Frozen(view) => view.is_alt(),
        }
    }

    /// Content revision at assembly or capture.
    pub fn revision(self) -> u64 {
        match self {
            Self::Live(grid) => grid.revision(),
            Self::Frozen(view) => view.revision(),
        }
    }

    /// Incarnation of the active screen.
    pub fn screen_epoch(self) -> u64 {
        match self {
            Self::Live(grid) => grid.screen_epoch(),
            Self::Frozen(view) => view.screen_epoch(),
        }
    }

    /// Generation of the grid dimensions.
    pub fn size_generation(self) -> u64 {
        match self {
            Self::Live(grid) => grid.size_generation(),
            Self::Frozen(view) => view.size_generation(),
        }
    }

    /// Upper bound on dirty writes the frame may acknowledge.
    pub fn dirty_generation(self) -> u64 {
        match self {
            Self::Live(grid) => grid.dirty_generation(),
            Self::Frozen(view) => view.dirty_generation(),
        }
    }

    /// Borrow a retained absolute row without copying cells.
    pub fn row_at_abs(self, absolute: u64) -> Option<&'a Row> {
        match self {
            Self::Live(grid) => grid.row_at_abs(absolute),
            Self::Frozen(view) => view.row_at_abs(absolute),
        }
    }

    /// Content stamp for the row ink at this absolute row.
    pub fn row_content_seq_at_abs(self, absolute: u64) -> Option<u64> {
        match self {
            Self::Live(grid) => grid.row_content_seq_at_abs(absolute),
            Self::Frozen(view) => view.row_content_seq_at_abs(absolute),
        }
    }

    /// Dirty live row indices, including those below a pinned viewport.
    pub fn dirty_rows(self) -> impl Iterator<Item = usize> + 'a {
        (0..self.rows())
            .filter(move |&row| match self {
                Self::Live(grid) => grid.is_row_dirty(row),
                Self::Frozen(view) => view.is_row_dirty(row),
            })
            .map(usize::from)
    }
}

/// Immutable pane data lent for one frame, including shared media and per-pane colors.
pub struct FramePane<'a> {
    /// Stable pane identifier.
    pub id: PaneId,
    /// Pane rectangle in window pixels.
    pub rect_px: PixelRect,
    /// Live or frozen read-only grid.
    pub grid: GridRead<'a>,
    /// Presentation-relative live indices. `Some` overrides captured bits even when empty;
    /// `None` preserves the source grid's dirty rows for callers without a presentation ledger.
    pub live_damage: Option<&'a sonicterm_grid::grid::RowSet>,
    /// Requested absolute top, or `None` to follow the live screen.
    pub viewport_top_abs: Option<u64>,
    /// Whether this pane owns active overlays and cursor.
    pub is_active: bool,
    /// Terminal cursor presentation for this pane.
    pub cursor_style: CursorStyle,
    /// Whether broadcast safety chrome is required.
    pub is_broadcast_participant: bool,
    /// Scrollbar opacity from zero to one.
    pub scrollbar_alpha: f32,
    /// The pane's shared media list, never a copy of pixel data.
    pub inline_images: Arc<Vec<InlineImage>>,
    /// Revision of the shared list; zero disables figure reuse.
    pub inline_media_revision: u64,
    /// Borrowed program colors; absent means theme colors alone.
    pub colors: Option<&'a sonicterm_types::ColorOverrides>,
}

impl FramePane<'_> {
    /// Materialize the live row indices used by the shared hardware and software planner.
    pub fn dirty_live_rows(&self) -> Vec<usize> {
        let mut rows = Vec::new();
        self.fill_dirty_live_rows(&mut rows);
        rows
    }

    /// Refresh caller-owned row storage, respecting an explicitly empty presentation mask.
    pub fn fill_dirty_live_rows(&self, output: &mut Vec<usize>) {
        output.clear();
        match self.live_damage {
            Some(rows) => {
                output.extend(rows.iter().take_while(|&row| row < usize::from(self.grid.rows())))
            }
            None => output.extend(self.grid.dirty_rows()),
        }
    }
}

impl<'a> From<&'a PaneRender<'_>> for FramePane<'a> {
    fn from(pane: &'a PaneRender<'_>) -> Self {
        Self {
            id: pane.id,
            rect_px: pane.rect_px,
            grid: GridRead::Live(pane.grid),
            live_damage: None,
            viewport_top_abs: pane.viewport_top_abs,
            is_active: pane.is_active,
            cursor_style: pane.cursor_style,
            is_broadcast_participant: pane.is_broadcast_participant,
            scrollbar_alpha: pane.scrollbar_alpha,
            inline_images: Arc::clone(&pane.inline_images),
            inline_media_revision: pane.inline_media_revision,
            colors: pane.colors,
        }
    }
}

/// Consumed once to lend read-only panes; the return value cannot borrow them.
pub trait SnapshotSource {
    /// Lend the entire frame through all assembly passes, releasing its storage before presentation.
    fn lend<R>(
        self,
        assemble: impl for<'slice, 'grid> FnOnce(&'slice [FramePane<'grid>]) -> R,
    ) -> R;
}

impl SnapshotSource for &[FramePane<'_>] {
    fn lend<R>(
        self,
        assemble: impl for<'slice, 'grid> FnOnce(&'slice [FramePane<'grid>]) -> R,
    ) -> R {
        assemble(self)
    }
}

/// A frame's panes, lent to the renderer once. The renderer assembles the frame inside `lend`'s
/// closure; when `lend` returns, the source is gone, so an owning source releases every parser
/// guard before the frame is presented.
pub trait FrameSource {
    /// Lend the frame's panes to `assemble` exactly once, then drop every guard.
    ///
    /// The closure is higher-ranked over both lifetimes, so its result cannot hold a pane or a grid.
    fn lend<R>(
        self,
        assemble: impl for<'slice, 'grid> FnOnce(&'slice mut [PaneRender<'grid>]) -> R,
    ) -> R;
}

/// A source over panes the caller keeps borrowing; lending releases nothing.
pub struct BorrowedSource<'slice, 'grid>(pub &'slice mut [PaneRender<'grid>]);

impl FrameSource for BorrowedSource<'_, '_> {
    fn lend<R>(
        self,
        assemble: impl for<'slice, 'grid> FnOnce(&'slice mut [PaneRender<'grid>]) -> R,
    ) -> R {
        assemble(self.0)
    }
}

/// Which of a pane's dirty rows a presented frame drew and may acknowledge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AckRows {
    /// Every row: the frame drew the whole pane.
    All,
    /// Only these live row indices, not viewport slots.
    Rows(sonicterm_grid::grid::RowSet),
}

/// What a presented frame drew of one pane, as metadata only: the pane's position in the frame, its
/// id, the grid identities it was assembled from, and the rows it may acknowledge. Applying it clears
/// those rows only when every identity still matches the grid, so dirt written after assembly stays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AckReceipt {
    /// The pane's index in the frame's pane slice.
    pub index: usize,
    /// The pane's id.
    pub pane_id: PaneId,
    /// Incarnation of the source grid, independent of pane id and revision.
    pub grid_identity: u64,
    /// The grid's cell-content revision when the frame was assembled.
    pub revision: u64,
    /// The grid's dirty generation when the frame was assembled.
    pub dirty_generation: u64,
    /// The grid's size generation when the frame was assembled.
    pub size_generation: u64,
    /// The grid's screen epoch when the frame was assembled.
    pub screen_epoch: u64,
    /// The rows the frame drew.
    pub rows: AckRows,
}

impl AckReceipt {
    /// The receipt for what a frame drew of `grid`, read from the grid as it is now.
    pub fn of(
        index: usize,
        pane_id: PaneId,
        grid: &sonicterm_grid::grid::Grid,
        rows: AckRows,
    ) -> Self {
        Self::from_read(index, pane_id, GridRead::Live(grid), rows)
    }

    /// Record exactly the generations read by assembly, not later writes to the live grid.
    pub fn from_read(index: usize, pane_id: PaneId, grid: GridRead<'_>, rows: AckRows) -> Self {
        AckReceipt {
            index,
            pane_id,
            grid_identity: grid.identity(),
            revision: grid.revision(),
            dirty_generation: grid.dirty_generation(),
            size_generation: grid.size_generation(),
            screen_epoch: grid.screen_epoch(),
            rows,
        }
    }

    /// Whether `grid` retains the incarnation, size and screen this receipt names, so its row
    /// slots still name the same rows. Content and dirt may have moved on since.
    pub fn same_structure(&self, grid: &sonicterm_grid::grid::Grid) -> bool {
        self.grid_identity != 0
            && self.grid_identity == grid.identity()
            && self.size_generation == grid.size_generation()
            && self.screen_epoch == grid.screen_epoch()
    }

    /// Whether `grid` is still exactly the grid this receipt was assembled from.
    pub fn matches(&self, grid: &sonicterm_grid::grid::Grid) -> bool {
        self.same_structure(grid)
            && self.revision == grid.revision()
            && self.dirty_generation == grid.dirty_generation()
    }

    /// Clear the receipt's rows from `grid`, keeping every row dirtied after the frame was assembled;
    /// returns whether the receipt applied. A replacement, resize or screen switch clears nothing.
    pub fn try_apply(&self, grid: &mut sonicterm_grid::grid::Grid) -> bool {
        if !self.same_structure(grid) {
            // When: `same_structure` is false, the grid, size or screen changed; keep all dirt.
            return false;
        }
        match &self.rows {
            AckRows::All => grid.clear_dirty_through(self.dirty_generation),
            AckRows::Rows(rows) => grid.clear_dirty_rows_through(rows, self.dirty_generation),
        }
        true
    }
}

/// Cursor presentation style carried directly in the render boundary so the
/// GPU does not depend on a concrete UI cursor-state representation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CursorStyle {
    /// The configured `[terminal] cursor_shape` and `cursor_blink`: the program asked for nothing,
    /// or restored them (DECSCUSR 0).
    #[default]
    Configured,
    /// Solid filled block, no blink (DECSCUSR 2).
    BlockSteady,
    /// Solid filled block with blink (DECSCUSR 1).
    BlockBlink,
    /// Vertical bar (I-beam) without blink (DECSCUSR 6).
    BarSteady,
    /// Vertical bar (I-beam) with blink (DECSCUSR 5).
    BarBlink,
    /// Underline under the cell without blink (DECSCUSR 4).
    UnderlineSteady,
    /// Underline under the cell with blink (DECSCUSR 3).
    UnderlineBlink,
}

impl CursorStyle {
    /// The style a program's DECSCUSR request names; `None` is the configured cursor.
    #[must_use]
    pub fn from_request(request: Option<sonicterm_types::CursorRequest>) -> Self {
        use sonicterm_types::CursorRequestShape as Shape;
        let Some(request) = request else {
            // When: the program made no request, the configured cursor is drawn.
            return Self::Configured;
        };
        match (request.shape, request.steady) {
            (Shape::Block, true) => Self::BlockSteady,
            (Shape::Block, false) => Self::BlockBlink,
            (Shape::Underline, true) => Self::UnderlineSteady,
            (Shape::Underline, false) => Self::UnderlineBlink,
            (Shape::Bar, true) => Self::BarSteady,
            (Shape::Bar, false) => Self::BarBlink,
        }
    }

    /// The shape to draw: this style's, or `configured` for [`CursorStyle::Configured`].
    #[must_use]
    pub fn shape_or(
        self,
        configured: sonicterm_cfg::config::CursorShape,
    ) -> sonicterm_cfg::config::CursorShape {
        use sonicterm_cfg::config::CursorShape as Shape;
        match self {
            Self::Configured => configured,
            Self::BlockSteady | Self::BlockBlink => Shape::Block,
            Self::BarSteady | Self::BarBlink => Shape::Bar,
            Self::UnderlineSteady | Self::UnderlineBlink => Shape::Underline,
        }
    }
}

#[cfg(test)]
#[path = "pane_render_tests.rs"]
mod pane_render_tests;
