use super::*;
use crate::history::{History, RowCost};

impl Grid {
    /// Bytes retained by cell storage across primary and alternate screens.
    ///
    /// Counts reserved capacity rather than live length, because capacity is
    /// what the allocator is holding. The same figure drives
    /// [`Self::enforce_retained_capacity_budget`], so what the grid enforces
    /// and what it can shrink cannot drift apart.
    ///
    /// This is *not* the whole of what the grid retains — it excludes
    /// per-cell boxes and shared line headers. See
    /// [`Self::retained_amount`] for the total a governor is charged.
    fn retained_cell_bytes(&self) -> usize {
        self.screens_cost().capacity
    }

    /// The summed [`RowCost`] of this screen's rows and any saved primary's. History is read from
    /// its running totals in O(1); only the visible rows, which are bounded, are walked.
    fn screens_cost(&self) -> RowCost {
        let saved =
            self.alt_screen.as_ref().map_or(RowCost::default(), |primary| primary.screen_cost());
        let own = self.screen_cost();
        own.add(saved)
    }

    /// The summed [`RowCost`] of this screen's visible rows and history, not any saved primary's.
    fn screen_cost(&self) -> RowCost {
        self.debug_check_history_totals();
        let history = self.scrollback.totals();
        let visible = self.visible_cost();
        visible.add(history)
    }

    /// The summed [`RowCost`] of the visible rows, walked: they are at most one screen.
    fn visible_cost(&self) -> RowCost {
        self.visible.iter().map(RowCost::of).fold(RowCost::default(), RowCost::add)
    }

    /// In debug builds, every 64th read recomputes history's totals from its rows and asserts they
    /// match, so a mutation that bypassed them fails a debug run. Release builds read the totals.
    // Ordering: HISTORY_CHECKS Relaxed; the counter only spaces the checks out.
    fn debug_check_history_totals(&self) {
        #[cfg(debug_assertions)]
        {
            let checks = HISTORY_CHECKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            // Only every 64th read pays for the walk.
            debug_assert!(
                !checks.is_multiple_of(64) || self.scrollback.totals_match_rows(),
                "history totals drifted from its rows"
            );
        }
    }

    /// Bytes held by the row containers themselves, rather than by cells.
    ///
    /// A `VecDeque<RowSlot>` reserves space for each slot independently
    /// of the cell storage each header points at. `dirty_rows` reserves one flag
    /// per visible row, and `row_content_seq` one `u64` change stamp. None is
    /// counted by cell accounting, and nothing else in the process counts them.
    ///
    /// The saved primary behind an alternate screen is a whole `Box<Grid>`: its
    /// deque spines, its own dirty bitset, its prompt ring, and the `Grid`
    /// struct itself. Counting only its rows leaves the rest uncounted, which
    /// measured as a 232-byte shortfall while an alternate screen was active —
    /// fixed rather than proportional, and counted for the same reason the rest
    /// is.
    ///
    /// Measured at 33 KiB against 4.9 MiB of cells on a 200x50 grid with full
    /// scrollback — 0.68%. Counted anyway: "small" was also the answer for the
    /// rare-attribute boxes before they were measured at 1.67x the figure that
    /// was being reported. An unmeasured term is not a small term, it is an
    /// unknown one.
    pub(super) fn container_bytes(&self) -> usize {
        let line = std::mem::size_of::<RowSlot>();
        let prompt = std::mem::size_of::<PromptRegion>();
        let primary = self.visible.capacity().saturating_add(self.scrollback.capacity()) * line;
        let saved = self.alt_screen.as_ref().map_or(0, |screen| {
            let rows =
                screen.visible.capacity().saturating_add(screen.scrollback.capacity()) * line;
            let dirty = screen.dirty_rows.capacity() * std::mem::size_of::<bool>()
                + screen.dirty_stamps.capacity() * std::mem::size_of::<u64>();
            let content_stamps = screen.row_content_seq.capacity() * std::mem::size_of::<u64>();
            let prompts = screen.prompts.capacity() * prompt;
            // The `Box<Grid>` holding it all.
            rows.saturating_add(dirty)
                .saturating_add(content_stamps)
                .saturating_add(prompts)
                .saturating_add(screen.semantic_bytes())
                .saturating_add(screen.row_buffers.capacity_bytes())
                .saturating_add(std::mem::size_of::<Grid>())
        });
        let dirty = self.dirty_rows.capacity() * std::mem::size_of::<bool>()
            + self.dirty_stamps.capacity() * std::mem::size_of::<u64>();
        let content_stamps = self.row_content_seq.capacity() * std::mem::size_of::<u64>();
        primary
            .saturating_add(saved)
            .saturating_add(dirty)
            .saturating_add(content_stamps)
            .saturating_add(self.semantic_bytes())
            .saturating_add(self.row_buffers.capacity_bytes())
    }

