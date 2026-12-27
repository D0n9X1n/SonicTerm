//! Command palette (Cmd+Shift+P). Pure-data state holder.
//!
//! The palette is a fuzzy-searchable list of keymap actions, live tab targets,
//! and palette-only entries such as About. The app's keyboard-event handler
//! routes printable characters, arrow keys, Enter and Esc
//! into this state instead of forwarding them to the active pty when
//! [`CommandPalette::is_open`] returns `true`. On Enter the dispatcher
//! reads [`CommandPalette::current`] and handles that entry.
//!
//! Filtering is a VSCode-style fuzzy match using
//! [`nucleo_matcher`]: each candidate label gets a score, results are
//! sorted descending by score, and ties fall back to the canonical
//! order returned by [`all_actions`]. Empty query lists the recent commands, then groups every
//! command by category with their relative canonical order preserved. Subsequence matching is the
//! underlying ranker, so substring runs score above scattered matches.

use nucleo_matcher::{
    pattern::{CaseMatching, Normalization, Pattern},
    Config, Matcher, Utf32Str,
};
use sonicterm_cfg::keymap::{Action, Direction, Keymap, ScrollAction};

use crate::command_label::{
    descriptor, disabled_reason, keybinding_hint, label, localized_label,
    localized_search_haystack, search_haystack, CommandCategory, CommandContext, DisabledReason,
    ALL_VARIANT_KINDS,
};
use crate::i18n::I18n;
use crate::tabs::{Tab, TabBar, TabId};
use crate::text_edit::{EditOutcome, TextEdit, TextSelection};
use std::hash::{Hash, Hasher};

const NO_SELECTION: usize = usize::MAX;

/// Longest custom window name, in Unicode scalar values after trimming; native titles cap a tab's
/// title to the same length.
pub const MAX_WINDOW_NAME_SCALARS: usize = 128;

/// Rejection reason for a custom native window name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WindowNameError {
    /// Native titles must remain single-line and contain no control characters.
    ControlCharacter,
    /// The trimmed name exceeds 128 Unicode scalar values.
    TooLong,
}

/// Validate raw input before trimming so line breaks cannot silently become a different title.
pub fn validate_window_name(name: &str) -> Result<&str, WindowNameError> {
    if name
        .chars()
        .any(|character| character.is_control() || matches!(character, '\u{2028}' | '\u{2029}'))
    {
        // When: name contains controls or line separators, reject even those removed by trim.
        return Err(WindowNameError::ControlCharacter);
    }
    let name = name.trim();
    if name.chars().count() > MAX_WINDOW_NAME_SCALARS {
        // When: trimmed name exceeds 128 scalars, reject rather than truncate a user's chosen identity.
        return Err(WindowNameError::TooLong);
    }
    Ok(name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandPaletteMode {
    Commands,
    RenameTab,
    RenameWindow,
    TabColor,
    /// A confirmation page: Apply and Cancel rows above the items the change affects.
    Confirm,
    /// The status line checklist: toggles, grouped segment rows and Reset; the query filters it.
    StatusSegments,
    /// A live-preview picker, of the [`PickerKind`] the palette holds: the query filters its rows,
    /// moving the highlight previews a row, Enter keeps it and Escape restores the original.
    Picker,
    /// The connected MCP agents; Enter on a session or Disconnect all opens a confirm page.
    Agents,
}

/// What a [`CommandPaletteMode::Picker`] page lists and applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PickerKind {
    /// Installed monospace font families.
    #[default]
    FontFamily,
    /// Bundled and user color themes.
    Theme,
}

/// One picker row: the value it applies, which is also its label, and the dim text at its right.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PickerRow {
    /// The value the row applies: a font family or a theme name.
    pub value: String,
    /// What the row says about the value: a theme's tone, and `✓` for the live one. May be empty.
    pub note: String,
}

