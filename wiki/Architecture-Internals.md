# Architecture Internals

[简体中文](Architecture-Internals-zh-CN)

These are the rules that tests must protect: accurate memory reports, complete
frames, safe native lifetimes, and verified release assets. Read
[Architecture](Architecture) first; resource limits are in [Memory](Memory).

### Heap-truth accounting

Integration tests compare retention reports with live heap using a counting
`#[global_allocator]` for allocation, deallocation, and reallocation. They check:

- the reported value does not materially understate live heap;
- the reported value does not materially overstate live heap;
- live heap itself stops within the enforced cap and stated tolerance.

These tests must stay in `tests/`. A `#[global_allocator]` applies to the whole
crate, so a sibling unit-test module cannot isolate it.

The allocator is process-global. Every test in one measurement binary holds a
file-local `Mutex` for its full measurement lifetime. The test builds fixture
strings and buffers before opening the measurement window. Otherwise sibling
work or test-harness allocations become part of the subject's result.

The heap-truth checks cover the grid, hyperlink registry, PTY queues, VT capture
staging, inline media, owner close, and long-lived atlas. Important enforced
limits include:

| Seam | Current limit |
| --- | --- |
| Grid storage | bytes of `MAX_GRID_CELLS = 1,048,576` cells, and `MAX_SCROLLBACK_ROWS = 250,000`; visible geometry is capped by `MAX_VISIBLE_GRID_CELLS = 524,288` |
| Hyperlink registry | `MAX_HYPERLINKS = 16,384`, `MAX_HYPERLINK_URI_BYTES = 8 KiB`, `MAX_HYPERLINK_CLIENT_ID_BYTES = 1 KiB`, `MAX_HYPERLINK_METADATA_BYTES = 8 MiB` |
| VT media payload | `MAX_MEDIA_PAYLOAD_BYTES = 16 MiB` |
| Process VT capture staging | `MAX_PROCESS_CAPTURE_STAGING_BYTES = 64 MiB`, with a `MIN_CAPTURE_STAGING_BYTES = 4 MiB` floor and `GUARANTEED_CONCURRENT_CAPTURES = 13` |
| PTY input | At most 64 queued messages holding 64 MiB together; each message is at most 16 MiB |
| PTY output | 64 queued chunks plus one blocked sender chunk; each retained reader ring is 64 KiB; structural worst case is 65 rings, or 4.0625 MiB |
| Retained inline media | 128 images and 64 MiB per pane; 256 MiB process target plus at most one 4 MiB newest-image residual per live pane before reclamation converges; each rendered side is at most 1,024 pixels |

Capture staging and inline media each count against one pool. Production uses
`CaptureStagingPool::process_default()` and `InlineMediaPool::process_default()`,
so those limits hold per process. The capture-staging heap-truth test measures
the default staging pool against the real heap. The inline-media heap-truth
test checks the retained-media figure that pane charges are set from, not the
media pool's totals. Unit tests that need a capture admitted, or that measure
admission or budgets, inject private pools.

A grid report includes cell storage, rare attributes, combining text, row
containers, and reserved capacity. Scrollback is limited by configured rows and
retained bytes. The scroll path checks the byte budget in amortized batches.

The hyperlink registry counts its URI strings and both hash tables. `clear`
shrinks those tables. The registry may reclaim unreferenced entries when full;
it does not sweep the grid for every OSC 8 link.

The PTY output report counts ring allocations pinned by queued `Bytes` views.
It does not multiply the slot count by an assumed chunk size, and it does not
mistake payload length for retained allocation.

### Resource ledger invariants

The GUI creates this live owner tree:

```mermaid
flowchart TD
    process["Process"] --> window["Window"]
    window --> pane["AppPane"]
    process --> transport["Retired PtyTransport"]
```

Process and window owners use tracking-only limits. Each `AppPane` owner uses
`PANE_COMMITTED_BUDGET_BYTES`. That value is twice
`PANE_SEAM_CAP_SUM_BYTES`, which is calculated from the grid, inline-media,
hyperlink, parser-capture, PTY-output, and PTY-input seam caps.

The seam caps remain the primary enforcement points. The pane budget is a
backstop. Retention is measured before it is charged, so a failed charge does
not undo memory already retained. A failed growth keeps the previous charge. A
failed new charge leaves that class absent and writes a `memory` debug record.

A pane owns one `CommittedReservation` per charged `ResourceClass`. Retention
uses `try_resize` in place, including samples where bytes grow while items shrink
or vice versa. Final admission is `current total - old charge + new charge`, not
a component-wise maximum or release/re-reserve cycle. Any growing axis requires
open ancestors; reductions can settle while closing. State locks precede class
locks and ascending owner-usage locks; process-byte growth uses the existing CAS
as the final fallible step. Refusal leaves the token and all balances unchanged.
Snapshots remain observational rather than one linearizable global reading.

One-pane reconciliation uses `CommittedReservation::transfer_batch`; tab
attachment uses `transfer_many` for every moved pane's charges and individual
target owner in one same-ledger transaction. Both preserve classes and validate
source balances, target states, and final owner limits before changing any
shard. Immutable parent ids precede children, so both follow the same ordered
state/class/owner locks. Success changes owner-path balances and token owner ids
without changing process or per-class totals. Refusal preserves all source
tokens; provisional empty owners drop before source custody is restored.

Close order is load-bearing:

1. move each PTY and its reservation into `App::retire_pane`'s unique process-root
   `PtyTransport`, charged as one `ReaperWork` item;
2. clear pane charges;
3. close each `AppPane` owner;
4. close the parent `Window` owner.

`PaneState` declares `charges` before `owner`. `WindowState` declares `panes`
before its window `owner`. Rust drops fields in declaration order, so the normal
drop path follows the same leaf-first rule. `finish_close` refuses an owner with
live charges or children. `OwnerGuard::drop` logs a warning and retains a refused
record; it does not retry.

A failed window-owner registration leaves the window usable but omits that
window and its panes from hierarchy accounting for the rest of the window's
life. A failed pane-owner registration leaves the pane usable; periodic
reconciliation can retry it. Renderer-owned surfaces, glyph atlases, row glyph
and quad caches, and software frames are measured outside this ledger. The row
cache classes are explicit `UnchargedRetention`: reports carry exact current
allocation while the coverage table records conservative per-renderer high-water
envelopes. No report invents GPU memory or presents an uncharged class as a
governor reservation.

After owner transfer and charging, the App samples the root once and adds each
renderer’s uncharged CPU storage once. It never adds the window and pane totals
again. This signal coordinates spare admission and early reclamation of
rebuildable storage on one covered background owner per pass. It cannot cancel
reaper work, invalidate outstanding receipts or evict history. A lower ledger
balance alone proves no physical release. See [Memory](Memory).

`ReapShutdownHandle` separates shutdown control from `ReaperSupervisor::run_until`.
Closing admission wakes reservers and can only shorten the shared drain deadline;
it does not set cancellation or run tasks on the control thread. A running loop
uses the earlier shared deadline at cutoffs and clock waits. While deferred work
exists, clock waits are bounded by `HELPER_POLL_INTERVAL` so a deadline published
after a wait begins is observed without waking the deferred task early. An empty
loop returns without polling. A timed-out helper remains counted and its task
stays retained; a shutdown request does not itself prove settlement.

Whole-unit reaper reservation changes task and native-handle counts under one
counter lock, or changes neither. Each handle permit has its own lifetime after
reservation. Helper grants are admitted all-or-none before starting the outer
call, installed without the counter lock, and retained by the task and worker
clones across retries. A worker slot cannot be occupied twice. The last grant
clone returns the whole helper count; settlement does not separately return it.
`max_helpers` and `live_helpers` describe reserved helper capacity, not running
threads. A retained whole grant keeps that capacity occupied until its last clone
drops, including between retries or when no worker is running. A failed spawn may
drop its closure, so native recovery state must stay owned outside that closure.
The default `PerCall` task contract is unchanged.

Opted-in completed retained tasks are collected at the top of every run-loop
iteration, before pending work retries admission. Collection requires whole-task
completion and finished worker handles; joins and destruction happen after the
retained lock is released, and a guard returns the task permit even on unwind.
Opting into collection requires one unique transport owner per unit; collection
retracts that owner's unresolved record. Shared-owner tasks keep the default
non-collectable behavior. Closed admission and late failure keep terminal custody
reported until explicit release.

At a normal cutoff, an opted-in unstarted task retains its task permit and any
already-created blocking call in a separate carry-over queue. The expired run
cannot consume it again. The next run moves carry-over to the queue front.
After every wake, timer recheck and run return, the caller collects retained
completions, checks control, then calls `has_startable_work`, including while
carry-over is blocked. The query answers admission readiness only; it does not
itself release collectable grants. It uses the same whole-grant capacity test as
worker admission, releasing the queue lock before taking counters. Closed
admission disables normal readiness; shutdown drains carried work without
requeueing it.

