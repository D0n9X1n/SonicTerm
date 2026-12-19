//! The planned trim evicts exactly what a per-buffer set selects, keeps entry order, and reports
//! the retained figure the trim leaves.

use std::sync::Arc;

use super::*;
use crate::lib_tests::CountAllocations;

/// The per-buffer oracle: the oldest distinct buffers by id until the rest fit, every entry of an
/// evicted buffer removed.
fn oracle_trim(images: &mut Vec<InlineImage>, byte_budget: usize) -> Vec<InlineImage> {
    let mut buffers: Vec<(u64, usize)> = Vec::new();
    for image in images.iter() {
        if !buffers.iter().any(|(id, _)| *id == image.id) {
            buffers.push((image.id, image.bgra.len()));
        }
    }
    buffers.sort_by_key(|(id, _)| *id);
    let mut retained: usize = buffers.iter().map(|(_, bytes)| bytes).sum();
    let mut evict = 0;
    while buffers.len() - evict > MAX_RETAINED_INLINE_IMAGES
        || (retained > byte_budget && buffers.len() - evict > 1)
    {
        retained -= buffers[evict].1;
        evict += 1;
    }
    let evicted_ids: Vec<u64> = buffers[..evict].iter().map(|(id, _)| *id).collect();
    let (evicted, kept) =
        std::mem::take(images).into_iter().partition(|image| evicted_ids.contains(&image.id));
    *images = kept;
    evicted
}

/// An entry of buffer `id` holding `bytes`; entries made with one `id` share one buffer.
fn entry(
    id: u64,
    bytes: usize,
    buffers: &mut std::collections::HashMap<u64, Arc<[u8]>>,
) -> InlineImage {
    let bgra = Arc::clone(buffers.entry(id).or_insert_with(|| Arc::from(vec![0u8; bytes])));
    InlineImage { id, row: 0, col: 0, scroll_mark: 0, width: 1, height: 1, bgra, kitty: None }
}

// Give each placement a distinct row so reordering two entries of the same buffer is observable.
fn check_media_plan(ids: &[u64], budget: usize) -> [(u64, usize); 2] {
    let mut buffers = std::collections::HashMap::new();
    let mut images: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(row, &id)| {
            let mut image = entry(id, id as usize * 4, &mut buffers);
            image.row = row as u16;
            image
        })
        .collect();
    let placements = |list: &[InlineImage]| {
        list.iter().map(|image| (image.id, image.row, image.bgra.as_ptr())).collect::<Vec<_>>()
    };
    let original = placements(&images);
    let mut kept = images.clone();
    let removed = oracle_trim(&mut kept, budget);

    // Measure each read-only pass independently, excluding the oracle and eviction vector.
    let counter = CountAllocations::start();
    let retained = retained_inline_media(&images);
    let count_cost = (counter.count(), counter.peak_bytes());
    drop(counter);
    let counter = CountAllocations::start();
    let plan = TrimPlan::new(&images, budget);
    let plan_cost = (counter.count(), counter.peak_bytes());
    drop(counter);

    assert_eq!(placements(&images), original);
    let amount = |buffers: &std::collections::HashMap<u64, Arc<[u8]>>| ResourceAmount {
        bytes: buffers.values().map(|pixels| pixels.len()).sum(),
        items: buffers.len(),
    };
    assert_eq!(retained, amount(&buffers));
    assert_eq!(plan.before, retained);
    for image in &removed {
        buffers.remove(&image.id);
    }
    assert_eq!(plan.after, amount(&buffers));
    assert_eq!(plan.cutoff, removed.iter().map(|image| image.id).max());
    assert_eq!(placements(&plan.take(&mut images)), placements(&removed));
    assert_eq!(placements(&images), placements(&kept));
    assert_eq!(images.iter().map(|image| image.id).max(), ids.iter().copied().max());
    let costs = [count_cost, plan_cost];
    if ids.is_sorted() {
        assert_eq!(costs, [(0, 0); 2], "ids={ids:?}, budget={budget}");
    }
    costs
}