/// What one status line checklist row does when it is activated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StatusSegmentRowKind {
    /// A dimmed group heading; never selected.
    Heading,
    /// Show or hide the strip.
    ShowStrip,
    /// Hide or show sensitive segments.
    HideSensitive,
    /// Let mouse presses run segment clicks, or stop them; saved to the config file at once.
    Clickable,
    /// Enable or disable one segment.
    Segment(sonicterm_cfg::status_line::StatusSegmentId),
    /// Drop every session choice.
    Reset,
}

/// One status line checklist row as the host built it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StatusSegmentRow {
    /// What activating the row does.
    pub kind: StatusSegmentRowKind,
    /// The text the row shows: its check mark and what it toggles.
    pub label: String,
    /// The dim text at the row's right: the list a segment is in, and its tags. May be empty.
    pub note: String,
    /// The localized segment name the query also matches; empty for other rows.
    pub name: String,
}

impl StatusSegmentRow {
    /// Whether the row can be highlighted and activated.
    fn selectable(&self) -> bool {
        self.kind != StatusSegmentRowKind::Heading
    }

    /// Whether `query` (lowercase) keeps the row: only segment rows, by id or localized name.
    fn matches(&self, query: &str) -> bool {
        match self.kind {
            StatusSegmentRowKind::Segment(id) => {
                id.as_str().contains(query) || self.name.to_lowercase().contains(query)
            }
            _ => false,
        }
    }
}

/// One row of a confirmation page.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ConfirmRow {
    /// Carry out the change the page describes.
    Apply(String),
    /// Close the page and change nothing.
    Cancel(String),
    /// An extra answer after Cancel, reported by its position among the choices.
    Choice(String),
    /// One thing the change affects; shown dimmed and never selectable.
    Item(String),
}

impl ConfirmRow {
    /// The text the row shows.
    pub fn label(&self) -> &str {
        match self {
            Self::Apply(label) | Self::Cancel(label) | Self::Choice(label) | Self::Item(label) => {
                label
            }
        }
    }
}

/// The row a confirmation page highlights when it opens, so a stray Enter cancels.
const CONFIRM_CANCEL_ROW: usize = 1;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TabColorChoice {
    pub name: String,
    pub hex: Option<String>,
}

/// A palette entry whose executable identity is independent of its display position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteEntry {
    /// An existing keymap action executed by App.
    Command(Action),
    /// Show a product/version notification without introducing a keymap action.
    About,
    /// A tab in the attached terminal window.
    Tab {
        /// Process-unique runtime identity, revalidated before activation.
        id: TabId,
        /// Current literal title.
        title: String,
        /// Zero-based current position, used only for the display label.
        position: usize,
    },
}

impl PaletteEntry {
    /// Compare executable identity without treating tab titles or positions as targets.
    pub fn same_identity(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Command(left), Self::Command(right)) => left == right,
            (Self::About, Self::About) => true,
            (Self::Tab { id: left, .. }, Self::Tab { id: right, .. }) => left == right,
            _ => false,
        }
    }

    fn category(&self) -> CommandCategory {
        match self {
            Self::Command(action) => descriptor(action).category,
            Self::About => CommandCategory::Settings,
            Self::Tab { .. } => CommandCategory::Tabs,
        }
    }

    fn disabled_reason(&self, context: &CommandContext) -> Option<DisabledReason> {
        match self {
            Self::Command(action) => disabled_reason(action, context),
            Self::About if !context.window_available => Some(DisabledReason::NoWindow),
            Self::About => None,
            Self::Tab { .. } if !context.window_available => Some(DisabledReason::NoWindow),
            Self::Tab { .. } if context.tab_count == 0 => Some(DisabledReason::NoTab),
            Self::Tab { .. } => None,
        }
    }

    fn presentation(&self, i18n: Option<&I18n>, hint: Option<String>) -> CommandPresentation {
        let (label, mut search) = match self {
            Self::Command(action) => i18n.map_or_else(
                || (label(action), search_haystack(action)),
                |i18n| (localized_label(action, i18n), localized_search_haystack(action, i18n)),
            ),
            Self::About => {
                let label = i18n
                    .and_then(|i18n| i18n.try_t_args("palette-about-title", None))
                    .unwrap_or_else(|| "About SonicTerm".to_string());
                let aliases = i18n
                    .and_then(|i18n| i18n.try_t_args("palette-about-search", None))
                    .unwrap_or_default();
                let search = format!("{label} About SonicTerm version build {aliases}");
                (label, search)
            }
            Self::Tab { title, position, .. } => {
                let number = (position + 1).to_string();
                let english = format!("Go to Tab {number}: {title}");
                let label = i18n
                    .and_then(|i18n| {
                        i18n.try_t_args(
                            "palette-go-to-tab",
                            Some(&[("number", &number), ("title", title)]),
                        )
                    })
                    .unwrap_or_else(|| english.clone());
                let search = if label == english {
                    format!("{english} switch tab")
                } else {
                    // When: `label` is translated, English Go to Tab queries must still discover the target.
                    format!("{label} {english} switch tab")
                };
                (label, search)
            }
        };
        if let Some(hint) = &hint {
            search.push(' ');
            search.push_str(hint);
        }
        CommandPresentation { label, search, hint, folder: None }
    }
}

