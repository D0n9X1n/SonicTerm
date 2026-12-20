//! Renderer-owned per-frame scratch: the draw vectors one assembly pass fills.
//!
//! The renderer keeps one [`FrameScratch`] between frames in a [`ScratchHome`]. An assembly pass
//! leases it after its unchanged and no-op exits. The [`ScratchLease`] guard holds it from there
//! to the end of presentation: a pass that produces drawable layers marks it complete and carries
//! the lease inside those layers, and dropping the lease on any exit (presentation's end, `?`
//! errors, the atlas retry, the partial fallback, unwinding) restores the scratch. Exactly one of
//! the home or a lease holds it at any time.
//!
//! On restore each vector is cleared and held within its element cap. After a completed pass it
//! is also shrunk by the vertex scratch's release rule, so one large frame cannot pin its peak;
//! an incomplete pass keeps every warm buffer, because its use understates the frame.

use std::cell::RefCell;
use std::ops::Range;

use sonicterm_render_model::boundary::ui::pane::Rect as PaneRect;
use sonicterm_text::row_glyph_cache::UnderlineRun;
use sonicterm_text::GlyphInstance;
use sonicterm_types::ResourceAmount;

use crate::color::ChromeColor;
use crate::cursor::RowGlyphSpan;
use crate::quad::QuadInstance;
use crate::wezterm_pipeline::{release_excess, ImageInstance};

#[cfg(test)]
#[path = "frame_scratch_tests.rs"]
mod frame_scratch_tests;

/// One underline run with the origin and column count of the pane that drew it.
pub(crate) type FrameUnderline = (f32, f32, u16, u16, UnderlineRun);

/// One missing-glyph outline: `(x, y, width, height, color)` in raster px.
pub(crate) type TofuQuad = (f32, f32, f32, f32, ChromeColor);

const MIB: usize = 1024 * 1024;
const KIB: usize = 1024;

/// Byte cap of the main glyph list.
pub(crate) const GLYPHS_CAP_BYTES: usize = 4 * MIB;
/// Byte cap of the main quad list.
pub(crate) const QUADS_CAP_BYTES: usize = 4 * MIB;
/// Byte cap of each overlay list, the image list, the image sort's emitted list, row spans,
/// underlines and missing tofu.
pub(crate) const OVERLAY_CAP_BYTES: usize = MIB;
/// Byte cap of the returned receipt vector. The fixed layer slot is bounded separately.
pub(crate) const RECEIPTS_CAP_BYTES: usize = 64 * KIB;
/// A fixed allowance for the one empty layer slot; every target verifies its payload fits.
pub(crate) const LAYER_SLOT_CAP_BYTES: usize = 4 * KIB;
const _: () =
    assert!(std::mem::size_of::<Option<super::AssembledLayers>>() <= LAYER_SLOT_CAP_BYTES);
/// Byte cap of the pane-fill, pane-rect and staged-range lists.
pub(crate) const SMALL_CAP_BYTES: usize = 64 * KIB;
/// Byte cap of the underline-owner, row-key and image allocation-order index lists.
pub(crate) const INDEX_CAP_BYTES: usize = 256 * KIB;
/// Byte cap of all column-edge slots together, headers included.
pub(crate) const SNAPPED_CAP_BYTES: usize = MIB;
/// Byte cap of each kitty placeholder index map, past the 1,152 entries a pane can hold (1,024
/// placements and 128 uploads).
pub(crate) const PLACEHOLDER_INDEX_CAP_BYTES: usize = 64 * KIB;
/// Byte cap of the renderer's media revision list, 64 `(pane id, revision)` pairs, reported with
/// the scratch.
pub(crate) const MEDIA_REVISIONS_CAP_BYTES: usize = KIB;

/// The most one renderer retains for draws, media revisions and planning: the sum of every
/// cap. `sonicterm-types` records the same figure for the `FrameScratch` class; a test ties the two.
#[cfg(test)]
pub(crate) const FRAME_SCRATCH_CAP: usize = GLYPHS_CAP_BYTES
    + QUADS_CAP_BYTES
    + 7 * OVERLAY_CAP_BYTES
    + 3 * SMALL_CAP_BYTES
    + 3 * INDEX_CAP_BYTES
    + SNAPPED_CAP_BYTES
    + 2 * PLACEHOLDER_INDEX_CAP_BYTES
    + MEDIA_REVISIONS_CAP_BYTES
    + crate::frame_plan::PLAN_CAP_BYTES
    + RECEIPTS_CAP_BYTES
    + LAYER_SLOT_CAP_BYTES;

