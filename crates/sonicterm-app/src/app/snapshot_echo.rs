//! One pane-matrix dispatch. Sample the exact source borrowed by assembly, then require a
//! matching drawn row and a successful main-window presentation. Never sample a later parser.

use std::sync::{Arc, Weak};

use sonicterm_gpu::core::{GpuRenderer, PaneLayoutSnapshot};
use sonicterm_gpu::graphics_ledger::GraphicsLedgerHandle;
use sonicterm_render_model::{AckReceipt, AckRows, GridRead};
use winit::window::WindowId;

use super::osc52_read_ticket::ReadIdentity;
use super::redraw::FrameSettlement;
use super::visible_frame::DisplayFrame;
use super::{App, EchoRowIdentity, EchoWatchTarget, WindowState};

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
        let Some(arming) = self.diagnostics.matrix_arming.checked_add(1) else {
            // When: matrix_arming is exhausted, leave the watch disarmed rather than reuse an identity.
            return;
        };
        self.diagnostics.matrix_arming = arming;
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
        let armed = self.current_matrix_echo(pane_id)?;
        (armed.target.abs_row == abs_row).then_some(armed.presented).flatten()
    }

    fn current_matrix_echo(&self, pane_id: u64) -> Option<&MatrixEcho> {
        let armed = self.diagnostics.matrix_echo.as_ref()?;
        let pane = self.main()?.panes.get(&pane_id)?;
        (armed.pane == pane_id
            && self.main_active_pane_id() == Some(pane_id)
            && !self.main_is_hidden()
            && armed.owner.as_ptr() == Arc::as_ptr(&pane.read_identity)
            && armed.owner_epoch == pane.read_identity.owner_epoch()
            && armed.incarnation == pane.read_identity.incarnation()
            && armed.viewport_write == pane.viewport_anchor.write_generation())
        .then_some(armed)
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
}

impl Captured {
    fn center(
        &self,
        layout: PaneLayoutSnapshot,
        (width, height): (u32, u32),
    ) -> Option<(f32, f32)> {
        let center_x =
            layout.origin_x_logical + (f32::from(self.col) + 0.5) * layout.cell_w_logical;
        let center_y =
            layout.origin_y_logical + (f32::from(self.row) + 0.5) * layout.cell_h_logical;
        // A pane can extend beyond the surface even when its row has a receipt.
        ((0.0..width as f32).contains(&center_x) && (0.0..height as f32).contains(&center_y))
            .then_some((center_x, center_y))
    }

    fn renderer_hit(&self, renderer: &GpuRenderer) -> Option<(u64, u16, u16)> {
        let layout = renderer.pane_layout(self.receipt.pane_id)?;
        let (center_x, center_y) = self.center(layout, renderer.surface_size())?;
        renderer.pixel_to_pane_cell(center_x, center_y)
    }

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

// A device can host several renderers. Hold the actual ledger across the callback so
// replacement cannot recycle its identity, even when frame counters are disabled.
struct RendererStamp {
    ledger: GraphicsLedgerHandle,
    generation: u64,
    sequence: u64,
}

impl WindowState {
    fn matrix_renderer_stamp(&self, _owner: WindowId) -> Option<RendererStamp> {
        if !self.frame_deadlines_allowed() {
            // When: frame_deadlines_allowed excludes a hidden or stopped window, it cannot prove presentation.
            return None;
        }
        #[cfg(all(test, any(windows, unix)))]
        if self.renderer.is_none() {
            // When: renderer is absent, only the enrolled headless owner supplies observations.
            let sample = snapshot_echo_projected_tests::observation(_owner)?;
            return sample.usable.then_some(RendererStamp {
                ledger: sample.ledger,
                generation: sample.generation,
                sequence: sample.sequence,
            });
        }
        let renderer = self.renderer.as_ref()?;
        renderer.device_accepts_gpu_work().then(|| RendererStamp {
            ledger: renderer.__graphics_ledger_handle(),
            generation: renderer.device_generation(),
            sequence: renderer.successful_frame_count(),
        })
    }
}

pub(super) struct ProjectedEcho {
    arming: u64,
    before: RendererStamp,
    cell: Captured,
}

impl App {
    /// Invalidate the main dispatch's prior proof even if projection exits before rendering.
    pub(super) fn clear_projected_echo(&mut self, owner: WindowId) {
        if self.registry.main_window_id == Some(owner) {
            if let Some(armed) = self.diagnostics.matrix_echo.as_mut() {
                armed.presented = None;
            }
        }
    }

    /// Capture the admitted active publication, never a newer parser or ready view.
    pub(super) fn begin_projected_echo(
        &self,
        owner: WindowId,
        frame: &DisplayFrame,
    ) -> Option<ProjectedEcho> {
        if self.registry.main_window_id != Some(owner) {
            // When: owner is a child, it cannot present a main-window dispatch.
            return None;
        }
        let active = &frame.entries[frame.active_pos];
        let armed = self.current_matrix_echo(active.id)?;
        let view = &active.view.payload;
        let cell = armed.capture(
            frame.active_pos,
            active.id,
            GridRead::Frozen(&view.grid),
            view.viewport_top_abs,
        )?;
        let before = self.main()?.matrix_renderer_stamp(owner)?;
        Some(ProjectedEcho { arming: self.diagnostics.matrix_arming, before, cell })
    }

    /// Check borrowed receipts before settlement consumes them. Only an accepted active
    /// ticket on the current frame can commit the resulting sequence and row stamp.
    pub(super) fn projected_echo_candidate(
        &self,
        owner: WindowId,
        _frame: &DisplayFrame,
        attempt: ProjectedEcho,
        settlement: FrameSettlement,
        receipts: &[AckReceipt],
    ) -> Option<(u64, u64)> {
        if settlement != FrameSettlement::Presented
            || self.registry.main_window_id != Some(owner)
            || self.diagnostics.matrix_arming != attempt.arming
        {
            // When: settlement, owner or matrix_arming differs, the returned frame cannot credit this dispatch.
            return None;
        }
        let cell = attempt.cell;
        self.current_matrix_echo(cell.receipt.pane_id)?;
        let window = self.main()?;
        let after = window.matrix_renderer_stamp(owner)?;
        if !attempt.before.ledger.same_ledger(&after.ledger)
            || attempt.before.generation != after.generation
            || attempt.before.sequence.checked_add(1) != Some(after.sequence)
        {
            // When: ledger, generation or sequence disagrees, no single presentation is proven.
            return None;
        }
        #[cfg(all(test, any(windows, unix)))]
        if window.renderer.is_none() {
            // When: renderer is absent, hit-test the observed center against the actual lent split.
            let sample = snapshot_echo_projected_tests::observation(owner)?;
            let center = cell.center(sample.layout?, sample.surface)?;
            let hit = snapshot_echo_projected_tests::hit(_frame, center);
            return cell.credit(settlement, after.sequence, receipts, hit);
        }
        let hit = cell.renderer_hit(window.renderer.as_ref()?);
        cell.credit(settlement, after.sequence, receipts, hit)
    }

    /// A missing candidate must not clear a replacement watch armed inside the callback.
    pub(super) fn commit_projected_echo(&mut self, candidate: Option<(u64, u64)>) {
        if let (Some(armed), Some(proof)) = (&mut self.diagnostics.matrix_echo, candidate) {
            armed.presented = Some(proof);
        }
    }
}

#[cfg(test)]
#[path = "snapshot_echo_tests.rs"]
mod snapshot_echo_tests;

#[cfg(all(test, any(windows, unix)))]
#[path = "snapshot_echo_projected_tests.rs"]
mod snapshot_echo_projected_tests;
