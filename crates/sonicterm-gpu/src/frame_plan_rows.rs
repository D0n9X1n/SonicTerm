//! Partial-frame row selection and revision-qualified acknowledgements.

use super::*;

impl PlannedPane {
    /// Iterate resolved viewport slots without retaining copied rows or hidden-history entries.
    pub(crate) fn rows(&self) -> impl ExactSizeIterator<Item = (u16, u64)> + '_ {
        (0..self.row_count).map(|slot| (slot, self.view_top_abs.saturating_add(u64::from(slot))))
    }

    /// Whether the boxes the cursor and the scrollbar follow reach past this pane's rectangle onto
    /// `surface`: the pane is smaller than one cell, has no width at all, or has negative padding.
    /// Damage bounded by the rectangle would then leave their old pixels on screen.
    pub(super) fn outgrows_rect(&self, surface: PixelRect) -> bool {
        /// Room for the rounding of sums that should meet the edge exactly.
        const ROUNDING_PX: f32 = 0.01;
        let (layout, chrome, pane) = (self.layout, self.chrome, self.full_rect);
        // What a box draws outside the surface is never seen.
        let left = layout.x.min(chrome.x).max(surface.x as f32);
        let top = layout.y.min(chrome.y).max(surface.y as f32);
        let right = (layout.x + layout.w).max(chrome.x + chrome.w).min(surface.right() as f32);
        let bottom = (layout.y + layout.h).max(chrome.y + chrome.h).min(surface.bottom() as f32);
        let outside = left < pane.x as f32 - ROUNDING_PX
            || top < pane.y as f32 - ROUNDING_PX
            || right > pane.right() as f32 + ROUNDING_PX
            || bottom > pane.bottom() as f32 + ROUNDING_PX;
        outside && left < right && top < bottom
    }
}

/// The absolute row at the top of a pane's view: its requested top, clamped to the live top.
pub(crate) fn resolved_view_top(viewport_top_abs: Option<u64>, scrollback_len: u64) -> u64 {
    viewport_top_abs.unwrap_or(scrollback_len).min(scrollback_len)
}

/// Map a grid dirty row, a live-buffer index, to the viewport slot that draws it.
///
/// Live row `live_row` is absolute row `scrollback_len + live_row`; a view whose top is
/// `view_top_abs` draws it at slot `scrollback_len + live_row - view_top_abs` when that is
/// below `rows`, and draws it nowhere otherwise. The view top is clamped to the live top, as
/// [`FramePlan::build`] clamps it, so an unscrolled view maps every live row to itself.
pub(crate) fn live_row_to_slot(
    scrollback_len: u64,
    view_top_abs: u64,
    rows: u16,
    live_row: usize,
) -> Option<u16> {
    let view_top_abs = view_top_abs.min(scrollback_len);
    let row_abs = scrollback_len.checked_add(u64::try_from(live_row).ok()?)?;
    let slot = row_abs.checked_sub(view_top_abs)?;
    u16::try_from(slot).ok().filter(|slot| *slot < rows)
}

impl FramePlan {
    /// Widen a presenting plan's damage by the cursor recolors: whenever the record assembly
    /// produced (`current`) differs from the last presented one (`previous`), both bounds are
    /// damaged, so a replaced, removed or new recolored glyph is repainted; with the cursor or
    /// focus class set, the current bounds are damaged even when the record is unchanged.
    /// `Unbounded` damages the active pane. A partial plan's widened damage can reach a row it did
    /// not emit; [`Self::partial_reaches_unemitted_ink`] reports that, and assembly falls back.
    pub(crate) fn widen_for_recolor(&mut self, previous: RecolorRecord, current: RecolorRecord) {
        if self.mode == RenderMode::Noop {
            // When: `mode` is Noop, the plan presents nothing and no damage is read.
            return;
        }
        let changed = previous != current;
        let class = self.change.cursor || self.change.focus;
        let records =
            [changed.then_some(previous.bounds), (changed || class).then_some(current.bounds)];
        let active_clip = self.panes.get(self.active_index).and_then(|pane| pane.full_clip);
        for bounds in records.into_iter().flatten() {
            let Some(rect) = resolve_recolor(bounds, active_clip, self.surface) else {
                // When: the bounds are empty, nothing was recolored on that side.
                continue;
            };
            self.add_damage(rect);
        }
    }
}

impl FramePlan {
    /// Widen a full plan's damage by the tab-title ink the last presented frame and this frame
    /// drew. A title glyph can reach above the padded tab band, so whenever the tab-band or
    /// focus class is set, or the ink changed, both sides' ink is repainted. `Unbounded` ink
    /// damages the whole surface. As with the recolor, a partial plan checks the widened damage
    /// against the rows it did not emit.
    pub(crate) fn widen_for_tab_ink(&mut self, previous: RecolorBounds, current: RecolorBounds) {
        if self.mode == RenderMode::Noop {
            // When: `mode` is Noop, the plan presents nothing and no damage is read.
            return;
        }
        if previous == current && !self.change.tab_band && !self.change.focus {
            // When: the ink is unchanged and no tab-band or focus class is set, it is on screen.
            return;
        }
        for bounds in [previous, current] {
            if let Some(rect) = resolve_recolor(bounds, Some(self.surface), self.surface) {
                self.add_damage(rect);
            }
        }
    }
}

