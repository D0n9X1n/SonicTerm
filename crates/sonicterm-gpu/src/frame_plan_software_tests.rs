//! Which plans the CPU presenter may bound, the area it rewrites, and every case that needs whole
//! rows.

use super::super::frame_plan_tests::{
    cursor_at, emitted, facts, live_pane, neighbour_edit, rows_ack, seeded, seeded_edit,
    ten_row_edit, ten_row_facts, ten_row_pane,
};
use super::*;
use crate::row_ink::{RowInk, RowInkTable};

fn degraded_facts() -> FrameFacts {
    FrameFacts { degraded: true, ..ten_row_facts(0.0) }
}

/// The records of `plan`'s pane as presented, then this pass's staged rows, each emitted slot's
/// record at its own 20 px row and slot 5's `edited` ink.
fn staged(plan: &FramePlan, edited: PixelRect) -> RowInkTable {
    staged_rows(plan, Some(edited))
}

/// [`staged`], with every row as it was presented when no ink is `edited`.
fn staged_rows(plan: &FramePlan, edited: Option<PixelRect>) -> RowInkTable {
    let mut table = RowInkTable::default();
    let row = |slot: u16| PixelRect { x: 2, y: 2 + 20 * i32::from(slot), w: 80, h: 20 };
    let abs = |slot: u16| plan.panes[0].view_top_abs + u64::from(slot);
    for slot in 0..10 {
        let ink = RowInk { rect: row(slot), abs_row: abs(slot), content_seq: Some(1) };
        table.stage(7, slot, ink);
    }
    table.commit([(7_u64, 10_u16)]);
    for (slot, _) in (0..10u16).zip(plan.panes[0].emit_rows.iter()).filter(|(_, emit)| **emit) {
        let changed = edited.filter(|_| slot == 5).map(|ink| (ink, Some(2)));
        let (rect, content_seq) = changed.unwrap_or((row(slot), Some(1)));
        table.stage(7, slot, RowInk { rect, abs_row: abs(slot), content_seq });
    }
    table
}

fn evidence(table: &RowInkTable) -> SoftwareEvidence<'_> {
    SoftwareEvidence { row_ink: table, certified: true, drawn: [RecolorBounds::Empty; 4] }
}

/// `seeded_edit`'s plan with no valid record for the edited row, as the renderer hands it over.
fn stale_edit() -> FramePlan {
    let first = FramePlan::build(degraded_facts(), [ten_row_pane()], None);
    let mut edited = seeded(&degraded_facts(), &first, ten_row_pane());
    edited.revision += 1;
    edited.dirty_rows = vec![5];
    edited.row_ink[5] = None;
    FramePlan::build(degraded_facts(), [edited], Some(&first.key))
}

/// An edit assembles the rows its padded damage touches, acknowledges only the edited one, and its
/// area, clipped to its pane's columns, becomes the damage once the ink is known.
#[test]
fn an_edit_assembles_the_rows_of_its_area() {
    let mut plan = stale_edit();
    let strip = plan.software_damage.expect("a bounded edit");
    assert_eq!(strip, PixelRect { x: 0, y: 102, w: 100, h: 20 });
    assert_eq!(plan.mode, RenderMode::Partial);
    assert_eq!(plan.damage, PixelRect { x: 0, y: 100, w: 102, h: 24 });
    assert_eq!(emitted(&plan, 0), [4, 5, 6]);
    assert_eq!(plan.acknowledged_rows(0, 7, 2), Some(rows_ack([5])));
    let table = staged(&plan, strip);
    let area = PixelRect { x: 0, y: 101, w: 101, h: 22 };
    assert_eq!(plan.software_area(evidence(&table)), Some(area));
    assert_eq!((plan.damage, plan.damage_parts), (area, vec![area]));
}