    /// Rows retained across primary and alternate screens.
    ///
    /// One row container is the item unit for grid accounting: a cell is far
    /// too fine to reserve against, and the row is what actually gets
    /// allocated, trimmed, and compacted.
    fn retained_rows(&self) -> usize {
        let primary = self.visible.len().saturating_add(self.scrollback.len());
        let saved = self
            .alt_screen
            .as_ref()
            .map_or(0, |screen| screen.visible.len().saturating_add(screen.scrollback.len()));
        primary.saturating_add(saved)
    }

    /// Storage this grid is holding, for governor accounting and telemetry.
    ///
    /// Bytes cover visible, history, saved-primary and alternate cell storage
    /// including reserved row capacity, the heap allocations behind cells'
    /// rare-attribute boxes, and retained prompt regions. Items count retained
    /// row containers. Add [`Grid::view_retention`]'s charge once per grid for the shared
    /// counter block, view vectors and backing allocations no longer owned by either screen.
    ///
    /// Hyperlink *targets* are deliberately excluded: the registry that owns
    /// the URI strings meters and bounds them separately, so counting them
    /// here would charge them twice. The per-cell `Box<FatAttributes>` is not
    /// registry-owned and is counted — it is grid storage that happens to hold
    /// a link id, and it is also what grapheme extras and non-default
    /// underline metadata allocate, neither of which the registry knows about.
    ///
    /// **Deliberately larger than the figure
    /// `Self::enforce_retained_capacity_budget` acts on.** Enforcement can
    /// only shrink what `shrink_capacity_to_fit` reaches, which is row
    /// capacity; a rare-attribute box is freed by clearing the cell, not by
    /// compacting the row. Reporting the enforceable figure instead would make
    /// the governor's charge smaller than the memory actually held, which is
    /// the direction that lets a process past its ceiling. The two numbers
    /// answer different questions and are allowed to differ.
    #[must_use]
    pub fn retained_amount(&self) -> ResourceAmount {
        let rows = self.screens_cost();
        let prompt_bytes = self.prompts.capacity() * std::mem::size_of::<PromptRegion>();
        ResourceAmount {
            bytes: rows
                .capacity
                .saturating_add(rows.shared)
                .saturating_add(prompt_bytes)
                .saturating_add(rows.fat)
                .saturating_add(self.container_bytes()),
            items: self.retained_rows(),
        }
    }

    /// Storage split by the region that holds it.
    ///
    /// [`Self::retained_amount`] returns one figure for the whole grid, which
    /// is what a governor charges but not what an operator can act on: a pane
    /// holding 14 MiB of scrollback and one holding 14 MiB in a saved primary
    /// behind an alternate screen call for different responses, and the total
    /// cannot tell them apart.
    ///
    /// The three parts sum to [`Self::retained_amount`] exactly, so charging
    /// them to separate classes and charging the total are the same charge —
    /// which is the property that lets attribution improve without the
    /// aggregate moving.
    ///
    /// Rare-attribute boxes follow the rows that own them, and live prompt
    /// regions are attributed to `visible`. Container overhead—including the
    /// saved primary's prompt-ring capacity while the alternate screen is
    /// active—is also assigned to `visible` so the three parts sum exactly.
    #[must_use]
    pub fn retained_amount_by_region(&self) -> GridRegionAmounts {
        // Container bytes ride with the visible region rather than being split
        // across the three: the deques are one allocation each, not divisible
        // by which rows they hold, and attributing a shared allocation to the
        // parts that share it would be inventing a split the allocator does
        // not have.
        let visible_rows = self.visible_cost();
        let visible = ResourceAmount {
            bytes: visible_rows.capacity
                + visible_rows.fat
                + visible_rows.shared
                + self.prompts.capacity() * std::mem::size_of::<PromptRegion>()
                + self.container_bytes(),
            items: self.visible.len(),
        };
        self.debug_check_history_totals();
        let history_rows = self.scrollback.totals();
        let history = ResourceAmount {
            bytes: history_rows.capacity + history_rows.fat + history_rows.shared,
            items: self.scrollback.len(),
        };
        let alternate = self.alt_screen.as_ref().map_or_else(ResourceAmount::default, |saved| {
            let rows = saved.screen_cost();
            ResourceAmount {
                bytes: rows.capacity.saturating_add(rows.fat).saturating_add(rows.shared),
                items: saved.visible.len().saturating_add(saved.scrollback.len()),
            }
        });

        GridRegionAmounts { visible, history, alternate }
    }

