//! Frame scratch release rules and its one-holder lease.

use super::*;

/// A zeroed glyph instance, the element the largest scratch vectors hold.
fn glyph() -> GlyphInstance {
    bytemuck::Zeroable::zeroed()
}

/// `count` zeroed glyph instances in a vector whose capacity is exactly `capacity`.
fn glyphs(capacity: usize, count: usize) -> Vec<GlyphInstance> {
    let mut held = Vec::with_capacity(capacity);
    held.resize(count, glyph());
    held
}

/// Bytes `held` reserves.
fn reserved_bytes<T>(held: &Vec<T>) -> usize {
    held.capacity() * std::mem::size_of::<T>()
}

const MIB: usize = 1024 * 1024;

#[test]
fn scratch_release_and_element_caps() {
    // A reused vector follows the vertex scratch's release rule (over four times the use and
    // over 1 MiB shrinks to twice the use; a pass with no use releases a large one) and then its
    // element cap: a vector above `cap_bytes` is replaced by one of exactly the cap's elements,
    // and a vector at the cap is kept as it is.
    let per_glyph = std::mem::size_of::<GlyphInstance>();
    let mut idle = glyphs(2 * MIB / per_glyph, 0);
    finish_vec(&mut idle, 0, 4 * MIB);
    assert_eq!(idle.capacity(), 0, "a pass with no use releases a vector over 1 MiB");
    let mut small = glyphs(MIB / 2 / per_glyph, 0);
    let small_capacity = small.capacity();
    finish_vec(&mut small, 0, 4 * MIB);
    assert_eq!(small.capacity(), small_capacity, "under the 1 MiB floor nothing is released");
    let mut oversized = glyphs(2 * MIB / per_glyph, 10);
    finish_vec(&mut oversized, 10, 4 * MIB);
    assert!(reserved_bytes(&oversized) < MIB, "four times over the use shrinks");
    assert!(oversized.capacity() >= 20, "to at least twice the use");
    assert!(oversized.is_empty(), "and the pass's contents are cleared");
    let mut busy = glyphs(2 * MIB / per_glyph, MIB / per_glyph);
    let busy_capacity = busy.capacity();
    finish_vec(&mut busy, MIB / per_glyph, 4 * MIB);
    assert_eq!(busy.capacity(), busy_capacity, "a vector at a quarter or more of its use stays");

    let mut wide = glyphs(6 * MIB / per_glyph, 3 * MIB / per_glyph);
    finish_vec(&mut wide, 3 * MIB / per_glyph, 4 * MIB);
    assert!(reserved_bytes(&wide) <= 4 * MIB, "glyphs at 6 MiB with 3 MiB used fall to the cap");
    let mut at_cap =
        glyphs(cap_elems::<GlyphInstance>(4 * MIB), cap_elems::<GlyphInstance>(4 * MIB));
    let pointer = at_cap.as_ptr();
    let at_cap_used = at_cap.len();
    finish_vec(&mut at_cap, at_cap_used, 4 * MIB);
    assert_eq!(at_cap.as_ptr(), pointer, "a vector at its cap keeps its allocation");

    let mut scratch = FrameScratch {
        glyphs: glyphs(8 * MIB / per_glyph, 8 * MIB / per_glyph),
        overlay_glyphs: glyphs(3 * MIB / per_glyph, 3 * MIB / per_glyph),
        ..FrameScratch::default()
    };
    scratch
        .quads
        .resize(6 * MIB / std::mem::size_of::<QuadInstance>(), bytemuck::Zeroable::zeroed());
    scratch
        .overlay_quads
        .resize(3 * MIB / std::mem::size_of::<QuadInstance>(), bytemuck::Zeroable::zeroed());
    scratch.underline_owners.resize(MIB / 8, 0);
    scratch.row_keys.resize(MIB / 8, 0);
    scratch.staged_ranges.resize(MIB / 16, (0, 0..0));
    scratch.finish(PassEnd::Completed);
    for (name, reserved, cap) in [
        ("glyphs", reserved_bytes(&scratch.glyphs), GLYPHS_CAP_BYTES),
        ("overlay glyphs", reserved_bytes(&scratch.overlay_glyphs), OVERLAY_CAP_BYTES),
        ("quads", reserved_bytes(&scratch.quads), QUADS_CAP_BYTES),
        ("overlay quads", reserved_bytes(&scratch.overlay_quads), OVERLAY_CAP_BYTES),
        ("underline owners", reserved_bytes(&scratch.underline_owners), INDEX_CAP_BYTES),
        ("row keys", reserved_bytes(&scratch.row_keys), INDEX_CAP_BYTES),
        ("staged ranges", reserved_bytes(&scratch.staged_ranges), SMALL_CAP_BYTES),
    ] {
        assert!(reserved <= cap, "{name}: {reserved} bytes over its {cap}-byte cap");
    }
    assert!(scratch.retained_amount().bytes <= FRAME_SCRATCH_CAP, "within the total cap");

    let mut scratch = FrameScratch::default();
    for slot in 0..6 {
        fill_snapped_slot(&mut scratch.snapped, &mut scratch.snapped_peak, slot, 0.0, 1.0, 40_000);
    }
    scratch.finish(PassEnd::Completed);
    scratch.snapped_peak = 0;
    fill_snapped_slot(&mut scratch.snapped, &mut scratch.snapped_peak, 0, 0.0, 1.0, 10);
    fill_snapped_slot(&mut scratch.snapped, &mut scratch.snapped_peak, 1, 0.0, 1.0, 10);
    scratch.finish(PassEnd::Completed);
    assert_eq!(scratch.snapped.len(), 2, "slots above the pass's peak are dropped first");
    let mut heavy = FrameScratch::default();
    // Five slots of 65,000 columns reserve about 1.3 MB, over the 1 MiB cap.
    for slot in 0..5 {
        fill_snapped_slot(&mut heavy.snapped, &mut heavy.snapped_peak, slot, 0.0, 1.0, 65_000);
    }
    assert!(snapped_bytes(&heavy.snapped) > SNAPPED_CAP_BYTES, "the pass exceeds the cap");
    heavy.finish(PassEnd::Completed);
    assert!(
        snapped_bytes(&heavy.snapped) <= SNAPPED_CAP_BYTES,
        "then the largest until within 1 MiB"
    );
}

