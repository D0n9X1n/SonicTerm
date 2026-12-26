use super::*;
use crate::grid::grid_test_support::{is_packed, tinted};

// A row mask is embedded in every partial receipt, including those retained between frames.
#[cfg(target_pointer_width = "64")]
#[test]
fn row_mask_stays_within_three_words() {
    assert!(std::mem::size_of::<RowSet>() <= 24);
}

// Only words through the highest selected bit participate in equality, hashing and Debug.
// Interior zero words matter; unused capacity and insertion order do not.
#[test]
fn row_mask_keeps_canonical_words_across_storage_boundaries() {
    use std::hash::{DefaultHasher, Hash, Hasher};

    fn digest(value: &impl Hash) -> u64 {
        let mut hasher = DefaultHasher::new();
        value.hash(&mut hasher);
        hasher.finish()
    }

    let high = 1_u64 << 63;
    for (selected, words) in [
        (vec![], vec![]),
        (vec![0, 63], vec![high | 1]),
        (vec![64], vec![0, 1]),
        (vec![63, 64, 127], vec![high, high | 1]),
        (vec![0, 127, 128], vec![1, high, 1]),
        (vec![128], vec![0, 0, 1]),
    ] {
        let mut mask = RowSet::default();
        for &row in selected.iter().rev() {
            mask.insert(row);
            mask.insert(row);
        }
        assert_eq!(mask, selected.iter().copied().collect::<RowSet>());
        assert_eq!(mask.is_empty(), selected.is_empty());
        assert!(mask.iter().eq(selected.iter().copied()));
        for row in [0, 1, 63, 64, 65, 126, 127, 128, 129] {
            assert_eq!(mask.contains(row), selected.contains(&row));
        }
        assert_eq!(digest(&mask), digest(&words));
        assert_eq!(format!("{mask:?}"), format!("RowSet {{ words: {words:?} }}"));
    }
}

// A lone high row starts with no low words to grow from. Reserve the direct sparse length
// beyond the four-word minimum, without exposing unused capacity as selected words.
#[test]
fn row_mask_direct_sparse_insert_reserves_only_the_required_words() {
    for row in [128, 256, 320, 384, 448, 4095, 65534] {
        let mut mask = RowSet::new();
        mask.insert(row);
        let RowWords::Heap(words) = &mask.words else { panic!("row {row} must spill") };
        let required = row / 64 + 1;
        assert_eq!((words.len(), words.capacity()), (required, required.max(4)));
        assert!(mask.iter().eq([row]));
    }
}

// Each batch after the first starts from a clone, including empty batches. A cloned Vec
// can grow differently from a fresh one with the same bits; compare every heap step.
#[test]
fn row_mask_cloned_growth_matches_vec_at_each_spill_and_extension() {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};

    let hashes = BuildHasherDefault::<DefaultHasher>::default();
    let mut mismatches = Vec::new();
    let mut replay = |batches: &[&[usize]]| {
        let mut mask = RowSet::new();
        let mut fresh = RowSet::new();
        let mut words = Vec::<u64>::new();
        for (index, batch) in batches.iter().enumerate() {
            if index != 0 {
                let cloned = (mask.clone(), words.clone());
                assert_eq!(cloned.0, mask);
                assert_eq!(cloned.1, words);
                (mask, words) = cloned;
            }
            // Check the clone itself before the next insert can change its storage again.
            for step in std::iter::once(None).chain(batch.iter().copied().map(Some)) {
                if let Some(row) = step {
                    mask.insert(row);
                    fresh.insert(row);
                    let word = row / 64;
                    if word >= words.len() {
                        words.resize(word + 1, 0);
                    }
                    words[word] |= 1 << (row % 64);
                }
                assert_eq!(mask, fresh, "clone history must not affect equality: {batches:?}");
                assert_eq!(hashes.hash_one(&mask), hashes.hash_one(&words));
                assert_eq!(format!("{mask:?}"), format!("RowSet {{ words: {words:?} }}"));
                if words.len() > 2 {
                    let RowWords::Heap(stored) = &mask.words else { panic!("missing spill") };
                    assert_eq!(stored, &words);
                    if stored.capacity() != words.capacity() {
                        mismatches.push(format!(
                            "{batches:?} batch {index} row {step:?}: {} != {}",
                            stored.capacity(),
                            words.capacity()
                        ));
                    }
                }
            }
        }
    };
    replay(&[&[], &[1, 256, 320]]);
    replay(&[&[63], &[128, 192]]);
    replay(&[&[127], &[128, 192]]);
    replay(&[&[63], &[63, 256, 576]]);
    replay(&[&[63], &[64, 256, 320]]);
    replay(&[&[63], &[64], &[256, 576]]);
    replay(&[&[127], &[], &[127, 64, 256, 576]]);
    replay(&[&[1, 127], &[2, 126, 384, 448]]);
    replay(&[&[127], &[256, 576]]);
    replay(&[&[127], &[256, 896, 960, 3712, 3776]]);
    replay(&[&[256, 576, 576, 4095]]);
    replay(&[&[1, 127, 128, 192, 256, 320], &[320, 384, 896, 4095]]);
    assert!(mismatches.is_empty(), "mask vs Vec capacity: {mismatches:#?}");
}

