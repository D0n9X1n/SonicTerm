use super::*;
use sonicterm_cfg::{config::Config, keymap::Keymap, theme::Theme};
use sonicterm_grid::grid::Grid;

fn sample() -> (App, u64, Grid) {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane = app.__test_seed_tab("echo");
    let mut grid = Grid::new(8, 3);
    grid.row_mut(1)[2].ch = 'x';
    let coordinates = (grid.scrollback_evicted(), grid.screen_epoch(), grid.size_generation());
    app.arm_pane_matrix_echo(pane, (1, 2, 'x'), coordinates);
    (app, pane, grid)
}

// A real row write can race presentation. Attribute the frozen ink, not the newer live cell.
#[test]
fn frozen_target_requires_the_exact_row_and_content() {
    let (app, pane, mut grid) = sample();
    let armed = app.diagnostics.matrix_echo.as_ref().unwrap();
    let view = grid.freeze_view(None);
    grid.row_mut(1)[2].ch = 'y';
    assert!(armed.capture(1, pane, GridRead::Live(&grid), None).is_none());
    let frozen = GridRead::Frozen(&view);
    let captured = armed.capture(1, pane, frozen, None).unwrap();
    assert_eq!(Some(captured.stamp), view.row_content_seq_at_abs(1));
    assert_ne!(Some(captured.stamp), grid.row_content_seq_at_abs(1));
    assert!(armed.capture(1, pane + 1, frozen, None).is_none());
    assert!(armed.capture(1, pane, frozen, Some(0)).is_none());
    for target in [(0, 2, 'x'), (1, 3, 'x'), (1, 2, 'y'), (u64::MAX, 2, 'x')] {
        let mut wrong = armed.target;
        (wrong.abs_row, wrong.col, wrong.character) = target;
        assert!(capture_cell(wrong, frozen).is_none());
    }
}

// The parser can already contain the echo while a busy pane still presents an earlier view.
// Neither that view nor its receipt can supply proof for the newer publication.
#[test]
fn a_live_echo_cannot_credit_a_stale_frame() {
    let (app, pane, mut grid) = sample();
    let armed = app.diagnostics.matrix_echo.as_ref().unwrap();
    grid.row_mut(1)[2].ch = ' ';
    let before = grid.freeze_view(None);
    grid.row_mut(1)[2].ch = 'x';
    let after = grid.freeze_view(None);
    let stale = GridRead::Frozen(&before);
    assert!(armed.capture(1, pane, stale, None).is_none());
    let old = AckReceipt::from_read(1, pane, stale, AckRows::All);
    let hit = Some((pane, 1, 2));
    for read in [GridRead::Live(&grid), GridRead::Frozen(&after)] {
        let captured = armed.capture(1, pane, read, None).unwrap();
        let drawn = AckReceipt::from_read(1, pane, read, AckRows::All);
        assert_eq!(
            captured.credit(FrameSettlement::Presented, 8, std::slice::from_ref(&old), hit),
            None
        );
        assert_eq!(
            captured.credit(FrameSettlement::Presented, 8, &[drawn], hit),
            Some((8, captured.stamp))
        );
    }
}

// A request to follow the tail cannot make a pinned slot into a live presentation.
#[test]
fn pinned_echo_is_rejected_even_when_the_cell_is_in_the_projection() {
    let (app, pane, mut grid) = sample();
    grid.scroll_up(1);
    let pinned = grid.freeze_view(Some(0));
    let read = GridRead::Frozen(&pinned);
    let armed = app.diagnostics.matrix_echo.as_ref().unwrap();
    assert!(capture_cell(armed.target, read).is_some());
    assert!(armed.capture(1, pane, read, None).is_none());
}

// Recycled coordinates can show the same character. A changed history, screen or size invalidates them.
#[test]
fn stale_geometry_is_not_echo_evidence() {
    let (app, _, mut grid) = sample();
    let view = grid.freeze_view(None);
    let target = app.diagnostics.matrix_echo.as_ref().unwrap().target;
    for axis in 0..3 {
        let mut stale = target;
        match axis {
            0 => stale.identity.scrollback_evicted += 1,
            1 => stale.identity.screen_epoch += 1,
            _ => stale.identity.size_generation += 1,
        }
        assert!(capture_cell(stale, GridRead::Live(&grid)).is_none());
        assert!(capture_cell(stale, GridRead::Frozen(&view)).is_none());
    }
}

