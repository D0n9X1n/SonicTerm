//! Which panes a scroll repaints, what it damages, and everything that keeps the whole repaint.

use super::super::frame_plan_tests::{facts, live_pane, rows_ack};
use super::*;
use sonicterm_render_model::boundary::grid::grid::Grid;
use sonicterm_render_model::AckRows;

/// Four stacked 100 px tall panes on a 240 x 400 surface, pane 8 active. Four 20 px rows sit at
/// the bottom of each, below 16 px of slack.
fn stacked_facts() -> FrameFacts {
    let window = WindowIdentity { width: 240, height: 400, ..Default::default() };
    FrameFacts { window, tab_bar_top: None, ..facts(false) }
}

fn stacked_pane(index: i32) -> PaneMetadata {
    PaneMetadata {
        rect: PixelRect { x: 0, y: 100 * index, w: 240, h: 100 },
        is_active: index == 1,
        ..live_pane(7 + index as u64, 1)
    }
}

fn stacked() -> [PaneMetadata; 4] {
    [0, 1, 2, 3].map(stacked_pane)
}

/// The record of `slot` of the pane at `index`: its own 20 px row.
fn row_record(index: i32, slot: u16) -> PixelRect {
    PixelRect { x: 2, y: 100 * index + 18 + 20 * i32::from(slot), w: 80, h: 20 }
}

/// `panes` as the renderer hands them over after a presented frame: a record per slot, and for the
/// panes in `moved` one more history row, every row dirty and the ink they presented.
fn scrolled(mut panes: [PaneMetadata; 4], moved: &[usize]) -> [PaneMetadata; 4] {
    for (index, pane) in panes.iter_mut().enumerate() {
        pane.row_ink = (0..4).map(|slot| Some(row_record(index as i32, slot))).collect();
        if moved.contains(&index) {
            pane.revision += 1;
            pane.scrollback_len += 1;
            pane.dirty_rows = (0..4).collect();
            pane.row_ink = vec![None; 4];
            pane.prior_ink = Some(row_record(index as i32, 0).union(row_record(index as i32, 3)));
        }
    }
    panes
}

fn emitted(plan: &FramePlan) -> Vec<usize> {
    plan.panes.iter().map(|pane| pane.emit_rows.iter().filter(|emit| **emit).count()).collect()
}

fn planned(facts: FrameFacts, panes: [PaneMetadata; 4]) -> FramePlan {
    let first = FramePlan::build(stacked_facts(), stacked(), None);
    FramePlan::build(facts, panes, Some(&first.key))
}

/// One of four panes scrolls: only its rectangle is damaged, it emits every row, the other three
/// emit none, and only its receipt acknowledges every row.
#[test]
fn one_scrolled_pane_of_four_repaints_alone() {
    let plan = planned(stacked_facts(), scrolled(stacked(), &[0]));
    assert_eq!(plan.mode, RenderMode::Partial);
    assert_eq!(plan.damage, PixelRect { x: 0, y: 0, w: 240, h: 100 });
    assert_eq!(emitted(&plan), [4, 0, 0, 0]);
    assert!(plan.change.scroll && !plan.change.full);
    assert_eq!(plan.acknowledged_rows(0, 7, 2), Some(AckRows::All));
    assert_eq!(plan.acknowledged_rows(2, 9, 1), Some(rows_ack([])));
}

/// A still pane that shows the cursor assembles the cursor's row too, since the frame's recolor
/// record has to describe the glyphs under it, and no other row.
#[test]
fn a_still_pane_adds_only_its_cursor_row() {
    let mut facts = stacked_facts();
    facts.window.cursor_cell = Some(CursorCell { pane_id: 8, slot: 2, col: 1, span: 1 });
    let first = FramePlan::build(facts.clone(), stacked(), None);
    let plan = FramePlan::build(facts, scrolled(stacked(), &[0]), Some(&first.key));
    assert_eq!(plan.mode, RenderMode::Partial);
    assert_eq!(plan.damage, PixelRect { x: 0, y: 0, w: 240, h: 100 });
    assert_eq!(emitted(&plan), [4, 1, 0, 0]);
    assert!(plan.panes[1].emit_rows[2]);
}

