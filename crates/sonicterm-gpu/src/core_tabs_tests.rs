//! Renderer tabs contracts, sharing one root fixture owner.

use super::super::core_tests::*;
use super::*;

#[test]
fn an_in_tab_pointer_move_keeps_the_hovered_tab_and_requests_no_redraw() {
    // The hovered tab and whether the pointer is on its close icon are the only hover facts a
    // frame draws, so a move between two points of one tab beside the icon asks for no frame.
    for geometry in hover_test_geometries() {
        let (tabs, rects) = hover_test_bar(geometry);
        let tab = rects[0];
        let center_y = tab.y + tab.h / 2.0;
        let start = (tab.x + 2.0, center_y);
        let end = (tab.x + tab.w - 2.0, center_y);
        assert_eq!(hovered_tab_at(&tabs, geometry, Some(start)).index, 0);
        assert_eq!(hovered_tab_at(&tabs, geometry, Some(end)).index, 0);
        assert!(!hover_tab_changed(&tabs, geometry, Some(start), Some(end)));
    }
}

#[test]
fn crossing_from_one_tab_to_another_changes_the_hovered_tab_exactly_once() {
    // A 1 px sweep from the first tab's center to the second's must report a
    // change only on the steps that cross the close icon and move the hover to the second tab.
    for geometry in hover_test_geometries() {
        let (tabs, rects) = hover_test_bar(geometry);
        let center_y = rects[0].y + rects[0].h / 2.0;
        let from_x = rects[0].x + rects[0].w / 2.0;
        let to_x = rects[1].x + rects[1].w / 2.0;
        let mut previous = Some((from_x, center_y));
        let mut change_count = 0;
        let mut pointer_x = from_x + 1.0;
        while pointer_x <= to_x {
            let next = Some((pointer_x, center_y));
            if hover_tab_changed(&tabs, geometry, previous, next) {
                change_count += 1;
            }
            previous = next;
            pointer_x += 1.0;
        }
        assert_eq!(hovered_tab_at(&tabs, geometry, previous).index, 1);
        // The sweep enters and leaves the first tab's close icon. The inter-tab gap, when there
        // is one, holds no tab, so crossing it reports leaving the first tab and entering the
        // second.
        let gap_px = rects[1].x - (rects[0].x + rects[0].w);
        let expected_changes = if gap_px > 1.0 { 4 } else { 3 };
        assert_eq!(change_count, expected_changes, "gap {gap_px} px");
    }
}

#[test]
fn leaving_the_bar_changes_the_hovered_tab_once() {
    // Leaving a hovered tab, through the terminal area or out of the window,
    // reports one change; later moves that hover no tab report none.
    for geometry in hover_test_geometries() {
        let (tabs, rects) = hover_test_bar(geometry);
        let tab = rects[0];
        let inside = Some((tab.x + tab.w / 2.0, tab.y + tab.h / 2.0));
        let terminal_y = if geometry.top_offset_px > 0.0 { 100.0 } else { 300.0 };
        let below = Some((tab.x + tab.w / 2.0, terminal_y));
        let further = Some((tab.x + tab.w / 2.0 + 30.0, terminal_y + 30.0));
        let path = [inside, below, further, None];
        let change_count = path
            .windows(2)
            .filter(|pair| hover_tab_changed(&tabs, geometry, pair[0], pair[1]))
            .count();
        assert_eq!(hovered_tab_at(&tabs, geometry, inside).index, 0);
        assert_eq!(change_count, 1);
        assert!(hover_tab_changed(&tabs, geometry, inside, None));
    }
}

#[test]
fn bar_space_outside_every_tab_hovers_no_tab() {
    // Empty bar space past the last tab hovers nothing, so moves inside it
    // need no frame even though they fall inside the bar's band.
    for geometry in hover_test_geometries() {
        let (tabs, rects) = hover_test_bar(geometry);
        let last = rects[rects.len() - 1];
        let empty_x = geometry.width_px - 2.0;
        assert!(last.x + last.w < empty_x, "two short tabs leave empty bar space");
        let center_y = last.y + last.h / 2.0;
        assert_eq!(hovered_tab_at(&tabs, geometry, Some((empty_x, center_y))).index, u32::MAX);
        assert!(!hover_tab_changed(
            &tabs,
            geometry,
            Some((empty_x, center_y)),
            Some((empty_x - 1.0, center_y)),
        ));
        let hidden = TabBarHoverGeometry { visible: false, ..geometry };
        let inside = Some((rects[0].x + 2.0, center_y));
        assert_eq!(hovered_tab_at(&tabs, hidden, inside).index, u32::MAX);
        assert!(!hover_tab_changed(&tabs, hidden, inside, None));
    }
}

