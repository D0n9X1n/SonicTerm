# sonicterm-grid

## Purpose
Terminal cell storage: visible grid, scrollback, line metadata, dirty
tracking, wide-character handling, and hyperlink references.

## Key files
- `grid.rs` - grid mutation, scrollback, resize, dirty tracking.
- `line.rs` - row storage (flat, cluster, trimmed, packed or colored) and cell/span helpers.
- `line_tail.rs` - the private owner of a row's storage: its stamp word and what it remembers about the cells.
- `line_packed.rs` - byte-coded rows: packing at eject, the cold pass, and their resizes.
- `line_colored.rs` - colored ASCII rows: two-byte codes into shared tables of cells. `line_colored_learned.rs`
  gives a program's own styles (24-bit colors, backgrounds) blocks of codes once they keep coming back.
  `line_colored_shared.rs` does the same for characters outside ASCII and letters with marks.
  `line_colored_marked.rs` reads a line of such letters from output straight into codes.
- `line_text.rs` - the bottom row written as codes from its first character, and its copy into history.
- `grid_graphemes.rs` - joining a character to the cell before it, and grapheme clusters (mode 2027).
- `line_extent.rs` - where a row's text ends, and whether the row above it ends in padding.
- `grid_rewrap.rs` - every resize: wrapping lines at a new width, and the row the screen starts at.
- `line_fill.rs` - bitwise comparing, writing and releasing of fill copies.
- `grid_tabs.rs` - tab stops, shared by both screens and kept across a resize.
- `hyperlink.rs` - hyperlink metadata.
- `lib.rs` - public exports.

## Local gate
```bash
cargo test -p sonicterm-grid
```

## Guardrails
- Wide and zero-width characters must keep cells visually and logically
  aligned after resize/scroll.
- Dirty tracking should be precise; do not mark the whole grid dirty for
  narrow updates unless unavoidable.
- Preserve scrollback invariants when changing erase, scroll, or resize.
- `size_generation` advances exactly when `resize` changes the bounded rows or
  columns. Callers holding cell addresses across a resize compare it rather than
  re-check addressability, which a resize can satisfy with different content.
- `cursor.col == cols` means a wrap is pending. Read a column for display or an edit through
  `physical_cursor_col`. No EL or ED clears the pending wrap, and EL 0 and ED 0 keep that last
  character.
- A resize never changes the primary screen's text, and `grid_rewrap_tests.rs` compares the logical
  lines before and after to hold that. Move a row whose line fits both widths; copy the others one row
  at a time and pack history rows at once. Whatever names a cell must move too: add it to `anchors_with`
  if the grid holds it, or pass it as a `CellAnchor`. Anchors count rows without the evictions of the
  resize itself. A height-only resize copies nothing and visits only the rows that cross the boundary.
- `ResizeHost::Console` must place rows as the pinned pseudoconsole does, or its cursor and ours
  differ. Read its `ResizeWindow` and `TextBuffer::Reflow` before changing which row the screen starts at.
- `Line::wrap_padded` says that the last column of the row above is blank only because a wide character
  did not fit. Whatever joins rows into one text reads `Line::line_columns` of each, without that column.
- `CellFlags::NARROWED` marks a wide character in the one column of a grid one column wide. Only a rewrap
  reads it, to give the character its second column back.
- `Line::soft_wrapped_from_previous` is incoming logical-line provenance. Set it
  only on an actual margin wrap; hard linefeeds, scrolling, inserted or deleted
  lines, whole-row screen erases, recycled rows, a clip to a new width, `row_mut`, and uncertain
  row surgery clear affected boundaries conservatively. As in xterm and WezTerm,
  only the wrapping row's last column carries the continuation:
  `revoke_successor_wrap` runs only when an edit changes that column (a write
  there, EL0, EL2, EL1/ECH reaching it, ICH, DCH, or a combining mark on a
  last-column cell). Erasing or writing a continuation row from column 0 keeps
  its incoming bit, so zsh's `\r ESC[K` redraw of a wrapped line stays one
  logical line. Preserve a continuation bit when its predecessor is evicted so
  callers can detect an incomplete chain and fail closed.