/// Ink that leaves the emitted rows, a recolor or composed text that reaches past them or without bounds, an
/// uncertified buffer and a row that changed without dirt give no area to a partial plan. The same
/// ink gives a whole plan its wider area, since every row is there to redraw it.
#[test]
fn unbounded_edits_give_a_partial_plan_no_area() {
    let strip = stale_edit().software_damage.unwrap();
    let tall = PixelRect { x: 20, y: 60, w: 9, h: 62 };
    let table = staged(&stale_edit(), tall);
    assert_eq!(stale_edit().software_area(evidence(&table)), None, "tall ink");
    let mut whole = stale_edit();
    whole.force_full();
    let table = staged(&whole, tall);
    let area = PixelRect { x: 0, y: 59, w: 101, h: 64 };
    assert_eq!(whole.software_area(evidence(&table)), Some(area));
    assert_eq!((whole.mode, whole.damage), (RenderMode::Full, whole.surface));
    let table = staged(&stale_edit(), strip);
    for recolor in [RecolorBounds::Rect(tall), RecolorBounds::Unbounded] {
        for source in 0..4 {
            let mut evidence = evidence(&table);
            evidence.drawn[source] = recolor;
            assert_eq!(stale_edit().software_area(evidence), None, "{source} {recolor:?}");
        }
    }
    let uncertified = SoftwareEvidence { certified: false, ..evidence(&table) };
    assert_eq!(stale_edit().software_area(uncertified), None, "uncertified");
    let mut changed = staged(&stale_edit(), strip);
    let rect = PixelRect { x: 2, y: 82, w: 90, h: 20 };
    changed.stage(7, 4, RowInk { rect, abs_row: 0, content_seq: Some(9) });
    assert_eq!(stale_edit().software_area(evidence(&changed)), None, "a clean row changed");
}

/// The snap margin is part of the check: a skipped row whose ink touches the pixel beyond the area
/// gives no area, although the area itself misses it.
#[test]
fn ink_beside_the_area_needs_every_row() {
    for (gap_px, bounded) in [(2, true), (1, false)] {
        let mut plan = stale_edit();
        let strip = plan.software_damage.unwrap();
        // The area ends one pixel below the edited ink; row 9's ink starts `gap_px` below that.
        let below = strip.bottom() + 1 + gap_px - 1;
        plan.panes[0].row_ink[9] = Some(PixelRect { x: 2, y: below, w: 80, h: 5 });
        let table = staged(&plan, strip);
        assert_eq!(plan.software_area(evidence(&table)).is_some(), bounded, "{gap_px}");
    }
}

/// Without the CPU presenter's retained buffer, or with an unknown clean row, a degraded plan
/// repaints whole and offers no area.
#[test]
fn unknown_rows_and_other_presenters_assemble_whole() {
    let first = FramePlan::build(degraded_facts(), [ten_row_pane()], None);
    let mut edited = seeded(&degraded_facts(), &first, ten_row_pane());
    edited.revision += 1;
    edited.dirty_rows = vec![5];
    let unretained = FrameFacts { cpu_retained: false, ..degraded_facts() };
    let mut unknown = edited.clone();
    unknown.row_ink[9] = None;
    for (facts, pane) in [(unretained, edited), (degraded_facts(), unknown)] {
        let plan = FramePlan::build(facts, [pane], Some(&first.key));
        assert!(plan.software_damage.is_none());
        assert_eq!((plan.mode, plan.damage), (RenderMode::Full, plan.surface));
    }
}

