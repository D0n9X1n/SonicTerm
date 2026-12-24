//! Assemble inline images in the existing painter order, with no device work.

use super::*;

impl GpuRenderer {
    /// Emit this phase into the borrowed frame scratch; the caller owns settlement and retries.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn assemble_inline_images(
        &mut self,
        geometry: AssemblyGeometry<'_>,
        scratch: &mut frame_scratch::FrameScratch,
        retained_inline_media_bytes: usize,
        inline_media_changed: bool,
    ) {
        let AssemblyGeometry {
            pane_views,
            cell_width_px: cell_w,
            cell_height_px: cell_h,
            surface_width_px: sw,
            surface_height_px: sh,
            ..
        } = geometry;
        let frame_scratch::FrameScratch {
            images: image_glyph_instances,
            image_sort,
            placeholder_index,
            ..
        } = scratch;
        // Anchored images first, then each pane's placeholder runs, in pane order. Placeholder runs
        // feed the same atlas promotion, newest-first residency and painter order as anchored images.
        let mut inline_image_placements: Vec<InlineImagePlacement<'_>> = Vec::new();
        for pv in pane_views.iter() {
            let rows = pv
                .planned
                .rows()
                .filter_map(|(slot, abs_row)| Some((slot, pv.grid.row_at_abs(abs_row)?)));
            kitty_placeholders::push_pane_placements(
                &mut inline_image_placements,
                placeholder_index,
                pv.inline_images,
                rows,
                (pv.origin_x, pv.origin_y),
                pv.planned.content_clip,
                (cell_w, cell_h),
                kitty_placeholders::AnchorScroll {
                    lines_scrolled: pv.grid.lines_scrolled(),
                    rows_back: pv.planned.scrollback_len.saturating_sub(pv.planned.view_top_abs),
                },
            );
        }
        let has_renderable_inline_media = inline_image_placements
            .iter()
            .any(|placement| placement.visible_rect(cell_w, cell_h, sw, sh).is_some());
        self.inline_media_absent_since = next_inline_media_absent_since(
            self.inline_media_absent_since,
            has_renderable_inline_media,
            Instant::now(),
        );
        self.demote_image_atlas_if_idle(has_renderable_inline_media);
        let image_atlas_promoted = self.promote_image_atlas_if_needed(
            has_renderable_inline_media,
            retained_inline_media_bytes,
        );
        if image_atlas_promoted {
            // A promoted atlas counts its contents from the start again, so an old record could match it.
            self.image_full_pack = None;
        }
        if inline_media_changed
            && !image_atlas_promoted
            && image_atlas_reset_warranted(&self.image_atlas)
        {
            self.reset_image_atlas();
        }
        // Scrolling changes which images are visible without changing the retained media, so the
        // emission itself reclaims the tiles of images that left the screen.
        let emission = emit_visible_inline_images(
            &mut self.image_atlas,
            &mut *image_glyph_instances,
            image_sort,
            &inline_image_placements,
            (cell_w, cell_h),
            (sw, sh),
            &mut self.image_full_pack,
        );
        if emission.repacked {
            tracing::debug!(
                target: "memory",
                renderer_role = self.render_timing_label,
                window_id = ?self.window.id(),
                atlas = "image",
                resident = self.image_atlas.len(),
                skipped = emission.skipped,
                "image atlas repacked with the visible images"
            );
        }
        report_inline_image_pressure(
            inline_media_changed || emission.newly_refused,
            emission.skipped,
            &self.image_atlas,
        );
    }
}
