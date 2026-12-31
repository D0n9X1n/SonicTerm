//! Immutable, presentation-qualified panes lent for both assembly passes.

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::time::Instant;

use sonicterm_gpu::core::{FrameOutcome as RenderOutcome, PresentOutcome};
use sonicterm_render_model::{CursorStyle, FramePane, GridRead, PaneId, PixelRect, SnapshotSource};
use sonicterm_ui::pane::Rect;
use winit::window::WindowId;

use super::frame_damage::{DamageTicket, PaneDamage};
use super::media::MediaSnapshot;
use super::pane_publication::{PaneView, PublishedView};
use super::visible_frame::{DisplayFrame, FrameUnavailable};
use super::App;

/// One committed view paired with the attempt that computed its live damage.
pub(super) struct ProjectedPane<'view> {
    pub(super) id: PaneId,
    rect: Rect,
    view: &'view PublishedView<PaneView>,
    pub(super) ticket: DamageTicket,
}

impl<'view> ProjectedPane<'view> {
    /// Reject tickets from a different frame even when pane IDs and grid counters coincide.
    pub(super) fn belongs_to(&self, entry: &super::visible_frame::DisplayEntry) -> bool {
        self.id == entry.id
            && self.rect == entry.rect
            && std::ptr::eq(self.view, entry.view.as_ref())
    }

    /// Start an attempt at the pane's validated visible index, without consulting the parser.
    pub(super) fn begin(
        index: usize,
        id: PaneId,
        rect: Rect,
        view: &'view PublishedView<PaneView>,
        ledger: &mut PaneDamage,
    ) -> Option<Self> {
        Some(Self { id, rect, view, ticket: ledger.begin(index, id, view)? })
    }
}

// Keep media out of the publication and damage tickets. The single lend consumes these
// snapshots before presentation, even when a partial plan falls back to full assembly.
pub(super) type DrawMedia = smallvec::SmallVec<[MediaSnapshot; 8]>;

impl DisplayFrame {
    // Apply only after every image probe succeeds: unconsumed work must survive a retry.
    pub(super) fn apply_draw_overlay(
        &self,
        window: &mut super::WindowState,
        counts_selection: bool,
    ) -> bool {
        let active = &self.entries[self.active_pos];
        // A pending thumb can still draw the plain commit, but that superseded request
        // cannot clear a retained count. Live fields and ranges always need exact proof.
        let needs_overlay = active.view.payload.overlay.is_some()
            || active.view.request().overlay.is_some()
            || window.tab_states[self.tab_index].search.is_some()
            || window.selection.is_some()
            || window.copy_mode.as_ref().and_then(|mode| mode.selected_range()).is_some()
            || (window.sel_status.counted_extent().is_some()
                && window.panes[&active.id].publication.pending_thumb().is_none());
        !needs_overlay
            || window
                .apply_active_overlay(active, window.redraw.selection_epoch, counts_selection)
                .is_ok()
    }

    // can_project checked every visible binding. Drop the partial vector on the first miss;
    // a missing store is not an empty list and cannot authorize a partial window update.
    pub(super) fn draw_media(
        &self,
        window: &super::WindowState,
    ) -> Result<DrawMedia, FrameUnavailable> {
        let mut images = DrawMedia::with_capacity(self.entries.len());
        for entry in &self.entries {
            let snapshot = window.panes[&entry.id]
                .inline_images
                .try_snapshot()
                .ok_or(FrameUnavailable::Contended { pane_id: entry.id, images: true })?;
            images.push(snapshot);
        }
        Ok(images)
    }
}

/// A validated layout in renderer order. The caller keeps the tickets to match returned receipts.
pub(super) struct ProjectedSource<'frame> {
    pub(super) panes: &'frame [ProjectedPane<'frame>],
    pub(super) images: DrawMedia,
    pub(super) active: PaneId,
    /// Active publication's DECTCEM after the owner's palette mask, independent of blink phase.
    pub(super) cursor_visible: bool,
    /// Only a timed search edit needs the instant before the adapter settles tab widths.
    pub(super) search_return: Option<&'frame Cell<Option<Instant>>>,
    pub(super) broadcast: &'frame BTreeSet<PaneId>,
    pub(super) scrollbar_alpha: &'frame HashMap<PaneId, f32>,
}

/// Truncate each split component before applying padding, identically for drawing and hit tests.
pub(super) fn projected_rect_px(rect: Rect) -> PixelRect {
    PixelRect { x: rect.x as i32, y: rect.y as i32, w: rect.w as u32, h: rect.h as u32 }
}

