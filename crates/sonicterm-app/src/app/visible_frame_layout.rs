//! Validated visible-pane layout before parser and image acquisition.

use super::*;

/// Validate live topology using ids only; hidden parser and image state is never read.
pub(super) fn validate_layout(
    leaves: &[u64],
    rects: Vec<(u64, Rect)>,
    active: u64,
    zoom: Option<u64>,
    exists: impl Fn(u64) -> bool,
) -> Result<VisibleLayout, LayoutInvalid> {
    // At most six comparisons for four leaves. Index larger trees, even when zoom hides all but one.
    let mut unique = (leaves.len() > 4).then(|| HashSet::with_capacity(leaves.len()));
    let mut has_active = false;
    for (index, &id) in leaves.iter().enumerate() {
        let duplicate =
            unique.as_mut().map_or_else(|| leaves[..index].contains(&id), |set| !set.insert(id));
        if duplicate {
            // When: a duplicate precedes a missing leaf, report the first structural error in tree order.
            return Err(LayoutInvalid::DuplicatePane(id));
        }
        if !exists(id) {
            // When: `exists` rejects a leaf, presenting a subset would conceal broken topology.
            return Err(LayoutInvalid::MissingPane(id));
        }
        has_active |= id == active;
    }
    if !has_active {
        // When: `has_active` is false, no coherent active parser index can be supplied.
        return Err(LayoutInvalid::ActiveNotLeaf(active));
    }
    if let Some(zoom) = zoom {
        // When: `zoom` is set, its owner must also be the active live leaf.
        if zoom != active {
            // When: `zoom` does not identify the active live leaf, do not guess another pane.
            return Err(LayoutInvalid::ZoomDisagrees(zoom));
        }
    }
    let expected = zoom.as_ref().map_or(leaves, std::slice::from_ref);
    if rects.iter().map(|(id, _)| id).ne(expected) {
        // When: `rects` differs from `expected` in length or order, a matching prefix is not enough.
        return Err(LayoutInvalid::VisibleDisagrees);
    }
    let Some(active_pos) = rects.iter().position(|(id, _)| *id == active) else {
        // When: `active_pos` is absent, even a nonempty layout cannot supply the active grid.
        return Err(LayoutInvalid::ActiveNotLeaf(active));
    };
    Ok(VisibleLayout { rects, active_pos })
}

#[cfg(test)]
#[path = "visible_frame_layout_tests.rs"]
mod visible_frame_layout_tests;