// Distinct placements, not distinct ids, bound the metadata workspace. Exercise both
// sides of the count cap and a last-pair inversion after a long ordered prefix.
#[test]
fn media_reordered_metadata_stays_inline_through_sixteen_and_spills_at_most_once() {
    let pair_bytes = std::mem::size_of::<(u64, usize)>();
    let counter = CountAllocations::start();
    let control = std::hint::black_box(vec![(0_u64, 0_usize); 17]);
    let measured = (counter.count(), counter.peak_bytes());
    drop(counter);
    assert_eq!(measured, (1, control.len() * pair_bytes));

    let mut excess = None;
    for count in (0..=18).chain([32, 128, 129, MAX_KITTY_PLACEMENTS]) {
        let ordered: Vec<_> = (1..=count as u64).collect();
        let mut late = ordered.clone();
        let mut replaced = ordered.clone();
        if count >= 2 {
            late.swap(count - 2, count - 1);
            // At 129 placements the repeated oldest id leaves exactly 128 distinct buffers.
            replaced[count - 1] = 1;
        }
        let reversed = ordered.iter().rev().copied().collect();
        // Both ids recur nonadjacently; together they account for exactly 16 bytes.
        let repeated = [3, 1].into_iter().cycle().take(count).collect();
        for (order, ids) in [
            ("ordered", ordered),
            ("late", late),
            ("reversed", reversed),
            ("repeated", repeated),
            ("replaced", replaced),
        ] {
            if count > 2 {
                assert_eq!(ids.is_sorted(), order == "ordered");
            }
            for budget in [0, 15, 16, usize::MAX] {
                let costs = check_media_plan(&ids, budget);
                for cost in costs {
                    if cost != (0, 0) && (count <= 16 || cost != (1, count * pair_bytes)) {
                        excess = Some((order, count, budget, costs));
                    }
                }
            }
        }
    }
    // Exercise the entire oracle matrix before reporting the last over-budget pair.
    assert_eq!(excess, None, "unexpected (order, count, budget, [retained, plan]) costs");
}

/// A real allocation verifies the counter before checking ordered growth across the count cap.
#[test]
fn media_ordered_counts_and_plans_without_scratch_allocations() {
    let control = CountAllocations::start();
    let allocation = std::hint::black_box(vec![0u8; 32]);
    assert!(control.count() > 0);
    drop(control);
    drop(allocation);

    let ids: Vec<_> = (1..=129).collect();
    for count in [0, 1, 2, 16, 64, 128, 129] {
        check_media_plan(&ids[..count], usize::MAX);
        check_media_plan(&ids[..count], 0);
    }
    // A repeated placement at the count cap must not evict the oldest buffer.
    let mut placements = ids[..128].to_vec();
    placements.push(128);
    check_media_plan(&placements, usize::MAX);
    placements.push(129);
    check_media_plan(&placements, usize::MAX);

    // Three distinct buffers need 24 bytes; keep both placements of the newest even at zero.
    for budget in [24, 23, 20, 19, 0] {
        check_media_plan(&[1, 1, 2, 3, 3], budget);
    }
}

/// Replacing an older image after a newer one must still evict by buffer age, not placement order.
#[test]
fn media_ordered_plan_matches_the_oracle_for_nonadjacent_repeated_ids() {
    for budget in [usize::MAX, 28, 16, 0] {
        check_media_plan(&[3, 1, 4, 2, 1, 4, 3], budget);
    }
}

/// A deterministic generator, so a failing list replays exactly.
struct Lcg(u64);

impl Lcg {
    fn below(&mut self, bound: u64) -> u64 {
        self.0 =
            self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % bound
    }
}

/// Over seeded lists whose entries repeat ids out of order (kitty placements re-placed after newer
/// images), the plan evicts the same entries in the same order as the oracle, keeps the rest in
/// order, and its retained figure is what the list holds afterwards.
#[test]
fn the_planned_trim_matches_the_per_buffer_set() {
    for seed in 0..128u64 {
        let mut rng = Lcg(seed);
        let mut buffers = std::collections::HashMap::new();
        let count = rng.below(160) as usize;
        let mut images: Vec<InlineImage> = (0..count)
            .map(|_| {
                let id = rng.below(140) + 1;
                entry(id, (id as usize % 7 + 1) * 100, &mut buffers)
            })
            .collect();
        let budget = rng.below(6000) as usize;
        let mut expected = images.clone();
        let expected_evicted = oracle_trim(&mut expected, budget);

        let plan = TrimPlan::new(&images, budget);
        let evicted = plan.take(&mut images);
        let ids = |list: &[InlineImage]| list.iter().map(|image| image.id).collect::<Vec<_>>();
        assert_eq!(ids(&evicted), ids(&expected_evicted), "seed {seed}: evicted");
        assert_eq!(ids(&images), ids(&expected), "seed {seed}: kept");
        assert_eq!(plan.after, retained_inline_media(&images), "seed {seed}: after");
    }
}