/// Clearing history moves its rows into the evicted count, as `Grid::clear_scrollback` does. The
/// view still follows live output, so the pane repaints whole and its neighbours stand still.
#[test]
fn a_cleared_history_repaints_its_pane_alone() {
    let mut grid = Grid::new(4, 2);
    for _ in 0..4 {
        grid.linefeed();
    }
    let history = |grid: &Grid| (grid.scrollback_evicted(), grid.scrollback_len() as u64);
    let before = history(&grid);
    grid.clear_scrollback();
    let after = history(&grid);
    assert_eq!((before, after), ((0, 3), (3, 0)));
    let with = |mut panes: [PaneMetadata; 4], (evicted, len)| {
        (panes[0].scrollback_evicted, panes[0].scrollback_len) = (evicted, len);
        panes
    };
    let first = FramePlan::build(stacked_facts(), with(stacked(), before), None);
    let cleared = with(scrolled(stacked(), &[0]), after);
    let plan = FramePlan::build(stacked_facts(), cleared, Some(&first.key));
    assert_eq!(plan.mode, RenderMode::Partial);
    assert_eq!(plan.damage, PixelRect { x: 0, y: 0, w: 240, h: 100 });
    assert_eq!(emitted(&plan), [4, 0, 0, 0]);
}

/// History at its limit evicts a row per scroll and keeps its length; the pane still repaints
/// alone, although its rows keep their absolute numbers and only their content moved.
#[test]
fn a_scroll_into_full_history_repaints_alone() {
    let mut panes = scrolled(stacked(), &[2]);
    panes[2].scrollback_len -= 1;
    panes[2].scrollback_evicted += 1;
    let plan = planned(stacked_facts(), panes);
    assert_eq!(plan.mode, RenderMode::Partial);
    assert_eq!(emitted(&plan), [0, 0, 4, 0]);
}

/// A second pane typing while the first scrolls adds its dirty row and the row the union reaches.
#[test]
fn a_typing_pane_emits_its_rows_beside_a_scrolling_one() {
    let mut panes = scrolled(stacked(), &[0]);
    panes[1].revision += 1;
    panes[1].dirty_rows = vec![1];
    let plan = planned(stacked_facts(), panes);
    assert_eq!(plan.mode, RenderMode::Partial);
    assert_eq!(plan.damage, PixelRect { x: 0, y: 0, w: 240, h: 158 });
    assert_eq!(emitted(&plan), [4, 2, 0, 0]);
    assert_eq!(plan.acknowledged_rows(1, 8, 2), Some(rows_ack([1])));
}

/// Ink the pane presented below its rectangle is damaged, so the neighbour's rows under it redraw.
#[test]
fn presented_overhang_damages_and_emits_the_neighbour() {
    let mut panes = scrolled(stacked(), &[0]);
    panes[0].prior_ink = Some(PixelRect { x: 20, y: 90, w: 9, h: 35 });
    let plan = planned(stacked_facts(), panes);
    assert_eq!(plan.damage, PixelRect { x: 0, y: 0, w: 240, h: 125 });
    assert_eq!(emitted(&plan), [4, 1, 0, 0]);
}

/// Ink the new rows draw below the pane widens the damage after assembly; reaching a neighbour's
/// row the plan skipped, it makes the pass fall back, and ink inside the pane does not.
#[test]
fn new_overhang_falls_back_only_when_it_reaches_a_skipped_row() {
    for (overhang, falls_back) in [(0, false), (10, false), (30, true)] {
        let mut plan = planned(stacked_facts(), scrolled(stacked(), &[0]));
        let mut ink = crate::row_ink::RowInkTable::default();
        for slot in 0..4u16 {
            let mut rect = row_record(0, slot);
            rect.h += if slot == 3 { overhang } else { 0 };
            ink.stage(7, slot, crate::row_ink::RowInk { rect, abs_row: 0, content_seq: None });
        }
        plan.widen_for_changed_ink(&ink);
        assert_eq!(plan.partial_reaches_unemitted_ink(), falls_back, "overhang {overhang}");
        assert_eq!(plan.damage.h, 100.max(98 + overhang), "overhang {overhang}");
    }
}