    fn retained_with_views(&self) -> usize {
        self.retained_amount().bytes.saturating_add(self.views.retained_amount().bytes)
    }

    /// Whether this grid is over `budget_bytes`, now or once its text rows are cells. Which rows are
    /// text depends on how output arrived, and the rows a budget gives up must not.
    fn over_budget(&self, budget_bytes: usize) -> bool {
        let mut saved = 0;
        let mut added = 0;
        for screen in std::iter::once(self).chain(self.alt_screen.as_deref()) {
            saved += screen.row_buffers.capacity_bytes();
            for row in screen.rows_iter() {
                saved += row.approx_capacity_byte_size();
                added += row.settled_capacity_bytes();
            }
        }
        let retained = self.retained_with_views();
        retained.max((retained + added).saturating_sub(saved)) > budget_bytes
    }

    /// Turn the text rows of both screens into cells and release the writer's buffers.
    fn settle_text_rows(&mut self) {
        for row in &mut self.visible {
            if let Some(line) = row.unique() {
                line.settle_text(&mut self.row_buffers);
            }
        }
        self.row_buffers = Default::default();
        if let Some(primary) = self.alt_screen.as_mut() {
            primary.settle_text_rows();
        }
    }

    pub(super) fn enforce_retained_capacity_budget(&mut self) {
        let visible_bytes = self.rows_iter().map(Line::approx_capacity_byte_size).sum::<usize>();
        let visible_budget_bytes = MAX_VISIBLE_GRID_CELLS as usize * std::mem::size_of::<Cell>();
        if visible_bytes > visible_budget_bytes {
            for row in &mut self.visible {
                row.shrink_capacity_to_fit();
            }
        }
        // Compare the figure this grid *reports*, not a subset of it.
        //
        // Enforcement used `retained_cell_bytes()`, which excludes the
        // rare-attribute boxes and row containers that `retained_amount()` —
        // the figure the governor is charged — includes. Two numbers for one
        // grid, and the smaller one held the budget.
        //
        // Measured against a counting allocator with `scrollback` raised, which
        // a user config reaches directly: 35 MiB held against a 24 MiB budget
        // at one column with hyperlinks, 63 MiB at eighty. Reported tracked
        // held exactly, so the reporting was honest and the comparison was not.
        let budget_bytes = MAX_GRID_CELLS as usize * std::mem::size_of::<Cell>();
        if !self.over_budget(budget_bytes) && !self.capacity_excess_is_material() {
            // When: over_budget is false and excess is immaterial, skip compaction.
            return;
        }
        for row in &mut self.visible {
            row.shrink_capacity_to_fit();
        }
        self.scrollback.shrink_rows();
        // Compaction reclaims capacity slack. When the overage is not slack it
        // reclaims nothing, and the check above would fire on every mutation
        // while the grid stayed over budget.
        //
        // Measured at 80 columns with every cell linked: 63 MiB retained, of
        // which cell capacity is 23 MiB — inside the budget — with **0 KiB of
        // reclaimable slack**. The other 40 MiB is rare-attribute boxes and
        // deque spine, neither of which `shrink_capacity_to_fit` can touch.
        //
        // So the budget has to be enforced against the term that can actually
        // shrink: scrollback rows. `bounded_scrollback_rows` bounds them by
        // cell count alone, which understates a linked row by up to 2.7x, so
        // rows are dropped here until what the grid *reports* fits.
        if let Some(primary) = self.alt_screen.as_mut() {
            for row in &mut primary.visible {
                row.shrink_capacity_to_fit();
            }
            primary.scrollback.shrink_rows();
        }
        self.trim_scrollback_to_reported_budget(budget_bytes);
    }