/// The folder part of a tab's automatic title when a user's or a program's name replaced that title,
/// so the tab list can still say where the tab is. The number and icon before it are left out.
fn hidden_folder(tab: &Tab) -> Option<&str> {
    if tab.title == tab.auto_title {
        // When: title is still auto_title, the row's label shows the folder already.
        return None;
    }
    let numbered = tab.auto_title.strip_prefix('#').and_then(|rest| rest.split_once(' '));
    let body = numbered.map_or(tab.auto_title.as_str(), |(_, body)| body).trim();
    let folder = match body.split_once(' ') {
        Some((icon, folder)) if icon.chars().count() == 1 => folder.trim_start(),
        _ => body,
    };
    (!folder.is_empty()).then_some(folder)
}

/// State for the command palette overlay. Owned by `App`.
#[derive(Debug, Clone)]
pub struct CommandPalette {
    open: bool,
    mode: CommandPaletteMode,
    tabs_only: bool,
    query: String,
    /// Caret and selection anchor over `query`, normalized against it on every use.
    selection: TextSelection,
    /// Canonical/keymap commands, then About, followed by the attached window's live tab targets.
    all: Vec<PaletteEntry>,
    presentation: Vec<CommandPresentation>,
    text: PaletteText,
    presentation_hash: u64,
    /// Command indices into `all`, or color-choice indices in TabColor mode. The first
    /// `recent_rows` of them repeat recent commands above the groups.
    items: Vec<usize>,
    recent_rows: usize,
    /// Commands run from the palette in this process, newest first; every window shares them.
    recent: Vec<PaletteEntry>,
    selected: usize,
    context: CommandContext,
    /// Logical pixels of the list above its visible part, kept so the highlighted row shows whole.
    scroll_offset: usize,
    /// Logical height of the list's visible part; zero until a layout sets it.
    list_height: usize,
    /// Trackpad travel that has not made a whole row yet.
    wheel: list::WheelTravel,
    tab_color_title: String,
    tab_color_choices: Vec<TabColorChoice>,
    /// Title and rows of the confirmation page while `mode` is `Confirm`.
    confirm_title: String,
    confirm_rows: Vec<ConfirmRow>,
    /// Query placeholder, footer and rows of the status line checklist while `mode` is
    /// `StatusSegments`; `items` indexes `status_rows`.
    status_title: String,
    status_footer: String,
    status_rows: Vec<StatusSegmentRow>,
    /// Kind, query placeholder, footer and rows of the picker while `mode` is `Picker`;
    /// `items` indexes `picker_items`.
    picker_kind: PickerKind,
    picker_title: String,
    picker_footer: String,
    picker_items: Vec<PickerRow>,
    /// The Agents page while `mode` is `Agents`; `items` indexes its rows.
    agents: agents::AgentsPage,
    window_name_error: Option<WindowNameError>,
    /// Increments on every open, so a gesture held across close and reopen is not
    /// mistaken for one in the new editor.
    session: u64,
}