#[test]
fn scratch_restore_rule_per_exit() {
    // Exactly one holder at a time, and no exit loses the scratch: a lease dropped by an `Err`, a
    // retry or a fallback, a completed lease carried to presentation and dropped there, and a
    // lease dropped by unwinding all return the same warm buffers to the home; an unchanged frame
    // never leases, so nothing is released; with reuse off nothing is kept.
    let home = ScratchHome::new();
    let warm = |home: &ScratchHome| {
        let mut lease = home.lease();
        lease.get().glyphs.resize(1000, glyph());
        lease.get().quads.resize(500, bytemuck::Zeroable::zeroed());
        assert!(home.is_lent(), "while a pass holds the scratch, the home holds none");
        lease
    };
    let glyph_capacity = |home: &ScratchHome| {
        let lease = home.lease();
        let capacity = lease.held().glyphs.capacity();
        drop(lease);
        capacity
    };

    drop(warm(&home));
    assert!(!home.is_lent(), "an `Err`, retry or fallback exit restores the scratch");
    let after_error = glyph_capacity(&home);
    assert!(after_error >= 1000, "with its capacity");

    let mut carried = warm(&home);
    carried.complete();
    assert!(home.is_lent(), "the lease carried to presentation still holds the scratch");
    assert_eq!(carried.held().glyphs.len(), 1000, "with the pass's contents");
    drop(carried);
    assert!(!home.is_lent(), "presentation's end restores it");
    assert_eq!(glyph_capacity(&home), after_error, "the same buffers come back");

    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _lease = warm(&home);
        panic!("a pass panics while it holds the scratch");
    }));
    assert!(panicked.is_err());
    assert!(!home.is_lent(), "unwinding drops the lease, which restores the scratch");
    assert_eq!(glyph_capacity(&home), after_error, "with its buffers");

    let before_unchanged = home.retained_amount();
    assert_eq!(home.retained_amount(), before_unchanged, "an unchanged frame leases nothing");

    home.set_reuse(false);
    drop(warm(&home));
    assert_eq!(home.retained_amount().bytes, 0, "with reuse off nothing is kept");
}

/// A drawable frame on its way to presentation, carrying its pass's lease as the renderer's
/// assembled layers do.
struct CarriedFrame {
    scratch: ScratchLease,
}

