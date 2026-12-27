//! Rename, confirmation, color, status and font-family palette modes.

use super::*;

impl CommandPalette {
    /// Switch to tab-rename mode, seeding the field with the current title.
    pub fn start_rename_tab(&mut self, title_body: impl Into<String>) {
        self.session = self.session.wrapping_add(1);
        self.open = true;
        self.mode = CommandPaletteMode::RenameTab;
        self.query = title_body.into();
        self.selection = TextSelection::collapsed(self.query.len());
        self.items.clear();
        self.selected = 0;
        self.scroll_offset = 0;
    }

    /// Open the window-name editor with only the existing custom-name portion.
    pub fn start_rename_window(&mut self, name: impl Into<String>) {
        self.start_rename_tab(name);
        self.mode = CommandPaletteMode::RenameWindow;
        self.window_name_error = None;
    }

    /// Replace the selection with a whole text event atomically.
    ///
    /// The complete replacement candidate is validated before commit; a
    /// rejection preserves the query, caret, and anchor and records the error.
    pub fn input_window_name(&mut self, text: &str) {
        if text.is_empty() {
            // When: text is empty, a swallowed command chord must not clear rejected-input feedback.
            return;
        }
        let mut candidate = self.query.clone();
        let mut selection = self.selection;
        selection.replace(&mut candidate, text);
        match validate_window_name(&candidate) {
            Ok(_) => {
                self.query = candidate;
                self.selection = selection;
                self.window_name_error = None;
            }
            Err(error) => self.window_name_error = Some(error),
        }
    }

    /// Current rejection feedback, retained until a successful text edit or cancellation.
    pub fn window_name_error(&self) -> Option<WindowNameError> {
        self.window_name_error
    }

    /// Validate the editor's complete value without dismissing its existing rejection feedback.
    pub fn window_name_submission(&mut self) -> Option<String> {
        if self.window_name_error.is_some() {
            // When: window_name_error records rejected input, require correction before saving the remaining query.
            return None;
        }
        match validate_window_name(&self.query) {
            Ok(name) => Some(name.to_string()),
            Err(error) => {
                self.window_name_error = Some(error);
                None
            }
        }
    }

    /// Switch to tab-colour mode, listing `choices` for the named tab.
    pub fn start_tab_color_picker(
        &mut self,
        tab_title: impl Into<String>,
        choices: Vec<TabColorChoice>,
    ) {
        self.session = self.session.wrapping_add(1);
        self.open = true;
        self.mode = CommandPaletteMode::TabColor;
        self.query.clear();
        self.selection = TextSelection::default();
        self.items = (0..choices.len()).collect();
        self.selected = 0;
        self.scroll_offset = 0;
        self.tab_color_title = tab_title.into();
        self.tab_color_choices = choices;
    }

    /// Title of the tab the colour picker is editing.
    pub fn tab_color_title(&self) -> &str {
        &self.tab_color_title
    }

    /// Colour choices offered in tab-colour mode, in display order.
    pub fn tab_color_choices(&self) -> &[TabColorChoice] {
        &self.tab_color_choices
    }

    /// Highlighted colour choice, if the selection still indexes the list.
    pub fn selected_tab_color(&self) -> Option<&TabColorChoice> {
        self.tab_color_choices.get(self.selected)
    }

    /// Open a confirmation page: `apply` and `cancel` rows, then each affected item.
    ///
    /// Cancel is highlighted first, so Enter right after opening changes nothing.
    pub fn start_confirm(
        &mut self,
        title: impl Into<String>,
        apply: impl Into<String>,
        cancel: impl Into<String>,
        items: Vec<String>,
    ) {
        self.start_confirm_with_choices(title, apply, cancel, Vec::new(), items);
    }

    /// Open a confirmation page whose `choices` follow Cancel as extra selectable answers, before
    /// the items; Cancel is still highlighted first.
    pub fn start_confirm_with_choices(
        &mut self,
        title: impl Into<String>,
        apply: impl Into<String>,
        cancel: impl Into<String>,
        choices: Vec<String>,
        items: Vec<String>,
    ) {
        self.session = self.session.wrapping_add(1);
        self.open = true;
        self.mode = CommandPaletteMode::Confirm;
        self.tabs_only = false;
        self.window_name_error = None;
        self.query.clear();
        self.selection = TextSelection::default();
        self.confirm_title = title.into();
        self.confirm_rows =
            vec![ConfirmRow::Apply(apply.into()), ConfirmRow::Cancel(cancel.into())];
        self.confirm_rows.extend(choices.into_iter().map(ConfirmRow::Choice));
        self.confirm_rows.extend(items.into_iter().map(ConfirmRow::Item));
        self.items = (0..self.confirm_rows.len()).collect();
        self.selected = CONFIRM_CANCEL_ROW;
        self.scroll_offset = 0;
        self.ensure_selected_in_view();
    }