/// Elements of `T` that fit in `cap_bytes`.
pub(crate) const fn cap_elems<T>(cap_bytes: usize) -> usize {
    cap_bytes / std::mem::size_of::<T>()
}

/// Bytes `held` reserves.
fn reserved<T>(held: &Vec<T>) -> usize {
    held.capacity().saturating_mul(std::mem::size_of::<T>())
}

/// End one pass for one reused vector that held `used` elements: clear it, release its excess
/// by the vertex scratch's rule, then replace it by an empty vector of exactly the cap's
/// elements when it still reserves more than `cap_bytes`.
pub(crate) fn finish_vec<T>(held: &mut Vec<T>, used: usize, cap_bytes: usize) {
    held.clear();
    release_excess(held, used);
    let cap = cap_elems::<T>(cap_bytes);
    if held.capacity() > cap {
        // The vector still reserves more than its cap, so it is replaced at the cap.
        *held = Vec::with_capacity(cap);
    }
}

/// End one pass for one vector: a completed pass releases by its use ([`finish_vec`]); an
/// incomplete one only clears the vector and holds it within its cap, keeping its warm capacity.
fn finish_part<T>(held: &mut Vec<T>, cap_bytes: usize, completed: bool) {
    if completed {
        // A completed pass's length is the frame's use, so it drives the release rule.
        let used = held.len();
        finish_vec(held, used, cap_bytes);
    } else {
        // When: `completed` is false, the length understates the frame; nothing is released by use.
        held.clear();
        let cap = cap_elems::<T>(cap_bytes);
        if held.capacity() > cap {
            // A vector reserving more than its cap is replaced at the cap.
            *held = Vec::with_capacity(cap);
        }
    }
}

/// How a pass that leased the scratch ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PassEnd {
    /// The pass assembled a drawable frame; presentation read it, whatever its outcome.
    Completed,
    /// The pass stopped part-way: an `Err`, an atlas retry, a partial fallback or unwinding.
    Incomplete,
}

/// Bytes the column-edge slots reserve: the slot headers and every slot's buffer.
pub(crate) fn snapped_bytes(snapped: &Vec<Vec<f32>>) -> usize {
    reserved(snapped) + snapped.iter().map(reserved).sum::<usize>()
}

/// Fill column-edge slot `slot` of `snapped` for a pane at `origin_x` with `cols` cells of
/// `cell_w`, growing the slot list as needed and recording the pass's peak slot count.
pub(crate) fn fill_snapped_slot(
    snapped: &mut Vec<Vec<f32>>,
    peak: &mut usize,
    slot: usize,
    origin_x: f32,
    cell_w: f32,
    cols: u16,
) {
    if snapped.len() <= slot {
        // This pass reaches a slot the list has never held, so empty slots are added.
        snapped.resize_with(slot + 1, Vec::new);
    }
    *peak = (*peak).max(slot + 1);
    super::fill_snapped_cell_x(&mut snapped[slot], origin_x, cell_w, cols);
}

/// Bytes a hash map of `capacity` usable slots of `(K, V)` reserves: hashbrown's bucket count (the
/// next power of two of 8/7 of the capacity, at least 4) times the entry and its control byte,
/// plus one control group.
pub(crate) fn map_bytes<K, V>(capacity: usize) -> usize {
    if capacity == 0 {
        // When: capacity is 0, the map has never allocated.
        return 0;
    }
    let buckets = (capacity.saturating_mul(8) / 7).max(4).next_power_of_two();
    buckets.saturating_mul(std::mem::size_of::<(K, V)>() + 1).saturating_add(16)
}

/// One pane's virtual kitty placements, indexed for placeholder runs: positions in the pane's
/// image list, rebuilt for each pane that has runs and kept between frames so a steady frame
/// allocates no map.
#[derive(Debug, Default)]
pub(crate) struct PlaceholderIndexScratch {
    /// `(image id, placement id)` to the first virtual placement's position.
    pub(crate) exact: std::collections::HashMap<(u32, u32), usize>,
    /// Image id to its first virtual placement's position, for placement id 0.
    pub(crate) any: std::collections::HashMap<u32, usize>,
}

impl PlaceholderIndexScratch {
    /// Bytes both maps reserve.
    pub(crate) fn retained_bytes(&self) -> usize {
        map_bytes::<(u32, u32), usize>(self.exact.capacity())
            + map_bytes::<u32, usize>(self.any.capacity())
    }