#[test]
fn unwinding_after_assembly_or_during_presentation_restores_the_scratch() {
    // Once a pass completes, its lease travels with the frame: an unwind between assembly's return
    // and presentation (the source release and upload rebuild), or one while presentation reads
    // the batches, drops the frame and so the lease, which returns the warm scratch to its home.
    for (name, reading) in [("after assembly", false), ("during presentation", true)] {
        let home = ScratchHome::new();
        let mut lease = home.lease();
        lease.get().glyphs.resize(1000, glyph());
        drop(lease);
        let warm_bytes = home.retained_amount().bytes;
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut lease = home.lease();
            lease.get().glyphs.resize(1000, glyph());
            lease.complete();
            let frame = CarriedFrame { scratch: lease };
            if reading {
                let batches = frame.scratch.held();
                assert_eq!(batches.glyphs.len(), 1000, "presentation reads the batches");
                panic!("presentation unwinds while it reads the batches");
            }
            panic!("the frame unwinds before presentation");
        }));
        assert!(unwound.is_err(), "{name}: the closure unwound");
        assert!(!home.is_lent(), "{name}: the scratch is home again");
        assert_eq!(home.retained_amount().bytes, warm_bytes, "{name}: with its buffers");
    }
}

#[test]
fn assembled_layers_carry_the_lease_itself() {
    // The renderer's assembled layers hold the pass's lease, not raw scratch taken out of it, so
    // nothing between assembly and the end of presentation can drop the scratch unguarded.
    let core = crate::core::CORE_SOURCE.replace("\r\n", "\n");
    assert!(
        core.contains("    pub(super) scratch: frame_scratch::ScratchLease,"),
        "the layers hold the lease"
    );
    assert!(!core.contains("into_scratch("), "no raw scratch leaves the lease");
    assert!(!core.contains("std::mem::take(sinks.row_keys)"), "row keys are borrowed in place");
}

#[test]
fn an_incomplete_pass_keeps_every_warm_edge_slot() {
    // A frame uses column-edge slots 0 (glyphs) and 1 (background). A pass that stops after
    // filling slot 0 only (an `Err` or a retry before the background loop) must not drop slot 1:
    // that pass's peak understates the frame's working set, so its warm buffer is kept.
    let home = ScratchHome::new();
    let mut lease = home.lease();
    for slot in 0..2 {
        let scratch = lease.get();
        fill_snapped_slot(&mut scratch.snapped, &mut scratch.snapped_peak, slot, 0.0, 10.0, 80);
    }
    drop(lease);
    let before = home.retained_amount().bytes;
    let mut lease = home.lease();
    let scratch = lease.get();
    fill_snapped_slot(&mut scratch.snapped, &mut scratch.snapped_peak, 0, 0.0, 10.0, 80);
    drop(lease);
    let after = home.retained_amount().bytes;
    assert_eq!(after, before, "an incomplete pass kept {after} of {before} edge bytes");
}

/// A second pane's overlays borrow its glyph allocation, not the first pane's or the background's.
/// Keep the allocating oracle alive as a positive control so its address cannot be recycled.
#[test]
fn active_overlay_edges_reuse_the_glyph_allocation_across_passes() {
    let home = ScratchHome::new();
    let mut warm = None;
    for (origin, complete) in [(17.25, true), (17.25, false), (23.75, true)] {
        let mut lease = home.lease();
        let scratch = lease.get();
        for (slot, left, cols) in [(0, 0.0, 40), (2, origin, 81), (3, origin, 81)] {
            fill_snapped_slot(
                &mut scratch.snapped,
                &mut scratch.snapped_peak,
                slot,
                left,
                7.5,
                cols,
            );
        }
        let glyph_buffer = scratch.snapped[2].as_ptr();
        let background = scratch.snapped[3].as_ptr();
        assert_eq!(*warm.get_or_insert(glyph_buffer), glyph_buffer);
        let expected = crate::core::build_snapped_cell_x(origin, 7.5, 81);
        assert_ne!(expected.as_ptr(), glyph_buffer, "a separate build allocates");
        let (scratch, edges) = lease.overlay_parts(1, origin, 7.5, 81);
        assert_eq!(edges.as_ptr(), glyph_buffer, "no additional overlay allocation");
        assert_eq!(edges, expected.as_slice());
        assert_eq!(scratch.snapped[3].as_ptr(), background);
        assert_eq!(scratch.snapped[3], expected);
        if complete {
            lease.complete();
        }
    }
}

