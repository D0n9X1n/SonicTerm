//! One pane-matrix dispatch. Sample the exact source borrowed by assembly, then require a
//! matching drawn row and a successful main-window presentation. Never sample a later parser.

use std::sync::{Arc, Weak};

use sonicterm_gpu::core::{GpuRenderer, PresentOutcome};
use sonicterm_render_model::{AckReceipt, AckRows, GridRead};

use super::osc52_read_ticket::ReadIdentity;
use super::redraw::FrameSettlement;
use super::{App, EchoRowIdentity, EchoWatchTarget};

pub(super) struct MatrixEcho {
    pane: u64,
    owner: Weak<ReadIdentity>,
    owner_epoch: u64,
    incarnation: u64,
    viewport_write: u64,
    target: EchoWatchTarget,
    presented: Option<(u64, u64)>,
}

impl App {
    /// Arm one main-pane echo cell for the next dispatch. The coordinates are absolute row,
    /// column and character; the identity is evicted rows, screen epoch and resize generation.
    #[doc(hidden)]
    pub fn arm_pane_matrix_echo(
        &mut self,
        pane_id: u64,
        (abs_row, col, character): (u64, u16, char),
        (scrollback_evicted, screen_epoch, size_generation): (u64, u64, u64),
    ) {
        self.diagnostics.matrix_echo = None;
        if self.main_active_pane_id() != Some(pane_id) || self.main_is_hidden() {
            // When: `pane_id` is not visible and active on main, no frame can credit it.
            return;
        }
        let Some(pane) = self.main().and_then(|window| window.panes.get(&pane_id)) else {
            // When: `pane` is missing, do not carry another dispatch's target forward.
            return;
        };
        self.diagnostics.matrix_echo = Some(MatrixEcho {
            pane: pane_id,
            owner: Arc::downgrade(&pane.read_identity),
            owner_epoch: pane.read_identity.owner_epoch(),
            incarnation: pane.read_identity.incarnation(),
            viewport_write: pane.viewport_anchor.write_generation(),
            target: EchoWatchTarget {
                abs_row,
                col,
                character,
                identity: EchoRowIdentity { scrollback_evicted, screen_epoch, size_generation },
            },
            presented: None,
        });
    }

    /// Return the successful frame sequence and displayed row stamp for this dispatch's target.
    #[doc(hidden)]
    pub fn pane_matrix_presented(&self, pane_id: u64, abs_row: u64) -> Option<(u64, u64)> {
        let armed = self.diagnostics.matrix_echo.as_ref()?;
        let pane = self.main()?.panes.get(&pane_id)?;
        (armed.pane == pane_id
            && armed.target.abs_row == abs_row
            && self.main_active_pane_id() == Some(pane_id)
            && !self.main_is_hidden()
            && armed.owner.as_ptr() == Arc::as_ptr(&pane.read_identity)
            && armed.owner_epoch == pane.read_identity.owner_epoch()
            && armed.incarnation == pane.read_identity.incarnation()
            && armed.viewport_write == pane.viewport_anchor.write_generation())
        .then_some(armed.presented)
        .flatten()
    }
}

// No cell data or grid lease escapes assembly. The receipt key includes the frame slot,
// since the interactive pane need not be the first one in a split.
pub(super) struct Captured {
    receipt: AckReceipt,
    row: u16,
    col: u16,
    stamp: u64,
}

fn capture_cell(target: EchoWatchTarget, grid: GridRead<'_>) -> Option<(u16, u64)> {
    let identity = EchoRowIdentity {
        scrollback_evicted: grid.scrollback_evicted(),
        screen_epoch: grid.screen_epoch(),
        size_generation: grid.size_generation(),
    };
    let row = u16::try_from(target.abs_row.checked_sub(grid.scrollback_len() as u64)?).ok()?;
    let stamp = grid.row_content_seq_at_abs(target.abs_row)?;
    let cell = grid.row_at_abs(target.abs_row)?.get(usize::from(target.col))?;
    (grid.identity() != 0
        && target.identity == identity
        && row < grid.rows()
        && target.col < grid.cols()
        && cell.ch == target.character
        && stamp != 0
        && stamp != u64::MAX)
        .then_some((row, stamp))
}

impl MatrixEcho {
    pub(super) fn capture(
        &self,
        index: usize,
        pane_id: u64,
        grid: GridRead<'_>,
        viewport: Option<u64>,
    ) -> Option<Captured> {
        if self.pane != pane_id || grid.viewport_top_abs(viewport).is_some() {
            // When: `pane_id` differs or the viewport is pinned, live row positions are not evidence.
            return None;
        }
        let (row, stamp) = capture_cell(self.target, grid)?;
        Some(Captured {
            receipt: AckReceipt::from_read(index, pane_id, grid, AckRows::All),
            row,
            col: self.target.col,
            stamp,
        })
    }

    pub(super) fn finish(
        &mut self,
        captured: Option<Captured>,
        renderer: &GpuRenderer,
        outcome: &PresentOutcome,
        receipts: &[AckReceipt],
    ) {
        self.presented = captured.and_then(|captured| {
            let layout = renderer.pane_layout(self.pane)?;
            let center_x =
                layout.origin_x_logical + (f32::from(captured.col) + 0.5) * layout.cell_w_logical;
            let center_y =
                layout.origin_y_logical + (f32::from(captured.row) + 0.5) * layout.cell_h_logical;
            let (width, height) = renderer.surface_size();
            if !(0.0..width as f32).contains(&center_x) || !(0.0..height as f32).contains(&center_y)
            {
                // When: `center_x` or `center_y` falls outside the surface, a row receipt cannot prove visibility.
                return None;
            }
            captured.credit(
                FrameSettlement::of(outcome),
                renderer.successful_frame_count(),
                receipts,
                renderer.pixel_to_pane_cell(center_x, center_y),
            )
        });
    }
}

impl Captured {
    fn credit(
        &self,
        outcome: FrameSettlement,
        sequence: u64,
        receipts: &[AckReceipt],
        hit: Option<(u64, u16, u16)>,
    ) -> Option<(u64, u64)> {
        let expected = &self.receipt;
        if outcome != FrameSettlement::Presented
            || hit != Some((expected.pane_id, self.row, self.col))
        {
            // When: `outcome` or `hit` lacks a visible presentation, the cell is not proven.
            return None;
        }
        let drawn = receipts.iter().find(|receipt| receipt.index == expected.index)?;
        let covers = match &drawn.rows {
            AckRows::All => true,
            AckRows::Rows(rows) => rows.contains(usize::from(self.row)),
        };
        (covers
            && drawn.pane_id == expected.pane_id
            && drawn.grid_identity == expected.grid_identity
            && drawn.revision == expected.revision
            && drawn.dirty_generation == expected.dirty_generation
            && drawn.size_generation == expected.size_generation
            && drawn.screen_epoch == expected.screen_epoch)
            .then_some((sequence, self.stamp))
    }
}

#[cfg(test)]
#[path = "snapshot_echo_tests.rs"]
mod snapshot_echo_tests;