/// Anything drawn over scrolled rows, anchored to them or unknown keeps the whole repaint: an
/// overlay, selection, hovered link, copy mode or pinned view, the degraded path, unknown previous
/// ink, a view that is or was scrolled back, history that shrank, a changed screen, size, position,
/// activity or grid, and a frame in which no drawn pane stands still.
#[test]
fn everything_else_keeps_the_whole_repaint() {
    type Vary = fn(&mut FrameFacts, &mut [PaneMetadata; 4]);
    let cases: [(&str, Vary); 16] = [
        ("overlay", |facts, _| facts.window.overlay_active = true),
        ("selection", |facts, _| facts.window.selection = Some(Selection::new(21, 0))),
        ("copy mode", |facts, _| {
            facts.window.copy_mode = Some(CopyModeIdentity {
                cursor: (0, 0),
                anchor: None,
                mode: 0,
                read_only: false,
                quick_select: None,
            });
        }),
        ("window view", |facts, _| facts.window.viewport_top_abs = Some(20)),
        ("degraded", |facts, _| facts.degraded = true),
        ("style", |facts, _| facts.window.style_rev += 1),
        ("unknown ink", |_, panes| panes[0].prior_ink = None),
        ("scrolled back", |_, panes| panes[0].viewport_top_abs = Some(20)),
        ("history lost", |_, panes| panes[0].scrollback_len = 3),
        ("screen", |_, panes| panes[0].is_alt = true),
        ("epoch", |_, panes| panes[0].screen_epoch += 1),
        ("size", |_, panes| panes[0].size_generation += 1),
        ("position", |_, panes| panes[0].rect.h -= 1),
        ("activity", |_, panes| panes[0].is_active = true),
        ("grid", |_, panes| panes[0].grid_identity += 1),
        ("neighbour", |_, panes| panes[3].size_generation += 1),
    ];
    for (name, vary) in cases {
        let (mut facts, mut panes) = (stacked_facts(), scrolled(stacked(), &[0]));
        vary(&mut facts, &mut panes);
        let plan = planned(facts, panes);
        assert_eq!(plan.mode, RenderMode::Full, "{name}");
        assert_eq!(plan.damage, plan.surface, "{name}");
        assert!(plan.change.full && !plan.change.scroll, "{name}");
        assert_eq!(emitted(&plan), [4; 4], "{name}");
    }
    let plan = planned(stacked_facts(), scrolled(stacked(), &[0, 1, 2, 3]));
    assert_eq!((plan.mode, plan.damage), (RenderMode::Full, plan.surface), "no still pane");
}

/// A selection, overlay or link that disappears in the frame of the scroll was on screen until
/// then, so its pixels need the whole repaint as much as a new one's.
#[test]
fn state_leaving_with_the_scroll_keeps_the_whole_repaint() {
    let mut before = stacked_facts();
    before.window.selection = Some(Selection::new(21, 0));
    let first = FramePlan::build(before, stacked(), None);
    let plan = FramePlan::build(stacked_facts(), scrolled(stacked(), &[0]), Some(&first.key));
    assert_eq!((plan.mode, plan.damage), (RenderMode::Full, plan.surface));
}

/// A still pane without a record for one of its rows cannot bound that row's ink, so every row of
/// every pane is assembled; the scrolled pane itself needs no record.
#[test]
fn a_still_pane_without_records_assembles_every_row() {
    let mut panes = scrolled(stacked(), &[0]);
    panes[3].row_ink[2] = None;
    let plan = planned(stacked_facts(), panes);
    assert_eq!(plan.mode, RenderMode::Full);
    assert_eq!(emitted(&plan), [4; 4]);
}