impl Default for CommandPalette {
    fn default() -> Self {
        Self::new()
    }
}

impl CommandPalette {
    /// Build a closed palette holding canonical actions and the palette-only About entry.
    pub fn new() -> Self {
        Self::build(None)
    }

    /// Build a closed palette with localized commands and live shortcut hints ready for first use.
    pub fn with_keymap(keymap: &Keymap, i18n: &I18n) -> Self {
        Self::build(Some((keymap, i18n)))
    }

    fn build(configured: Option<(&Keymap, &I18n)>) -> Self {
        let mut palette = Self {
            open: false,
            mode: CommandPaletteMode::Commands,
            tabs_only: false,
            query: String::new(),
            selection: TextSelection::default(),
            all: actions::command_entries(configured.map(|(keymap, _)| keymap)),
            presentation: Vec::new(),
            text: PaletteText::new(configured.map(|(_, i18n)| i18n)),
            presentation_hash: 0,
            items: Vec::new(),
            recent_rows: 0,
            recent: Vec::new(),
            selected: 0,
            context: CommandContext::default(),
            scroll_offset: 0,
            list_height: 0,
            wheel: list::WheelTravel::default(),
            tab_color_title: String::new(),
            tab_color_choices: Vec::new(),
            confirm_title: String::new(),
            confirm_rows: Vec::new(),
            status_title: String::new(),
            status_footer: String::new(),
            status_rows: Vec::new(),
            picker_kind: PickerKind::default(),
            picker_title: String::new(),
            agents: agents::AgentsPage::default(),
            picker_footer: String::new(),
            picker_items: Vec::new(),
            window_name_error: None,
            session: 0,
        };
        palette.refresh_commands(configured);
        palette.refresh_identity();
        // Stable grouping puts the first canonical tab command ahead of any added bindings.
        palette.refilter();
        palette
    }

    /// Report whether the overlay is showing and should absorb key events.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Identity of the current editor; it changes each time any palette mode opens.
    pub fn session(&self) -> u64 {
        self.session
    }

    /// Current query text, as typed.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// Byte offset of the text cursor within [`Self::query`], normalized to a scalar boundary.
    pub fn cursor(&self) -> usize {
        self.selection.caret(&self.query)
    }

    /// Nonempty selected byte range of [`Self::query`] in ascending order, normalized to scalars.
    pub fn selected_range(&self) -> Option<std::ops::Range<usize>> {
        self.selection.range(&self.query)
    }

    /// Selected query text for copy, or `None` when nothing is selected.
    pub fn selected_text(&self) -> Option<&str> {
        self.selection.selected_text(&self.query)
    }

    /// Select the whole query without refiltering or moving the highlighted row.
    pub fn select_all(&mut self) {
        self.selection.select_all(&self.query);
    }

    /// Move the caret to a byte offset, clearing the selection, without refiltering.
    pub fn set_cursor(&mut self, caret: usize) {
        self.selection.set_cursor(&self.query, caret);
    }

    /// Extend the selection to a byte offset from its anchor, without refiltering.
    pub fn extend_to(&mut self, caret: usize) {
        self.selection.extend_to(&self.query, caret);
    }

    /// Which input the overlay is collecting: commands, a tab name, or a colour.
    pub fn mode(&self) -> CommandPaletteMode {
        self.mode
    }

    /// Index of the highlighted row within the filtered view.
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Filtered command and tab entries in display order.
    pub fn visible(&self) -> Vec<&PaletteEntry> {
        if self.mode != CommandPaletteMode::Commands {
            // When: `mode` is not `Commands`, the overlay lists tab names or colours, not actions.
            return Vec::new();
        }
        self.items.iter().filter_map(|&index| self.all.get(index)).collect()
    }

    /// Localized command label in the filtered display order.
    pub fn label_for_visible_index(&self, visible_index: usize) -> Option<&str> {
        self.presentation_for_visible_index(visible_index).map(|entry| entry.label.as_str())
    }

