use super::*;

impl Grid {
    /// True if the alt screen is currently active (primary is saved).
    pub fn is_alt(&self) -> bool {
        self.alt_screen.is_some()
    }

    /// Switch to the alt screen, saving the current visible and scrollback.
    /// When already active, clears pending autowrap state but preserves the
    /// existing saved primary and alternate contents.
    pub fn enter_alt_screen(&mut self) {
        self.clear_pending_wrap();
        if self.alt_screen.is_some() {
            // When: `self.alt_screen.is_some()`, keep the already-saved primary unchanged.
            return;
        }
        let cols = self.cols;
        let rows = self.rows;
        let saved_visible = std::mem::replace(
            &mut self.visible,
            (0..rows).map(|_| make_row(cols)).collect::<VecDeque<_>>(),
        );
        let saved_scrollback = std::mem::take(&mut self.scrollback);
        let saved_cursor = self.cursor;
        self.cursor = Pos::default();
        let saved = Grid {
            views: self.views.clone(),
            identity: issue_grid_identity(&NEXT_GRID_IDENTITY),
            cols,
            rows,
            visible: saved_visible,
            scrollback: saved_scrollback,
            scrollback_requested_limit: self.scrollback_requested_limit,
            scrollback_limit: self.scrollback_limit,
            cursor: saved_cursor,
            default: self.default.clone(),
            alt_screen: None,
            revision: 0,
            content_seq: self.content_seq,
            screen_epoch: self.screen_epoch,
            size_generation: self.size_generation,
            row_content_seq: std::mem::replace(
                &mut self.row_content_seq,
                vec![self.content_seq; rows as usize].into(),
            ),
            visible_may_wrap: std::mem::take(&mut self.visible_may_wrap),
            scrollback_evicted: 0,
            lines_scrolled: self.lines_scrolled,
            alt_scroll_floor: 0,
            budget_trimmed_rows: 0,
            budget_trimmed_cleared: 0,
            row_storage_allocs: 0,
            row_buffers: std::mem::take(&mut self.row_buffers),
            rows_since_budget_check: 0,
            dirty_rows: vec![true; rows as usize],
            dirty_generation: 0,
            dirty_stamps: vec![0; rows as usize],
            prompts: std::mem::take(&mut self.prompts),
            // The seq counter and pinned run stay on the outer grid; the saved screen holds none.
            prompt_seq_next: 0,
            pinned_run: None,
            semantic: std::mem::take(&mut self.semantic),
            alt_semantic_floor: 0,
            autowrap: self.autowrap,
            // Insert mode and the tab stops stay on the outer grid, for both screens.
            insert_mode: false,
            tab_stops: Default::default(),
            pending_wrap: false,
            wrote_last_column: false,
        };
        self.alt_screen = Some(Box::new(saved));
        // The alternate screen's generations start past every earlier alternate screen's.
        self.semantic.generation = self.alt_semantic_floor.saturating_add(1);
        // The alternate screen counts from past the primary's count and every earlier alternate
        // screen's, so neither screen's images are drawn on the other.
        self.lines_scrolled = self
            .lines_scrolled
            .max(self.alt_scroll_floor)
            .saturating_add(Self::ALT_SCREEN_SCROLL_GAP);
        self.screen_epoch = self.screen_epoch.saturating_add(1);
        self.scrollback_limit = 0;
        self.enforce_alt_memory_budget();
        self.enforce_retained_capacity_budget();
        self.mark_all();
        self.content_changed_all();
        self.bump();
    }

    /// Leave the alt screen, restoring the saved primary screen. When no
    /// primary is saved, clears pending autowrap state and otherwise preserves
    /// the current screen.
    pub fn leave_alt_screen(&mut self) {
        self.clear_pending_wrap();
        let Some(saved) = self.alt_screen.take() else {
            // When: no primary screen is saved, the grid is already on its primary screen.
            return;
        };
        let saved = *saved;
        self.screen_epoch = self.screen_epoch.saturating_add(1);
        self.scrollback_evicted = self.scrollback_evicted.saturating_add(saved.scrollback_evicted);
        self.budget_trimmed_rows =
            self.budget_trimmed_rows.saturating_add(saved.budget_trimmed_rows);
        let content_seq = self.content_seq.max(saved.content_seq);
        self.visible = saved.visible;
        self.row_buffers = saved.row_buffers;
        self.scrollback = saved.scrollback;
        self.prompts = saved.prompts;
        self.alt_semantic_floor = self.semantic.generation;
        self.semantic = saved.semantic;
        // The primary screen's scroll count returns, so its images stay beside its text; the
        // alternate screen's last count is kept so the next one starts past it.
        self.alt_scroll_floor = self.lines_scrolled;
        self.lines_scrolled = saved.lines_scrolled;
        self.row_content_seq = saved.row_content_seq;
        self.visible_may_wrap = saved.visible_may_wrap;
        self.content_seq = content_seq;
        self.scrollback_requested_limit = saved.scrollback_requested_limit;
        self.scrollback_limit =
            bounded_scrollback_rows(self.cols, self.rows, self.scrollback_requested_limit);
        if self.scrollback.len() > self.scrollback_limit {
            let excess = self.scrollback.len() - self.scrollback_limit;
            drop(self.drain_scrollback_prefix(excess));
        }
        compact_scrollback_capacity(&mut self.scrollback);
        self.cursor = saved.cursor;
        // Every resize also resizes the saved screen, so it still has this one's size.
        debug_assert_eq!((saved.cols, saved.rows), (self.cols, self.rows));
        self.enforce_retained_capacity_budget();
        self.mark_all();
        self.content_changed_all();
        self.bump();
    }
}

#[cfg(test)]
#[path = "grid_screens_tests.rs"]
mod grid_screens_tests;

#[cfg(test)]
#[path = "grid_screens_resize_tests.rs"]
mod grid_screens_resize_tests;