    /// Title of the confirmation page.
    pub fn confirm_title(&self) -> &str {
        &self.confirm_title
    }

    /// Rows of the confirmation page in display order; empty in any other mode.
    pub fn confirm_rows(&self) -> &[ConfirmRow] {
        if self.mode != CommandPaletteMode::Confirm {
            // When: `mode` is not Confirm, stale rows from a closed page must not be shown.
            return &[];
        }
        &self.confirm_rows
    }

    /// Open the status line checklist with `rows`, highlighting `highlighted`'s row or else the
    /// first selectable one. `title` is the query placeholder and `footer` the key help.
    pub fn start_status_segments(
        &mut self,
        title: impl Into<String>,
        footer: impl Into<String>,
        rows: Vec<StatusSegmentRow>,
        highlighted: Option<sonicterm_cfg::status_line::StatusSegmentId>,
    ) {
        self.session = self.session.wrapping_add(1);
        self.open = true;
        self.mode = CommandPaletteMode::StatusSegments;
        self.tabs_only = false;
        self.window_name_error = None;
        self.query.clear();
        self.selection = TextSelection::default();
        self.status_title = title.into();
        self.status_footer = footer.into();
        self.status_rows = rows;
        self.scroll_offset = 0;
        self.filter_status_rows();
        let wanted = highlighted.map(StatusSegmentRowKind::Segment);
        self.selected = wanted
            .and_then(|kind| {
                self.items.iter().position(|&index| self.status_rows[index].kind == kind)
            })
            .unwrap_or_else(|| self.first_selectable_status_row());
        self.ensure_selected_in_view();
    }

    /// Replace the checklist rows after a change, keeping the query and the highlighted row.
    pub fn update_status_segments(&mut self, rows: Vec<StatusSegmentRow>) {
        if self.mode != CommandPaletteMode::StatusSegments {
            // When: mode is not StatusSegments, the checklist closed; there is nothing to refresh.
            return;
        }
        let kept = self.selected_status_row();
        let scroll = self.scroll_offset;
        self.status_rows = rows;
        self.filter_status_rows();
        self.selected = kept
            .and_then(|kind| {
                self.items.iter().position(|&index| self.status_rows[index].kind == kind)
            })
            .unwrap_or_else(|| self.first_selectable_status_row());
        self.scroll_offset = scroll;
        self.ensure_selected_in_view();
    }

    /// The checklist rows the query keeps, in display order; empty in any other mode.
    pub fn status_segment_rows(&self) -> Vec<&StatusSegmentRow> {
        if self.mode != CommandPaletteMode::StatusSegments {
            // When: mode is not StatusSegments, stale rows from a closed checklist must not show.
            return Vec::new();
        }
        self.items.iter().filter_map(|&index| self.status_rows.get(index)).collect()
    }

    /// What the highlighted checklist row does, if the checklist is open and a row is highlighted.
    pub fn selected_status_row(&self) -> Option<StatusSegmentRowKind> {
        if self.mode != CommandPaletteMode::StatusSegments {
            // When: mode is not StatusSegments, no checklist row is highlighted.
            return None;
        }
        let index = *self.items.get(self.selected)?;
        self.status_rows.get(index).filter(|row| row.selectable()).map(|row| row.kind)
    }

    /// Highlight checklist row `index` of the filtered view; a heading is never highlighted.
    pub fn select_status_row(&mut self, index: usize) -> bool {
        let selectable = self.mode == CommandPaletteMode::StatusSegments
            && self
                .items
                .get(index)
                .and_then(|&row| self.status_rows.get(row))
                .is_some_and(StatusSegmentRow::selectable);
        if selectable {
            self.selected = index;
            self.ensure_selected_in_view();
        }
        selectable
    }

    /// The checklist's query placeholder.
    pub fn status_title(&self) -> &str {
        &self.status_title
    }