// A sibling can present alone. Even a matching row number cannot substitute a foreign receipt,
// a clipped cell, a reblit, an omitted dirty row, or a non-presented attempt.
#[test]
fn only_drawn_matching_receipts_can_credit_a_frame() {
    let (app, pane, grid) = sample();
    let armed = app.diagnostics.matrix_echo.as_ref().unwrap();
    let captured = armed.capture(1, pane, GridRead::Live(&grid), None).unwrap();
    let receipt = AckReceipt::of(1, pane, &grid, AckRows::All);
    let credit = |outcome, receipt: &AckReceipt, cell| {
        captured.credit(outcome, 7, std::slice::from_ref(receipt), cell)
    };
    let hit = Some((pane, 1, 2));
    let presented = FrameSettlement::Presented;
    let expected = Some((7, captured.stamp));
    assert_eq!(credit(presented, &receipt, hit), expected);
    for outcome in [FrameSettlement::Cached, FrameSettlement::Failed, FrameSettlement::Settled] {
        assert_eq!(credit(outcome, &receipt, hit), None);
    }
    for miss in [None, Some((pane + 1, 1, 2)), Some((pane, 0, 2)), Some((pane, 1, 1))] {
        assert_eq!(credit(presented, &receipt, miss), None);
    }
    assert_eq!(captured.credit(presented, 7, &[], hit), None);
    for mutator in [
        (|other: &mut AckReceipt| other.index += 1) as fn(&mut AckReceipt),
        |other| other.pane_id += 1,
        |other| other.grid_identity += 1,
        |other| other.revision += 1,
        |other| other.size_generation += 1,
        |other| other.screen_epoch += 1,
        |other| other.dirty_generation += 1,
    ] {
        let mut other = receipt.clone();
        mutator(&mut other);
        assert_eq!(credit(presented, &other, hit), None);
    }
    let mut partial = receipt;
    partial.rows = AckRows::Rows([0, 2].into_iter().collect());
    assert_eq!(credit(presented, &partial, hit), None);
    partial.rows = AckRows::Rows([1].into_iter().collect());
    assert_eq!(credit(presented, &partial, hit), expected);
}

// Each dispatch is armed separately; a later lookup cannot reuse an earlier proof after transfer,
// PTY replacement or a viewport change even if the same pane id is still active.
#[test]
fn a_new_dispatch_or_changed_owner_revokes_the_marker() {
    for change in 0..5 {
        let (mut app, pane, _) = sample();
        app.diagnostics.matrix_echo.as_mut().unwrap().presented = Some((7, 9));
        assert_eq!(app.pane_matrix_presented(pane, 1), Some((7, 9)));
        assert_eq!(app.pane_matrix_presented(pane, 2), None);
        assert_eq!(app.pane_matrix_presented(pane + 1, 1), None);
        let state = app.main_mut().unwrap().panes.get_mut(&pane).unwrap();
        match change {
            0 => state.read_identity.bump_owner(),
            1 => state.read_identity.set_incarnation(42),
            2 => state.pin_viewport_top(Some(0)),
            3 => state.read_identity = Arc::default(),
            _ => app.arm_pane_matrix_echo(pane, (1, 2, 'x'), (0, 0, 0)),
        }
        assert_eq!(app.pane_matrix_presented(pane, 1), None);
    }
}

// An inactive tab or hidden main window cannot carry a successful marker into a new dispatch.
#[test]
fn visibility_and_active_owner_are_required_at_both_ends() {
    for hide in [false, true] {
        let (mut app, pane, _) = sample();
        app.diagnostics.matrix_echo.as_mut().unwrap().presented = Some((7, 9));
        if hide {
            app.__test_set_main_hidden(true);
        } else {
            app.__test_seed_tab("other");
            app.main_mut().unwrap().tabs.activate(1);
            assert_ne!(app.main_active_pane_id(), Some(pane));
        }
        assert_eq!(app.pane_matrix_presented(pane, 1), None);
        app.arm_pane_matrix_echo(pane, (1, 2, 'x'), (0, 0, 0));
        assert!(app.diagnostics.matrix_echo.is_none());
    }
}