`UnresolvedSink` owns type-erased payloads under a separate lock. Admission and
live-task snapshots read its atomic entry count without nesting that lock under
supervisor counters or retained custody. Terminal task release may transfer its
payload into the sink before returning its task permit, so unresolved custody
continues to prevent fresh admission. Reports include sink owners, entry counts,
and open slotless cancellation duplicates; any of these keeps shutdown unclean.
Supervisor terminal disposal forgets unresolved payloads, retaining their owner,
charge and native permits until process exit rather than invoking unsafe native
cleanup. A duplicate token is released only after its native wrapper closes the
duplicate. The GUI ledger permits only `Process → PtyTransport` for this retired
transport role; window, pane and local-PTY parents remain invalid.

The foreground-probe map is bounded by the live panes: each pane holds at most one
entry and one stored result, its `ProbeRegistration` removes the entry when the
pane drops, and a late result for a removed or re-identified pane recreates
nothing. At most one ready event is undelivered, and `live_fg_probe_workers`
reports the App's worker thread (0 or 1).

### Rendering correctness invariants

SonicTerm retains rendered pixels between frames. Damage therefore decides
correctness, not only speed.

- A primary-screen pane contributes the union of the strips of the viewport slots
  that draw its dirty live rows. Live row `r` is absolute row `scrollback_len + r`,
  drawn at slot `scrollback_len + r - view_top_abs` when that is inside the view;
  a dirty row scrolled out of view contributes nothing. The strips include pane
  padding and are clipped to the pane and surface.
- A frame whose only change is pane revisions, with all of their dirt scrolled
  out of view and no overlay active, plans `Noop` with empty damage and
  acknowledges nothing, on both paths.
- Classification is exhaustive: `WindowIdentity::classify` and
  `PaneIdentity::classify` destructure every field without `..`, so a new field
  does not compile until it has a class. Cursor, focus, tab-band, selection and
  scrollbar changes damage only their areas. History that advances under a pane
  following live output damages that pane and the ink its rows drew before and
  after, while another drawn pane stands still and nothing is drawn over or
  anchored to its rows. A pane's `revision` and
  `dirty_generation` are dirt fields, damaged through their dirty slots, and
  `hovered_url_cells` damages the old and new hovered rows. Every other field,
  any key change while an overlay is active in the old or new key, the degraded
  path (except edited rows, a scrolled pane, the cursor and an IME preedit that is the only overlay,
  under Windows GDI) and the first frame damage the
  whole surface; a class change on an
  alternate-screen pane damages that pane.
- A local drag reuses its last selection only after checking the press pane,
  tab, screen, grid size and eviction state. The grid incarnation, content
  sequence, viewport, cursor, mode and committed selection must still match.
  An edit beside a selected word can change its boundary. Leaving the pressed
  cell cancels a prompt click even when the pointer comes back. Revalidation
  checks only retained rows in the selection for newer stamps, then compares
  the selected cells and interior wrap marks if needed.
- Narrow damage relies on assembling every primitive that meets it, drawn in
  order under the scissor. `Noop` (an unchanged key, revision-only dirt all
  scrolled out of view, or a changed key with empty damage and no dirty live row)
  assembles nothing; any other frame is `Partial` or `Full`. `Full` assembles
  every row; `Partial` assembles every row of a scrolled pane, every dirty slot, every row whose padded strip
  meets the damage, every row whose valid ink record meets the damage, the drawn
  cursor cell, the last recolor bounds or the line an IME preedit is drawn on, and every non-row primitive whole. A
  row it does not emit keeps its pixels and its record. Ink records are committed only by a presented frame and trusted only for
  the absolute row and content stamp they were drawn from; a clean visible row
  of a still pane without one makes the frame `Full`, and a final damage that reaches a skipped
  row's record reassembles the frame `Full` in the same call; the hardware path then repaints the whole surface. This supersedes the
  earlier rule that narrow damage needs `Full` assembly. Ink that can exceed a
  row's padded strip is also damaged by its recorded bounds: the glyphs a cursor recolors (previous and current
  record) and the tab-title glyphs (last presented and current). Both are kept
  only by a presented frame, and bounds that are not finite fall back to the
  active pane or the surface.
- A dirty alternate-screen pane contributes its complete surface-clipped pane.
  A clean alternate-screen pane contributes no damage.
- Full-surface replacement clears the retained attachment once; partial damage
  uses a non-blending background reset under its scissor. Reset and content share
  one vertex buffer and separate draw ranges, preserving content source-over and
  LCD blending while erasing prior ink without alpha accumulation. The CPU scratch
  mirrors queued geometry, not presented pixels. Exact matches at the same vertex
  offset skip encoding. Replacing the buffer invalidates all upload credit. A device
  with mapped uploads instead writes every vertex into a buffer of the frame's own,
  which the GPU is not reading, so no frame in flight can see the write.
- Projected background-cache validity includes the viewport row slot. Each
  `(pane id, absolute row)` owns one projection, replaced when its hash changes;
  dirty invalidation remains absolute and pane-local with the same capacity cap.
- Inline-image visibility intersects the original destination, pane content, and
  surface for both atlas residency and emission. Visible UVs preserve the source
  transform; separate original tile bounds clamp GPU and CPU bilinear taps. Images
  retain fractional pixel coordinates without changing text glyph alignment.
- Text that scrolls away within the piece of output it arrived in is not written to the screen.
  Where rows leave for good (a scroll region, the alternate screen, no scrollback), only the
  number of rows and the cursor's column are kept. Lines in the default style that scrollback
  keeps are stored there at once, in the buffers of the rows they push out. The screen,
  scrollback, prompts and scroll count end as if each character had been written; only the
  change counters advance less. Styled or linked text, shell input, special character sets and a
  pane whose output is being recorded take the ordinary path.
- Changes to terminal cells mark affected rows in the same frame. This includes
  scrolling, reverse index, line insertion/deletion, erase, resize, and
  wide-cell repair.
- Nonempty primary-history erasure advances the revision and exact eviction
  counter and marks all visible rows presentation-dirty, without changing their
  content stamps. Empty history and alternate-screen ED3 change neither screen.
  Every history-prefix removal drops prompts whose starts were removed and
  rebases surviving coordinates; saved-primary prompts stay with their rows.
- Cursor-position replies clamp the insertion sentinel to a physical column
  without consuming delayed wrap. Hard LF/VT/FF/IND/NEL advancement scrolls only
  at the effective bottom margin and otherwise clamps to physical bounds. Fill
  and carriage-return policies remain explicit per control.
- Each `Line` packs an incoming automatic-wrap bit into its existing content
  sequence word. Only an actual margin wrap sets it. Hard line advances, screen
  erases, scrolling, inserted or deleted lines, recycled rows, a change of width,
  `row_mut`, and uncertain region surgery clear affected boundaries. Only the
  wrapping row's last column carries the continuation, as in xterm and WezTerm: an
  edit that changes it (a write there, EL0, EL2, EL1/ECH reaching it, ICH, DCH, or
  a combining mark on a last-column cell) revokes the next row's incoming bit, while
  erasing or writing a continuation row from column 0 keeps its own. The bit
  travels into scrollback and enters row equality/hash identity, so an evicted
  predecessor remains detectable without increasing the row header.
- The same word holds what a row knows about its cells: where its uniform end starts, how
  far its start is plain ASCII, and whether no cell owns a rare-attribute box. Code that
  trusts a fact skips the cells it covers, so a wrong fact would show stale text or leak
  a box. Only `line_tail.rs` can reach a row's storage. A caller gets named columns, which
  keeps or lowers the facts, or the whole storage, which forgets them. Debug builds read
  the cells to check each claim.
- Recorded-wrap URI and local-target reconstruction joins at most 32 visible
  rows and 16 KiB across those boundaries, enough for a 1024-character target at
  ordinary widths; the scanner still caps each target at 4 KiB. URI resolution precedes
  local-target configuration gating and uses the complete candidate for preview,
  every highlight fragment, and a fresh activation-time lookup. No incomplete
  chain falls back to a row-local URI prefix. OSC 8 remains authoritative;
  file URIs retain filesystem authorization. The local-target authorization key binds every row
  fingerprint and wrap bit, ordered absolute spans, pointed cell, viewport,
  screen epoch, scrollback-eviction generation, and exact-pane OSC 7 state.
  Hard newlines, incomplete chains, unsafe cells, and any identity change fail
  closed before activation-time native revalidation. The primary screen joins only
  recorded wraps. On the alternate screen a pane segment whose last column holds
  text also continues into the next visible row's segment with the same pane edges
  when that segment starts with text, unless a recorded wrap between those rows
  joins different panes; a row reached this way whose own recorded wrap comes from out
  of view fails the scan closed; these inferred chains carry URIs and paths and stop at 32 rows and
  the view edges. A candidate that reaches a stopped pane edge is refused
  individually, and a pointed unspaced run that reaches one refuses the scan.
  Unrelated rows that exactly fill a pane edge can join into a longer URI; the
  modifier-hover preview shows the full destination before activation.
- Balanced quoted paths retain delimiter cells in safety checks while excluding
  them from the active span. Grouped source locations yield exactly one candidate
  for the pointed member, with the entire anchor/group in the validated span;
  comma/space separators do not initiate activation. No shell expansion occurs.
  Scanner results carry separate display and source byte ranges. A scalar-to-cell
  map assigns one wide character to its lead/continuation pair without duplicate
  byte offsets. Valid wide filename and boundary scalars keep both cells under
  combining/hyperlink/pair-integrity checks.