impl FramePlan {
    /// Union `rect`, clipped to the surface, into the damage and record it as a part.
    pub(super) fn add_damage(&mut self, rect: PixelRect) {
        if let Some(clipped) = rect.intersect(self.surface) {
            self.damage = if self.damage.is_empty() {
                clipped
            } else {
                // When: damage is non-empty, the single rectangle grows to the union.
                self.damage.union(clipped)
            };
            self.damage_parts.push(clipped);
        }
    }
}

impl FramePlan {
    /// Match the drawn pane without building its row mask. An empty mask still needs a receipt.
    pub(crate) fn receipt_pane(
        &self,
        index: usize,
        id: u64,
        revision: u64,
    ) -> Option<&PlannedPane> {
        self.panes.get(index).filter(|pane| {
            self.mode != RenderMode::Noop
                && pane.full_clip.is_some()
                && pane.id == id
                && pane.expected_revision == revision
        })
    }

    /// A live `Full` plan draws every row, as any plan does for a scrolled pane; pinned and `Partial` plans acknowledge only dirty live
    /// rows whose slots they emitted. History slots cannot clear dirt below the viewport.
    pub(crate) fn acknowledged_rows(
        &self,
        index: usize,
        id: u64,
        revision: u64,
    ) -> Option<sonicterm_render_model::AckRows> {
        let pane = self.receipt_pane(index, id, revision)?;
        match self.mode {
            RenderMode::Noop => None,
            RenderMode::Full if pane.view_top_abs == pane.scrollback_len => {
                Some(sonicterm_render_model::AckRows::All)
            }
            RenderMode::Partial if pane.scrolled => Some(sonicterm_render_model::AckRows::All),
            RenderMode::Full | RenderMode::Partial => Some(sonicterm_render_model::AckRows::Rows(
                pane.dirty_live_rows
                    .iter()
                    .copied()
                    .filter(|&row| {
                        live_row_slot(
                            pane.is_alt,
                            pane.scrollback_len,
                            pane.view_top_abs,
                            pane.row_count,
                            row,
                        )
                        .is_some_and(|slot| {
                            pane.emit_rows.get(usize::from(slot)).copied().unwrap_or(false)
                        })
                    })
                    .collect(),
            )),
        }
    }
}

impl FramePlan {
    /// Fixtures that reuse a borrowed plan need an owned list of its drawn panes.
    #[cfg(test)]
    pub(crate) fn drawn_row_counts(&self) -> Vec<(u64, u16)> {
        self.panes
            .iter()
            .filter(|pane| pane.full_clip.is_some())
            .map(|pane| (pane.id, pane.row_count))
            .collect()
    }
}

impl FramePlan {
    /// Turn a plan into the whole repaint assembly falls back to: every row emitted, every pane
    /// acknowledged whole and the whole surface damaged. The forced pass gathers no ink records, so
    /// its composed damage could miss what a changed row drew before; with every row assembled,
    /// repainting everything needs no such bound. The reassembled frame counts as one full frame,
    /// and the fallback itself is counted where assembly consumes it.
    pub(crate) fn force_full(&mut self) {
        if self.mode == RenderMode::Noop {
            // When: `mode` is Noop, no row is presented and no damage is read.
            return;
        }
        self.damage = self.surface;
        self.damage_parts.clear();
        self.damage_parts.push(self.surface);
        if self.mode == RenderMode::Full {
            // When: `mode` is already Full, every row is emitted and the frame is counted.
            return;
        }
        self.mode = RenderMode::Full;
        for pane in &mut self.panes {
            // Partial masks are owned, so widening never copies a shared uniform mask.
            pane.emit_rows.to_mut().fill(true);
        }
        crate::frame_stats::note_full_frame(true);
    }
}

impl FramePlan {
    /// Whether a partial plan's final damage, after the recolor and tab-ink widening, reaches the
    /// committed ink of a row it did not emit. The scissor would then reset pixels that row drew
    /// without redrawing them, so assembly must fall back to `Full`. A missing record counts as
    /// reaching, conservatively.
    pub(crate) fn partial_reaches_unemitted_ink(&self) -> bool {
        if self.mode != RenderMode::Partial {
            // When: `mode` is not Partial, every drawn row was emitted.
            return false;
        }
        self.reaches_unemitted_ink(self.damage)
    }