    /// Disabled reason for a command row, while keeping it available for search and inspection.
    pub fn disabled_reason_for_visible_index(
        &self,
        visible_index: usize,
    ) -> Option<DisabledReason> {
        if self.mode != CommandPaletteMode::Commands {
            // When: `mode` uses title or color state, no command requirement applies to the row.
            return None;
        }
        self.all.get(*self.items.get(visible_index)?)?.disabled_reason(&self.context)
    }

    /// The dim text at the right of a row, if it has any: why a command cannot run here, the folder
    /// of a tab whose title hides it, or what a picker or checklist row says about its value.
    pub fn note_for_visible_index(&self, visible_index: usize) -> Option<&str> {
        let index = *self.items.get(visible_index)?;
        let note = match self.mode {
            CommandPaletteMode::Commands => self.command_note(index),
            CommandPaletteMode::StatusSegments => {
                self.status_rows.get(index).map(|row| row.note.as_str())
            }
            CommandPaletteMode::Picker => self.picker_items.get(index).map(|row| row.note.as_str()),
            _ => None,
        };
        note.filter(|note| !note.is_empty())
    }

    /// Why entry `index` of `all` cannot run here, else the folder its tab's title hides.
    fn command_note(&self, index: usize) -> Option<&str> {
        let reason = self.all.get(index)?.disabled_reason(&self.context);
        let folder = self.presentation.get(index)?.folder.as_deref();
        reason.map(|why| self.text.disabled_reasons[why as usize].as_str()).or(folder)
    }

    /// Keybinding hint for a row of [`Self::visible`], in the same display order.
    pub fn shortcut_hint_for_visible_index(&self, visible_index: usize) -> Option<&str> {
        self.presentation_for_visible_index(visible_index)?.hint.as_deref()
    }

    fn presentation_for_visible_index(&self, visible_index: usize) -> Option<&CommandPresentation> {
        if self.mode != CommandPaletteMode::Commands {
            // When: `mode` is not Commands, `items` does not index command presentation records.
            return None;
        }
        self.presentation.get(*self.items.get(visible_index)?)
    }

    /// Cached command-text identity for retained-frame invalidation without per-frame translation.
    pub fn presentation_hash(&self) -> u64 {
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        self.presentation_hash.hash(&mut hash);
        std::mem::discriminant(&self.mode).hash(&mut hash);
        self.tabs_only.hash(&mut hash);
        // A changed Recent group can keep the row count, so the order itself is part of the frame.
        self.items.hash(&mut hash);
        self.recent_rows.hash(&mut hash);
        self.window_name_error.hash(&mut hash);
        // Caret and anchor both change what the query field paints, including same-caret reanchoring.
        self.cursor().hash(&mut hash);
        self.selection.anchor(&self.query).hash(&mut hash);
        // A checklist toggle changes only row text (check marks, lists, tags), not the row count,
        // so the rows, title and footer are part of what the frame shows.
        if self.mode == CommandPaletteMode::StatusSegments {
            self.status_title.hash(&mut hash);
            self.status_footer.hash(&mut hash);
            self.status_rows.hash(&mut hash);
        }
        // Two confirmation pages, or two color pages, can differ only in their text.
        if self.mode == CommandPaletteMode::Confirm {
            self.confirm_title.hash(&mut hash);
            self.confirm_rows.hash(&mut hash);
        }
        if self.mode == CommandPaletteMode::TabColor {
            self.tab_color_title.hash(&mut hash);
            self.tab_color_choices.hash(&mut hash);
        }
        // A picker reopened after the live value moved changes only row text.
        if self.mode == CommandPaletteMode::Picker {
            self.picker_kind.hash(&mut hash);
            self.picker_title.hash(&mut hash);
            self.picker_footer.hash(&mut hash);
            self.picker_items.hash(&mut hash);
        }
        self.hash_agents(&mut hash);
        hash.finish()
    }

