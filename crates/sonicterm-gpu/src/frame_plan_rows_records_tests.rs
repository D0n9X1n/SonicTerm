//! Partial-frame eligibility and bounded dirty-slot membership work.

use super::super::frame_plan_tests::{emitted, facts, live_pane, padded_strip, seeded};
use super::*;
use crate::row_ink::RowInkTable;
use sonicterm_render_model::{boundary::grid::grid::Grid, GridRead};
use std::cell::Cell;

thread_local! {
    static CANDIDATES: Cell<usize> = const { Cell::new(0) };
}

pub(super) fn count(candidates: usize) {
    CANDIDATES.set(CANDIDATES.get().wrapping_add(candidates));
}

// A contains call contributes the prefix through its first match, or the full slice on
// a miss. This measures logical candidates, independent of vectorized implementations.
pub(super) fn count_lookup(slots: &[u16], slot: u16) {
    count(
        slots
            .iter()
            .position(|&candidate| candidate == slot)
            .map_or(slots.len(), |index| index + 1),
    );
}

// Use the renderer's read seam, including its live-row dirt and absolute ink coordinates.
fn metadata(grid: GridRead<'_>, top: Option<u64>, ink: &RowInkTable) -> PaneMetadata {
    let scrollback_len = grid.scrollback_len() as u64;
    let viewport_top_abs = grid.viewport_top_abs(top);
    PaneMetadata {
        id: 7,
        grid_identity: grid.identity(),
        screen_epoch: grid.screen_epoch(),
        size_generation: grid.size_generation(),
        scrollback_evicted: grid.scrollback_evicted(),
        revision: grid.revision(),
        dirty_generation: grid.dirty_generation(),
        rect: PixelRect { x: 0, y: 0, w: 84, h: 20 * u32::from(grid.rows()) + 4 },
        cols: grid.cols(),
        rows: grid.rows(),
        scrollback_len,
        viewport_top_abs,
        is_active: true,
        is_alt: grid.is_alt(),
        scrollbar_alpha: 0.0,
        dirty_rows: grid.dirty_rows().collect(),
        row_ink: ink.valid_records(
            7,
            grid,
            resolved_view_top(viewport_top_abs, scrollback_len),
            grid.rows(),
            Vec::new(),
        ),
        scroll_ink: None,
    }
}

// Compare every four-slot ink pattern and truncation to independent membership. Dirty
// slots may already have ink, appear twice or arrive out of order in supplied metadata.
#[test]
fn records_complete_matches_membership_for_arbitrary_slot_order_and_short_ink() {
    let mut plan = FramePlan::build(facts(false), [live_pane(7, 1)], None);
    let pane = &mut plan.panes[0];
    let ink = pane.full_clip.unwrap();
    for dirty in [&[][..], &[1], &[0, 0, 2, 3], &[3, 0, 2], &[2, 2, 0, 3], &[0, 3, 4]] {
        pane.dirty_slots = dirty.to_vec();
        for len in 0..=pane.row_count {
            for bits in 0..(1_u16 << len) {
                pane.row_ink =
                    (0..len).map(|slot| (bits & (1 << slot) != 0).then_some(ink)).collect();
                let expected = (0..pane.row_count)
                    .all(|slot| bits & (1 << slot) != 0 || dirty.contains(&slot));
                assert_eq!(records_complete(pane), expected, "{dirty:?} len={len} bits={bits}");
                assert_eq!(pane.dirty_slots.as_slice(), dirty);
            }
        }
    }
    pane.full_clip = None;
    pane.dirty_slots.clear();
    pane.row_ink.clear();
    assert!(records_complete(pane));
}