/// Every change but edited rows, a scroll and the cursor offers no area and assembles whole, and so
/// does anything drawn over the rows in either frame.
#[test]
fn other_transitions_offer_no_area() {
    let base = degraded_facts();
    let first = FramePlan::build(base.clone(), [ten_row_pane()], None);
    assert!(first.software_damage.is_none());
    let mut edited = seeded(&base, &first, ten_row_pane());
    edited.revision = 2;
    edited.dirty_rows = vec![5];
    let selected = |facts: &mut FrameFacts| {
        facts.window.selection = Some(Selection::new(25, 1));
    };
    for change in [
        "overlay",
        "scale",
        "font",
        "media",
        "selection",
        "hover",
        "resize",
        "tab",
        "status",
        "focus",
    ] {
        let mut after = base.clone();
        match change {
            "overlay" => after.window.overlay_active = true,
            "scale" => after.cell_h += 1.0,
            "font" => after.window.style_rev += 1,
            "media" => after.window.inline_media_hash += 1,
            "selection" => selected(&mut after),
            "hover" => {
                let cells = HoveredUrlCells::single(7, 5, 1, 5, true);
                after.window.hovered_url_cells = cells;
            }
            "resize" => after.window.width += 20,
            "tab" => after.window.tab_hash += 1,
            "status" => after.window.status_hash += 1,
            "focus" => after.window.window_focused = !after.window.window_focused,
            _ => unreachable!(),
        }
        let plan = FramePlan::build(after, [edited.clone()], Some(&first.key));
        assert!(plan.software_damage.is_none(), "{change}");
        assert_eq!((plan.mode, plan.damage), (RenderMode::Full, plan.surface), "{change}");
    }
    // The selection stays where it was: its class is unset, but it is still drawn over the rows.
    let mut held = base.clone();
    selected(&mut held);
    let first = FramePlan::build(held.clone(), [ten_row_pane()], None);
    let plan = FramePlan::build(held, [edited], Some(&first.key));
    assert_eq!((plan.mode, plan.damage), (RenderMode::Full, plan.surface), "held selection");
    assert!(ten_row_edit(false).software_damage.is_none(), "the hardware path has no CPU area");
}

/// Facts of a frame that shows text composed at column 2 of slot 5, told apart by `ime_hash`.
fn composing_facts(ime_hash: u64) -> FrameFacts {
    let mut facts = degraded_facts();
    facts.window.overlay_active = true;
    facts.window.ime_hash = ime_hash;
    facts.window.preedit = cursor_at(5);
    facts
}

/// Composed text that appears, changes and goes away damages the cursor's cell and what the last
/// frame drew of it, and assembles the rows its line can reach. An area then takes in what this
/// frame drew. Text drawn at an unknown place gives no partial plan.
#[test]
fn composed_text_damages_its_cell_and_its_last_ink() {
    let cell = PixelRect { x: 22, y: 102, w: 10, h: 20 };
    let ink = PixelRect { x: 22, y: 100, w: 70, h: 24 };
    let plain = degraded_facts();
    for (before, after, previous_preedit, damage) in [
        (plain.clone(), composing_facts(1), RecolorBounds::Empty, cell),
        (composing_facts(1), composing_facts(2), RecolorBounds::Rect(ink), ink),
        (composing_facts(2), plain, RecolorBounds::Rect(ink), ink),
    ] {
        let first = FramePlan::build(before, [ten_row_pane()], None);
        let pane = seeded(&after, &first, ten_row_pane());
        let build = |previous_preedit| {
            let after = FrameFacts { previous_preedit, ..after.clone() };
            FramePlan::build(after, [pane.clone()], Some(&first.key))
        };
        let mut plan = build(previous_preedit);
        assert_eq!((plan.mode, plan.software_damage), (RenderMode::Partial, Some(damage)));
        assert!(plan.change.preedit && !plan.change.full);
        assert_eq!(emitted(&plan, 0), [4, 5, 6]);
        let table = staged_rows(&plan, None);
        let drawn = RecolorBounds::Rect(PixelRect { x: 22, y: 102, w: 150, h: 20 });
        let evidence = SoftwareEvidence { drawn: [drawn; 4], ..evidence(&table) };
        let area = plan.software_area(evidence).expect("a bounded step");
        assert!(area.x <= 21 && area.right() == 173, "{area:?}");
        let unknown = build(RecolorBounds::Unbounded);
        assert_eq!((unknown.mode, unknown.damage), (RenderMode::Full, unknown.surface));
    }
}