// A clone can cross the spill boundary and grow again without changing any earlier mask.
#[test]
fn row_mask_clones_preserve_sparse_bits_and_mutate_independently() {
    let low: RowSet = [127, 0, 64, 63].into_iter().collect();
    let mut spilled = low.clone();
    spilled.insert(128);
    spilled.insert(4095);
    let mut tall = spilled.clone();
    tall.insert(65534);
    tall.insert(1);
    spilled.insert(65);
    assert!(low.iter().eq([0, 63, 64, 127]));
    assert!(spilled.iter().eq([0, 63, 64, 65, 127, 128, 4095]));
    let selected = [0, 1, 63, 64, 127, 128, 4095, 65534];
    assert!(tall.iter().eq(selected));
    for row in selected {
        assert!(tall.contains(row));
    }
    for missing in [2, 65, 126, 129, 4096, 65533, 65535, usize::MAX] {
        assert!(!tall.contains(missing));
    }
}

// Exhaust each walk: one step per selected bit and one final check per word, including
// empty interior words. Reverse insertion and cloning must not affect order or work.
#[test]
fn row_mask_walk_visits_only_selected_bits_and_word_ends() {
    let mut excess = Vec::new();
    for mut input in [
        vec![],
        vec![63, 63],
        vec![0, 63, 64, 64, 127],
        vec![63, 64, 127, 128, 4095, 65534, 65534],
        vec![65534],
        (0..=4095).collect(),
        (0..=4095).step_by(2).collect(),
    ] {
        let original: RowSet = input.iter().rev().copied().collect();
        input.sort_unstable();
        input.dedup();
        let words = input.last().map_or(0, |row| row / 64 + 1);
        let cloned = original.clone();
        for mask in [&original, &cloned] {
            let before = ROW_MASK_STEPS.get();
            let actual = mask.iter().collect::<Vec<_>>();
            let steps = ROW_MASK_STEPS.get().wrapping_sub(before);
            assert_eq!(actual, input);
            if steps != words + input.len() {
                excess.push((words, input.len(), steps));
            }
        }
    }
    assert!(excess.is_empty(), "(words, selected, steps): {excess:?}");
}

// Coverage needs the highest bit without walking the selected rows or the empty words
// before a distant suffix. Check both fresh masks and their tight clones.
#[test]
fn row_mask_highest_skips_the_iterator_for_inline_cloned_and_spilled_words() {
    fn highest(mask: &RowSet) -> Option<usize> {
        mask.last()
    }

    let mut walks = Vec::new();
    for selected in [
        &[][..],
        &[0],
        &[63, 0],
        &[64],
        &[127, 64, 63],
        &[128, 0, 127],
        &[4095],
        &[65534, 4095, 0, 65534],
    ] {
        let expected = selected.iter().copied().max();
        let original: RowSet = selected.iter().copied().collect();
        let cloned = original.clone();
        for mask in [&original, &cloned] {
            let before = ROW_MASK_STEPS.get();
            let actual = highest(mask);
            let steps = ROW_MASK_STEPS.get().wrapping_sub(before);
            assert_eq!(actual, expected, "rows {selected:?}");
            if steps != 0 {
                walks.push((actual, steps));
            }
        }
    }
    assert!(walks.is_empty(), "(highest row, iterator steps): {walks:?}");
}