- Filesystem candidates longer than `clickable_path_max_chars` Unicode scalars are
  dropped; the rest are probed shortest first by scalar count of the displayed
  candidate, with ties going to the earlier start. A tier whose candidates are all
  missing is skipped. In the first tier with any present candidate, a blocked one
  ends the probe with the blocked refusal; otherwise the earliest actionable one
  wins. No candidate depends on a longer literal being absent. The open worker
  repeats the selection over every candidate at or before the selected tier and
  opens only when it still yields the same path and decision, and a new candidate
  at or before that tier drops cached authorization. Only the selected path is
  highlighted; auto-detected text whose candidates all name no file leaves the
  click as an ordinary terminal click.
- HTTP(S) extraction also recognizes explicit `()`/`[]` wrappers across at most
  32 visible hard rows, with the joined URL body capped at 4 KiB. The first fragment must contain the complete
  authority and a path slash; non-final fragments reach the margin and subsequent
  rows share at most eight ASCII spaces of indentation. A matching closer and
  exact whole-URI scanner match are required. This tri-state scan precedes logical
  URI fallback: incomplete owned fragments are inert, unrelated text is untouched,
  and complete destinations use the same preview, span, and fresh activation lookup.
  Unsafe cells, internal whitespace/wrappers, multiple schemes, and mixed wrap kinds
  cannot authorize a join. OSC 8 stays first; filesystem targets never use this path.
- Changes to overlays or window chrome promote damage to the full surface.
  One hovered target carries up to 32 ordered viewport fragments
  (`MAX_HOVERED_URL_SPANS`) in the frame key. OSC 8 fragments join recorded wraps;
  on the alternate screen a fragment also continues into the next row's fragment
  of the same link when, inside one pane, at most two blank cells follow it before
  the pane's right edge and only blank indentation of at most eight cells precedes
  the lower fragment; a rule or border glyph is not blank. Activation opens the stored destination, so this changes
  only the underline. Hover-only changes on the accelerated path damage the old and new
  pane rows, including glyph ink padding, rather than the whole window. Preview
  and other chrome changes retain full-surface damage. Active recoloring folds
  only each intersecting row's fragment columns into its glyph content key; underline geometry emits one clipped
  quad per fragment. A busy event-time lookup preserves the existing hint but
  drops modifier-only feedback when the modifier is released, and requests a
  source-window redraw. Main and child frames resolve hover from their installed
  text and incoming split geometry before presentation.
  URL and path detection reads rows only through `FrameRows`, which serves the
  displayed frame `[view_top, view_top + rows)` and nothing else, not even the wrap
  flag or pane-border glyph of the row just above or below it. A wrap, border
  inference or target that touches a frame edge fails closed where the unread row
  could change the result: on a scrolled-back view a bottom-row segment reaching the
  grid's edge leaves its chain `Incomplete` (on the primary screen every segment spans
  the row, so every plain-text target whose chain reaches the bottom row is refused),
  and the hard-wrap pre-pass treats that boundary as possibly wrapped. `rows_below` answers from the row count alone.
  Each window keeps one `HoverDetectionCache` entry: the detection's key (pane,
  grid identity, pointed cell, `view_top`, `rows_below`, `scrollback_evicted`,
  `screen_epoch`, `size_generation`, alternate screen, OSC 7 CWD revision and the
  three `clickable_*` settings) and each row stamp in the span the scan read.
  A zero grid identity prevents reuse. If the scan consulted an OSC 8 link, the
  cache also checks whether that ID still resolves, even for a cached miss.
  A terminal reset (RIS) can clear the registry without changing the history row.
  Plain text needs no registry lookup. When all checks match, hover reuses the result,
  `PathProbeKey` and row fingerprints included, without reading a cell or hashing a
  row; any difference detects again and recomputes the fingerprints, so a same-value
  repaint, which advances a stamp, yields an equal key and keeps authorization. The
  cache gates the scan only: `apply_target_hover` runs on every lookup, so modifier
  changes, probe completions, previews and frontmost state still apply. Cursor leave,
  `invalidate_path_hover` (pane removal or transfer, config reload, focus, resize and
  palette) and window close drop the entry; theme changes do not. A click never uses
  the cache: it computes its own fresh target.
  A detection run that does happen is linear in the rows it reads with a bounded
  multiplier. The structural bracket parse reads its prefix once as it advances
  (`PrefixScan`) instead of rescanning from its floor at every pair; the URI-wins
  check scans only the run of URL-body bytes around the pointer (`find_url_at`) and
  the overlap check only the hard-delimited segment; span mapping binary-searches the
  ordered scalars; the hard-wrap pre-pass reads a scheme into a fixed buffer; the
  chain stops gathering cells past what the 16 KiB cap refuses; and the hit test
  binary-searches snapped column edges without building them. The `frame_counters`
  hover fields (`hover_lookups`, `hover_detections`, `hover_cache_hits`,
  `hover_rows_read`, `path_probes_submitted`, `quick_select_rows_scanned`) measure
  this, and the `S6/rest` perf variant exercises it.
  Each window retains at most one current-epoch filesystem-probe completion and
  requests a frame to validate it against a fresh target, rather than discarding
  it during parser contention. Clicks always require a fresh lookup, never
  authorization from retained visuals or an unvalidated completion.
  One probe worker serves windows in first-queued order. Each live window keeps
  at most one waiting probe, which only that window's newer target replaces in
  place, so waiting work is bounded by one probe per live window plus the one
  executing. Closing a window drops its waiting probe; a late result for a
  closed window or a stale epoch is discarded.
  Effective per-pane scrollbar opacity is window chrome: its quantized
  pane identity participates in the frame key, and a bucket change damages the full
  surface.
- A degraded wgpu frame with work repaints the full surface. Windows GDI keeps
  whole native transfers, but edited rows, a scrolled pane and the cursor assemble
  and acknowledge rows as a hardware `Partial` does. The CPU write area is one
  rectangle that includes the committed and staged ink of every changed row and one
  pixel more on each side. A skipped row that can draw on it, a missing stamp, a
  changed clean record or an unverified atlas forces full assembly before
  composition. Only
  a successful present publishes the buffer for reuse; a failed transfer clears the
  frame key. Degraded scrollbars snap and
  arm one idle-hide deadline; accelerated scrollbars request bounded fade frames.
- `FramePlan` reports `RenderMode::Noop` for an unchanged key on either presenter,
  or a changed degraded key with no visible work. It does not rebuild or clear
  dirty rows; an unchanged Windows CPU frame may still be reblitted while its
  device accepts work.
- Windows software glyph presentation stabilizes NDC roundoff at integer and
  half-pixel origins before one-to-one raster placement. The row glyph cache keys
  rows by content and projects position-free records at the current slot; a
  software block row is accepted only where each block keeps its rasterized size.
- Every authored quad color is finite premultiplied linear RGBA. Opacity and
  coverage changes scale RGB and alpha together; debug builds validate both quad
  layers immediately before the GPU/software presenter split. Windows software
  quads decode retained sRGB destination channels, blend the same source in
  linear light, encode RGB once, and source-over alpha as linear UNORM.
- Windows LCD text is eligible only for an opaque configured backdrop, effective
  opacity `1`, and either the CPU/GDI presenter or a wgpu device with
  `DUAL_SOURCE_BLENDING`. The effective `off`/`rgb`/`bgr` mode enters the frame
  key. GPU and CPU presenters apply the foreground transform before coverage,
  attenuate destination RGB independently in linear light, and use maximum
  channel weight for alpha. Images and color glyphs have higher branch priority.
- A display-scale transition commits one physical inner size through winit's
  event-scoped writer. On macOS, the observed native size already uses AppKit's
  current backing scale; convert from that scale, not the stored previous event
  scale. Other platforms retain the stored-scale input contract. The target
  preserves logical geometry and the 30×10 terminal minimum; Windows additionally
  caps it to the destination monitor work area (`window_setup/windows.rs`).
  Renderer surface, pane grids/PTYs, IME geometry, and redraw follow the same
  target before the native size commit. No such event reports the scale a window
  opens at, so main, new, torn-out and report windows record their own native
  scale when they are built (`initial_dpi_scale`). The first transition then
  converts from the real scale.

Both native roles admit the owner with `admit_installed_redraw` and call
`draw_projected`. The whole redraw dispatch, including rejection and bookkeeping,
never probes or locks a parser. Test builds check this with `invariants::projecting`
even with counters off. The event loop installs producer publications before redraw.
A busy sibling can retain its last complete text while another pane advances.
A missing or incompatible publication waits for the owner wake, not a timer.

The projected adapter publishes text, terminal facts, viewport and overlay state,
not images. Worker and local capture need no image lock. After text and Sync
validation, a draw takes one nonblocking image list and revision per visible pane
in layout order. A miss drops all earlier lists before arming the owner retry;
no overlay work or damage ticket is spent. The source moves each list into the
frame descriptors and releases it before presentation. Device recovery rebuilds
from fresh lists, not a discarded GPU texture or software frame.

The worker stamps each changed list with the batch generation, grid identity,
screen and size epochs, and synchronized-output state under the store lock.
The draw reads that stamp with the revision. A newer list can lead the committed
text only on the same screen and size, with matching closed Sync state. Otherwise
the draw waits for a compatible publication from the normal flush, reset or
deadline, not a lock retry. Idle eviction alone does not advance the batch stamp.