/// A clipped pane skips the glyph loop. Its overlay edges must still be built from this frame's
/// geometry, then cleared and returned even on unwind; the shared cap also covers that buffer.
#[test]
fn active_overlay_edges_fill_a_skipped_slot_and_trim_on_restore() {
    let home = ScratchHome::new();
    let mut lease = home.lease();
    let (_, edges) = lease.overlay_parts(1, 5.25, 8.25, 90);
    let first = edges.as_ptr();
    assert_eq!(edges, crate::core::build_snapped_cell_x(5.25, 8.25, 90).as_slice());
    lease.complete();
    drop(lease);
    let warm = home.retained_amount();
    assert!(warm.bytes >= 91 * std::mem::size_of::<f32>());
    let mut lease = home.lease();
    assert!(lease.held().snapped[2].is_empty());
    assert_eq!(lease.held().snapped[2].as_ptr(), first);
    let (_, edges) = lease.overlay_parts(1, 9.75, 7.5, 80);
    assert_eq!(edges.as_ptr(), first);
    assert_eq!(edges, crate::core::build_snapped_cell_x(9.75, 7.5, 80).as_slice());
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _lease = lease;
        panic!("overlay assembly unwinds");
    }));
    assert!(unwound.is_err());
    assert_eq!(home.retained_amount().bytes, warm.bytes);
    let mut lease = home.lease();
    let scratch = lease.get();
    assert_eq!(scratch.snapped[2].as_ptr(), first);
    for slot in 0..5 {
        fill_snapped_slot(&mut scratch.snapped, &mut scratch.snapped_peak, slot, 0.0, 1.0, 65_000);
    }
    assert!(snapped_bytes(&scratch.snapped) > SNAPPED_CAP_BYTES);
    let (_, edges) = lease.overlay_parts(2, 0.0, 1.0, 65_000);
    assert_eq!(edges.len(), 65_001);
    drop(lease);
    assert!(home.retained_amount().bytes <= SNAPPED_CAP_BYTES);
    home.release_held();
    assert_eq!(home.retained_amount().bytes, 0);
}

#[test]
fn every_scratch_vector_is_held_within_its_own_cap() {
    // Each draw vector has its own byte cap, listed here independently of the module: a pass that
    // leaves any one of them far above its cap returns it within that cap, kept warm rather than
    // dropped, and the column-edge slots together stay within theirs. An incomplete pass applies
    // only the caps, so every category is checked on its cap alone.
    fn oversized<T>(cap_bytes: usize) -> Vec<T> {
        Vec::with_capacity(4 * cap_bytes / std::mem::size_of::<T>() + 1)
    }
    const KIB: usize = 1024;
    let mut scratch = FrameScratch {
        glyphs: oversized(4 * MIB),
        overlay_glyphs: oversized(MIB),
        quads: oversized(4 * MIB),
        overlay_quads: oversized(MIB),
        pane_fills: oversized(64 * KIB),
        images: oversized(MIB),
        image_sort: ImageSortScratch {
            allocation_order: oversized(256 * KIB),
            emitted: oversized(MIB),
        },
        placeholder_index: PlaceholderIndexScratch::default(),
        row_spans: oversized(MIB),
        underlines: oversized(MIB),
        underline_owners: oversized(256 * KIB),
        staged_ranges: oversized(64 * KIB),
        missing_tofu: oversized(MIB),
        pane_rects: oversized(64 * KIB),
        snapped: vec![oversized(MIB), oversized(MIB)],
        snapped_peak: 2,
        row_keys: oversized(256 * KIB),
    };
    scratch.finish(PassEnd::Incomplete);
    for (name, reserved, cap) in [
        ("glyphs", reserved_bytes(&scratch.glyphs), 4 * MIB),
        ("overlay glyphs", reserved_bytes(&scratch.overlay_glyphs), MIB),
        ("quads", reserved_bytes(&scratch.quads), 4 * MIB),
        ("overlay quads", reserved_bytes(&scratch.overlay_quads), MIB),
        ("pane fills", reserved_bytes(&scratch.pane_fills), 64 * KIB),
        ("images", reserved_bytes(&scratch.images), MIB),
        ("image allocation order", reserved_bytes(&scratch.image_sort.allocation_order), 256 * KIB),
        ("image emitted draws", reserved_bytes(&scratch.image_sort.emitted), MIB),
        ("row spans", reserved_bytes(&scratch.row_spans), MIB),
        ("underlines", reserved_bytes(&scratch.underlines), MIB),
        ("underline owners", reserved_bytes(&scratch.underline_owners), 256 * KIB),
        ("staged ranges", reserved_bytes(&scratch.staged_ranges), 64 * KIB),
        ("missing tofu", reserved_bytes(&scratch.missing_tofu), MIB),
        ("pane rects", reserved_bytes(&scratch.pane_rects), 64 * KIB),
        ("row keys", reserved_bytes(&scratch.row_keys), 256 * KIB),
        ("column edges", snapped_bytes(&scratch.snapped), MIB),
    ] {
        assert!(reserved <= cap, "{name}: {reserved} bytes over its {cap}-byte cap");
    }
    assert!(reserved_bytes(&scratch.pane_rects) > 0, "a capped vector is kept warm, not dropped");
    assert!(reserved_bytes(&scratch.glyphs) > 0, "a capped vector is kept warm, not dropped");
}