// A sparse walk crosses empty words and the grid boundary. The captured generation cannot
// clear the newer bottom-row edit, and neither clearance may touch unselected neighbours.
#[test]
fn row_mask_walk_sparse_clearance_preserves_newer_dirt() {
    let mut grid = Grid::new(2, MAX_GRID_AXIS);
    grid.clear_dirty();
    for row in [62, 63, 64, 127, 128, 129, 4094, 4095] {
        grid.row_mut(row)[0].ch = 'a';
    }
    let captured = grid.dirty_generation();
    let mask: RowSet = [65534, 4095, 128, 127, 64, 63, 63].into_iter().collect();
    grid.row_mut(4095)[0].ch = 'b';
    let written = grid.dirty_generation();
    assert!(written > captured);
    grid.clear_dirty_rows_through(&mask, captured);
    assert!(grid.dirty_rows().eq([62, 129, 4094, 4095]));
    assert_eq!(grid.dirty_generation(), written);
    grid.clear_dirty_rows_through(&mask, written);
    assert!(grid.dirty_rows().eq([62, 129, 4094]));
    assert_eq!(grid.dirty_generation(), written);
}

#[test]
fn frozen_rows_share_unchanged_storage_and_isolate_row_mut() {
    // The first capture moves the existing buffer; editing detaches only the modified row.
    let mut grid = Grid::new(8, 2);
    grid.row_mut(0)[0].ch = 'a';
    let original = std::ptr::from_ref(&grid.row(0)[0]);
    let first = grid.freeze_row(0).unwrap();
    let second = grid.freeze_row(1).unwrap();
    assert_eq!(std::ptr::from_ref(&first[0]), original);
    grid.row_mut(0)[0].ch = 'b';
    assert_eq!(first[0].ch, 'a');
    assert_eq!(grid.row(0)[0].ch, 'b');
    assert!(!std::sync::Arc::ptr_eq(&first, &grid.freeze_row(0).unwrap()));
    assert!(std::sync::Arc::ptr_eq(&second, &grid.freeze_row(1).unwrap()));
    assert!(grid.freeze_row(2).is_none());
}

/// A replacement can share every local stamp with the source. Never recycle a key after
/// exhaustion, and decline reuse once a content edit might leave the sequence unchanged.
#[test]
fn selection_keys_distinguish_grids_and_refuse_saturated_clocks() {
    let mut grid = Grid::new(10, 3);
    let first = grid.selection_content_key().unwrap();
    assert_ne!(first, Grid::new(10, 3).selection_content_key().unwrap());
    grid.row_mut(0)[0].ch = 'x';
    assert_ne!(Some(first), grid.selection_content_key());
    grid.enter_alt_screen();
    assert_ne!(grid.selection_content_key(), grid.primary_screen().selection_content_key());
    grid.leave_alt_screen();
    grid.content_seq = MAX_LINE_CONTENT_SEQ;
    assert_eq!(grid.selection_content_key(), None);
    let next = std::sync::atomic::AtomicU64::new(u64::MAX - 1);
    assert_eq!(issue_grid_identity(&next), u64::MAX - 1);
    assert_eq!(issue_grid_identity(&next), 0);
    assert_eq!(issue_grid_identity(&next), 0);
}

#[test]
fn bounded_grid_size_caps_axes_and_total_cells() {
    let (cols, rows) = bounded_grid_size(u64::MAX, u64::MAX);

    assert!(cols <= MAX_GRID_AXIS);
    assert!(rows <= MAX_GRID_AXIS);
    assert!(u32::from(cols) * u32::from(rows) <= MAX_GRID_CELLS);
}