`DisplayFrame` validates unique live leaves, active-pane identity and zoom
agreement before borrowing visible publications in layout order. The cached layout
can reuse the leaf check only for the same `PaneMap` membership revision. A tab
transfer requires a fresh check even at the same size. The cache holds no parser
or image handles. Each image probe releases the store after taking its list's
`Arc`. A decoder copies the list on write only while a reader shares it.

Each frame takes fresh publication handles. Up to eight entries fit inline.
For 9–256 visible panes the window lends one empty buffer, not a cached set of
handles. An overlapping frame gets separate storage. A rejected or dropped
frame releases every handle before returning storage. Larger lists are temporary.

A missing leaf, duplicate identity, or
active/zoom disagreement is instead `StructuralInvalid`: no partial frame, no render
call, and no new retry deadline. A window latch bounds its `frame_collection` warning
until a complete frame passes media, overlay and ticket validation; layout alone
does not reset it. Debug builds assert the invariant outside unit tests.
A closing tab bar with no live tab is silent `NoLayout`. Structural skips do not write
`last_render` or `retry_not_before`. The owner scheduler consumes the captured
causes and parks every frame-family deadline until a topology/input/visibility/
recovery cause. Worker Output does not unpark, but command maintenance still runs.
The warning latch is independent of parking. The collector adds no timer or redraw.

The producer reconciles the viewport anchor before freezing rows. The active and
per-pane viewports come from the same publication. The validated active index need
not be zero. Focus, selection, copy range, search and selection-count policy changes
stage new overlay demand outside redraw. Only matching prepared state can update
the field, selection and status. A changed surface may request one replacement
for the new geometry during a synchronized hold, not a flush of later bytes.

One `FramePlan` composes the key, mode, damage, clips, and viewport slots from
captured metadata. Copy-mode identity covers every field and quick-select hint
without cloning its owned text. The plan retains visible-pane and dirty-row
metadata, never hidden history or cell rows. `render_snapshot_releasing` assembles
inside a single `SnapshotSource::lend` and releases the descriptors and image lists
before presentation. PTY writes can proceed during both phases.

Each `AckReceipt` names the pane index and ID, revision, dirty and size generations,
screen epoch and rows. The App validates the ordered group and each pane's current
publication and damage ticket. Only complete live-row coverage advances the observed
output generation, and only to the installed generation. Partial coverage can still
retire the rows actually drawn. The producer receives per-row dirty ceilings. A
worker services them on its mailbox wake. For a local producer the App posts a
`LocalViewReleased` ticket after drawing. A failed post returns that ticket without
consuming the pending work. The event handler verifies the ticket before service.

The renderer clears no grid dirt. A frame issues its metadata receipts only when it is
`Presented`, which `finish_successful_frame` follows:

- on Windows CPU presentation, after `SetDIBitsToDevice` returns success;
- on wgpu presentation, after command submission and `queue.present(frame)` are
  invoked.

On both paths the frame's device must also still accept GPU work, as described
under GPU error containment below. The producer checks the exact demand, grid,
size and screen before clearing eligible rows. A newer dirty stamp survives.
A demand change during clearance makes the whole screen dirty again.

`SetDIBitsToDevice` can report failure. wgpu's present call has no result that
reports a later presentation failure. Surface timeout, occlusion, outdated,
suboptimal, and lost results invalidate the frame key without acknowledging dirt.
Typed timeout retries are app-paced; backend occlusion suppresses frames and has
only the Metal availability probe described in [Rendering Modes](Rendering-Modes).
The Result adapter restores those two legacy self-retries. Outdated and suboptimal
surfaces are reconfigured and retain their presenter-owned redraw. A lost surface is
recreated and configured, and a later frame acquires from it only while its
device still accepts work. A `Validation` result stops the device, and that
frame returns an error. None of these acquisition failures clears dirty rows.
Each exit reports a typed `PresentOutcome`, listed under Presentation outcomes in
[Rendering and Fonts](Rendering-and-Fonts).

Grid geometry accounts for retained row allocations, not only visible
`cols × rows`. A material column shrink compacts rows. Adjacent resize changes
keep reusable capacity to avoid repeated allocation. Reducing the scrollback
limit releases excess `VecDeque` capacity. A new width wraps the primary screen's
lines again, history included. Rows whose line fits both widths keep their storage; the
others are rebuilt one row at a time and packed at once. The alternate screen is clipped: each
row's new right edge is checked for a clipped `WIDE` lead, which becomes the resize fill.

Clipboard serialization keeps isolated or incomplete right-edge box drawing.
It removes only a coherent multi-row side that ends in a lower-right frame
corner. On Windows, the clipboard worker gives a successful OSC 52 write of at
most 262,144 UTF-16 units one reassertion 150 ms later. The write reads the
`CF_UNICODETEXT` value it replaces (only when `GlobalSize` reports a block of at
most 512 KiB), checks its binding and replaces the clipboard in one
`OpenClipboard` acquisition. When due, the reassertion writes again only when the
write's binding still holds, no newer clipboard job was posted (any newer job
cancels it), the current block has exactly the snapshot's `GlobalSize` (checked
before `GlobalLock`) and the same UTF-16 units, `GetClipboardSequenceNumber` did
not move during that comparison, and the binding still holds after it. The
comparison and the replacement share one acquisition, so no other program can
change the clipboard between them. A newer, larger or unreadable clipboard owner
is never overwritten, and a clear is never reasserted.

Nested applications under rmux/tmux emit OSC 52 through `DCS tmux` passthrough.
Trusted sessions require both options; `set-clipboard` alone does not relay the
wrapper:

```tmux
set -s set-clipboard on
set -g allow-passthrough on
```

Both options trust pane output. Arbitrary DCS passthrough remains outside
SonicTerm's OSC 52 parser; the multiplexer must validate and unwrap it.

The parser takes some units whole from ground state: text runs, line controls and
short CSI sequences ([Terminal IO and VT](Terminal-IO-and-VT)). A whole-unit path must
leave exactly what the per-byte path leaves: cells, cursor, pending wrap, the character
REP repeats, the output tap and the change counters. It must not run while `vte` holds
part of a character, and its look-ahead must be bounded. `vt_stream_chunks_tests.rs`
cuts streams at different points and compares the results.

CAN and SUB cancel an active escape sequence. The parser resets escape
accounting before a cancelled DCS or APC media sequence can emit a partial
image. A host-cancelled stalled capture discards the remaining payload until its
terminating boundary instead of printing it into the grid.

### GPU error containment

wgpu hands every Validation, OutOfMemory, or Internal error that no error scope
captures to the device's uncaptured-error handler. The default handler panics,
and the release profile sets `panic = "abort"`, so one GPU error would end the
process with every window and shell. `GpuRenderer::new_async` therefore installs
SonicTerm's own uncaptured-error handler and device-lost callback where it
requests a device. Every renderer built from the same `GpuSharedContext` shares
that device's one `Arc<DeviceErrorState>`: containment is per device, not per
window. Every later window reuses the first window's context, so all windows in
the process share one device and one error state.

```mermaid
flowchart LR
    usable["Usable"] -- "Validation, OutOfMemory, or Internal error" --> unusable["Unusable"]
    usable -- "device lost or destroyed" --> lost["Lost"]
    unusable -- "device lost or destroyed" --> lost
```

- `DeviceState` moves one way within a device generation: `Usable`, then
  `Unusable`, then `Lost`. Each device has a process-unique generation number.
  Device loss, including an intentional `Device::destroy`, reaches only the lost
  callback, which records `Lost`; `destroy_requested` is a separate flag set
  before an intentional destroy.
- Production code pushes no error scopes, so every such error reaches the
  handler, which wgpu runs inline on the thread that raised it. The handler and
  the callback take no app, window, or renderer lock and never panic.
- Per-kind counters (`validation`, `out_of_memory`, `internal`, `isolated`,
  `lost`) coalesce repeats. Each transition wakes the app at most once by posting
  `UserEvent::GpuDeviceGenerationChanged` with its generation; callbacks from
  retired generations are ignored, as are posts after event-loop closure.

Every renderer method that issues GPU work runs only while its device is
`Usable` and no destroy is requested. Once the device has stopped:

- `GpuRenderer::new` and `new_with_shared_context` return `Err`, including when
  the device stops during the initial surface configuration or pipeline creation;
- `try_resize` validates the size as before; an accepted size is recorded and
  returns `true` without configuring the surface;
- `set_software_render_degrade` records the flag and skips the surface
  configuration and the GPU atlas-upload rebuilds;
- `set_scale_factor` and `force_rebuild_for_scale` recompute the CPU-side font
  metrics and skip the GPU upload rebuild;
- `allocator_snapshot` returns `None`, and `render_snapshot_releasing`,
  `render_releasing`, `render_with_outcome` and `render` do no work.

Reading device features for the LCD policy is not GPU work.