impl SnapshotSource for ProjectedSource<'_> {
    fn lend<R>(
        self,
        assemble: impl for<'slice, 'grid> FnOnce(&'slice [FramePane<'grid>]) -> R,
    ) -> R {
        // Keep common splits inline and size a single spill to the exact number of visible panes.
        let mut panes = smallvec::SmallVec::<[FramePane<'_>; 8]>::with_capacity(self.panes.len());
        assert_eq!(self.panes.len(), self.images.len(), "one image snapshot per visible pane");
        panes.extend(self.panes.iter().zip(self.images).map(|(pane, images)| {
            let view = &pane.view.payload;
            FramePane {
                id: pane.id,
                rect_px: projected_rect_px(pane.rect),
                grid: GridRead::Frozen(&view.grid),
                live_damage: Some(&pane.ticket.damage),
                viewport_top_abs: view.viewport_top_abs,
                is_active: pane.id == self.active,
                cursor_style: CursorStyle::from_request(view.facts.cursor_request()),
                is_broadcast_participant: self.broadcast.contains(&pane.id),
                scrollbar_alpha: self.scrollbar_alpha.get(&pane.id).copied().unwrap_or(0.0),
                inline_images: images.images,
                inline_media_revision: images.revision,
                colors: view.facts.color_overrides(),
            }
        }));
        assemble(&panes)
    }
}

impl App {
    // A projected miss is not a guarded parser sample. The draw owns the one retry;
    // its caller receives the typed error only after every temporary list has dropped.
    pub(super) fn collect_draw_media(
        &mut self,
        owner: WindowId,
        frame: &DisplayFrame,
        now: Instant,
    ) -> Result<Option<DrawMedia>, FrameUnavailable> {
        let window = self.registry.windows.get_mut(&owner).ok_or(FrameUnavailable::NoLayout)?;
        let images = match frame.draw_media(window) {
            Ok(images) => images,
            Err(error) => {
                // When: error identifies a busy image store, only the ordinary contention floor applies.
                if let Some(counters) = window.redraw.frame_counters.as_deref_mut() {
                    counters.snapshot_image_misses += 1;
                }
                let input = window.redraw.input_pending();
                self.visible_frame_unavailable(owner, error, input, now);
                return Err(error);
            }
        };
        if !frame.entries.iter().zip(&images).all(|(entry, list)| list.compatible_with(&entry.view))
        {
            // When: images outrun compatible text, the worker's reset, timeout or publication wakes
            // the owner. No lock was missed and an older reset cannot authorize these pixels.
            window.discard_sync_resets();
            window.redraw.attempt_causes = None;
            if let Some(counters) = window.redraw.frame_counters.as_deref_mut() {
                counters.snapshot_pending += 1;
            }
            return Ok(None);
        }
        Ok(Some(images))
    }

    /// Draw an admitted main or child window. Only a complete lease can start presentation;
    /// the caller handles structural errors and delivers local clearance tickets outside redraw.
    pub(super) fn draw_projected(
        &mut self,
        owner: WindowId,
        process_privileged: bool,
        hold_tab_widths: bool,
        broadcast: &BTreeSet<PaneId>,
        timing: &mut Option<super::render_timing::RenderTiming>,
        post: impl FnMut(PaneId, u64) -> bool,
    ) -> Result<Option<PresentOutcome>, FrameUnavailable> {
        let window = self.registry.windows.get_mut(&owner).ok_or(FrameUnavailable::NoLayout)?;
        let Some(renderer) = window.renderer.as_ref() else {
            // When: renderer is absent, no surface can consume this owner's admission credits.
            window.discard_sync_resets();
            return Ok(None);
        };
        let outer = Self::pane_area(renderer);
        let Some(frame) = self.capture_projected_draw(owner, outer)? else {
            // When: capture_projected_draw is pending, wait for publication without a render attempt.
            return Ok(None);
        };
        // Main fades must progress even on a later image miss. Child fades start only once
        // the complete projection, including media and overlays, is ready for the renderer.
        let child = self.registry.main_window_id != Some(owner);
        let scrollbar_alpha = if child {
            HashMap::new()
        } else {
            // When: child is false, fade requests must precede a possible image miss.
            self.projected_scrollbars(owner, &frame, timing)
        };
        let mut animate_child = false;
        let mut child_alpha = None;
        let outcome = self.present_projected(
            owner,
            &frame,
            broadcast,
            &scrollbar_alpha,
            |app, source| {
                if let Some(timer) = timing.as_mut() {
                    // A single projected preparation now covers media, titles, fields and pane tickets.
                    timer.lap("layout");
                }
                let source = if child {
                    // Keep the child alpha map alive through both renderer passes.
                    let alpha = child_alpha.insert(app.projected_scrollbars(owner, &frame, timing));
                    animate_child = app.scrollbar_animating(owner);
                    ProjectedSource { scrollbar_alpha: alpha, ..source }
                } else {
                    // When: child is false, main motion was ticked before the image probes.
                    source
                };
                app.render_projected(owner, &frame, source, process_privileged, hold_tab_widths)
            },
            post,
        );
        // The synchronous bridge has released all borrows, even on a rejected attempt.
        let alpha = if child {
            child_alpha
        } else {
            // When: child is false, main has already ticked even if the projection was rejected.
            Some(scrollbar_alpha)
        };
        if let (Some(window), Some(alpha)) = (self.registry.windows.get_mut(&owner), alpha) {
            window.redraw.scrollbar_alpha = super::scrollbar_visibility::recycle_alpha(alpha);
        }
        if animate_child {
            self.registry.windows[&owner].request_window_redraw();
        }
        outcome
    }