- Scrollback is bounded twice: by the configured row count, at most
  `MAX_SCROLLBACK_ROWS` and the same at every width, and by retained
  bytes. Rows carrying hyperlinks, combining marks, or non-default underlines
  cost more than plain text, so the byte budget can bite first. Enforcement
  runs on the scroll path, amortized every 512 rows, and at once when history's
  totals alone pass the budget. History is a `History`
  (`history.rs`) that keeps running totals of its rows' reserved, live and
  rare-attribute bytes; its rows change only through `push_back`,
  `drain_front`, `compact_cold`, `update_each` and `shrink_rows`, which keep the totals exact,
  so a check reads them and walks only the visible rows. A debug build
  re-sums history on every 64th read and asserts the totals match.
- Rows are stored `Flat`, `Cluster`, `Trimmed`, `Packed` or `Colored`; read them through `iter`,
  `get` and `get_range`, never `as_vec`/`as_flat_slice`, which panic on the
  other forms. On unpinned scroll eject, `compact_for_history` first stores a row of colored ASCII text
  as `Colored`: every cell needs a code, in the fixed table (a palette foreground, or bold in the default or
  one of 16 ANSI colors, on the default background) or in a learned style's block, and at least one is styled,
  so plain text always stays `Packed`. A style's number has no bit left for the overline, so an overlined style gets no block. Learned blocks are shared by the process, bounded and never freed; unit
  tests must call `learned::allow_learning` to use them, so other tests keep the form of their rows. Nothing is reserved for a row that does not qualify. Else it packs a row
  that starts and ends in the default rendition and has at most 64 other cells,
  if that is smaller than its cells. Else it can replace an
  eligible trim with at most four runs including the fill. Price against the
  trimmed row including rare attributes, not the flat input. `try_trim` itself
  still only trims. Keep eject at most one row-buffer allocation per scrolled
  row (`row_storage_allocs`, which counts a packed row's header, codes and palette
  once); never clone a prefix, and try no
  encoding that a constant-time check already refuses. Full history evicts first, and the arriving packed row takes the evicted one's buffers only when they fit without much waste.
  Cold history packing runs separately at VT batch boundaries. Keep its byte codes
  and exact styled cells row-local so readers never need a decoded cache.
- The bottom row of a screen with history is written as codes (`line_text.rs`) until anything but plain text
  reaches it. It must leave the screen exactly as packing its cells would store it: the same codes, palette
  and reserved bytes, whatever way the output was split. Otherwise the budget gives up different rows.
- A flat row remembers where its uniform end starts (`StampedStorage`), so an eject or a display snapshot reads its text,
  not the window's width. It also remembers a plain ASCII start, and `UNBOXED`: no cell owns a rare-attribute box. Drops,
  refills and prices skip the cells of an `UNBOXED` row, so a wrong claim leaks. Write known columns through `Line::cells_mut`, which keeps that column
  right; `as_vec_mut`, `as_flat_slice_mut` and `iter_mut` forget it and cost the next eject a full
  read. Only `line_tail.rs` touches the storage field, and debug builds check the claim.
- `Grid::freeze_view` shares only displayed rows. `RowSlot` promotes a row
  on first capture. Edit through its COW path, but use `unique` for optional
  compaction. Never detach a pinned row just to recover spare capacity.
  `freeze_display_view` may also pack short plain ASCII on unique primary
  rows before pinning. Raw captures and search loans skip this work.
  Each shared row has one owning grid slot. When it leaves that slot, account
  for its storage in `ViewRetention` until the final view drops. Add the view
  charge once per grid family, including its saved primary. History trimming
  includes this charge but cannot reclaim live or still-pinned storage.
- The hyperlink registry shares one `Arc<str>` per URI and per client id
  between its tables and charges each allocation once; lookup is two hashes,
  never a scan.
- The hyperlink registry reclaims on fill rather than per link. Sweeping the
  grid on every OSC 8 would be quadratic; retention is therefore a sawtooth,
  not a flat line, and a test asserting a flat line is asserting the wrong
  shape.

## Cross-references
- Consumes: `sonicterm-types`.
- Consumed by: `sonicterm-vt`, `sonicterm-app`, `sonicterm-ui`,
  `sonicterm-render-model`.
