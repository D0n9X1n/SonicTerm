//! The plan of a one-row edit on the CPU presenter's path, and every case that needs whole rows.

use super::super::frame_plan_tests::{
    neighbour_edit, rows_ack, scrolled_back_pane, seeded, seeded_edit, ten_row_edit, ten_row_facts,
    ten_row_pane,
};
use super::*;
use crate::row_ink::{RowInk, RowInkTable};

fn degraded_facts() -> FrameFacts {
    FrameFacts { degraded: true, ..ten_row_facts(0.0) }
}

/// The records of `plan`'s pane as presented, then this pass's staged rows, each emitted slot's
/// record at its own 20 px row and slot 5's `edited` ink.
fn staged(plan: &FramePlan, edited: PixelRect) -> RowInkTable {
    let mut table = RowInkTable::default();
    let row = |slot: u16| PixelRect { x: 2, y: 2 + 20 * i32::from(slot), w: 80, h: 20 };
    let abs = |slot: u16| plan.panes[0].view_top_abs + u64::from(slot);
    for slot in 0..10 {
        let ink = RowInk { rect: row(slot), abs_row: abs(slot), content_seq: Some(1) };
        table.stage(7, slot, ink);
    }
    table.commit([(7_u64, 10_u16)]);
    for (slot, _) in (0..10u16).zip(plan.panes[0].emit_rows.iter()).filter(|(_, emit)| **emit) {
        let (rect, content_seq) = if slot == 5 { (edited, Some(2)) } else { (row(slot), Some(1)) };
        table.stage(7, slot, RowInk { rect, abs_row: abs(slot), content_seq });
    }
    table
}

fn evidence(table: &RowInkTable) -> SoftwareEvidence<'_> {
    SoftwareEvidence {
        row_ink: table,
        certified: true,
        recolors: [RecolorBounds::Empty, RecolorBounds::Empty],
    }
}

/// The edit assembles the rows its padded scan lines touch and acknowledges only the edited one,
/// and its band becomes the damage once the ink is known.
#[test]
fn a_one_row_edit_assembles_the_rows_of_its_band() {
    let mut plan = seeded_edit(&degraded_facts(), ten_row_pane(), &[5]);
    let strip = plan.software_damage.expect("a one-row edit");
    assert_eq!((strip.y, strip.h), (102, 20));
    assert_eq!(plan.mode, RenderMode::Partial);
    assert_eq!(plan.damage, PixelRect { x: 0, y: 100, w: plan.surface.w, h: 24 });
    let emitted: Vec<bool> = plan.panes[0].emit_rows.to_vec();
    assert_eq!(emitted, (0..10).map(|slot| (4..=6).contains(&slot)).collect::<Vec<_>>());
    assert_eq!(plan.acknowledged_rows(0, 7, 2), Some(rows_ack([5])));
    let table = staged(&plan, strip);
    assert_eq!(plan.software_rows(evidence(&table)), Some(101..123));
    assert_eq!(plan.damage, PixelRect { x: 0, y: 101, w: plan.surface.w, h: 22 });
    assert_eq!(plan.damage_parts, [plan.damage]);
}

