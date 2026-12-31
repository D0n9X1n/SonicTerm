# sonicterm-ui

## Purpose
Pure UI state and layout helpers: tabs, tab bar spans, drag chips, command
palette, search overlay, copy/READONLY affordances, selection, IME,
scrollbar, broadcast UI, and shared UI tokens.

## Key files
- `tabs.rs`, `tabbar_view.rs`, `tab_spans.rs`, `tab_title.rs` - tab UI.
- `tab_icons.rs` - built-in executable glyphs and immutable process-wide override snapshots; tests use scoped thread-local policies.
- `command_palette.rs`, `command_label.rs` - command UI; private `command_palette_modes.rs`,
  `command_palette_presentation.rs`, `command_palette_list.rs` and `command_palette_actions.rs` hold
  typed modes, cached localized phrases, the list (recent commands, headings, highlight, scroll and
  trackpad travel) and the canonical action catalog without moving palette ownership.
- `search.rs`, `overlays.rs`, `overlays_palette.rs` - search state, marker-free field display, overlay
  layout and the palette's own layout; `ui_tokens_palette.rs` resolves the palette's theme colors.
- `search_matcher.rs`, `search_wraps.rs`, `search_rescan.rs`, `search_segments.rs` - matchers over
  gathered rows, the units a wrapped line is searched in, and the synchronous and resumable scans.
- `text_edit.rs` - UTF-8 caret/anchor selection and atomic range edits shared by palette and search.
- `selection.rs`, `copy_mode.rs`, `cursor.rs`, `pane.rs` - terminal UI state.
- `quick_select.rs` - what quick select matches in a line of text, and its labels.
- `ime.rs`, `drag_chip.rs`, `scrollbar.rs`, `broadcast.rs` - interaction UI.
- `i18n.rs`, `ui_tokens.rs` - localized labels and shared constants.
- `window_band.rs` - the integrated titlebar band's size and insets, caption-button layout and
  resize-edge hit tests, as pure geometry testable on every host.

## Local gate
```bash
cargo test -p sonicterm-ui
```

## Guardrails
- Keep this crate renderer-agnostic; it should compute state/layout, not
  issue GPU commands. macOS word deletion may use AppKit's string-only word
  boundary API, never native views, windows, or presentation calls.
- Search remains single-line; IME commit text is accepted, newline input is
  ignored.
- READONLY UI must align with app-level behavior: terminal input blocked,
  search and safe navigation shortcuts allowed.
- Selection validity fingerprints exact selected cells and the automatic-wrap
  marks on selected rows after the first. Same-value repaints must survive;
  character, style, hyperlink, wide-cell, combining, or interior wrap-mark
  changes must not.
- Copy joins a row carrying the grid's automatic-wrap mark to its predecessor
  without a newline and keeps the predecessor's trailing cells; hard breaks and
  the selection end trim trailing whitespace. Unmarked rows are hard breaks, and
  a coherent right-edge frame is stripped only across hard breaks.
- A block selection (`Selection::block`, `selection_block.rs`) covers the same columns of every row: it
  breaks after each row, ignores wrap marks and takes a wide character on an edge whole. Copy, highlight,
  fingerprint and extent all use `block_columns`.
- Quick select scans only the displayed viewport (`QuickSelectState::from_viewport`, given the
  pane's resolved view top), history included when scrolled back; hint rows stay
  scrollback-absolute and hint columns are grid columns. Rows carrying the automatic-wrap mark join
  into one line for the scan; a match that may go on past either edge of the view gets
  no hint, and a hidden row's text is never read. Paths come only from the shared detector in
  `sonicterm-cfg` (`quick_select.rs`), one token at a time so output cannot make the scan slow.
  Copy-mode word navigation and search read history by design.
- Search matches one unit at a time (`Wraps::unit`): a wrapped line, cut into bounded parts. A
  `MatchRange` can end on a later row; painting uses `visible_spans`. A changed row, or a unit whose
  bounds moved, is matched again whole, and every incremental scan must equal `find_in_grid`.
- Keep localized labels and command labels in sync when adding actions.
- Tab widths come from `TabBar::refresh_content_widths`, which the renderer
  runs right before it draws the bar; every `TabBarLayout::compute*` reads the
  stored width, so layout, hit-testing, drag and tear-out code never measure
  text. Each width is clamped between the limits the bar was last laid out with
  (`tab_width_limits_of`), which each measurement pass records from the
  process-wide `min_tab_width()` and `max_tab_width()`; crowding and the overflow
  threshold use only the readable width. Tests pass explicit limits to `compute_at_y_with_limits`, or set them
  inside `with_scoped_tab_width_limits`, which keeps them on the calling thread.
  `laid_out_widths` and `restore_laid_out_widths` let a redraw whose frame does
  not present put back the widths and limits still on screen. `TabWidget::close_x_rect` is the close
  icon's one rectangle, for hit tests and drawing; it lies over the title and changes no width. `fit_title_to_width` cuts a
  title at a grapheme boundary by measured width.

## Cross-references
- Consumes: `sonicterm-types`, `sonicterm-cfg`, `sonicterm-grid`.
- Consumed by: `sonicterm-app`, `sonicterm-render-model`; GPU reaches UI
  identities only through the render-model boundary.