    /// Clear both maps and drop any that reserves more than its cap.
    fn finish(&mut self) {
        self.exact.clear();
        self.any.clear();
        if map_bytes::<(u32, u32), usize>(self.exact.capacity()) > PLACEHOLDER_INDEX_CAP_BYTES {
            // Over its cap, `exact` is dropped; the next pane rebuilds it.
            self.exact = std::collections::HashMap::new();
        }
        if map_bytes::<u32, usize>(self.any.capacity()) > PLACEHOLDER_INDEX_CAP_BYTES {
            // Over its cap, `any` is dropped; the next pane rebuilds it.
            self.any = std::collections::HashMap::new();
        }
    }
}

/// The two orderings inline-image emission sorts each frame, kept so a steady frame allocates
/// neither: placement indices in atlas-allocation order, and each emitted draw with its painter
/// order before the painter sort.
#[derive(Debug, Default)]
pub(crate) struct ImageSortScratch {
    /// Placement indices, newest image first.
    pub(crate) allocation_order: Vec<usize>,
    /// Each emitted draw with its placement's painter order.
    pub(crate) emitted: Vec<(usize, ImageInstance)>,
}

/// The draw vectors one assembly pass fills and presentation reads.
#[derive(Debug, Default)]
pub(crate) struct FrameScratch {
    /// Terminal and tab-title glyphs.
    pub(crate) glyphs: Vec<GlyphInstance>,
    /// Modal and overlay glyphs, drawn after the overlay quads.
    pub(crate) overlay_glyphs: Vec<GlyphInstance>,
    /// Backgrounds, cursors, decorations and chrome quads.
    pub(crate) quads: Vec<QuadInstance>,
    /// Overlay quads, drawn after the terminal text.
    pub(crate) overlay_quads: Vec<QuadInstance>,
    /// Program-background pane fills, which replace the pixels under them before any quad
    /// blends, so a translucent window shows them at its opacity; one per overridden pane.
    pub(crate) pane_fills: Vec<QuadInstance>,
    /// Inline image draws.
    pub(crate) images: Vec<ImageInstance>,
    /// Inline-image emission's two sort buffers.
    pub(crate) image_sort: ImageSortScratch,
    /// The kitty placeholder index of the pane being drawn.
    pub(crate) placeholder_index: PlaceholderIndexScratch,
    /// Each emitted row's glyph range and ink.
    pub(crate) row_spans: Vec<RowGlyphSpan>,
    /// Underline runs with their pane's origin and columns.
    pub(crate) underlines: Vec<FrameUnderline>,
    /// Per underline, the staging index of the row that pushed it.
    pub(crate) underline_owners: Vec<usize>,
    /// Per drawn pane, the staging indices its rows took.
    pub(crate) staged_ranges: Vec<(u64, Range<usize>)>,
    /// Missing-glyph outlines collected during the cell walk.
    pub(crate) missing_tofu: Vec<TofuQuad>,
    /// Every planned pane's rect.
    pub(crate) pane_rects: Vec<(u64, PaneRect)>,
    /// Column-edge buffers, one slot per (pane, site).
    pub(crate) snapped: Vec<Vec<f32>>,
    /// Slots this pass filled; slots above it are dropped first on release.
    pub(crate) snapped_peak: usize,
    /// One pane's row keys while its rows are pinned.
    pub(crate) row_keys: Vec<u64>,
}