#[test]
fn frozen_eject_and_eviction_share_instead_of_copying_a_grapheme() {
    // A borrowed short row must not be cloned for trimming, restamping or recycling.
    let mut grid = Grid::new(80, 1);
    grid.set_scrollback_limit(1);
    for glyph in ['a', '\u{0301}'] {
        grid.put_char(glyph, Color::Default, Color::Default, CellFlags::empty());
    }
    let frozen = grid.freeze_row(0).unwrap();
    grid.scroll_up(1);
    assert!(std::sync::Arc::ptr_eq(&frozen, &grid.freeze_row(0).unwrap()));
    let next = grid.freeze_row(1).unwrap();
    grid.scroll_up(1);
    assert_eq!(grid.row_storage_allocs(), 2);
    assert_eq!(grid.scrollback_evicted(), 1);
    assert!(std::sync::Arc::ptr_eq(&next, &grid.freeze_row(0).unwrap()));
    assert_eq!(frozen[0].extras(), Some("\u{0301}"));
    assert_eq!(std::sync::Arc::strong_count(&frozen), 1);
    assert!(grid.scrollback.totals_match_rows());
}

#[test]
fn frozen_compact_history_charges_each_shared_header_once_and_preserves_storage() {
    // Eject before capturing to exercise every compact form, not just flat rows.
    let mut grid = Grid::new(80, 3);
    grid.row_mut(0).fill_range(0, 80, tinted(' '));
    grid.row_mut(1)[0] = tinted('q');
    grid.row_mut(2)[0].ch = 'p';
    grid.scroll_up(3);
    let before = grid.retained_amount().bytes;
    let payload = grid.scrollback_approx_bytes();
    let cluster = grid.freeze_row(0).unwrap();
    let trimmed = grid.freeze_row(1).unwrap();
    let packed = grid.freeze_row(2).unwrap();
    assert!(cluster.is_clustered() && trimmed.is_trimmed() && is_packed(&packed));
    assert!(std::sync::Arc::ptr_eq(&trimmed, &grid.freeze_row(1).unwrap()));
    let header = std::mem::size_of::<SharedLine>() + 2 * std::mem::size_of::<usize>();
    assert_eq!(grid.retained_amount().bytes, before + 3 * header);
    assert_eq!(grid.scrollback_approx_bytes(), payload);
    assert!(grid.scrollback.totals_match_rows());
    grid.resize(80, 4);
    assert!(std::sync::Arc::ptr_eq(&trimmed, &grid.freeze_row(1).unwrap()));
    assert!(std::sync::Arc::ptr_eq(&packed, &grid.freeze_row(2).unwrap()));
    grid.enter_alt_screen();
    assert_eq!(grid.retained_amount_by_region().total(), grid.retained_amount());
    grid.resize(40, 2);
    grid.leave_alt_screen();
    assert_eq!(grid.scrollback_row(1).unwrap().len(), 40);
    assert!(grid.scrollback.totals_match_rows());
    grid.clear_scrollback();
    assert_eq!(grid.scrollback.totals(), crate::history::RowCost::default());
    assert_eq!((cluster.len(), trimmed.len(), trimmed[0].ch), (80, 80, 'q'));
    assert_eq!((packed.len(), packed[0].ch, packed[79].ch), (80, 'p', ' '));
}