    /// The checklist's key help.
    pub fn status_footer(&self) -> &str {
        &self.status_footer
    }

    /// Open a `kind` picker with `rows`, highlighting `current`'s row or else the first.
    /// `title` is the query placeholder and `footer` the key help. A font family matches without
    /// ASCII case, as font lookup does; a theme name matches exactly, since two theme files may
    /// differ only in case on a case-sensitive file system.
    pub fn start_picker(
        &mut self,
        kind: PickerKind,
        title: impl Into<String>,
        footer: impl Into<String>,
        rows: Vec<PickerRow>,
        current: &str,
    ) {
        self.session = self.session.wrapping_add(1);
        self.open = true;
        self.mode = CommandPaletteMode::Picker;
        self.tabs_only = false;
        self.window_name_error = None;
        self.query.clear();
        self.selection = TextSelection::default();
        self.picker_kind = kind;
        self.picker_title = title.into();
        self.picker_footer = footer.into();
        self.picker_items = rows;
        self.scroll_offset = 0;
        self.filter_picker_rows();
        self.selected = self
            .items
            .iter()
            .position(|&index| {
                let value = &self.picker_items[index].value;
                match kind {
                    PickerKind::FontFamily => value.eq_ignore_ascii_case(current),
                    PickerKind::Theme => value == current,
                }
            })
            .unwrap_or(0);
        self.ensure_selected_in_view();
    }

    /// The open picker's kind, or `None` when the palette shows no picker.
    pub fn picker_kind(&self) -> Option<PickerKind> {
        (self.mode == CommandPaletteMode::Picker).then_some(self.picker_kind)
    }

    /// The picker rows the query keeps, in display order; empty in any other mode.
    pub fn picker_rows(&self) -> Vec<&PickerRow> {
        if self.mode != CommandPaletteMode::Picker {
            // When: mode is not Picker, stale rows from a closed picker must not show.
            return Vec::new();
        }
        self.items.iter().filter_map(|&index| self.picker_items.get(index)).collect()
    }

    /// The highlighted picker value, if a picker is open and a row is highlighted.
    pub fn selected_picker_value(&self) -> Option<&str> {
        if self.mode != CommandPaletteMode::Picker {
            // When: mode is not Picker, no picker row is highlighted.
            return None;
        }
        let index = *self.items.get(self.selected)?;
        self.picker_items.get(index).map(|row| row.value.as_str())
    }

    /// Replace an open `kind` picker's title and rows in place, keeping the typed filter and, when
    /// it is still listed, the highlighted value; does nothing once that picker has closed.
    pub fn update_picker(
        &mut self,
        kind: PickerKind,
        title: impl Into<String>,
        rows: Vec<PickerRow>,
    ) {
        if self.picker_kind() != Some(kind) {
            // When: no `kind` picker is open, a late refresh must not replace another page's rows.
            return;
        }
        let kept = self.selected_picker_value().map(str::to_owned);
        self.picker_title = title.into();
        self.picker_items = rows;
        self.filter_picker_rows();
        self.selected = kept
            .and_then(|value| {
                self.items.iter().position(|&index| self.picker_items[index].value == value)
            })
            .unwrap_or(0);
        self.ensure_selected_in_view();
    }

    /// Highlight picker row `index` of the filtered view.
    pub fn select_picker_row(&mut self, index: usize) -> bool {
        let selectable = self.mode == CommandPaletteMode::Picker && index < self.items.len();
        if selectable {
            self.selected = index;
            self.ensure_selected_in_view();
        }
        selectable
    }

    /// The picker's query placeholder.
    pub fn picker_title(&self) -> &str {
        &self.picker_title
    }

    /// The picker's key help.
    pub fn picker_footer(&self) -> &str {
        &self.picker_footer
    }

    /// Keep every picker row for an empty query, else the rows whose value or note contains it,
    /// without case; a theme's note holds its tone, so `light` and `dark` filter by it.
    pub(super) fn filter_picker_rows(&mut self) {
        let query = self.query.trim().to_lowercase();
        self.items = (0..self.picker_items.len())
            .filter(|&index| {
                let row = &self.picker_items[index];
                query.is_empty()
                    || row.value.to_lowercase().contains(&query)
                    || row.note.to_lowercase().contains(&query)
            })
            .collect();
    }