/// Composed text beside another overlay, over a selection, in a pane that scrolled, without the
/// CPU presenter's buffer and on the hardware path repaints whole.
#[test]
fn composed_text_that_is_not_alone_repaints_whole() {
    for case in ["beside", "opened", "selection", "scroll", "unretained", "hardware"] {
        let (mut before, mut after) = (composing_facts(1), composing_facts(2));
        let mut pane = ten_row_pane();
        match case {
            "beside" => (before.window.preedit, after.window.preedit) = (None, None),
            "opened" => (after.window.preedit, after.window.search_hash) = (None, 1),
            "selection" => {
                before.window.selection = Some(Selection::new(25, 1));
                after.window.selection = before.window.selection;
            }
            "scroll" => pane.scrollback_len += 1,
            "unretained" => (before.cpu_retained, after.cpu_retained) = (false, false),
            "hardware" => (before.degraded, after.degraded) = (false, false),
            _ => unreachable!(),
        }
        let first = FramePlan::build(before, [ten_row_pane()], None);
        let pane = seeded(&after, &first, pane);
        let plan = FramePlan::build(after, [pane], Some(&first.key));
        assert_eq!((plan.mode, plan.damage), (RenderMode::Full, plan.surface), "{case}");
    }
}

/// Several rows, the alternate screen and an edit in one of two panes are bounded as on the
/// hardware path; the neighbour emits the row whose ink the edit reaches.
#[test]
fn edits_of_any_rows_in_any_pane_are_bounded() {
    let several = seeded_edit(&degraded_facts(), ten_row_pane(), &[2, 3]);
    assert_eq!((several.mode, several.damage.h), (RenderMode::Partial, 44));
    let alternate = PaneMetadata { is_alt: true, ..ten_row_pane() };
    let alternate = seeded_edit(&degraded_facts(), alternate, &[2]);
    assert_eq!(alternate.mode, RenderMode::Partial);
    assert!(alternate.panes[0].emit_rows.iter().all(|emit| *emit), "it damages its whole pane");
    let split = neighbour_edit(true);
    assert_eq!(split.mode, RenderMode::Partial);
    assert_eq!(split.damage, PixelRect { x: 98, y: 20, w: 104, h: 24 });
    assert!(emitted(&split, 0).contains(&1) && emitted(&split, 1).contains(&1));
}

/// A pane that scrolls beside a still one damages its own rectangle and assembles its own rows,
/// plus the neighbour's rows within the snap margin; its receipt covers every row it showed.
#[test]
fn a_scrolled_pane_is_bounded_beside_a_still_one() {
    let facts = FrameFacts {
        window: WindowIdentity { width: 240, height: 200, ..Default::default() },
        tab_bar_top: None,
        degraded: true,
        ..facts(false)
    };
    let pane = |index: i32| PaneMetadata {
        rect: PixelRect { x: 0, y: 100 * index, w: 240, h: 100 },
        is_active: index == 1,
        ..live_pane(7 + index as u64, 1)
    };
    let first = FramePlan::build(facts.clone(), [pane(0), pane(1)], None);
    let mut upper = seeded(&facts, &first, pane(0));
    let lower = seeded(&facts, &first, pane(1));
    upper.revision += 1;
    upper.scrollback_len += 1;
    upper.dirty_rows = (0..4).collect();
    upper.row_ink = vec![None; 4];
    upper.prior_ink = Some(upper.rect);
    let plan = FramePlan::build(facts.clone(), [upper.clone(), lower.clone()], Some(&first.key));
    assert_eq!(plan.mode, RenderMode::Partial);
    assert_eq!(plan.software_damage, Some(PixelRect { x: 0, y: 0, w: 240, h: 100 }));
    assert_eq!(plan.damage, PixelRect { x: 0, y: 0, w: 240, h: 102 });
    assert_eq!((emitted(&plan, 0).len(), emitted(&plan, 1).len()), (4, 0));
    assert_eq!(plan.acknowledged_rows(0, 7, 2), Some(sonicterm_render_model::AckRows::All));
    upper.prior_ink = None;
    let plan = FramePlan::build(facts, [upper, lower], Some(&first.key));
    assert_eq!((plan.mode, plan.damage), (RenderMode::Full, plan.surface), "unknown old ink");
}