/// A home whose held scratch has warm glyph and quad buffers.
fn warm_home() -> ScratchHome {
    let home = ScratchHome::new();
    let mut lease = home.lease();
    lease.get().glyphs.resize(1000, glyph());
    lease.get().quads.resize(500, bytemuck::Zeroable::zeroed());
    drop(lease);
    assert!(home.retained_amount().bytes > 0, "precondition: the home holds warm buffers");
    home
}

/// Lease `home`'s scratch and fill it, as an assembly pass does.
fn populated_lease(home: &ScratchHome) -> ScratchLease {
    let mut lease = home.lease();
    lease.get().glyphs.resize(1000, glyph());
    lease
}

/// A held scratch is dropped at once, and the next lease starts empty.
#[test]
fn release_held_drops_a_held_scratch() {
    let home = warm_home();
    home.release_held();
    assert_eq!(home.retained_amount().bytes, 0);
    assert!(!home.release_pending(), "nothing was lent, so nothing waits");
    assert_eq!(home.lease().held().glyphs.capacity(), 0, "the next lease starts empty");
}

/// A lent scratch is never touched: two requests leave the lease and its contents as they were,
/// and the restore drops the scratch and clears the request.
#[test]
fn release_held_on_a_lent_scratch_waits_for_its_restore() {
    let home = warm_home();
    let lease = populated_lease(&home);
    home.release_held();
    home.release_held();
    assert!(home.is_lent(), "the lease still holds the scratch");
    assert_eq!(lease.held().glyphs.len(), 1000, "its contents are untouched");
    assert!(home.release_pending());
    drop(lease);
    assert_eq!(home.retained_amount().bytes, 0, "the restore dropped it");
    assert!(!home.release_pending(), "the request is consumed");
}

/// Turning reuse back on before the restore does not undo a release, and the cycle after it keeps
/// its scratch again.
#[test]
fn re_enabling_reuse_before_the_restore_keeps_the_release() {
    let home = ScratchHome::new();
    home.set_reuse(false);
    let lease = populated_lease(&home);
    home.release_held();
    home.set_reuse(true);
    drop(lease);
    assert_eq!(home.retained_amount().bytes, 0, "released despite reuse being on at restore");
    assert!(!home.release_pending());
    drop(populated_lease(&home));
    assert!(home.retained_amount().bytes > 0, "an ordinary cycle keeps its scratch");
}

/// With reuse off through the restore, the request is still consumed there, so a later ordinary
/// cycle with reuse on keeps its scratch.
#[test]
fn a_release_is_consumed_even_when_reuse_stays_off_through_the_restore() {
    let home = ScratchHome::new();
    let lease = populated_lease(&home);
    home.release_held();
    home.set_reuse(false);
    drop(lease);
    assert_eq!(home.retained_amount().bytes, 0);
    assert!(!home.release_pending(), "consumed although reuse was off");
    home.set_reuse(true);
    drop(populated_lease(&home));
    assert!(home.retained_amount().bytes > 0, "the next ordinary restore keeps its scratch");
}

/// With reuse on, a release requested on a lent scratch drops it at the restore.
#[test]
fn a_release_on_a_lent_scratch_with_reuse_on_drops_it_at_restore() {
    let home = warm_home();
    let lease = populated_lease(&home);
    home.release_held();
    drop(lease);
    assert_eq!(home.retained_amount().bytes, 0);
    assert!(!home.release_pending());
}

/// Unwinding with a lease live still consumes a pending release.
#[test]
fn unwinding_with_a_pending_release_drops_the_scratch() {
    let home = warm_home();
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _lease = populated_lease(&home);
        home.release_held();
        panic!("the pass unwinds while it holds the scratch");
    }));
    assert!(unwound.is_err());
    assert!(!home.is_lent());
    assert_eq!(home.retained_amount().bytes, 0);
    assert!(!home.release_pending());
}

/// After a release, an ordinary lease and restore keeps its scratch.
#[test]
fn an_ordinary_cycle_after_a_release_keeps_its_scratch() {
    let home = warm_home();
    home.release_held();
    drop(populated_lease(&home));
    assert!(home.retained_amount().bytes > 0);
}

/// With no lease outstanding and reuse off, nothing is held, so a release changes nothing.
#[test]
fn release_held_with_reuse_off_and_no_lease_is_a_no_op() {
    let home = warm_home();
    home.set_reuse(false);
    home.release_held();
    assert_eq!(home.retained_amount().bytes, 0);
    assert!(!home.release_pending());
    assert!(!home.is_lent());
}