    pub(super) fn scrollbar_animating(&self, owner: WindowId) -> bool {
        let window = &self.registry.windows[&owner];
        let motion = super::scrollbar_visibility::window_scrollbar_motion(
            Some(window.renderer().is_software_render_degraded()),
            self.software_render_degrade,
        );
        window.scrollbar_vis.values().any(|state| {
            super::scrollbar_visibility::is_animating(
                state,
                self.config.appearance.scrollbar,
                motion,
            )
        })
    }

    // An incomplete or invalid layout never reaches the bridge that replaces provisional resets.
    fn capture_projected_draw(
        &mut self,
        owner: WindowId,
        outer: Rect,
    ) -> Result<Option<DisplayFrame>, FrameUnavailable> {
        let frame = self.capture_display_frame(owner, outer);
        if !matches!(frame, Ok(Some(_))) {
            if let Some(window) = self.registry.windows.get_mut(&owner) {
                window.discard_sync_resets();
            }
        }
        frame
    }

    fn render_projected(
        &mut self,
        owner: WindowId,
        frame: &DisplayFrame,
        source: ProjectedSource<'_>,
        process_privileged: bool,
        hold_tab_widths: bool,
    ) -> RenderOutcome {
        self.check_capture_before_draw(owner);
        let main = self.registry.main_window_id == Some(owner);
        let attached = self.interaction.palette_attached_window;
        let marker = self.render_marker(owner);
        let palette = if main {
            attached.is_none()
        } else {
            // When: main is false, only the child named by attached may draw the shared palette.
            attached == Some(owner)
        }
        .then_some(&mut self.interaction.command_palette);
        // The synchronous bridge revalidates the frame and never pumps window events.
        let window = self.registry.windows.get_mut(&owner).expect("admitted display owner");
        let renderer = window.renderer.as_mut().expect("admitted display renderer");
        let active = &frame.entries[frame.active_pos];
        if main {
            if let Some(smoke) = self.services.runtime_smoke.as_mut() {
                // The producer counted history too; an echo of the input command is not the marker.
                if smoke.is_waiting_for_marker()
                    && frame.entries.iter().any(|entry| {
                        entry
                            .view
                            .payload
                            .recovery_mark(entry.id, smoke.marker())
                            .is_some_and(|mark| mark.marker_rows > 0)
                    })
                {
                    smoke.begin_present_wait(renderer.successful_frame_count());
                }
            }
        }
        let viewport_top_abs = active.view.payload.viewport_top_abs;
        let search = window.tab_states[frame.tab_index].search.as_ref();
        let cursor_visible = source.cursor_visible;
        let search_return = source.search_return;
        let drawn = window.tabs.laid_out_widths();
        let fonts = renderer.begin_frame_fonts();
        renderer.measure_tab_widths(
            &fonts,
            &mut window.tabs,
            process_privileged,
            hold_tab_widths,
            Instant::now(),
        );
        renderer.set_held_tab_close(window.pressed_close);
        renderer.set_render_timing_label(if main { "main" } else { "child" });
        if let Some(marker) = &marker {
            marker.enter();
        }
        let frame_outcome = renderer.render_snapshot_releasing(
            &fonts,
            source,
            &self.theme,
            cursor_visible,
            window.selection.as_ref(),
            window.copy_mode.as_ref(),
            &window.tabs,
            process_privileged,
            search,
            palette,
            Some(&window.ime),
            viewport_top_abs,
            window.notification.as_ref(),
            window.hovered_url.as_ref().map(|hovered| hovered.to_cells()),
            window.link_preview.as_ref(),
        );
        let returned_at = (marker.is_some()
            || matches!(frame_outcome.outcome, PresentOutcome::Presented)
                && search_return.is_some())
        .then(Instant::now);
        // A watched retry closes its render marker, but only a fresh presentation can time an edit.
        if let Some(returned_at) = returned_at {
            if let (PresentOutcome::Presented, Some(slot)) = (&frame_outcome.outcome, search_return)
            {
                slot.set(Some(returned_at));
            }
            if let Some(marker) = marker {
                marker.exit_at(returned_at);
            }
        }
        super::tab_widths::settle_tab_widths(&mut window.tabs, drawn, &frame_outcome.outcome);
        if let Some(recovery) = self.services.gpu_recovery.as_mut() {
            recovery.observe_frame(
                renderer.device_generation(),
                &frame_outcome.outcome,
                Instant::now(),
            );
        }
        frame_outcome
    }
}

#[cfg(test)]
#[path = "frame_projection_tests.rs"]
mod frame_projection_tests;