/// A pane smaller than one cell, even one without any width or height, still draws a cell-sized
/// cursor and scrollbar, so both reach its neighbour. A scroll or a cursor move in it repaints the
/// whole surface on either presenter, and a pane of exactly one cell stays bounded.
#[test]
fn a_pane_smaller_than_a_cell_repaints_whole() {
    let split = |narrow_px: u32, height_px: u32| {
        let still = PixelRect { x: narrow_px as i32, y: 0, w: 240 - narrow_px, h: 400 };
        let small = PixelRect { x: 0, y: 0, w: narrow_px, h: height_px };
        [small, still].map(|rect| PaneMetadata {
            rect,
            cols: 1,
            is_active: rect == small,
            ..live_pane(if rect == small { 7 } else { 8 }, 1)
        })
    };
    for (width_px, height_px, bounded) in
        [(0, 400, false), (100, 0, false), (8, 400, false), (100, 16, false), (14, 24, true)]
    {
        for degraded in [false, true] {
            let case = format!("{width_px} x {height_px}, degraded {degraded}");
            let mut before = FrameFacts { degraded, ..stacked_facts() };
            before.window.cursor_cell = Some(CursorCell { pane_id: 7, slot: 0, col: 0, span: 1 });
            let mut after = before.clone();
            after.window.cursor_cell = Some(CursorCell { pane_id: 7, slot: 1, col: 0, span: 1 });
            let recorded = |mut panes: [PaneMetadata; 2]| {
                for pane in &mut panes {
                    pane.row_ink = vec![Some(PixelRect { w: 1, h: 1, ..pane.rect }); 4];
                }
                panes
            };
            let first = FramePlan::build(before.clone(), split(width_px, height_px), None);
            let still =
                FramePlan::build(before.clone(), split(width_px, height_px), Some(&first.key));
            assert_eq!(still.mode, RenderMode::Noop, "{case}: an unchanged frame draws nothing");
            let moved = recorded(split(width_px, height_px));
            let moved = FramePlan::build(after, moved, Some(&first.key));
            let mut panes = recorded(split(width_px, height_px));
            panes[0].revision += 1;
            panes[0].scrollback_len += 1;
            panes[0].dirty_rows = (0..4).collect();
            panes[0].row_ink = vec![None; 4];
            panes[0].prior_ink = Some(PixelRect { w: 1, h: 1, ..panes[0].rect });
            let scrolled = FramePlan::build(before, panes, Some(&first.key));
            for plan in [moved, scrolled] {
                assert_eq!(plan.change.full, !bounded, "{case}: {:?}", plan.change);
                assert_eq!(plan.damage == plan.surface, !bounded, "{case}: {:?}", plan.damage);
            }
        }
    }
}

/// Negative padding moves a pane's boxes over the edge it pads. That edge matters only where another
/// pane is beside it: past the surface nothing is drawn, so a lone pane stays bounded.
#[test]
fn negative_padding_repaints_whole_only_beside_another_pane() {
    let surface = PixelRect { x: 0, y: 0, w: 240, h: 160 };
    let left_half = PixelRect { w: 120, ..surface };
    let right_half = PixelRect { x: 120, ..left_half };
    let bottom_half = PixelRect { y: 80, h: 80, ..surface };
    for (padding, rect, outgrows) in [
        ([-4.0, 2.0, 2.0, 2.0], right_half, true),
        ([2.0, -4.0, 2.0, 2.0], left_half, true),
        ([2.0, 2.0, -4.0, 2.0], bottom_half, true),
        ([2.0, 2.0, 2.0, -4.0], PixelRect { y: 0, ..bottom_half }, true),
        ([-4.0; 4], surface, false),
        ([2.0; 4], right_half, false),
    ] {
        let facts = FrameFacts { padding, ..facts(false) };
        let plan = FramePlan::build(facts, [PaneMetadata { rect, ..live_pane(7, 1) }], None);
        assert_eq!(plan.panes[0].outgrows_rect(surface), outgrows, "{padding:?} {rect:?}");
    }
}