impl FrameScratch {
    /// Return the scratch after a pass. Every vector is cleared and held within its cap. Only a
    /// `Completed` pass, which assembled a drawable frame, also shrinks each vector by its use and
    /// drops the column-edge slots above its peak; an `Incomplete` one (an `Err`, a retry, a
    /// fallback or unwinding) stopped part-way, so its use understates the frame's working set
    /// and keeps every warm buffer.
    pub(crate) fn finish(&mut self, pass: PassEnd) {
        let completed = pass == PassEnd::Completed;
        finish_part(&mut self.glyphs, GLYPHS_CAP_BYTES, completed);
        finish_part(&mut self.overlay_glyphs, OVERLAY_CAP_BYTES, completed);
        finish_part(&mut self.quads, QUADS_CAP_BYTES, completed);
        finish_part(&mut self.overlay_quads, OVERLAY_CAP_BYTES, completed);
        finish_part(&mut self.pane_fills, SMALL_CAP_BYTES, completed);
        finish_part(&mut self.images, OVERLAY_CAP_BYTES, completed);
        finish_part(&mut self.image_sort.allocation_order, INDEX_CAP_BYTES, completed);
        finish_part(&mut self.image_sort.emitted, OVERLAY_CAP_BYTES, completed);
        self.placeholder_index.finish();
        finish_part(&mut self.row_spans, OVERLAY_CAP_BYTES, completed);
        finish_part(&mut self.underlines, OVERLAY_CAP_BYTES, completed);
        finish_part(&mut self.underline_owners, INDEX_CAP_BYTES, completed);
        finish_part(&mut self.staged_ranges, SMALL_CAP_BYTES, completed);
        finish_part(&mut self.missing_tofu, OVERLAY_CAP_BYTES, completed);
        finish_part(&mut self.pane_rects, SMALL_CAP_BYTES, completed);
        finish_part(&mut self.row_keys, INDEX_CAP_BYTES, completed);
        if completed {
            // After a completed pass, slots above its peak are not part of the working set.
            self.snapped.truncate(self.snapped_peak);
        }
        for slot in &mut self.snapped {
            finish_part(slot, SNAPPED_CAP_BYTES, completed);
        }
        self.snapped_peak = 0;
        while snapped_bytes(&self.snapped) > SNAPPED_CAP_BYTES {
            let Some(largest) =
                (0..self.snapped.len()).max_by_key(|index| self.snapped[*index].capacity())
            else {
                // When: there is no `largest` slot yet the headers pass the cap, they are released.
                self.snapped = Vec::new();
                break;
            };
            if self.snapped[largest].capacity() == 0 {
                // When: even the `largest` slot has no capacity, only the headers are left to release.
                self.snapped = Vec::new();
                break;
            }
            self.snapped[largest] = Vec::new();
        }
    }

    /// Bytes and allocated vectors the scratch retains: every vector's capacity times its
    /// element size, plus the column-edge slot headers.
    pub(crate) fn retained_amount(&self) -> ResourceAmount {
        let parts = [
            reserved(&self.glyphs),
            reserved(&self.overlay_glyphs),
            reserved(&self.quads),
            reserved(&self.overlay_quads),
            reserved(&self.pane_fills),
            reserved(&self.images),
            reserved(&self.image_sort.allocation_order),
            reserved(&self.image_sort.emitted),
            self.placeholder_index.retained_bytes(),
            reserved(&self.row_spans),
            reserved(&self.underlines),
            reserved(&self.underline_owners),
            reserved(&self.staged_ranges),
            reserved(&self.missing_tofu),
            reserved(&self.pane_rects),
            reserved(&self.row_keys),
            snapped_bytes(&self.snapped),
        ];
        ResourceAmount {
            bytes: parts.iter().sum::<usize>(),
            items: parts.iter().filter(|bytes| **bytes > 0).count(),
        }
    }
}

/// Where the scratch lives between passes.
#[derive(Debug, Default)]
struct HomeState {
    /// The scratch while no pass or presentation holds it.
    held: Option<FrameScratch>,
    /// Whether a lease or presentation holds the scratch.
    lent: bool,
    /// Whether a restored scratch is kept for the next pass; off drops it, so every pass
    /// allocates afresh (a test compares the two).
    no_reuse: bool,
    /// A release was requested while the scratch was lent: the next restore drops it, whatever
    /// the reuse setting is then, and clears this.
    release_on_restore: bool,
}

/// The renderer's frame scratch between passes, shared with the lease a pass holds.
#[derive(Debug, Clone, Default)]
pub(crate) struct ScratchHome {
    state: std::rc::Rc<RefCell<HomeState>>,
}

impl ScratchHome {
    /// A home holding no scratch yet.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Lend the scratch to one assembly pass; an empty one when none is held.
    pub(crate) fn lease(&self) -> ScratchLease {
        let mut state = self.state.borrow_mut();
        state.lent = true;
        let scratch = state.held.take().unwrap_or_default();
        ScratchLease {
            home: self.clone(),
            scratch: Some(scratch),
            overlay_edges: None,
            pass: PassEnd::Incomplete,
        }
    }

    /// Take the scratch back from the lease that held it: finish it by how its `pass` ended and
    /// keep it for the next pass, or drop it when reuse is off. Only the lease's drop calls this.
    fn restore(&self, mut scratch: FrameScratch, pass: PassEnd) {
        scratch.finish(pass);
        let mut state = self.state.borrow_mut();
        debug_assert!(state.lent, "only the one holder restores the frame scratch");
        debug_assert!(state.held.is_none(), "the home never holds a second scratch");
        state.lent = false;
        // The release request is consumed here exactly once, before reuse is consulted, so turning
        // reuse on while the scratch is lent cannot undo it.
        let release = std::mem::take(&mut state.release_on_restore);
        if !release && !state.no_reuse {
            // Reuse is on and no release is pending, so the finished buffers wait for the next pass.
            state.held = Some(scratch);
        }
    }