#[test]
fn frozen_wrap_and_wide_cells_survive_surgery_and_screen_recycling() {
    // A last-column edit revokes the live successor's wrap without changing the saved pair.
    let mut grid = Grid::new(4, 3);
    for glyph in "abcd界".chars() {
        grid.put_char(glyph, Color::Default, Color::Default, CellFlags::empty());
    }
    let wrapped = grid.freeze_row(1).unwrap();
    grid.erase_cells(0, 3, 1);
    assert!(!grid.row(1).soft_wrapped_from_previous());
    grid.insert_cells(1, 0, 1);
    grid.delete_cells(1, 1, 1);
    grid.enter_alt_screen();
    grid.row_mut(0)[0].ch = 'z';
    let alternate = grid.freeze_row(0).unwrap();
    grid.scroll_up(1);
    grid.scroll_down(1);
    grid.leave_alt_screen();
    grid.erase_screen();
    assert_eq!(alternate[0].ch, 'z');
    assert!(wrapped.soft_wrapped_from_previous());
    assert_eq!(wrapped[0].ch, '界');
    assert!(wrapped[1].flags.contains(CellFlags::WIDE_CONT));
}

#[test]
fn frozen_view_maps_history_and_live_rows_without_rebasing_dirty_indices() {
    // The view shows one history row and two live rows; dirty row 2 is offscreen but still live.
    let mut grid = Grid::new(40, 3);
    grid.set_scrollback_limit(2);
    grid.row_mut(0)[0].ch = 'a';
    grid.row_mut(1)[0].ch = 'b';
    grid.scroll_up(2);
    grid.clear_dirty();
    grid.row_mut(0)[0].ch = 'c';
    grid.row_mut(2)[0].ch = 'e';
    grid.goto(1, 3);
    let view = grid.freeze_view(Some(1));
    assert_eq!((view.view_top_abs(), view.scrollback_len()), (1, 2));
    assert_eq!((view.cols(), view.rows(), view.cursor()), (40, 3, grid.cursor));
    assert_eq!(view.cursor_absolute_row(), grid.cursor_absolute_row());
    assert_eq!(view.identity(), grid.identity);
    assert_eq!(view.content_seq(), grid.content_seq());
    assert_eq!(view.revision(), grid.revision());
    assert_eq!(view.size_generation(), grid.size_generation());
    assert_eq!(view.screen_epoch(), grid.screen_epoch());
    assert_eq!(view.dirty_generation(), grid.dirty_generation());
    assert_eq!(view.dirty_rows().collect::<Vec<_>>(), grid.dirty_rows().collect::<Vec<_>>());
    assert_eq!(view.slot_dirty_stamp(0), None);
    assert_eq!(view.slot_dirty_stamp(1), Some(grid.dirty_stamps[0]));
    assert_eq!(view.slot_dirty_stamp(2), Some(grid.dirty_stamps[1]));
    assert_eq!(view.slot_dirty_stamp(3), None);
    for slot in 0..3 {
        let abs = 1 + u64::from(slot);
        assert_eq!(view.slot_abs(slot), Some(abs));
        assert_eq!(view.row_content_seq_at_abs(abs), grid.row_content_seq_at_abs(abs));
        assert!(std::ptr::eq(view.row_at_abs(abs).unwrap(), grid.row_at_abs(abs).unwrap()));
    }
    for absent in [0, 4, u64::MAX] {
        assert!(view.row_at_abs(absent).is_none());
        assert_eq!(view.row_content_seq_at_abs(absent), None);
    }
    let same = grid.freeze_view(Some(1));
    grid.row_mut(0)[0].ch = 'z';
    grid.scroll_up(2);
    grid.resize(12, 1);
    grid.enter_alt_screen();
    grid.clear_dirty();
    assert!(grid.is_alt() && !view.is_alt());
    assert!(view.is_row_dirty(2));
    assert_eq!(view.row_at_abs(1).unwrap()[0].ch, 'b');
    assert_eq!(view.row_at_abs(2).unwrap()[0].ch, 'c');
    assert_eq!(view.row_at_abs(3).unwrap().len(), 40);
    assert!(std::ptr::eq(view.row_at_abs(2).unwrap(), same.row_at_abs(2).unwrap()));
    assert_eq!((view.scrollback_evicted(), view.lines_scrolled()), (0, 2));
    assert!(grid.freeze_view(None).is_alt());
}