The releasing render calls check the gate during assembly, right after the empty-pane exit, and report a
stopped device as `PresentOutcome::RenderingUnavailable`, with the device
generation and gate reading. Only the first such outcome on each renderer
carries the stop report: `render` maps it to `Err`, which the app logs once, and
maps later ones to `Ok(())`. Those frames do no work, so dirty rows stay
unacknowledged. A frame presents only if its device still accepts work after submission, and it is
acknowledged, which advances `successful_frame_count`, only if the device still
accepts work after presentation. A frame whose submission stopped the device
drops its surface texture unpresented, and every stopped frame clears
`last_frame_key` and leaves its plan unacknowledged. The pure function
`decide_frame_outcome` maps the three gate readings (before the frame, after
submission, after presentation) to `DeviceFrameOutcome`: `NotStarted`,
`SubmittedNotPresented`, `PresentedNotAcknowledged`, or `Presented`. The Windows
CPU presenter obeys the same stop. Its reblit of an unchanged frame passes the
same gate: it presents only while the device still accepts work, a stop observed
before or during it clears `last_frame_key`, and it never advances
`successful_frame_count` or acknowledges a plan.

Some wgpu paths are fatal whatever handler is installed. Production code never
polls the device or the instance, uses no render bundles, and acquires only from
a successfully configured surface. `WeztermPipeline` creates its uniform buffer
with `create_buffer`, not `wgpu::util`'s `create_buffer_init`, whose `expect`
panics when the buffer is invalid. `mapped_upload.rs` creates buffers already mapped
with the same call and writes one only if its mapping is available, so a refused buffer
also reaches the error handler. These rules avoid the fatal paths found in
the pinned wgpu source. They do not prove that the backend never panics: the
test fault hook's bounded poll and wgpu's own destructors keep exceptional fatal
paths.

An explicit MCP `screenshot` enables `COPY_SRC` on the retained GPU texture for
that renderer, including after a trim or resize. The request forces a full frame.
Only after presentation does `frame_capture.rs` copy the requested physical
rectangle into its own buffer and start `map_async`. While the map is pending,
a bounded timer submits an empty queue batch every 10 ms to drive callbacks even
when no frame is due. Only a successful callback permits `get_mapped_range`;
the loop copies the rows, drops the view and unmaps the buffer. These two mapping
calls, and one reviewed call in each of three functions of `mapped_upload.rs`, are the
narrow exceptions to the source check. The device gate covers the
copy, submission and mapped access. No device poll is needed. Device loss, a
presenter switch or a two-second timeout abandons the capture. A GPU texture
without `COPY_SRC` is refused before encoding a copy. Windows GDI copies the
presented CPU frame instead. The MCP worker encodes the PNG outside the event loop.

The consequence is deliberate: one wgpu error in any window stops rendering in
every window, because the windows share the device and the owner of an invalid
object cannot always be proven. PTYs, input, sessions, and
window lifecycle keep working. There is no GPU-drawn notice, and whether the last
presented pixels stay visible is up to the OS and driver. On
a current-generation device-state event or the legacy `GpuDeviceStateChanged`,
the app requests a redraw of every window whose renderer refuses work, so each
renderer observes the stop once. The recovery adapter checks the installed
renderer snapshot: only a usable, non-destroy-requested, different device
generation clears that owner's stopped state, unparks it, and queues at most
one visible redraw. A `DeviceRecovered` cause alone cannot clear a stopped
generation; a repeated recovery event does not request another frame. The warm
pool creates no renderer while the
main window's device is stopped, and creating a renderer on a stopped shared
device fails immediately, so there is no creation retry or relog loop. A tear-out
onto a pooled spare whose device stopped is refused before the spare is taken:
the spare stays pooled, the source window keeps its tab, and the refusal logs
once, as a fresh destination does when its renderer cannot be created. A
destination whose device stops while it is being sized is discarded and the
source restored. Commit checks the device again after native drop-target
registration, before transferring pane ownership or revealing the window; a
stop revokes that registration, discards the hidden destination, and restores
the source, including its last tab. A recorded loss starts bounded recovery of
the shared context; an unusable device without loss stays stopped. All live and
warm renderers are rebound in one event-loop callback, and any partially
committed candidate is stopped before dispatch resumes. Dirty revisions remain
unacknowledged until actual presentation. [Rendering Modes](Rendering-Modes)
describes retries, disposal and stability limits. Startup still fails when no
device can be created, and CPU atlases remain the source of truth.

`#[doc(hidden)] GpuRenderer::__inject_gpu_fault(GpuFaultKind)` is compiled into
every build, so a test can raise each fault in any build:

| Fault kind | Effect |
| --- | --- |
| `IsolatedOperation` | `create_buffer` with an empty usage inside an explicit Validation error scope; logged as isolated, the device stays `Usable`, and a later frame still presents |
| `RetainedResourceCreation` | arms the next glyph-upload rebuild to create an invalid texture |
| `FrameValidation` | records an invalid command in every later frame |
| `DestroyDevice` | sets `destroy_requested`, calls `Device::destroy`, then polls with a 5 s bounded wait so the lost callback runs |

The release runtime smoke's default and `frame-validation` scenarios disable
recovery to prove containment and PTY liveness on a stopped device. Its explicit
`device-recovery` scenario instead destroys the shared device with two live
windows and one warm renderer, requires one replacement and a fresh marker in the
visible viewport presented by the replacement generation from both original PTYs,
replays an old-generation wake through the event-loop queue, and rechecks the
committed generation and request count during final release. It releases the
child and shrinks the warm pool through production maintenance. Recovery-oracle
failures use exit code 19; startup failure codes are unchanged. The 24 s phase
deadline begins after initial presentation; the 30 s process watchdog includes
startup and may expire first. Logs distinguish `phase-deadline` from `watchdog`
and identify the active stage. These are native API observations, not pixel or
scanout proof.

For a local macOS hardware run, select the scenario explicitly through the
canonical wrapper; an inherited scenario variable is deliberately removed:

```bash
WGPU_BACKEND=metal python3 scripts/native-smoke-runner.py \
  --timeout-seconds 45 --scenario device-recovery \
  --state-dir /tmp/sonicterm-recovery-state \
  --log-file /tmp/sonicterm-recovery.log \
  -- target/release/sonicterm-mac --runtime-smoke
```

Use fresh scratch paths for each run and the binary from that exact source
build. The wrapper preserves `HOME`, removes inherited `NO_COLOR`, and returns
the scenario's exit code. Local Metal evidence does not satisfy another
platform's native acceptance, and this command does not claim CI execution.

Retained-resource and destroy phases require a fresh stopped `RedrawRequested`
refusal for the faulted main window and device generation, with the expected
`Unusable`/not-destroyed or `Lost`/destroy-requested state. The smoke-only observation
counter is frozen before each injection and advances at the stopped boundary,
even after the renderer's one-time error has been reported. It is not a render
attempt. Both phases still require a new shell marker, frozen present/successful
frame totals, a 250 ms quiet interval, and the original 5 s phase deadline; destroy
also requires a loss record. `FrameValidation` still requires an actual renderer
call, so refusal observations alone cannot satisfy it. The bounded 25 ms smoke
probe adds no normal-session heartbeat or frame assembly on a stopped device.

The hook's isolated scope and bounded poll are the only error scope and the only
device poll outside tests. On Windows, the doc-hidden
`GpuRenderer::__stop_device_before_cached_present` stops the device just before
the next cached CPU reblit, the one checkpoint that no production GPU call
reaches, so a native test can pin that gate.

### Atlas and font invariants

The CPU glyph atlas grows by doubling up to 2,048 × 2,048 BGRA8 pixels, about
16 MiB. Its metadata holds at most `MAX_ATLAS_ENTRIES = 16,384` entries,
including blank and missing sentinels. Growth copies resident pixels in place,
recomputes their UVs and advances the atlas identity without rasterizing
anything again. `GlyphAtlas::grow_to` accepts only the growth policy's next
doubling: a fixed atlas, an atlas at its maximum, and any other size are
refused without changing the atlas. Only the glyph atlas grows. A reset clears
it in place at its size; a covered-window trim may also shrink a grown atlas back
to its start (`GlyphAtlas::shrink_to`), which clears it into a smaller buffer.

On a miss, the atlas uses reclaimed rectangles before its shelf packer. Under
metadata or packing pressure, a growable atlas below 2,048 grows first; at
2,048 or the entry cap it deterministically evicts the coldest quarter.
Frame and preedit validity use the exact tuple of device generation, renderer-owned
allocation generation, atlas-local content identity and growth count, not the
resettable eviction count. When this stamp changes during assembly, the renderer
discards the frame before presentation and requests one retry without
acknowledging the grid. A change caused only by growth (same device, same
allocation, no eviction, more growths) keeps the atlas: the retry drops the
UV-bearing caches and recreates the texture at the new size, and eviction stays
enabled. Any other change, including a growth and an eviction in one assembly, a
reset or a replacement, resets the atlas in place, invalidates UV-bearing caches
and disables eviction until one frame presents successfully. That presentation
re-enables eviction and keeps the rows the recovered frame admitted: only
complete rows enter the row glyph cache, and any later eviction changes the
identity they are checked against. Only the preedit output (`PreeditGlyphCache`) is
dropped, because chrome layout keeps a run whose glyph the retry refused. Diagnostic eviction
fields remain actual counts, and reset/replacement has a distinct reason.
The glyph texture is resized after the frame source releases its assembly inputs
and before any present, so a grown atlas never syncs into a smaller texture and
recreating it never blocks PTY parsing.