    /// Cached locale text shared by all palette layout modes.
    pub(crate) fn text(&self) -> &PaletteText {
        &self.text
    }

    /// Number of rows in the filtered view.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Report whether the query matched nothing.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Open the palette and reset to a clean state.
    pub fn open(&mut self) {
        self.session = self.session.wrapping_add(1);
        self.open = true;
        self.mode = CommandPaletteMode::Commands;
        self.tabs_only = false;
        self.window_name_error = None;
        self.query.clear();
        self.selection = TextSelection::default();
        self.selected = 0;
        self.scroll_offset = 0;
        self.refilter();
    }

    /// Open the same palette restricted to live tabs in its attached window.
    pub fn open_tabs(&mut self) {
        self.open();
        self.tabs_only = true;
        self.refilter();
    }

    /// Whether the command input is showing only live tab targets.
    pub fn tabs_only(&self) -> bool {
        self.tabs_only
    }

    /// Close the palette and clear the query so the next open starts clean.
    pub fn close(&mut self) {
        self.open = false;
        self.mode = CommandPaletteMode::Commands;
        self.confirm_title.clear();
        self.confirm_rows.clear();
        self.status_title.clear();
        self.status_footer.clear();
        self.status_rows.clear();
        self.picker_kind = PickerKind::default();
        self.picker_title.clear();
        self.picker_footer.clear();
        self.picker_items.clear();
        self.clear_agents();
        self.tabs_only = false;
        self.window_name_error = None;
        self.query.clear();
        self.selection = TextSelection::default();
        self.selected = 0;
        self.scroll_offset = 0;
        self.refilter();
    }

    /// Toggle open/close. Returns the new open state.
    pub fn toggle(&mut self) -> bool {
        if self.open {
            self.close();
        } else {
            // When: `open` is false, the same shortcut reopens the overlay from a clean query.
            self.open();
        }
        self.open
    }

    /// Replace the query wholesale and re-filter, putting the cursor at the end and clearing the selection.
    pub fn set_query(&mut self, query: impl Into<String>) {
        self.query = query.into();
        self.window_name_error = None;
        self.selection = TextSelection::collapsed(self.query.len());
        self.selected = 0;
        self.scroll_offset = 0;
        self.refilter_typed();
    }

    /// Rebuild command bindings and localized text while retaining the current tab-target inventory.
    pub fn set_keymap(&mut self, keymap: &Keymap, i18n: &I18n) {
        let highlight = self.highlight();
        let first_tab = self.tab_start();
        let targets = self.all.split_off(first_tab);
        let mut folders = self.presentation.split_off(first_tab);
        self.all = actions::command_entries(Some(keymap));
        let first_tab = self.all.len();
        self.all.extend(targets);
        self.text = PaletteText::new(Some(i18n));
        self.refresh_commands(Some((keymap, i18n)));
        for (fresh, kept) in self.presentation[first_tab..].iter_mut().zip(&mut folders) {
            fresh.folder = kept.folder.take();
        }
        self.refresh_identity();
        self.refilter_preserving(highlight);
    }

    fn refresh_commands(&mut self, configured: Option<(&Keymap, &I18n)>) {
        self.presentation = self
            .all
            .iter()
            .map(|entry| {
                let hint = match (configured, entry) {
                    (Some((keymap, _)), PaletteEntry::Command(action)) => {
                        keybinding_hint(keymap, action)
                    }
                    _ => None,
                };
                entry.presentation(configured.map(|(_, i18n)| i18n), hint)
            })
            .collect();
    }

    /// Where the live tab targets start in `all`.
    fn tab_start(&self) -> usize {
        self.all
            .iter()
            .position(|entry| matches!(entry, PaletteEntry::Tab { .. }))
            .unwrap_or(self.all.len())
    }