    /// Drop the oldest scrollback until the reported figure fits the budget.
    ///
    /// The last resort in [`Self::enforce_retained_capacity_budget`], and the
    /// only remedy that works when the overage is not capacity slack.
    ///
    /// Scrollback is the right term to cut: the visible screen is what the user
    /// is looking at, the saved primary belongs to a program that will exit,
    /// and history is the one part that is both large and already understood to
    /// be finite. `bounded_scrollback_rows` already bounds it — by cell count,
    /// which understates a row carrying rare-attribute boxes by up to 2.7x.
    ///
    /// Packs every cold row first. A flood leaves packing behind, so without this the rows that fit
    /// would depend on how the output was split into batches.
    ///
    /// Drops in blocks rather than one row at a time. Each check reads
    /// history's running totals and walks only the visible rows, so a block
    /// costs the rows it drops.
    pub(super) fn trim_scrollback_to_reported_budget(&mut self, budget_bytes: usize) {
        if self.primary_screen().scrollback.is_empty() || !self.over_budget(budget_bytes) {
            // When: primary_screen has no scrollback or over_budget is false, no eviction is needed.
            return;
        }
        self.settle_text_rows();
        self.primary_history_mut().pack_skipped();
        while self.retained_with_views() > budget_bytes && self.primary_history_mut().compact_cold()
        {
        }
        const TRIM_BLOCK_ROWS: usize = 64;
        while !self.primary_screen().scrollback.is_empty()
            && self.retained_with_views() > budget_bytes
        {
            let removed = TRIM_BLOCK_ROWS.min(self.primary_screen().scrollback.len());
            if let Some(primary) = self.alt_screen.as_mut() {
                // Fold the saved primary's evictions into the active clock exactly once.
                drop(primary.drain_scrollback_prefix(removed));
                self.scrollback_evicted = self
                    .scrollback_evicted
                    .saturating_add(std::mem::take(&mut primary.scrollback_evicted));
            } else {
                // When: alt_screen is absent, draining the active primary already advances its clock.
                drop(self.drain_scrollback_prefix(removed));
            }
            self.budget_trimmed_rows = self.budget_trimmed_rows.saturating_add(removed as u64);
        }
        compact_scrollback_capacity(self.primary_history_mut());
    }

    /// The primary screen's history, whichever screen is shown.
    fn primary_history_mut(&mut self) -> &mut History {
        self.alt_screen.as_mut().map_or(&mut self.scrollback, |primary| &mut primary.scrollback)
    }

    /// `true` when rows are holding materially more capacity than they use.
    ///
    /// The absolute ceiling above is not reached by ordinary sessions — a grid
    /// at 80×24 with full scrollback sits at roughly 0.4% of it — so on its own
    /// it never releases anything. What it misses is a *relative* excess.
    ///
    /// The mechanism, measured at the primitive: `Line::resize(81)` on an
    /// 80-cell row allocates capacity **160**, `Vec`'s amortized doubling, and
    /// `Line::resize(80)` leaves it at 160. Eighty wasted cells per row. Across
    /// a 1024-row scrollback that is **1.875 MiB retained by a ±1 column window
    /// drag** — about 8% of a pane's entire grid ceiling, from a gesture the
    /// user would not describe as doing anything. Twenty panes make it 37.5 MiB.
    ///
    /// Per row the excess is invisible: eighty spare cells is far below any
    /// sensible per-row threshold, which is why `shrink_vec_if_excessive` does
    /// not catch it. It is material only in aggregate — the same composition
    /// shape as the rest of this work, locally correct decisions summing to a
    /// wrong one.
    ///
    /// Deliberately hysteretic. The criterion is that *adjacent* resizing must
    /// avoid allocation churn, and a user dragging a window edge produces a
    /// continuous stream of ±1 resizes. Shrinking on every one would compact
    /// every row per frame of the drag. Requiring the excess to clear both a
    /// proportion of live bytes and an absolute floor lets a drag settle into
    /// steady state — measured at one change across eight adjacent steps —
    /// while a drag that ends materially smaller still returns its memory.
    fn capacity_excess_is_material(&self) -> bool {
        let live = self.screen_cost().live;
        let reserved = self.retained_cell_bytes();
        let excess = reserved.saturating_sub(live);

        excess >= CAPACITY_EXCESS_FLOOR_BYTES && excess > live / CAPACITY_EXCESS_DIVISOR
    }
}

/// Reads of history's totals in debug builds, so the oracle in `debug_check_history_totals` walks
/// history only on every 64th.
#[cfg(debug_assertions)]
static HISTORY_CHECKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(test)]
#[path = "grid_retention_tests.rs"]
mod grid_retention_tests;