// A tall edit in a narrow split still leaves the neighbouring pane intact. Only the
// edited pane needs membership checks: its peer has valid ink or is wholly clipped.
// Count ordering and search candidates, not the separate pass that emits the rows.
#[test]
fn records_complete_ordered_membership_is_linear_and_preserves_partial_plans() {
    let mut excess = Vec::new();
    for rows in [128, MAX_GRID_AXIS] {
        for case in [
            "cold",
            "quiet",
            "valid-dirt",
            "sparse",
            "dense",
            "all",
            "clipped-peer",
            "alternate",
            "pinned",
            "cold-ink",
            "incomplete",
            "unsorted",
            "duplicate",
            "missing-clean",
        ] {
            let mut grid = Grid::new(8, rows);
            if case == "alternate" {
                grid.enter_alt_screen();
            }
            let top = (case == "pinned").then_some(0);
            if top.is_some() {
                grid.scroll_up(3);
                assert_eq!(grid.scrollback_len(), 3);
            }
            let mut ink = RowInkTable::default();
            let mut target = metadata(GridRead::Live(&grid), top, &ink);
            target.row_ink.clear();
            let mut frame = facts(false);
            frame.window.width = 840;
            frame.window.height = target.rect.h;
            frame.window.viewport_top_abs = top;
            frame.tab_bar_top = None;
            let clipped = case == "clipped-peer";
            let peer = PaneMetadata {
                rect: PixelRect { x: if clipped { 840 } else { 84 }, w: 756, ..target.rect },
                is_active: false,
                cols: 75,
                rows,
                scrollback_len: 0,
                grid_identity: target.grid_identity + 1,
                ..live_pane(9, 1)
            };
            let prior = FramePlan::build(frame.clone(), [target, peer.clone()], None);
            assert_eq!(prior.mode, RenderMode::Full);
            let before = &prior.panes[0];
            ink.begin_frame();
            for slot in 0..rows {
                ink.stage_row(
                    7,
                    slot,
                    &grid,
                    before.view_top_abs,
                    padded_strip(&frame, before, slot),
                );
            }
            ink.commit([(7, rows)]);
            grid.clear_dirty();
            let dense = rows - rows / 8;
            match case {
                "quiet" => grid.set_autowrap(false),
                "valid-dirt" => grid.mark_all_dirty(),
                "sparse" | "cold-ink" | "unsorted" | "duplicate" | "missing-clean" => {
                    for row in [1, 3] {
                        grid.row_mut(row)[0].ch = 'x';
                    }
                }
                _ => {
                    let changed = if matches!(case, "all" | "pinned") { rows } else { dense };
                    for row in 0..changed {
                        grid.row_mut(row)[0].ch = 'x';
                    }
                }
            }
            let view = grid.freeze_view(top);
            let mut edited = metadata(GridRead::Frozen(&view), top, &ink);
            assert!(GridRead::Live(&grid).dirty_rows().eq(edited.dirty_rows.iter().copied()));
            assert_eq!(
                edited.row_ink,
                ink.valid_records(7, &grid, before.view_top_abs, rows, Vec::new())
            );
            let mut peer = if clipped { peer } else { seeded(&frame, &prior, peer) };
            if clipped {
                // A wholly clipped pane has neither committed ink nor drawable damage.
                peer.dirty_rows = (0..usize::from(rows)).collect();
                peer.revision += 1;
            }
            match case {
                "cold" => {
                    edited.row_ink.clear();
                    peer.row_ink.clear();
                }
                "cold-ink" => edited.row_ink.clear(),
                "incomplete" => edited.row_ink.truncate(usize::from(dense)),
                "unsorted" => edited.dirty_rows = vec![3, 1, 3],
                "duplicate" => edited.dirty_rows = vec![1, 1, 3],
                "missing-clean" => {
                    edited.dirty_rows = vec![3, 1, 3];
                    edited.row_ink[2] = None;
                }
                _ => {}
            }
            let previous = (case != "cold").then_some(&prior.key);
            let start = CANDIDATES.get();
            let plan = FramePlan::build(frame, [edited, peer], previous);
            let candidates = CANDIDATES.get().wrapping_sub(start);
            let pane = &plan.panes[0];
            let height = usize::from(rows);
            let count = pane.dirty_slots.len();
            let mode = match case {
                "quiet" => RenderMode::Noop,
                "cold" | "cold-ink" | "incomplete" | "missing-clean" => RenderMode::Full,
                _ => RenderMode::Partial,
            };
            assert_eq!(plan.mode, mode, "{case}");
            if matches!(case, "cold" | "quiet" | "valid-dirt") {
                assert_eq!(candidates, 0, "{case}");
            } else {
                assert!(candidates > 0, "membership counter missed {case}");
                if pane.dirty_slots.is_sorted() && candidates > height + count {
                    excess.push((case, height, count, candidates));
                }
            }
            if mode == RenderMode::Partial {
                assert_eq!(plan.panes[1].full_clip.is_none(), clipped);
                assert_eq!(plan.damage.w, 84);
                assert!(!plan.damage.is_empty());
                assert!(!plan.partial_reaches_unemitted_ink());
                assert!(plan.panes[1].emit_rows.iter().all(|&emit| !emit));
                assert!(pane.dirty_slots.iter().all(|&slot| pane.emit_rows[usize::from(slot)]));
                if clipped {
                    assert!(plan.acknowledged_rows(1, 9, 2).is_none());
                }
            }
            // The dirty slots at 1 and 3 also damage the clean strip between them.
            let expected = match case {
                "quiet" => 0..0,
                "sparse" | "unsorted" | "duplicate" => 1..4,
                "dense" | "clipped-peer" => 0..usize::from(dense),
                "pinned" => 3..height,
                _ => 0..height,
            };
            assert!(emitted(&plan, 0).into_iter().eq(expected), "{case}");
            match case {
                "quiet" => assert!(!plan.unchanged && plan.damage.is_empty()),
                "alternate" => {
                    assert_eq!(plan.damage, pane.full_rect);
                    assert!(pane.dirty_slots.iter().copied().eq(0..dense));
                }
                "pinned" => assert!(pane.dirty_slots.iter().copied().eq(3..rows)),
                "valid-dirt" => {
                    assert_eq!(count, height);
                    assert!(pane.row_ink.iter().all(Option::is_some));
                }
                "unsorted" | "missing-clean" => assert_eq!(pane.dirty_slots, [3, 1, 3]),
                "duplicate" => assert_eq!(pane.dirty_slots, [1, 1, 3]),
                "dense" | "clipped-peer" | "all" => {
                    let changed = if case == "all" { rows } else { dense };
                    assert!(pane.dirty_slots.iter().copied().eq(0..changed));
                }
                _ => {}
            }
            // Isolate the predicate from the plan's own vectors and check its decision even
            // on the cold and quiet paths that short-circuit before calling it.
            let (complete, allocations) =
                crate::lib_tests::allocations_of(|| records_complete(pane));
            assert_eq!(allocations, 0, "{case}");
            assert_eq!(complete, mode != RenderMode::Full, "{case}");
        }
    }
    assert!(excess.is_empty(), "(case, rows, dirty slots, candidates): {excess:?}");
}