#[test]
fn frozen_view_clamps_to_live_and_promotes_only_displayed_rows() {
    // Deep history must not be walked to find the requested range, even on the first capture.
    let mut grid = Grid::new(8, 4);
    for _ in 0..250 {
        grid.scroll_up(4);
    }
    let before = grid.retained_amount().bytes;
    let visits = || FROZEN_ROW_VISITS.with(std::cell::Cell::get);
    let start = visits();
    let view = grid.freeze_view(Some(790));
    assert_eq!(visits() - start, usize::from(grid.rows));
    let header = std::mem::size_of::<SharedLine>() + 2 * std::mem::size_of::<usize>();
    assert_eq!(grid.retained_amount().bytes - before, 4 * header);
    assert_eq!(view.scrollback_len(), 1000);
    assert_eq!(view.slot_abs(0), Some(790));
    assert_eq!(view.slot_abs(3), Some(793));
    assert_eq!(view.slot_abs(4), None);
    assert!(view.row_at_abs(794).is_none());
    for top in [None, Some(u64::MAX)] {
        let start = visits();
        let live = grid.freeze_view(top);
        assert_eq!(visits() - start, usize::from(grid.rows));
        assert_eq!(live.view_top_abs(), 1000);
        assert!(live.row_at_abs(999).is_none());
        assert_eq!(live.row_at_abs(1000), Some(grid.row(0)));
    }
    grid.trim_scrollback_to_reported_budget(0);
    grid.clear_scrollback();
    let after_trim = grid.freeze_view(None);
    assert_eq!(after_trim.budget_trimmed_rows(), 1000);
    assert_eq!(after_trim.budget_trimmed_at_clear(), grid.budget_trimmed_at_clear());
    assert_eq!(after_trim.scrollback_evicted(), grid.scrollback_evicted());
    assert_eq!(view.budget_trimmed_rows(), 0);
    assert!(is_packed(view.row_at_abs(790).unwrap()), "the view keeps the compact form");
}

#[test]
fn frozen_moved_rows_keep_their_payload_and_use_the_new_live_stamp() {
    // Only the exposed row needs a new buffer; a moved row's stamp is carried by its live slot.
    for region in [false, true] {
        let mut grid = Grid::new(80, 4);
        if !region {
            grid.enter_alt_screen();
        }
        grid.row_mut(1)[0].ch = 'k';
        let before = grid.freeze_view(None);
        if region {
            grid.scroll_region_up(0, 2, 1);
        } else {
            grid.scroll_up(1);
        }
        let after = grid.freeze_view(None);
        assert_eq!(after.row_at_abs(0).unwrap()[0].ch, 'k');
        assert!(after.row_content_seq_at_abs(0).unwrap() > before.content_seq());
        assert!(std::ptr::eq(before.row_at_abs(1).unwrap(), after.row_at_abs(0).unwrap()));
        assert_eq!(grid.row_storage_allocs(), 1);
        if region {
            // History must receive the newer slot stamp even though the old frame still pins the row.
            grid.scroll_up(1);
            assert_eq!(grid.row_content_seq_at_abs(0), after.row_content_seq_at_abs(0));
        }
    }
}

#[test]
fn frozen_scroll_counts_detached_buffers_for_stamp_and_wrap_changes() {
    // A donor stamp needs reconciliation on eject. A changed wrap boundary also needs its own
    // payload, independent of the one new blank replacing the pinned row in each case.
    let mut grid = Grid::new(8, 3);
    let mut donor = Line::flat_filled(8, Cell::default());
    donor[0].ch = 'x';
    *grid.row_mut(0) = donor;
    let before = grid.freeze_view(None);
    grid.scroll_up(1);
    assert_eq!(grid.row_content_seq_at_abs(0), before.row_content_seq_at_abs(0));
    assert_eq!(grid.row_storage_allocs(), 2);
    grid.set_soft_wrapped_from_previous(1, true);
    let wrapped = grid.freeze_view(None);
    grid.scroll_down(1);
    assert!(wrapped.row_at_abs(2).unwrap().soft_wrapped_from_previous());
    assert!(!grid.row(2).soft_wrapped_from_previous());
    assert_eq!(grid.row_storage_allocs(), 4);
}