    /// Release the scratch for a covered window's trim: drop it if the home holds it, else ask
    /// the lease's restore to drop it. Nothing is taken from a live lease, so exactly one holder
    /// remains. Calling it again before the restore changes nothing more.
    pub(crate) fn release_held(&self) {
        let mut state = self.state.borrow_mut();
        if state.lent {
            // A lease holds the scratch, so its restore drops it instead of keeping it.
            state.release_on_restore = true;
        } else {
            // When: `lent` is false, the home holds the scratch and drops it now.
            state.held = None;
        }
    }

    /// Whether a release waits for the lease's restore; tests check that it is consumed once.
    #[cfg(test)]
    pub(crate) fn release_pending(&self) -> bool {
        self.state.borrow().release_on_restore
    }

    /// Whether a lease holds the scratch; tests check the one-holder rule with it.
    #[cfg(test)]
    pub(crate) fn is_lent(&self) -> bool {
        self.state.borrow().lent
    }

    /// Keep restored scratch for the next pass when `reuse`; otherwise drop it now and on every
    /// later restore.
    pub(crate) fn set_reuse(&self, reuse: bool) {
        let mut state = self.state.borrow_mut();
        state.no_reuse = !reuse;
        if !reuse {
            // Reuse is turned off, so the held buffers are released at once.
            state.held = None;
        }
    }

    /// What the home retains between passes; zero while the scratch is lent.
    pub(crate) fn retained_amount(&self) -> ResourceAmount {
        self.state.borrow().held.as_ref().map(FrameScratch::retained_amount).unwrap_or_default()
    }
}

/// One pass's hold on the frame scratch, from assembly through presentation; dropping it, on
/// any exit including unwinding, restores the scratch to its home.
#[derive(Debug)]
pub(crate) struct ScratchLease {
    home: ScratchHome,
    scratch: Option<FrameScratch>,
    /// The active glyph slot and its buffer, split out while overlays mutate the draw lists.
    overlay_edges: Option<(usize, Vec<f32>)>,
    /// How the pass ended so far: `Incomplete` until assembly produced a drawable frame.
    pass: PassEnd,
}

impl ScratchLease {
    /// The leased scratch.
    pub(crate) fn get(&mut self) -> &mut FrameScratch {
        self.scratch.as_mut().expect("a live lease holds the scratch")
    }

    /// The leased scratch, read-only.
    pub(crate) fn held(&self) -> &FrameScratch {
        self.scratch.as_ref().expect("a live lease holds the scratch")
    }

    /// Lend the active pane's glyph edges alongside the mutable draw lists once per pass.
    pub(super) fn overlay_parts(
        &mut self,
        active_index: usize,
        origin_x: f32,
        cell_w: f32,
        cols: u16,
    ) -> (&mut FrameScratch, &[f32]) {
        let scratch = self.scratch.as_mut().expect("a live lease holds the scratch");
        // Even slots belong to glyphs, odd slots to backgrounds. Restore clears every slot,
        // and even a zero-column glyph pass writes one edge, so empty means the pane was clipped.
        let slot = 2 * active_index;
        if scratch.snapped.get(slot).is_none_or(Vec::is_empty) {
            fill_snapped_slot(
                &mut scratch.snapped,
                &mut scratch.snapped_peak,
                slot,
                origin_x,
                cell_w,
                cols,
            );
        }
        let (_, edges) =
            self.overlay_edges.insert((slot, std::mem::take(&mut scratch.snapped[slot])));
        (scratch, edges)
    }

    /// Record that assembly produced a drawable frame, so the restore trims by this pass's use.
    /// The lease itself then travels with the frame to presentation.
    pub(crate) fn complete(&mut self) {
        self.pass = PassEnd::Completed;
    }
}

// Lifecycle: a ScratchLease restores its scratch to its home when dropped, after presentation,
// on an `Err`, a retry, a fallback or unwinding, so no exit loses the buffers.
impl Drop for ScratchLease {
    fn drop(&mut self) {
        if let Some(mut scratch) = self.scratch.take() {
            if let Some((slot, edges)) = self.overlay_edges.take() {
                // Return the loan before finish clears and caps all slots, including on unwind.
                scratch.snapped[slot] = edges;
            }
            self.home.restore(scratch, self.pass);
        }
    }
}