Each frame that grew the atlas starts a growth episode. The frame counters count
`glyph_atlas_growths` at every end-of-frame check, and the next successful
present records the episode's `atlas_growth_to_present` time. An episode that no
frame can present any more is counted in `atlas_growth_abandoned`: when the
device stops (including the App's stopped-device path, which renders nothing),
before a rebind replaces the device, and when the App settles a window's
statistics for retirement or exit. That settlement is idempotent, and `Drop`
repeats it as a fallback that then adds nothing. A reset in place keeps the
device, so it abandons nothing.

The image atlas starts as a 1 × 1 placeholder and is promoted to a fixed
2,048 × 2,048 allocation; after promotion it never grows.
The private `atlas_lifecycle` child of `core` owns those transitions and the existing
upload gates. `FrameBatches` groups only borrowed slices of the owned batches;
frozen pane descriptors stay with assembly. Receipt settlement follows presentation.

`RowGlyphCache` holds one entry per `(pane id, content key)`, validated by atlas
content identity and, for software block rows, by each block's size at the
current position; only complete rows are admitted. Each assembly pass starts
with one `begin_frame` that releases undrawn and resized panes; each pane pins
its committed slot keys and every row it will emit before its first admission,
stages each emitted slot's key, and commits the stage through the settlement
seam only when the frame presents. Per-pane quotas (`4 × rows` entries,
`4 × rows × cols` cells of payload) evict unpinned rows, oldest first; the
renderer-wide 448 MiB payload and 64 MiB tracking budgets refuse admission or
leave a pane untracked, so its retention never exceeds the 512 MiB envelope.
Dirt drops no glyph row. `LineQuadCache` holds one entry per `(pane id,
absolute row)`, validated by its row hash, with about four times the sum of
visible rows; every assembled frame, `Full` or `Partial`, drops absolute row
`scrollback_len + r` for each dirty live row `r` of each pane on the surface, on
screen or not, as one keyed removal, and it clears at capacity. Font, theme,
scale, surface resize and atlas replacement invalidate both caches. Retention
counts allocated table buckets, slot and pin vectors and every nested vector's
capacity. Ordinary clearing leaves table capacity reusable, so bounded churn
forms a high-water envelope rather than a flat byte line. When a pane leaves a
renderer, one event-loop-owned operation removes its glyph-cache entries and
slots first and its quad-cache entries second, preserves peer hits, then asks
each table to shrink. No concurrent retention snapshot can observe only half
that ordered eviction.

Every glyph a row or a chrome layout should draw but cannot is reported. In a
terminal row, a shaped glyph with a real id is listed in the frame's missing
characters (`last_missing_tofu()`) and keeps its row out of the cache when the
atlas refuses it, when it rasterized nothing (the missing sentinel), or when its
tile is larger than the atlas can ever place (a zero-area sentinel marked
`GlyphInfo::oversize`). A character-fallback glyph (the ASCII fast path and a
shaped glyph with id 0) draws tofu and is listed missing when the atlas refuses
it or caches it as missing; its oversize sentinel is skipped like an empty
glyph, records nothing and leaves the row complete. Chrome layout notes an
oversize glyph as missing chrome, as it does a missing one. A tab title is reported by its final drawn outcome alone: a title
whose whole text never shaped is reported once at the title-draw boundary; a
cut that did not shape while fitting is shaped again at draw time, and only that
retry reports it if it fails; a title that drew, including one whose ellipsis
failed to measure, and every kept title report nothing. An intentionally empty
glyph, such as a space, records nothing, and its row stays complete. The glyph
working-set helper lists an oversize required tile in `oversize_required`,
beside `raster_failed` and
`unresolved_chars`; all three count as incomplete required glyphs.

The inline-image atlas starts as a 1 × 1 CPU/GPU placeholder. It promotes to a
2,048 × 2,048 atlas when renderable media appears. After 240 rendered frames
without inline media, it returns to the placeholder. It also returns to it
without a frame 30 s after renderable media was last visible: an idle visible
window collects `DueCause::ImageAtlasRelease`, and servicing checks again that
the window is still idle (no deferred frame, no request in flight, no pending
cause). A stopped device releases only the CPU atlas, and recovery sizes the
GPU mirror from it. Text and image atlases are
separate so image pressure cannot evict text glyphs.

The image atlas has a fixed capacity and no eviction, because instances already
emitted in the frame hold tile coordinates. Residency follows the visible
placements, not the retained-media hash, which scrolling does not change. When
`emit_visible_inline_images` skips a visible image, it truncates this frame's
image instances, resets the atlas in place and emits the visible set once more,
newest first. `FullImagePack` records a set that still did not fit together with
the atlas identity it was packed into, so unchanged frames neither reset nor
upload again.

On Windows degraded presentation, the full CPU atlases remain available while
GPU atlas textures become 1 × 1 placeholders. Returning to wgpu presentation
recreates matching textures, resets atlas state, invalidates UV-bearing caches,
and forces a full redraw before sampling the new textures.

Weight adjustment follows face selection for every monochrome style and fallback.
At a fixed size/DPI it changes coverage only: cell pitch, baseline, bitmap bounds,
bearings, and advances stay fixed. Color artwork is excluded. Windows disables
DirectWrite grid fitting and routes color-capable faces through FreeType.

DirectWrite subpixel tiles remain native linear BGRA coverage in both the CPU
atlas and the GPU unorm coverage view; no hidden contrast curve precedes the
explicit `weight_scale` control. They must never pass through the color-rectangle
conversion or the sRGB color view. Alpha remains the maximum RGB coverage so
ineligible and `off` presentation has a deterministic grayscale value. Changing
LCD mode is presentation-only and must not rebuild or reinterpret either atlas.

Font discovery, shaping, and rasterization stay separate from renderer policy.
Generated FFI bindings remain in their wrapper crates. Malformed, missing, or
out-of-range variable-font metadata falls back to base OS/2 weight and width.
FreeType embedded bitmap strikes are checked against the 2,048-pixel and 16 MiB
glyph allocation limits before pixel decoding. BGRA crop bounds are half-open:
all nontransparent ink survives, and removing `(crop_x, crop_y)` changes bearings
to `bitmap_left + crop_x` and `bitmap_top - crop_y`. Fully transparent nonempty
rasters retain their dimensions, metrics, and valid blank atlas representation.

Crash history intersects the selected filter with a DEBUG ceiling and an
explicit payload-exclusion predicate, including original log-facade targets.
Owned variable retention is bounded by 50 records, 4 KiB per record including a
256-byte target limit, and 64 KiB in aggregate. Formatting stops within those
bounds; panic payload and summary each have a separate 4 KiB limit. Fixed record
metadata is count-bounded. Backtraces and allocations inside arbitrary producer
formatters are outside these guarantees; this is not generic secret sanitization.

The hidden warm-window pool defaults to one. Zero disables it. Normal hardware
accepts at most five. An actual software adapter or resolved degradation caps
any nonzero target at one. A live config reload clears the pool; later
`about_to_wait` passes rebuild it one entry at a time.

### PTY and native-thread invariants

Terminal input enqueue is non-blocking. `PtyHandle::send_input_nonblocking`
uses `try_send` on a 64-message channel that holds at most 64 MiB. A message over 16 MiB, a full queue,
or a disconnected writer returns `PtyInputError` with the original bytes. The
app drops the payload and posts metadata-only `UserEvent::PtyInputRejected`,
logs the pane, current window, typed source, and concurrent queue/writer
observations, and notifies that pane's window if it still exists. It does not
replay refused discrete bytes automatically. Before admission, pointer motion
coalesces in a fixed 64-byte pane slot; queue saturation retains its latest
position for a non-rendering retry. Following discrete input combines the pending
position into one admission when it fits; otherwise it supersedes that position.
Changed mouse profiles invalidate the pending slot; unavailable profiles defer
motion-only retries, while discrete input supersedes unvalidated motion. Queue occupancy excludes the active native
write/flush, whose phase, size, elapsed time, and progress are observed separately.

Pointer handlers read a pane's mouse modes without its parser lock. After each
parse the VT worker stores `Parser::pointer_input_snapshot` in the pane's
`pointer_input` byte (tracking in bits 0-1, report format in bits 2-4, alternate
screen bit 5, application cursor bit 6, focus reporting bit 7); pane construction and the parser
test hooks store it too. One `Relaxed` store keeps the bits coherent. No freshness bound is
needed, because pointer events and mode changes are already unordered: a move
during a parse routes with the last completed parse's modes. The main and child
motion, wheel and press routes read that byte for protocol selection, and a focus
change reads it to decide whether to send a report. Local scrolling only tries the
parser lock; while the VT worker holds it, the scroll moves from the newest history
position the viewport anchor or the published display view knows, and the next
measurement corrects it. A focus or a key also only tries the lock to end a pane's done
and error records. When it is busy, a later event ends the records that were held at
that moment, wherever focus is by then; one that arrived afterwards stays. Grid resize still takes the lock. Scrollbar
motion only probes it. On a miss the producer resolves the last requested position.
The window validates the press before accepting that exact replacement outside redraw.
The press pane, parser, tab activation, owner epoch, grid instance, screen, size
and viewport writes must still match. Eviction alone rebases the projection;
a deliberate new pin or release supersedes the pending target.

Each pane has one `output_outstanding` token, an `Arc<AtomicBool>` its VT worker
shares, which travels with the pane across transfers. A targeted flush swaps it to
`true` (`AcqRel`) and sends `UserEvent::PaneOutput` only when it was clear; a send
the event loop refuses stores `false` (`Release`). The event loop finds the pane in
the window that holds it now (pane ids are never reused, so a retired pane's late
event finds nothing and does nothing), swaps the token to `false` (`AcqRel`), then
immediately samples the dispatch clock once before checking output generations.
If a quiet synchronized-output timeout shared the queued event, that sample is
at or past the deadline, so the ready view can release its slot without another
PTY write. Both sides change the token by read-modify-write, so whichever comes
first, either the service reads the generation of the suppressed batch or the
later flush sends a fresh event. At most one `PaneOutput` per live pane is queued.

A PTY child's identity is its pid plus a start token, captured once at spawn while
the child is unreaped: the macOS `pidinfo` start time, or Windows `GetProcessTimes`
on the retained child handle; other platforms capture none. `exit_observed` is
published (`Release`) before anything can release that identity. `has_exited`
peeks with non-consuming `waitid(WNOWAIT)` and returns without waiting while the
child runs; a pending exit is published before the consuming `try_wait`. The exit
probe publishes before signalling the group, and termination, `kill`,
`into_teardown` and drop publish at entry. A live child is never marked exited by
a peek.

Foreground processes are sampled off the event-loop thread. Frames and the Windows
timer only set demand and read each pane's cache. One `sonicterm-fg-probe` thread
per App, started at first demand, samples the panes that want a sample and stores
the newest result per pane in a shared map. One process-table snapshot serves the
batch, and each walk follows a parent-to-children index built from it once. On macOS
it reads every pid's start token before the snapshot and again after. The
event loop drains the map on `ForegroundProbeReady` and accepts a result only for
a live pane registered with the same start token whose child has not published
exit. A failed spawn or a dead worker enters `Unavailable` once, with one warning;
demand then resolves synchronously to no process. Dropping the App sets
`shutdown`, clears the map and drops the wake sender, so a buffered wake exits
without probing.

The macOS snapshot retains each process's group and, when readable, its tty and
foreground group. Restricted full BSD metadata falls back to the short BSD
record for parent/group links only. The root wins when it owns the foreground
group. Otherwise, reachable members of that group rank by terminal-facing stdout,
then stdin, then group membership; permission-denied descriptors remain eligible
in their descriptor tier. Within a tier, deeper processes win, then higher pids.
Descriptor matching requires a character vnode on the root's valid tty device.
All native records require exact returned sizes and checked pid conversions.
Unavailable metadata uses the ordered deepest-descendant fallback; unreadable
executable paths fall through the ranked candidates. Linux and Windows keep
their own existing probe behavior.

PTY resize is fallible and its cache is success-only. The callback holds the
native call and the last applied size, in cells and pixels, behind one lock, so native
resizes are serialized and the cache records the last successful native call. A
zero axis is refused as an `InvalidInput` error before the native call and
before the cache changes; a request equal to the last *applied* size is skipped;
only a successful native call caches a size. A failed request is therefore not
deduplicated away — the next identical request reaches the native call again —
and the last successful size stays cached. The first request always reaches the
native call, because the cache starts empty rather than seeded from the spawn
dimensions.

The host first resizes the grid through `Parser::resize_for`, which wraps lines again and
keeps the newest rows ([Terminal IO and VT](Terminal-IO-and-VT)), and moves what the window
holds by row and column with it (`resize_anchors.rs`). Grid
bounds apply, and an effective row or
column change clears parser-owned scrolling margins without homing the cursor.
Duplicate-size relayouts preserve partial margins. The grid is never rolled back
when the native call fails: the pane keeps the requested geometry and only the
child's view of it lags.
`PaneState::resize_pty` reports the failure once per failing run — first failure
logged with pane id, requested columns and rows, and error, then silence until a
success clears the latch. The latch gates the log line only. Warning suppression
never suppresses a resize attempt; an invalid size and a successful duplicate
are decided at the IO boundary, not by the latch.

The PTY reader uses a reusable 64 KiB `BytesMut` allocation. On Unix, `GatherReader`
joins full reads into one chunk of at most 64 KiB and returns at the first short read or
a short run of empty ones, so nothing waits for more output. The reader sends
`PtyOutputChunk` views through a 64-slot channel. A full channel blocks the
reader and lets the operating system apply back-pressure; output is not dropped.

A pane VT worker locks its own parser to advance VT state, snapshot modes,
freeze display text or clear acknowledged rows. It moves the owned VT events out of that guard,
then handles clipboard and command events, decodes or resizes inline media, and
updates retained stores after unlocking. Main-born and child-born panes use the
same host-event processor. Tear-out changes the shared redraw `WindowId`, so the
worker follows the pane without retaining `Arc<Window>`.

Native frame counters distinguish valid snapshot collections, pending publications
and busy image stores. Native redraws add no parser waits, custody intervals or
UI guard spans. Those fields remain available for guarded comparisons. VT workers
still record each section's lock wait as a nanosecond total beside its histogram.
The totals do not attribute worker waits to individual frames.

Desktop shells collect these totals without retaining raw records. An `App`
constructed directly with counters enabled, or a caller that forces counters on
before the first window or pane, also records raw guard data for an offline join
in `guard_correlation.rs`. In this mode each pane's VT worker registers its section in
that pane's log before the `before_lock` read, outside the parser-guard scope,
and publishes it with the section counters' own `before_lock` and `locked_at`
reads. A section that unwinds is abandoned after its parser guard drops, so the
log mutex is never taken while a parser guard is held. Optional S13 release
bounds share the section identity and swap under that same mutex. Release bounds
are logged after the take, separately from V1. The native UI miss list is empty.
See [Logging](Logging). Each buffer is allocated before recording and again before
each take, so recording never allocates. A record that does not fit is counted, a located one adds a loss
interval, and nothing is overwritten. Section, collection and take sequences stop
at `u64::MAX`, and a refusal issues no identity. Every time counts from one
process-wide clock epoch, set on first use; a time that cannot be converted is
counted as unlocated. `App::take_guard_correlation_v1` swaps each log under its
own mutex and never takes a parser lock. It returns `GateOff` without raw recording,
even if totals are enabled, and prunes a closed log once it is drained with nothing pending. The App
correlates nothing itself.

`PtyHandle::into_teardown` publishes closing and transfers the owned payload
without native waits. Reserved panes enqueue to the App's single reaper driver;
slotless retirement retries admission once, then uses explicit synchronous
fallback. Live pane transfers move their reservation with the PTY. Direct
fixture drops keep bounded inline cleanup rather than using an App supervisor.

Every pass starts with cancellation, synchronous-I/O cancellation where
supported, and child termination. On Unix, `waitid(P_PID, ..., WEXITED | WNOHANG |
WNOWAIT)` observes natural exit without releasing the session id. Teardown kills
the original process group and repeatedly kills active members of the same
session, closes the master, waits for reader and writer, then reaps the leader.
Failed termination prevents reaping, preserving the session identity. Child and
master locks and IO joins use bounded waits; a phase timeout does not skip later
phases.

Windows cancels reader and writer on grant-backed workers under one 500 ms
shared deadline, then waits up to 500 ms for each IO thread. A cloned reader
on `sonic-conpty-drain` drains concurrently with `sonic-conpty-close`; each has a
2 s wait budget. Unfinished handles stay owned for later joins. Native values
remain in shared recovery slots until their worker starts, so spawn refusal
preserves payload and permits. A drain refusal never destroys the undrained
master. Slotless cancellation uses the bounded fallback entry and holds an opaque
counter token until the actual duplicate closes. Native termination checks the
same retained process handle, never a newly opened numeric PID.

Completion counts successful phases once, publishes the final flag with
Release/Acquire, and sends a bounded wake hint. The observer separately checks
actual thread exit without waiting on the payload lock. Only whole completion
and joined workers release custody; channel disconnection and intermediate
phase success do not. Explicit phase failures return `Failed`, wait expiry
returns `TimedOut`, and neither releases the charge. Final incomplete custody
moves intact to `UnresolvedSink`. `PTY_TEARDOWN_TAIL_BOUND` derives from the
configured phase wait budgets; it is not proof that detached external clients
have exited. Windows still-attached cleanup does not promise forced termination
of detached descendants or custom clients that refuse close notification.

One driver owns normal runs and shutdown runs. It collects completed retained
custody and rechecks control/readiness after every wake, timer and run return.
Complete-but-unjoined custody gets a 50 ms recheck; idle or sink-only custody does
not poll. `App::finish_session` retires every window, including hidden main,
before closing admission and caches its terminal disposition. Shared shell
returns `ShellRunResult` with the original run result and independent teardown
settlement. Only a clean report with no sink entries, open fallback duplicates
or detached driver permits a clean-session marker.

Teardown adds no synthetic input: destroying the writer contributes nothing to
the child's input stream. Ordinary terminal input and parser-generated replies
are unchanged, since replies are legitimate input the terminal produces. That is
an invariant of writer *construction*, not of teardown ordering: a writer's
destructor is part of the child's input stream, so `pty_writer` decides it once
per platform rather than at the spawn site. Unix writes through an
`F_DUPFD_CLOEXEC` duplicate of the master descriptor, whose close is silent. The
master and the reader's and writer's duplicates share one open file description, and
`pty_gather.rs` makes it `O_NONBLOCK`. Every read or write of them can return
`EAGAIN`, so only `GatherReader` and `WaitingWriter`, which sleep in `poll`, may use
them. `FD_CLOEXEC` is a per-descriptor flag set
on each duplicate alone. The writer's lifetime is independent, so it keeps delivering
after the master is dropped. A Unix master exposing no descriptor is an
`Unsupported` error; there is no fallback to `portable-pty`'s Unix writer, which
writes a newline and `VEOF` when dropped whenever the line discipline reports
one. Windows keeps that crate's writer, whose ConPTY destructor writes nothing.

The verification boundary is the child side of a real PTY. `pty_tests.rs` opens
a pair, puts the line discipline in raw mode with an explicit nonzero `VEOF`,
and asserts that precondition through the *master* — the descriptor the upstream
destructor reads — because a zero `VEOF` would suppress the synthetic write and
make every later assertion vacuous. Each of the four ways the writer thread can
end — cancellation, input-channel disconnect, a failed native write, a failed
native flush — consumes its typed bytes first, requires the thread to have
exited on its own before joining, and then requires the child-side stream to be
empty. Proving exit matters because an expired shutdown wait retains the writer's
native custody, so an empty stream alone would not prove its destructor ran. Write and
flush failures are injected by a test-only wrapper that owns the real production
writer, so the production destructor still runs; the child side is never closed,
so an empty result means nothing was sent rather than nothing could be read.
Separate tests assert the duplicate is close-on-exec and outlives its master,
that an explicit Ctrl+D still ends a canonical shell whose readiness was proven
by a marker it had to execute to emit, and that dropping a handle reaps both the
shell leader and a background descendant of its session within a bounded drop.
The no-fallback contract has its own test: a master double exposing no
descriptor must make `pty_writer` return an `Unsupported` error, with the
double's `take_writer` never called. A live PTY always exposes a descriptor, so
nothing else reaches that branch, and a silent fallback would restore the defect
with every other test still green. These are Unix-gated: they compile to nothing
on Windows.

### Release verification boundary

Root `Cargo.toml` `[workspace.package]` is the version source. The release
workflow starts for tags matching `v[0-9]+.[0-9]+.[0-9]+*`. It first peels the
tag ref to its commit, then requires that commit to be in `origin/main` history
and an exact completed successful `Main CI` push run to exist for it. It continues
only when
`prepare-release-assets.py check-version` parses the tag as a semantic version,
finds that version on every workspace package, and the normal source-consistency
gates pass.

The workflow builds five required package tuples:

| Platform | Architecture | Package |
| --- | --- | --- |
| macOS | `aarch64` | `.dmg` |
| macOS | `x86_64` | `.dmg` |
| Windows | `x86_64` | `.msi` |
| Linux | `x86_64` | `.deb` |
| Linux | `x86_64` | `.tar.gz` |

Each package has a typed JSON fragment. Consolidation requires all five tuples,
rejects duplicate names or tuples, recalculates hashes, and rejects unregistered
`.dmg`, `.msi`, `.deb`, and `.tar.gz` files in `dist`. It emits
`release-assets.json`, deterministic `SHA256SUMS.txt`, and
`release-upload-paths.txt`. The release action uploads only the paths in that
list.

The Windows CI test shard runs:

```bash
cargo test -p sonicterm-gpu --test windows_warp_allocator_baseline -- --nocapture
```

The gate requires WARP and allocator reporting. Production reserved bytes must
be below 64 MiB. The largest block must be below 128 MiB. The
`MemoryHints::MemoryUsage` candidate must reserve fewer bytes than the
`MemoryHints::Performance` control under the same allocations. Release requires
an exact successful `main` CI run for the tag commit before `build-windows`
starts, so a failed gate blocks the MSI and publication without being rerun at
tag time.

Linux package verification builds both `.deb` and `.tar.gz` layouts. The runtime
smoke runs them on X11/Xvfb and Wayland/Weston with Vulkan/lavapipe. Like the
macOS and Windows binary smokes, it requires native window and renderer/device
creation, a platform-shell PTY marker observed in the live grid, a later native
presentation, and default warm-renderer create/report/adopt/release with the
process renderer count restored.

macOS packaging verifies binary architecture and the app's ad-hoc signature.
Each just-built macOS architecture and the just-built Windows executable must
pass the shared native runtime smoke before packaging can advance. For each
macOS architecture, package verification mounts the DMG, copies its app into an
installed layout, and runs that executable's runtime smoke with Homebrew access
denied. The workflow does not perform Developer ID signing, notarization, MSI
signing, or MSI install-run; those remain outside the verified release boundary.

Release validation requires an exact completed successful `main` CI run for the
tag commit, then validates every workspace package version and the release-asset
tooling. It does not repeat the source, unit, integration, documentation,
platform-runtime, allocator, coverage, or normal-CI package gates. The platform
jobs start directly from that provenance boundary and perform only native
release builds, native binary smokes, package validation, MSI metadata validation,
and installed-DMG and Linux package smokes. Release Rust target builds do not read or write Rust caches; the Windows
job may restore the vcpkg binary cache published immediately by normal CI.

Test instrumentation stays out of release binaries. `sonicterm-app`'s
`test-support` feature gates every `__test_*` hook and `test_*` App field that
only its unit and integration tests read, with
`#[cfg(any(test, feature = "test-support"))]`. The crate turns the feature on
through a dev-dependency on itself, so only its own test and example builds see
it; a release build of `sonicterm-mac`, `sonicterm-windows` or `sonicterm-linux`
compiles none of those items. `sonicterm-mac` and `sonicterm-windows` turn the
feature on in their own dev-dependencies, so their tests and examples may call
gated hooks too. Hooks that this crate's examples (the perf comparison overlays
the harness onto an older base, so it never gets the feature), another crate's
production code, or this crate's production code call stay ungated. The source
test `test_hooks_are_gated_unless_an_example_or_production_reads_them` reads each
crate's `Cargo.toml` to tell which callers build with the feature, and fails when
a hook or field is ungated without a listed reason, when a listed hook has no
remaining caller built without the feature, or when such a caller uses a gated
hook. `sonicterm-mcp-server` has a `test-support` feature of its own, for the
fixtures and private steps the App's tests share; only `sonicterm-app`'s
dev-dependencies turn it on.