    /// Refresh translated text without changing literal targets, input, or noncommand picker selection.
    pub fn set_locale(&mut self, i18n: &I18n) {
        let highlight = self.highlight();
        for (entry, presentation) in self.all.iter().zip(&mut self.presentation) {
            let folder = presentation.folder.take();
            *presentation = entry.presentation(Some(i18n), presentation.hint.take());
            presentation.folder = folder;
        }
        self.text = PaletteText::new(Some(i18n));
        self.refresh_identity();
        self.refilter_preserving(highlight);
    }

    /// Refresh only the attached window's live tab targets, preserving selection by TabId.
    pub fn set_tabs(&mut self, tabs: &TabBar, i18n: &I18n) {
        let command_count = self.tab_start();
        let shown = |palette: &Self, position: usize| {
            let index = command_count + position;
            let tab = &tabs.tabs()[position];
            matches!(palette.all.get(index), Some(PaletteEntry::Tab { id, title, position: previous }) if *id == tab.id && title == &tab.title && *previous == position)
                && palette.presentation[index].folder.as_deref() == hidden_folder(tab)
        };
        if self.all.len() - command_count == tabs.len()
            && (0..tabs.len()).all(|position| shown(self, position))
        {
            // When: tab identity, title, folder and position are unchanged, retain cached strings and selection.
            return;
        }
        let highlight = self.highlight();
        for (position, tab) in tabs.tabs().iter().enumerate() {
            if shown(self, position) {
                // When: the existing tab entry is shown as is, retain its translated presentation and allocated strings.
                continue;
            }
            let index = command_count + position;
            let entry = PaletteEntry::Tab { id: tab.id, title: tab.title.clone(), position };
            let mut presentation = entry.presentation(Some(i18n), None);
            presentation.folder = hidden_folder(tab).map(str::to_owned);
            if index < self.all.len() {
                self.all[index] = entry;
                self.presentation[index] = presentation;
            } else {
                // When: index extends the inventory, append one new tab and its matching presentation.
                self.all.push(entry);
                self.presentation.push(presentation);
            }
        }
        self.all.truncate(command_count + tabs.len());
        self.presentation.truncate(command_count + tabs.len());
        self.refresh_identity();
        self.refilter_preserving(highlight);
    }

    fn refresh_identity(&mut self) {
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        self.presentation.hash(&mut hash);
        self.text.hash(&mut hash);
        self.context.hash(&mut hash);
        for entry in &self.all {
            if let PaletteEntry::Tab { id, .. } = entry {
                id.hash(&mut hash);
            }
        }
        self.presentation_hash = hash.finish();
    }

    /// Replace attached-window facts without changing the highlighted action or translating text.
    pub fn set_context(&mut self, context: CommandContext) {
        if self.context == context {
            // When: `context` is unchanged, retain the existing selection and presentation identity.
            return;
        }
        // Availability affects row notes and execution, not the search text or category order.
        // Keep the ranked indices and highlight, but invalidate the painted presentation. Only the
        // Recent group lists by availability.
        self.context = context;
        self.refresh_identity();
        if !self.recent.is_empty() && self.query.is_empty() && !self.tabs_only {
            let highlight = self.highlight();
            self.refilter_preserving(highlight);
        }
    }

    /// Replace the selection, or insert at the cursor, with one typed character and re-filter.
    pub fn input_char(&mut self, character: char) {
        self.selection.replace(&mut self.query, character.encode_utf8(&mut [0; 4]));
        self.selected = 0;
        self.scroll_offset = 0;
        self.refilter_typed();
    }

    /// Replace the selection once with a whole committed or pasted string.
    ///
    /// RenameWindow validates the complete replacement through
    /// [`Self::input_window_name`], rejecting controls atomically. Other modes
    /// strip controls, and text that filters to nothing leaves the query and
    /// selection unchanged.
    pub fn input_str(&mut self, text: &str) {
        if self.mode == CommandPaletteMode::RenameWindow {
            // When: mode is RenameWindow, a control must reject the name rather than be silently dropped.
            self.input_window_name(text);
            return;
        }
        let accepted: String = text.chars().filter(|character| !character.is_control()).collect();
        if accepted.is_empty() {
            // When: accepted is empty after control filtering, preserve the query and selection.
            return;
        }
        let outcome = self.selection.replace(&mut self.query, &accepted);
        self.after_edit(outcome);
    }