#[test]
fn render_and_set_hover_cursor_share_one_hovered_tab_resolution() {
    // The renderer cannot be built in a unit test, so the source pins the
    // contract: both paths resolve the hovered tab through one method, and a
    // hover update never clears the frame key (the hovered tab is part of it).
    let source = crate::core::CORE_SOURCE.replace("\r\n", "\n");
    let hover_start = source.find("pub fn set_hover_cursor(").expect("set_hover_cursor");
    let hover_end = hover_start + source[hover_start..].find("\n    }\n").expect("body end");
    let hover_body = &source[hover_start..hover_end];
    assert!(hover_body.contains("tabs: &TabBar"), "callers pass their window's tab bar");
    assert!(hover_body.contains("self.hovered_tab(tabs, previous) != self.hovered_tab(tabs, pos)"));
    let index_start = source.find("fn hovered_tab(").expect("hovered_tab");
    let index_body = &source[index_start..index_start + 200];
    assert!(index_body.contains("hovered_tab_at(tabs, self.tab_bar_hover_geometry(), cursor)"));
    assert!(!hover_body.contains("last_frame_key"), "a hover move keeps the frame key");
    let render_body = method_body(&source, "    pub(super) fn assemble_frame(");
    assert!(render_body.contains("self.hovered_tab(tabs, self.hover_cursor)"));
    assert!(!render_body.contains("t.hover_at("), "render keeps no second hit test");
    assert!(!source.contains("fn hover_change_touches_tab_bar("));
}

/// Crossing the close icon asks for one frame when the pointer enters it and one when it leaves,
/// and for none while it moves inside. The tab stays hovered throughout, and the zone is the
/// rectangle the icon is drawn in.
#[test]
fn entering_and_leaving_the_close_icon_each_change_the_hover_once() {
    for geometry in hover_test_geometries() {
        let (tabs, rects) = hover_test_bar(geometry);
        let tab = rects[0];
        let icon =
            TabBarLayout::compute_with_height(&tabs, geometry.width_px, geometry.bar_height_px)
                .with_top_offset(geometry.top_offset_px)
                .tabs[0]
                .close_x_rect;
        assert!(icon.w > 0.0);
        let center_y = icon.y + icon.h * 0.5;
        let mut crossings = Vec::new();
        for step in 1..tab.w as usize - 1 {
            let (from_x, to_x) = (tab.x + step as f32, tab.x + step as f32 + 1.0);
            let hovered = hovered_tab_at(&tabs, geometry, Some((to_x, center_y)));
            assert_eq!(hovered.index, 0, "the icon is part of its tab");
            assert_eq!(hovered.on_close, icon.contains(to_x, center_y));
            let (from, to) = (Some((from_x, center_y)), Some((to_x, center_y)));
            if hover_tab_changed(&tabs, geometry, from, to) {
                crossings.push(to_x);
            }
        }
        assert_eq!(crossings, [icon.x.ceil(), (icon.x + icon.w).ceil()]);
    }
}

/// The hovered tab draws one icon: at rest until the pointer is on it, held only while that same
/// tab's icon is pressed. No hovered tab, and any dragged tab, draws none.
#[test]
fn the_close_icon_shows_only_on_the_hovered_tab_and_never_during_a_drag() {
    let geometry = hover_test_geometries()[0];
    let (tabs, _) = hover_test_bar(geometry);
    let [first, second] = [0, 1].map(|index| tabs.tabs()[index].id);
    let at = |index, on_close| HoveredTab { index, on_close };
    for (hovered, held, dragging, shown) in [
        (HoveredTab::NONE, None, false, None),
        (HoveredTab::NONE, Some(first), false, None),
        (at(0, false), None, false, Some(CloseIcon::Rest)),
        (at(0, false), Some(first), false, Some(CloseIcon::Rest)),
        (at(0, true), None, false, Some(CloseIcon::Hovered)),
        (at(0, true), Some(second), false, Some(CloseIcon::Hovered)),
        (at(0, true), Some(first), false, Some(CloseIcon::Held)),
        (at(0, false), None, true, None),
        (at(0, true), Some(first), true, None),
    ] {
        assert_eq!(
            close_icon_for(hovered, &tabs, held, dragging),
            shown,
            "{hovered:?} held {held:?} dragging {dragging}"
        );
    }
}
