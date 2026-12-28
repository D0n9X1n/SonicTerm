# sonicterm-vt

## Purpose
VT/ANSI parser and terminal-state mutation layer. It decodes PTY bytes,
handles escape/control sequences, applies modes/styles, and mutates the
grid through the terminal model.

## Key files
- `vt.rs` - parser, control sequence handling, terminal state mutation.
- `vt_charset.rs`, `vt_cursor_modes.rs`, `vt_queries.rs` - G0/G1 and line drawing; origin mode, tab-stop
  clearing and DECSTR; DECRQSS and the fixed XTGETTCAP table.
- `vt/staging.rs` - media-capture staging pools (`CaptureStagingPool`) and
  per-capture reservations.
- `vt_media.rs` - media events and `ImageErase`: the cells an ED, RIS or kitty delete-all cleared,
  sent to the host once and only in a pane that has received an image. The host owns the images.
- `vt_kitty_clipboard.rs` - OSC 5522 metadata grammar (strict Base64 fields, Ghostty's bounds,
  sanitized ids, overflow classification from complete metadata only), status replies, and the
  raw collector that holds one whole `5522;` packet (1 MiB wire cap) until BEL/ST, queues a valid
  payload in `kitty_clipboard_inbox` and raises a payload-free `VtEvent::KittyClipboard`. It
  decides no policy.
- `lib.rs` - public exports.

## Local gate
```bash
cargo test -p sonicterm-vt
```

## Guardrails
- Preserve the whole-unit paths in `Parser::consume_ground` when changing parser hot loops. From
  ground state it takes printable runs, valid UTF-8 text, BS to CR and whole CSI sequences (at most
  64 bytes, all of them in the chunk) without the per-byte path; a plain SGR and the functions of
  `Performer::edit_screen` skip `vte` too. Any other CSI ends the span, so its reply is delivered before
  later bytes. `Parser::consume_body` takes the inside of an open OSC, APC or Sixel string in slices.
  Everything else, and any unit the chunk's end cuts, goes through `feed_vte_byte`.
- Where a stream is cut never shows: a whole-unit path must leave exactly what the per-byte path
  leaves (cells, REP's character, pending wrap, tap, change counters, `fast_path_ready`). It must not
  run while `vte` holds a partial character, and it must look ahead a bounded distance, so parsing
  stays linear. `vt_stream_chunks_tests.rs` compares both; add new sequences to its lists.
- An active graphics set and insert mode print one character at a time through `print_graphic`. Both bulk
  writers must test for them, and must stay in use while neither is active.
- Do not flatten styled rows in ways that lose per-cell foreground,
  background, inverse, underline, or hyperlink data.
- Parser changes affect rendering and input semantics; add targeted tests
  for escape-sequence regressions.
- Keep PTY writes outside parser/grid locks. OSC 52 streams its encoded payload into the
  `ClipboardInbox` and raises payload-free `ClipboardStream` events; native clipboard policy,
  reads, consent and decoding belong above the parser.
- Preserve OSC 7 authority separately from its decoded path. Tab titles may use
  the permissive path, but relative local-path authorization must use the strict
  host-aware snapshot.
- Production media capture staging is drawn from one process-wide
  `CaptureStagingPool`, not per-parser. Unit tests inject a private pool with
  `Parser::new_with_staging_pool`; staging on the process-default pool panics
  under them.
  A capture that cannot be staged is refused and renders nothing; do not add
  a path that stages unconditionally or renders a partial payload. A cut
  Sixel is byte-identical to a complete short one, so a partial render is
  indistinguishable from correct output.
- DEC 2026 is stored, not acted on: `Parser::synchronized_output()` reports the mode,
  an epoch that moves only on reset-to-set, and a monotonic reset count (RIS counts
  too; `?1049l` clears no mode). DECRQM answers 1/2 only for modes the parser both honours
  and stores (`private_mode_state`), 0 for every other mode; never advertise a mode it does not
  store. Theme updates end with `finish_theme_update`, whose mode 2031 report the host sends
  through the pane's reply spool after the parser lock ends.
- Every kitty APC reads its control section (at most 512 bytes) into `ApcScratch` first and
  reserves no staging; only a new transmit or query then reserves, for its payload. A
  continuation streams into its transfer's one reservation. An overlong section is refused,
  never cut and run. Keep `live_capture_count` at most one, count the APC and the open
  transfer in `retained_amount` and `capture_progress`, end an open upload before a Sixel or
  iTerm2 capture reserves. Keep `I` distinct from `i`, preserve source-pixel `x/y/w/h`, and
  yield before later replies for every addressed command that needs a host response.
- The parser never opens files or inflates data. Reject `t=s` everywhere and `t=f`/`t=t` on
  Windows. On macOS and Linux pass base64 paths to the pane worker, which reads at most
  16 MiB outside parser and store locks. Check canonical paths, regular-file identity and
  Linux filesystem type. Only consume a marked temporary file inside a canonical temp root
  if the name still matches the open file. Never log paths. `o=z` is direct-only: bound
  inflation by validated raw dimensions or by PNG `S` (at most 16 MiB).
- OSC 133 annotations (L/N/P/I, A options) and OSC 9;12 pass `admit_annotation`, which never
  latches, and update only the per-screen semantic state, never prompt regions; a fresh line's
  physical scroll can rebase or evict marks on a full-screen upward scroll, or invalidate MCP
  input proof when a partial margin moves marked rows after B has arrived. Scrolling before the
  first B does not invalidate that later marker. Neither directly changes a pinned run.
- `cancel_capture` is called by the host on a stalled transfer, and the
  sender is never told. It must leave the parser swallowing the remaining
  payload rather than returning to ground — a payload is printable ASCII
  end to end, so a parser back in ground prints it into the grid.

## Cross-references
- Consumes: `sonicterm-grid`, `sonicterm-types`.
- Consumed by: `sonicterm-app`.