### Source and check map

| Contract | Primary source or check |
| --- | --- |
| Heap-truth tests | `crates/sonicterm-{grid,io,vt,app,resource,text}/tests/` |
| Resource inventory and baseline | `scripts/test-resource-inventory.sh`, `scripts/test-resource-baseline-evidence.sh` |
| Damage and present completion | `crates/sonicterm-gpu/src/core.rs` |
| GPU fault smoke phases | `crates/sonicterm-app/src/app/runtime_smoke.rs`, `crates/sonicterm-app/src/app/event_loop.rs`, `crates/sonicterm-app/src/app/window_event.rs`, `scripts/native-smoke-runner.py` |
| GPU error containment | `crates/sonicterm-gpu/src/{device_errors,core,present,wezterm_pipeline,mapped_upload}.rs` |
| Glyph atlas and row caches | `crates/sonicterm-text/src/{glyph_atlas,row_glyph_cache}.rs`, `crates/sonicterm-gpu/src/row_quad_cache.rs` |
| PTY gathering and waiting | `crates/sonicterm-io/src/pty_gather.rs`, `crates/sonicterm-io/src/pty_gather_tests.rs` |
| PTY teardown | `crates/sonicterm-io/src/pty.rs` |
| Where a stream is cut | `crates/sonicterm-vt/src/vt_stream.rs`, `crates/sonicterm-vt/src/vt_stream_chunks_tests.rs` |
| What a row remembers about its cells | `crates/sonicterm-grid/src/line_tail.rs`, `crates/sonicterm-grid/src/line_tail_tests.rs` |
| Pointer modes without the parser lock | `crates/sonicterm-vt/src/vt.rs` (`PointerModes`), `crates/sonicterm-app/src/app/{pane_state,spawn_pane,window_pointer,child_window_pointer}.rs` |
| Exit publication and process identity | `crates/sonicterm-io/src/pty.rs`, `crates/sonicterm-io/src/pty_tests.rs` |
| Foreground-probe worker and result map | `crates/sonicterm-app/src/app/fg_probe.rs`, `crates/sonicterm-app/src/app/fg_probe_tests.rs` |
| Pointer gestures without window-wide dirt | `crates/sonicterm-app/src/app/window_state.rs` (`TopologyDirt`), `crates/sonicterm-app/src/app/window_state_tests.rs` |
| Owner and charge ordering | `crates/sonicterm-app/src/app/{mod,owners,window_state,retention}.rs` |
| Release asset contract | `scripts/prepare-release-assets.py`, `scripts/test-release-assets.sh` |
| Release job graph | `.github/workflows/release.yml` |