    /// Whether `rect` reaches the committed ink of a drawn pane's row this plan does not emit.
    pub(super) fn reaches_unemitted_ink(&self, rect: PixelRect) -> bool {
        self.panes.iter().filter(|pane| pane.full_clip.is_some()).any(|pane| {
            pane.emit_rows.iter().enumerate().any(|(slot, emitted)| {
                !*emitted
                    && pane
                        .row_ink
                        .get(slot)
                        .copied()
                        .flatten()
                        .is_none_or(|record| meets(record, rect))
            })
        })
    }
}

/// The viewport slot that draws live row `live_row`: on the alternate screen, which keeps no
/// scrollback, the row itself; otherwise through [`live_row_to_slot`]. `None` when no slot does.
pub(crate) fn live_row_slot(
    is_alt: bool,
    scrollback_len: u64,
    view_top_abs: u64,
    rows: u16,
    live_row: usize,
) -> Option<u16> {
    if is_alt {
        u16::try_from(live_row).ok().filter(|slot| *slot < rows)
    } else {
        // When: `is_alt` is false, a primary view may be scrolled back, so the live row maps through its view top.
        live_row_to_slot(scrollback_len, view_top_abs, rows, live_row)
    }
}

/// Whether two rectangles share a positive pixel area.
pub(super) fn meets(left: PixelRect, right: PixelRect) -> bool {
    left.intersect(right).is_some()
}

/// Whether every row of `pane` a partial frame could leave unemitted has a valid record. Dirty
/// slots are always emitted, and a pane with no pixels on the surface draws no row.
pub(super) fn records_complete(pane: &PlannedPane) -> bool {
    if pane.full_clip.is_none() || pane.scrolled {
        // When: full_clip is absent or the pane scrolled, no row of it is drawn or left unemitted.
        return true;
    }
    let mut missing = (0..pane.row_count)
        .filter(|&slot| pane.row_ink.get(usize::from(slot)).is_none_or(Option::is_none))
        .peekable();
    if missing.peek().is_none() {
        // When: missing is empty, valid ink proves every row without reading dirty slots.
        return true;
    }
    // Grid dirt maps in ascending order, but caller-supplied metadata need not. Preserve
    // its order and duplicates for the emission and acknowledgement passes.
    let ordered = pane.dirty_slots.is_sorted_by(|left, right| {
        #[cfg(test)]
        records_tests::count(1);
        left <= right
    });
    if !ordered {
        // When: ordered is false, an earlier entry may still cover a later missing slot.
        return missing.all(|slot| {
            #[cfg(test)]
            records_tests::count_lookup(&pane.dirty_slots, slot);
            pane.dirty_slots.contains(&slot)
        });
    }
    // Missing slots strictly increase, so each match and every smaller candidate are spent.
    let mut dirty = pane.dirty_slots.iter().copied();
    missing.all(|slot| {
        dirty.find(|&candidate| {
            #[cfg(test)]
            records_tests::count(1);
            candidate >= slot
        }) == Some(slot)
    })
}

/// The rows a partial plan assembles for `pane`: every dirty slot, every slot whose padded strip
/// meets `damage`, and every slot whose valid record meets `damage` or a `reach` rectangle (the
/// drawn cursor cell, the last frame's recolor bounds and the line composed text is drawn on). A record is not clipped to its pane, so
/// a neighbour's overhanging glyph is assembled. A pane off the surface assembles nothing.
pub(super) fn partial_emit_rows(
    pane: &PlannedPane,
    damage: PixelRect,
    reach: [Option<PixelRect>; 3],
    geometry: DamageGeometry,
    mut emit: Vec<bool>,
) -> Vec<bool> {
    emit.clear();
    emit.resize(usize::from(pane.row_count), false);
    if pane.full_clip.is_none() {
        // When: `full_clip` is None, neither row loop draws this pane, so `emit` stays empty of rows.
        return emit;
    }
    if pane.scrolled {
        // When: the pane `scrolled`, its whole area is damaged and every slot shows another row.
        emit.fill(true);
        return emit;
    }
    for slot in &pane.dirty_slots {
        if let Some(row) = emit.get_mut(usize::from(*slot)) {
            *row = true;
        }
    }
    for slot in 0..pane.row_count {
        let index = usize::from(slot);
        if emit[index] {
            // When: `emit[index]` is set, the dirty slot is assembled whatever its record says.
            continue;
        }
        // The row's own strip, on either screen: an alternate-screen pane with dirt is damaged
        // whole, so every strip meets it, and cursor-only damage emits only the rows it reaches.
        let strip_meets = row_strip(pane, slot, geometry).is_some_and(|strip| meets(strip, damage));
        let record_meets = pane.row_ink.get(index).copied().flatten().is_some_and(|record| {
            meets(record, damage) || reach.iter().flatten().any(|target| meets(record, *target))
        });
        emit[index] = strip_meets || record_meets;
    }
    emit
}

#[cfg(test)]
#[path = "frame_plan_rows_records_tests.rs"]
mod records_tests;

#[cfg(test)]
#[path = "frame_plan_rows_tests.rs"]
mod frame_plan_rows_tests;
