//! Broadcast frame identity and safety chrome share one ordered participant slice.

use super::*;
use sonicterm_types::{ColorOverrides, DynamicColor};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// Check the measured helper's wiring: a draw-free exit still needs the key, and the
/// drawing path must pass the same slice to the safety borders without another collection.
#[test]
fn broadcast_storage_shares_the_key_and_border_slice() {
    let assembly = super::super::core_tests::method_body(
        crate::core::CORE_SOURCE,
        "    pub(super) fn assemble_frame(",
    );
    let compact: String = assembly.split_whitespace().collect();
    let collect =
        compact.find("let(participants,pane_colors_digest)=broadcast_and_colors(panes);").unwrap();
    let slice = compact.find("letbroadcast_participant_ids=participants.as_slice();").unwrap();
    let hash = compact.find("broadcast_participant_ids.hash(").unwrap();
    let draw = compact
        .find("self.assemble_decorations(geometry,inputs,scratch,broadcast_participant_ids);")
        .unwrap();
    assert!(collect < slice && slice < hash);
    assert!(compact.contains("pane_colors:pane_colors_digest.finish(),"));
    for exit in ["ifplan.unchanged{", "ifplan.mode==RenderMode::Noop{"] {
        let position = compact.find(exit).unwrap();
        assert!(hash < position && position < draw);
    }
    let decorations: String =
        include_str!("core_assemble_decorations.rs").split_whitespace().collect();
    assert!(decorations.contains(
        "emit_broadcast_borders(&mut*quads_overlay,pane_rects,broadcast_participant_ids,"
    ));
}

/// Only collection is measured. Unsorted high ids expose sorting or narrowing, and
/// distinct nonzero color generations make omitted non-participants observable.
fn measure_broadcast(count: usize, selected: &[usize], frozen: bool) -> usize {
    let mut grids: Vec<_> = (0..count).map(|_| Grid::new(2, 2)).collect();
    let snapshots: Vec<_> = grids.iter_mut().map(|grid| grid.freeze_view(None)).collect();
    let colors: Vec<_> = (0..count)
        .map(|index| {
            let mut overrides = ColorOverrides::default();
            overrides.set_dynamic(DynamicColor::Foreground, Some((index as u8, 40, 80)));
            overrides.advance_generation();
            overrides
        })
        .collect();
    let panes: Vec<_> = (0..count)
        .map(|index| FramePane {
            id: u64::MAX - (index as u64 * 17 % 67),
            rect_px: PixelRect { x: index as i32 * 12, y: 0, w: 12, h: 8 },
            grid: if frozen {
                GridRead::Frozen(&snapshots[index])
            } else {
                GridRead::Live(&grids[index])
            },
            live_damage: None,
            viewport_top_abs: None,
            is_active: index == count / 2,
            cursor_style: Default::default(),
            is_broadcast_participant: selected.contains(&index),
            scrollbar_alpha: 0.0,
            inline_images: Default::default(),
            inline_media_revision: 0,
            colors: Some(&colors[index]),
        })
        .collect();
    let (expected, cold) = crate::lib_tests::allocations_of(|| {
        selected.iter().map(|&index| panes[index].id).collect::<Vec<_>>()
    });
    if !selected.is_empty() {
        assert!(cold > 0, "the owned id list must allocate");
    }
    let ((participants, digest), calls) =
        crate::lib_tests::allocations_of(|| broadcast_and_colors(&panes));
    let ids = participants.as_slice();
    assert_eq!(ids, expected.as_slice());
    let mut owned_hash = DefaultHasher::new();
    expected.hash(&mut owned_hash);
    let mut slice_hash = DefaultHasher::new();
    ids.hash(&mut slice_hash);
    assert_eq!(slice_hash.finish(), owned_hash.finish());
    let all_colors =
        pane_colors::pane_colors_identity(panes.iter().map(|pane| (pane.id, pane.colors)));
    assert_eq!(digest.finish(), all_colors);
    if selected.len() < count {
        let participants_only = pane_colors::pane_colors_identity(selected.iter().map(|&index| {
            let pane = &panes[index];
            (pane.id, pane.colors)
        }));
        assert_ne!(all_colors, participants_only);
    }

    // Inspect every edge, including the last participant after a spill. An extra or missing
    // warning cannot be hidden by a correct digest or a border on a different pane.
    let rects: Vec<_> = panes
        .iter()
        .map(|pane| (pane.id, PaneRect::new(pane.rect_px.x as f32, 0.0, 12.0, 8.0)))
        .collect();
    let warning = [1.0, 0.0, 0.0, 1.0];
    let mut borders = Vec::with_capacity(4 * selected.len());
    emit_broadcast_borders(&mut borders, &rects, ids, warning, 1024.0, 16.0);
    assert_eq!(borders.len(), 4 * selected.len());
    for (&index, edges) in selected.iter().zip(borders.as_chunks::<4>().0) {
        let left = index as f32 * 12.0;
        let expected = [
            (left, 0.0, 12.0, 2.0),
            (left, 6.0, 12.0, 2.0),
            (left, 2.0, 2.0, 4.0),
            (left + 10.0, 2.0, 2.0, 4.0),
        ];
        for (edge, (origin, top, width, height)) in edges.iter().zip(expected) {
            assert_eq!(edge.rect, px_to_ndc(origin, top, width, height, 1024.0, 16.0));
            assert_eq!(edge.color, warning);
        }
    }
    calls
}

/// The allocation limit follows participant count, not layout width or the grid source.
#[test]
fn broadcast_storage_inline_and_sparse_need_no_list_allocation() {
    let slots: Vec<_> = (0..32).collect();
    let sparse: Vec<_> = (2..65).step_by(2).collect();
    let calls = [false, true].map(|frozen| {
        assert_eq!(measure_broadcast(0, &[], frozen), 0);
        assert_eq!(measure_broadcast(65, &[], frozen), 0);
        let dense: usize =
            (1..=32).map(|count| measure_broadcast(count, &slots[..count], frozen)).sum();
        (dense, measure_broadcast(65, &sparse, frozen))
    });
    assert_eq!(calls, [(0, 0); 2], "dense and sparse live/frozen allocations");
}

/// Crossing the inline boundary may allocate once, never regrow or truncate the ordered ids.
#[test]
fn broadcast_storage_wide_participants_spill_once() {
    let calls = [false, true].map(|frozen| {
        let dense =
            [33, 65].map(|count| measure_broadcast(count, &(0..count).collect::<Vec<_>>(), frozen));
        let sparse = measure_broadcast(65, &(0..65).step_by(2).collect::<Vec<_>>(), frozen);
        (dense, sparse)
    });
    assert_eq!(calls, [([1, 1], 1); 2]);
}