    /// Apply a plain cursor move or deletion, re-filtering only when the text changed.
    ///
    /// Moves collapse and clear a selection and deletions remove it first (see
    /// [`TextSelection::apply`]).
    pub fn apply_text_edit(&mut self, edit: TextEdit) {
        let outcome = self.selection.apply(&mut self.query, edit);
        self.after_edit(outcome);
    }

    /// Apply a selection-extending edit: navigation moves the cursor around a kept
    /// anchor without refiltering; deletions behave as [`Self::apply_text_edit`].
    pub fn apply_text_edit_extending(&mut self, edit: TextEdit) {
        let outcome = self.selection.apply_extending(&mut self.query, edit);
        self.after_edit(outcome);
    }

    /// Reset feedback, row selection, and filtering after an edit that changed the query.
    fn after_edit(&mut self, outcome: EditOutcome) {
        if outcome.changed {
            self.window_name_error = None;
            self.selected = 0;
            self.scroll_offset = 0;
            self.refilter_typed();
        }
    }

    /// Delete the character before the cursor.
    pub fn backspace(&mut self) {
        self.apply_text_edit(TextEdit::DeleteBackward);
    }

    /// Move the text cursor one character left.
    pub fn move_cursor_left(&mut self) {
        self.apply_text_edit(TextEdit::MoveBackward);
    }

    /// Move the text cursor one character right.
    pub fn move_cursor_right(&mut self) {
        self.apply_text_edit(TextEdit::MoveForward);
    }

    /// Move the text cursor to the start of the query.
    pub fn move_cursor_home(&mut self) {
        self.apply_text_edit(TextEdit::MoveStart);
    }

    /// Move the text cursor to the end of the query.
    pub fn move_cursor_end(&mut self) {
        self.apply_text_edit(TextEdit::MoveEnd);
    }

    /// Delete the character after the cursor.
    pub fn delete_forward(&mut self) {
        self.apply_text_edit(TextEdit::DeleteForward);
    }

    /// Highlight a filtered command row without executing it or permitting an unavailable command.
    pub fn select_visible_index(&mut self, index: usize) -> bool {
        if self.mode != CommandPaletteMode::Commands || index >= self.items.len() {
            // When: `index` is absent or `mode` is not Commands, preserve the existing picker selection.
            return false;
        }
        self.selected = index;
        self.ensure_selected_in_view();
        true
    }

    /// The highlighted entry, including a disabled row whose identity must survive refresh.
    pub fn highlighted(&self) -> Option<&PaletteEntry> {
        if self.mode != CommandPaletteMode::Commands {
            // When: `mode` collects a title or color, `items` cannot select a command entry.
            return None;
        }
        self.items.get(self.selected).and_then(|&index| self.all.get(index))
    }

    /// The highlighted entry only when its attached-window requirements permit execution.
    pub fn current(&self) -> Option<&PaletteEntry> {
        self.highlighted().filter(|entry| entry.disabled_reason(&self.context).is_none())
    }
}

#[cfg(test)]
#[path = "command_palette_tests.rs"]
mod command_palette_tests;

#[path = "command_palette_actions.rs"]
mod actions;
#[path = "command_palette_agents.rs"]
mod agents;
#[path = "command_palette_list.rs"]
mod list;
#[path = "command_palette_modes.rs"]
mod modes;
#[path = "command_palette_presentation.rs"]
mod presentation;

pub use actions::{
    action_display_name, all_actions, covers_every_variant_kind, palette_actions, palette_lists,
};
pub use agents::{AgentRow, AgentRowKind};
pub(crate) use list::ListLineKind;
pub use list::{HEADING_HEIGHT, MAX_RECENT_COMMANDS, ROW_HEIGHT};
use presentation::CommandPresentation;
pub(crate) use presentation::PaletteText;