    /// Keep every checklist row for an empty query, else the segment rows it matches.
    pub(super) fn filter_status_rows(&mut self) {
        let query = self.query.trim().to_lowercase();
        self.items = (0..self.status_rows.len())
            .filter(|&index| query.is_empty() || self.status_rows[index].matches(&query))
            .collect();
    }

    /// The filtered index of the first selectable checklist row, or 0 when none is left.
    pub(super) fn first_selectable_status_row(&self) -> usize {
        self.items.iter().position(|&index| self.status_rows[index].selectable()).unwrap_or(0)
    }

    /// Step the checklist highlight one selectable row forward or back, wrapping at both ends.
    pub(super) fn step_status_selection(&mut self, forward: bool) {
        let count = self.items.len();
        for step in 1..=count {
            let candidate = if forward {
                (self.selected + step) % count
            } else {
                // When: forward is false, step back without underflowing past the first row.
                (self.selected + count - step % count) % count
            };
            if self.row_selectable(candidate) {
                // When: the candidate row is selectable, it becomes the highlight and the search stops.
                self.selected = candidate;
                break;
            }
        }
        self.ensure_selected_in_view();
    }

    /// Refilter after the query changed: commands, or the checklist's segment rows.
    pub(super) fn refilter_typed(&mut self) {
        match self.mode {
            CommandPaletteMode::Commands => self.refilter(),
            CommandPaletteMode::StatusSegments => {
                self.filter_status_rows();
                self.selected = self.first_selectable_status_row();
            }
            CommandPaletteMode::Picker => {
                self.filter_picker_rows();
                self.selected = 0;
            }
            CommandPaletteMode::Agents => {
                self.filter_agent_rows();
                self.selected = self.first_selectable_row();
            }
            _ => {
                // When: mode edits a name or shows a fixed list, typing filters nothing.
            }
        }
    }

    /// Alternate between Apply and Cancel; with two choices, up and down are the same step.
    pub(super) fn step_confirm_selection(&mut self, down: bool) {
        // Apply, Cancel and the choices lead the page; the items after them are never selected.
        let actions = self
            .confirm_rows
            .iter()
            .take_while(|row| !matches!(row, ConfirmRow::Item(_)))
            .count()
            .max(1);
        let current = self.selected.min(actions - 1);
        self.selected = if down {
            (current + 1) % actions
        } else {
            // When: down is false, the highlight steps back, wrapping to the last action row.
            (current + actions - 1) % actions
        };
        self.ensure_selected_in_view();
    }

    /// Whether the open page has rows the highlight skips (checklist headings, Agents info rows)
    /// and at least one row, so Up and Down step through [`Self::row_selectable`] rows.
    pub(super) fn has_unselectable_rows(&self) -> bool {
        matches!(self.mode, CommandPaletteMode::StatusSegments | CommandPaletteMode::Agents)
            && !self.items.is_empty()
    }

    /// Highlight the confirmation page's row at `index`, as a click does; `false` and no change
    /// for an item row, a row past the page, or when no confirmation page is open.
    pub fn select_confirm_row(&mut self, index: usize) -> bool {
        let selectable = self.mode == CommandPaletteMode::Confirm
            && matches!(
                self.confirm_rows.get(index),
                Some(ConfirmRow::Apply(_) | ConfirmRow::Cancel(_) | ConfirmRow::Choice(_))
            );
        if selectable {
            self.selected = index;
        }
        selectable
    }

    /// Whether the highlighted row of an open confirmation page is Apply.
    pub fn confirm_applies(&self) -> bool {
        self.mode == CommandPaletteMode::Confirm
            && matches!(self.confirm_rows.get(self.selected), Some(ConfirmRow::Apply(_)))
    }

    /// The position among the choices of the highlighted choice row; `None` when Apply, Cancel or
    /// no confirmation page is highlighted.
    pub fn confirm_choice(&self) -> Option<usize> {
        if self.mode != CommandPaletteMode::Confirm {
            // When: `mode` is not Confirm, no page answers.
            return None;
        }
        let first_choice =
            self.confirm_rows.iter().position(|row| matches!(row, ConfirmRow::Choice(_)))?;
        matches!(self.confirm_rows.get(self.selected), Some(ConfirmRow::Choice(_)))
            .then(|| self.selected - first_choice)
    }
}

#[cfg(test)]
#[path = "command_palette_modes_tests.rs"]
mod command_palette_modes_tests;