/// Ink that leaves the emitted rows, a recolor that reaches past them or without bounds, an
/// uncertified buffer and a row that changed without dirt give no band to a partial plan. The same
/// ink gives a whole plan its wider band, since every row is there to redraw it.
#[test]
fn unbounded_edits_give_a_partial_plan_no_band() {
    let partial = || seeded_edit(&degraded_facts(), ten_row_pane(), &[5]);
    let strip = partial().software_damage.unwrap();
    let tall = PixelRect { x: 20, y: 60, w: 9, h: 62 };
    let table = staged(&partial(), tall);
    assert_eq!(partial().software_rows(evidence(&table)), None, "tall ink");
    let mut whole = partial();
    whole.force_full();
    let table = staged(&whole, tall);
    assert_eq!(whole.software_rows(evidence(&table)), Some(59..123));
    let table = staged(&partial(), strip);
    for recolor in [RecolorBounds::Rect(tall), RecolorBounds::Unbounded] {
        for recolors in [[recolor, RecolorBounds::Empty], [RecolorBounds::Empty, recolor]] {
            let evidence = SoftwareEvidence { recolors, ..evidence(&table) };
            assert_eq!(partial().software_rows(evidence), None, "{recolors:?}");
        }
    }
    let uncertified = SoftwareEvidence { certified: false, ..evidence(&table) };
    assert_eq!(partial().software_rows(uncertified), None, "uncertified");
    let mut changed = RowInkTable::default();
    for slot in 4..=6 {
        let ink = RowInk { rect: strip, abs_row: 0, content_seq: Some(9) };
        changed.stage(7, slot, ink);
    }
    assert_eq!(partial().software_rows(evidence(&changed)), None, "no committed rows");
}

/// A clean row without a record leaves the edit's strip but assembles every row, and giving up the
/// edit restores the whole surface.
#[test]
fn unknown_rows_and_abandoned_edits_assemble_whole() {
    let facts = degraded_facts();
    let first = FramePlan::build(facts.clone(), [ten_row_pane()], None);
    let mut edited = seeded(&facts, &first, ten_row_pane());
    edited.revision += 1;
    edited.dirty_rows = vec![5];
    edited.row_ink[9] = None;
    let plan = FramePlan::build(facts, [edited], Some(&first.key));
    assert!(plan.software_damage.is_some());
    assert_eq!((plan.mode, plan.damage), (RenderMode::Full, plan.surface));
    let mut abandoned = ten_row_edit(true);
    assert_eq!(abandoned.mode, RenderMode::Partial);
    abandoned.abandon_software_edit();
    assert!(abandoned.software_damage.is_none());
    assert_eq!((abandoned.mode, abandoned.damage), (RenderMode::Full, abandoned.surface));
    assert!(abandoned.panes[0].emit_rows.iter().all(|emit| *emit));
}

/// Every transition that is not a one-row edit of a single live pane offers no band and assembles
/// whole, including a scroll at a fixed history length, which dirties several rows.
#[test]
fn uncertain_transitions_offer_no_band() {
    let base = degraded_facts();
    let first = FramePlan::build(base.clone(), [ten_row_pane()], None);
    assert!(first.software_damage.is_none());
    let mut edited = seeded(&base, &first, ten_row_pane());
    edited.revision = 2;
    edited.dirty_rows = vec![5];
    for change in ["overlay", "scale", "font", "media", "scroll", "selection", "resize", "tab"] {
        let mut after = base.clone();
        let mut pane = edited.clone();
        match change {
            "overlay" => after.window.overlay_active = true,
            "scale" => after.cell_h += 1.0,
            "font" => after.window.style_rev += 1,
            "media" => after.window.inline_media_hash += 1,
            "scroll" => pane.dirty_rows = vec![4, 5, 6],
            "selection" => after.window.selection = Some(Selection::new(25, 1)),
            "resize" => after.window.width += 20,
            "tab" => after.window.tab_hash += 1,
            _ => unreachable!(),
        }
        let plan = FramePlan::build(after, [pane], Some(&first.key));
        assert!(plan.software_damage.is_none(), "{change}");
        assert_eq!((plan.mode, plan.damage), (RenderMode::Full, plan.surface), "{change}");
    }
    // Keep both keys on the same alternate screen or scrolled projection: only the row changes.
    for pane in [PaneMetadata { is_alt: true, ..ten_row_pane() }, scrolled_back_pane()] {
        assert!(seeded_edit(&base, pane, &[2]).software_damage.is_none());
    }
    assert!(neighbour_edit(true).software_damage.is_none());
    assert!(ten_row_edit(false).software_damage.is_none());
}
