# Memory

[简体中文](Memory-zh-CN)

Use the table below to find a memory limit and what happens when it is reached.
For a growing process, compare consecutive samples using [Logging](Logging).
This page explains what those figures count; protocol and atlas details are in
[Terminal IO and VT](Terminal-IO-and-VT) and [Rendering and Fonts](Rendering-and-Fonts).

### Resource limits

| Owner | Exact bound | Behavior at the bound |
| --- | --- | --- |
| Grid geometry | axis ≤ 4,096; one visible screen ≤ 524,288 cells; history ≤ 250,000 rows (`MAX_SCROLLBACK_ROWS`) | dimensions and requested history are clamped |
| Grid retained storage | `MAX_GRID_CELLS × size_of::<Cell>()`, about 24 MiB on the current build, shared by visible rows, history, the saved primary and grid views; a history row is charged its stored cells and indexes, not its width | compact row capacity, then drop oldest history in 64-row blocks; the scroll path checks at once when history's running totals alone pass the target, and everything every 512 rows |
| Cell combining extras | 64 UTF-8 bytes per cell | additional zero-width data is not retained |
| OSC 8 registry | 16,384 links, 8 KiB per URI, 1 KiB per client id, 8 MiB of shared strings and tables | reclaim entries no retained cell references, then admit; otherwise refuse the new link |
| Escape sequence | 1 MiB | discard through its terminator |
| OSC 0/2/7/8 raw collector | 16 KiB whole payload | reject oversized input; report retained capacity, without incrementing media-capture count |
| Media payload | 16 MiB per transfer | refuse rather than truncate or partially render |
| Media capture staging | 64 MiB process-wide; 4 MiB floor; 13 concurrent floor reservations guaranteed | refuse an unstaged capture; cancel after two unchanged 30 s progress samples |
| Program metadata | 32 OSC 7501 status records and 64 OSC 1337 user variables (16 KiB of names and values) per pane; `MAX_PROGRAM_METADATA_BYTES` bounds their owned heap, vector capacity and string capacity included | evict the least recently reported record or the oldest variable; persistent, so a capture cancel never releases or reports it |
| Decoded inline images | 64 MiB and 128 images per pane (a kitty image's placements share one buffer and count once); 256 MiB process target divided across live panes; 4 MiB minimum and newest image retained | discard oldest images; a process under pressure may retain at most one 4 MiB newest-image residual per live pane beyond the target until the idle-pane pass converges |
| Encoded image dimensions | pixels ≤ 2,048² and declared width/height ≤ 8,192; a larger image inside the budget is downscaled to 1,024 px on its long side | reject before decode |
| Rendered image dimensions | width/height ≤ 1,024; BGRA8 ≤ 4 MiB | resize iTerm2/kitty images; Sixel decodes into a buffer sized to the painted extent, clipped at 1,024 |
| PTY input | one fixed 64-byte pending pointer-motion slot per pane; up to 64 queued UI messages, 16 MiB each and 64 MiB together; reply FIFO uses 64 KiB RAM including framing, ≤32 KiB writer output, ≤32 KiB + 4 B read scratch, ≤32 KiB app reply-batch payload, and <32 KiB parser-dispatch payload (growable vectors may retain spare capacity) | UI refuses with bytes intact; replies spill to private temporary storage without waiting for native input capacity |
| Reply spill disk | 16 MiB of unconsumed records per pane (`SPILL_BUDGET_BYTES`); a consumed prefix of at least 1 MiB and half the file is compacted away, so the file stays below 32 MiB plus one record. Every pane's spill file length (consumed prefixes included) also counts against one process budget of 256 MiB (`PROCESS_SPILL_BUDGET_BYTES`); when it is full, a pane with a consumed prefix of at least 1 MiB compacts it first. This is file-length accounting, not exact filesystem allocation | refuse the one reply past either budget (`ReplyBudgetExceeded`, counted, warned once per backlog) and keep the spool; delete on drain, writer exit, or pane teardown; storage errors explicitly fail reply delivery while output/exit observation continues |
| PTY output | 64 queued chunks plus one blocked sender chunk, each backed by a 64 KiB reader ring; structural worst case 4.0625 MiB. Each chunk is 64 B on 64-bit targets (const-asserted), 16 B of it the optional read stamp. Chunk timestamp-storage subtotal: 1,024 B per PTY in the 64 reserved channel slots, stamped or not, plus 16 B each for the blocked sender's chunk and the chunk the VT worker holds, 1,056 B; freed with the PTY. App PTYs always enable native read stamps to order foreground writes, even with counters off. The immutable reader flag and the pane's one atomic input timestamp are outside that subtotal | block the reader and apply OS backpressure |
| S2 echo watch | one per pane while the counter gate is on: 232 B measured on 64-bit macOS, const-asserted ≤ 256 B (`ECHO_WATCH_MAX_BYTES`), not charged to the pane ledger; freed with the pane and its worker's handles | fixed size; a re-arm replaces the record |
| S2 echo timeline | per window, inline in its redraw state: 104 B, of which 40 B are accepted-tick metadata and 64 B the owner slot. Per window owner, from its arm: a 1,640 B slot record, whose 64 events of 24 B are 1,536 B (const-asserted) plus 104 B of metadata, and a 4,120 B flood ring, whose 256 entries of 16 B are 4,096 B (const-asserted) plus 24 B. The owner's take copies at most 4,096 B of flood entries (256 × 16 B) into the record, whose 32 B `FrozenFlood` metadata, comprising the 24 B vector header and eviction metadata, sits in its metadata, and frees the ring; the transfer builds at most 2,048 B of events (64 × 32 B), moves them, the copied entries and an 88 B `EchoTimelineV1` to the caller, and frees the record, so the App keeps nothing. Sizes other than the const-asserted arrays are measured on 64-bit macOS, not guaranteed. An owner that ends early, by a re-arm, the pane leaving the window or retiring, or the window closing, frees its ring and an unfrozen record; a frozen record not yet transferred lasts until the pane is re-armed or retired | the 65th event sets `overflow` and is dropped; the 257th flood entry evicts the oldest and records its `loop_seq`; a non-owner arming records nothing |
| Glyph atlas | one BGRA8 CPU atlas per renderer that starts at 1024×1024 (4 MiB) at scale 1, 512×512 (1 MiB) at scale 2 and 256×256 (256 KiB) for a warm spare, then grows by doubling up to 2048×2048, 16 MiB and 16,384 entries; a GPU-presented renderer's glyph texture has the same size | grow first; at 2048 or the entry cap, evict the coldest quarter and retry |
| Image atlas | 1×1 placeholder; 2048×2048 BGRA8 only while media is active | skip older images when full; release to placeholder after 240 media-free frames, or without a frame 30 s after renderable media was last visible |
| Windows software frame | axis ≤ 16,384; total ≤ 160 MiB | reject construction or resize and preserve the old valid allocation |
| Pane command events | 1,024 events | drop the oldest and shrink retained vector capacity |
| Crash event history | 50 records; 4 KiB owned variable payload per record including a target up to 256 bytes; 64 KiB aggregate variable retention | format within the bound and evict oldest records for both count and bytes |
| Panic text | 4 KiB each for the dump payload and rendered summary | truncate at UTF-8 boundaries, including the marker within the bound |

Media capture staging and decoded inline images each account against one
shared pool: production parsers stage in `CaptureStagingPool::process_default()`,
and production panes charge `InlineMediaPool::process_default()`, which is what
makes those limits process-wide. Tests that need a capture admitted, or that
measure admission or budgets, inject private pools instead of sharing a lock.

After any resize, iTerm2 and kitty images reuse owned RGBA8 storage to
premultiply alpha and reorder the channels to BGRA in place. Other pixel formats
first convert to RGBA8. The final shared slice still allocates; it holds only
the rendered pixels, not trailing bytes from the decoder.

Crash-history payloads retain exact-sized owned strings rather than spare
string capacity. Fixed record metadata is separately bounded by record count;
backtraces, the chained panic hook, and allocations inside arbitrary producer
formatters are outside the variable-retention bound. Admission and payload
exclusions are described on [Logging](Logging).

A pane's frozen text, including a pending replacement or a detached reader, owns no
image list or pixels. The decoded store keeps its FIFO limits. A draw borrows one
list and revision per visible pane through assembly only. A concurrent write can
copy the list while sharing pixel buffers. This temporary overlap is not an extra
retained-image allowance and does not change admission or cursor movement.

The inline-media figure is deliberately stated as a process **target**, not an
absolute 256 MiB ceiling. Every pane must keep its newest image, and one decoded
image is bounded at 4 MiB. The stateable aggregate bound under pressure is
therefore:

```text
256 MiB + live_panes × 4 MiB
```

While `live_panes × 4 MiB` fits the target, the periodic idle-pane walk returns
the total to 256 MiB or below. It checks the total before each pane and stops as
soon as the total is back at or under the target, so panes after that keep their
images. The larger formula is the pre-convergence bound,
and remains the bound when the required one-image-per-pane floor itself exceeds
the target.

On supported 64-bit targets, `size_of::<Cell>() = 24 B`. The character, colors
and flags are inline. Plain text needs no per-cell allocation. A link, combining
text or special underline uses one optional attribute box. Combining text of at
most 22 UTF-8 bytes is stored inside the box; a longer cluster has its own
allocation. This keeps flat rows directly mutable, including independent
borrows of the character and flags.

A 16-byte inline slot reduces plain-row storage but moves common fields into the
rich-cell allocation. On equal 80-column rows with a pinned viewport, the inline
variant saves about 32% for ASCII but costs about 12% more retained memory for
dense links and increases peak memory there. Its indirect fields also prevent
independent mutable borrows. A sparse attribute table saves about 31% for ASCII,
but dense rows cost more and a mutable flat slice requires materialization. The
24-byte layout avoids both trade-offs. These figures compare requested heap
bytes, not process footprint or speed.

The grid’s approximate 24 MiB figure is a shared trim target, not “24 MiB of
scrollback plus the visible screen.” It is not a hard heap limit. A full live
screen and a saved primary or pinned rows can exceed it even with no history
left to trim. `[terminal].scrollback` sets a row limit, the same at every width;
retained bytes can bind first when rows are long or carry hyperlinks,
combining marks, or non-default underline metadata. The ring of row slots grows by an eighth at a time,
so a long history reserves few empty slots.

`Grid::freeze_view` captures just the rows in one viewport, including any
visible history. It shares the rows with the grid, not the whole scrollback.
Writing a shared row detaches it from the view. A height-only resize keeps
unchanged rows shared. A new width stamps every row, so rows a view holds are copied. Optional compaction skips pinned rows and accounts for
their full capacity. A view can still read a row after the grid evicts it.

Before a display publication pins a primary-screen row, the grid can store
nonempty plain ASCII text as bytes with one trailing blank code. The prefix
and blank must fit in half the row. This keeps a short row compact if it
scrolls into history while pinned or a repaint displaces it. A cell write
copies a pinned packed row directly into a writable buffer. Empty, styled,
wide, alternate-screen and already pinned rows skip this packing step. While the
row's uniform blank end is remembered, the check reads the text and not the
blank columns of a wide window.
Raw viewport captures and search loans do not request it.

Each viewport slot packs the displayed row's 45-bit content stamp and a dirty
bit into one 64-bit integer. The dirty bit and a separate 64-bit dirty stamp refer to the
live row at the same index, even when it is offscreen. The shared line keeps
its own soft-wrap flag.

Plain ASCII text on the bottom row of either screen is not written as cells first. That row starts
as packed text in one buffer with room for a whole row, and becomes cells as soon as anything else
reaches it: a style, a link, an edit of a wide character or a display view's own copy. History gets an
exact copy of the text, stored and charged as packing the same cells would be, so how a program splits
its output never changes how much history is kept. The buffer is used again for the next row. When
a display view is taken, or when history is over its budget, the visible rows still held this way are
packed like the others first, so a view pins no spare room and the budget counts the same bytes.

An unpinned row compacts as it scrolls into history. It takes the first of these
forms that applies:

- **Colored text.** Every cell has a code, and at least one is not plain ASCII. Each
  stored column is a two-byte code into tables of cells that all rows share. A fixed table holds the 256
  palette colors on the default background, and bold in the default color and the 16 ANSI colors. It is
  part of the program file, so no pane reserves memory for it. A second table takes in any other style
  that a program keeps using: 24-bit colors, backgrounds and underlines, as syntax highlighters, diff
  viewers and prompts print them. SonicTerm counts such styles in one of four rows. A style gets its 95 cells
  when it comes up more than 32 times within a batch of 1,024 stretches of text in styles without cells, and
  keeps them. The count is approximate, because styles can share a counter. A gradient has a new style at
  every step, so its styles hardly ever get that far. The table has
  room for 243 styles, about 0.5 MiB for the whole process, and is charged to no pane. A third table holds
  characters outside ASCII, wide characters, and letters with at most 22 bytes of combining marks, in the
  default style without a link. One gets a place when it comes up four times within a batch of 8,192 that have none, and
  keeps it, so random output hardly ever gets any. There is room for 16,384, about 2 MiB if every one has
  marks. A row with marks looks its characters up as it leaves the screen, and gives its boxes to the
  letters to come. A line of ASCII letters with accents that scrolls away unseen is stored as codes at once,
  if each of its letters has a place already. Text without marks is packed first and gets its codes in the pass over cold history,
  because a lookup for each character would slow output down. In a colored log
  nearly every pair of character and color is different, and in a Chinese text nearly every character, so
  a palette kept with the row would save nothing. The last code repeats through the tail. A row of at most four long repeats becomes runs instead.
- **Packed text.** The row starts and ends in the default colors without
  attributes, and is mostly plain. Each stored column is one byte. A code below
  128 is that ASCII character; a higher code selects one of at most 64 other cells
  kept with the row, such as a wide, styled or linked cell. The second halves of
  plain wide characters share one entry. The last code repeats through the tail.
  A row with other cells packs only when that is smaller than its cells.
- **One run.** Every cell is identical, so one cell and a count are enough. The
  cell moves; its rare attributes and combining text are not cloned.
- **A trimmed prefix.** The row's end repeats one cell, the fill. The row keeps the
  prefix, one fill cell and the width. This must save at least 256 B and a quarter
  of the inline cell storage. The fill must span at least two columns and cannot be
  half of a wide character.
- **Two to four runs,** including the fill, in place of a trimmed prefix. They must
  save another 256 B and at least a quarter of the trimmed row's bytes. Both costs
  include rare attributes and combining text. Different link IDs or styles break a
  run even when the letters look alike.

Any other row keeps its cells. The grid moves cells into the new form without
cloning them or allocating a trial buffer. The original buffer, left with only copies
of the fill, becomes the next blank row at the bottom of the screen. Readers borrow
every form without expanding the row.

A flat row remembers three facts about its cells:

- a column from which every cell is the same, so finding the fill reads the row's
  text and not the blank columns of a wide window;
- a column before which every cell is plain ASCII in the default colors, so those
  cells need no comparison;
- whether no cell owns a rare-attribute box, so the row is priced, refilled and
  freed without visiting its cells.

Both columns are kept in steps of 16. A blank row starts with all three, and an erase to
the end of a line sets the first. Each write keeps what still holds. Any other change
forgets them, after which the whole row is read. They share the 64-bit word that holds the
row's content stamp and soft-wrap mark, so stored rows are no larger.

When a trimmed row widens, matching padding changes only its width. With different
padding, a prefix of at most six cells can become at most eight runs including the
old fill and the new padding. The runs must save at least 256 B and a quarter of
the widened flat row's inline bytes, excluding rare attributes and combining text.
Otherwise the grid expands the row to exactly the new width. A row already stored
as runs can extend its last run or append a new one.

Scrolling allocates at most one row buffer per row; a packed row's parts count as
one. When history is full, the grid evicts its oldest row first. An arriving row stored as
codes then reuses that row's buffers if they fit without much waste, and is charged
their full capacity. A row that a view still reads keeps its buffers. Recycling a
pinned row allocates a blank buffer instead of copying discarded cells.

After each VT batch the grid considers up to 64 cold rows, oldest first. If more than
32 rows arrived since the last pass, it considers only 8, because a flood evicts most
rows before anything reads them. Once output has paused for 50 ms, the VT
worker finishes the work: it packs block after block of 64 rows, releases the
parser lock between blocks, and stops when new output arrives. The
newest 256 rows keep their eject form. A FIFO cursor skips rows already considered,
including rows still held by a view. A view on screen packs the cold rows it captures
that were not considered yet, and rows a view held at their turn are tried again
before any row is given up for the budget. Rows packed as they left the screen need no more
work. Plain ASCII with default attributes uses
literal bytes and a static table of 128 cells, with no per-row palette. Changing
fixed-width counters then costs no extra dictionary entries. A row of colored text a view held takes the
colored form now. Other profitable
flat or trimmed rows get a dictionary of up to 255 distinct styled cells. One byte per stored
column selects the whole cell, including flags, link ID, underline, wide markers
and combining text. The last code repeats through the tail. A row that needs
more codes or would not save bytes stays intact. Existing runs stay compressed.

Search and viewport snapshots borrow dictionary and table cells directly. There is no
decoded history cache. Resizing clips or extends codes one row at a time and
repairs a clipped wide lead. A frozen row keeps its own backing, not its neighbors.
The grid charges the directory, codes, dictionary and rare payloads once. On
displacement that charge follows the row until its final view drops.

`CSI 3 J` releases active primary history and excess history-container capacity
without lowering the configured history limit. It resets the budget-check
cadence only for that explicit erasure; ordinary FIFO row reuse retains the
512-scroll cadence. History keeps running totals of its rows' reserved, live and
rare-attribute bytes, updated wherever a row enters, leaves or changes, so a
budget check or a reported figure reads them instead of summing every history
row; only the visible rows are walked. History-prefix removal updates exact eviction identity and
prompt coordinates, including prompts stored with the saved primary. A new
width rebuilds only the rows whose line does not fit, one row at a time, and packs them again at
once; the others keep their compact form and the existing capacity hysteresis, so history is never expanded.

### Ownership model

`sonicterm-resource` tracks each owner's charges by `ResourceClass`, not the
payload memory. Its process-local governor holds the owner tree and ledger;
RAII reservation tokens release their charges when dropped.

Production GUI topology is:

```mermaid
flowchart TD
    process["Process"] --> window["Window"]
    window --> pane["AppPane"]
    process --> retired["Retired PtyTransport"]
    process --> mcp["Mcp"]
```

Each retired PTY gets a unique process-root `PtyTransport` owner and one
`ReaperWork` item. The transport retains its native payload, permits, owner and
charge until whole native completion and worker joins, or transfers them together
to `UnresolvedSink`. Retired transport custody does not keep the former window or
pane owner open. `ReaperWork` is charged in production but contributes no pane
seam-cap term because its charge belongs to the retired transport.

One App-owned supervisor admits at most 256 task units, including reservations,
retained tasks and sink entries. Windows uses 20 helper slots and 2,048 native
handle permits; Unix uses 12 helper slots and 768 descriptor permits. One unit
reserves eight handles on Windows or three descriptors on Unix. A started unit
claims a whole helper grant of five slots on Windows or one on Unix; retries and
live workers retain that grant. Counts describe custody, not only running threads.

Admission refusal keeps ownership. A slotless close retries once, then takes an
explicit synchronous fallback; it does not inherit the reserved route's fast
caller return. Its time on the retiring thread is recorded, and one longer than
50 ms is warned about (see `pty queues` on [Logging](Logging)). Sink entries retain capacity until process exit, so `QueueFull`
can persist for the rest of the process. Terminal disposal preserves incomplete
native payloads and their accounting instead of running unsafe destructors.

A mass close is where the fallback runs most. On Unix a unit test closes 32 real
PTYs against a driver that admits two tasks and holds their runs, so no capacity is
recycled: exactly two are admitted and thirty fall back, each close is counted on
one path, the fallbacks' summed blocked time stays within thirty native tail bounds,
and once the runs are released the admitted tasks settle and the root's reaper work
returns to zero. In ordinary use the fallback count, slow count, longest and total
blocked time, and the blocked-time histogram, are in the memory log's `pty queues`
line and the Memory Usage report's `PTY QUEUES` section.

The type system also defines `SharedFont`, `SharedRaster`, `SharedAtlas`,
`LocalPty`, and mux owner kinds, but the GUI does not register those nodes.

Owner ids are monotonic and never reused. Legal parent/child combinations depend
on `ProcessKind` and are checked at creation. An owner moves from `Open` to
`Closing` to `Closed`; closing stops new children and reservations, and final
close requires zero live children and charges.

A window and its owner are inserted as one operation. Shared topology completion
registers ownerless panes in main and child windows; every 30 s retention pass
also reconciles them. Tab transfer prepares destination pane owners, moves all
existing charges for every moved pane in one atomic `transfer_many` operation,
then swaps guards and closes the empty source owners. Process and per-class
totals stay unchanged, even with contended parsers. A refusal removes provisional
owners and restores the entire source tab, including its original charges and
live PTYs, before any source window can be reaped.

If window registration fails, that window remains usable outside hierarchy
accounting. Only panes without nonzero charges can enter that unregistered
state; an already charged tab cannot silently lose its accounting on transfer.
Failed pane registration can be retried while the window has an owner.

### Enforcement and the pane tripwire

Each seam—an ownership boundary such as the grid, parser, or PTY queue—enforces
its own limit. The GUI governor uses unlimited process and
per-class limits, and window owners are tracking-only. This avoids maintaining a
second set of process limits that can drift from the code doing the allocation.

Each `AppPane` owner does have one committed-byte tripwire. The typed
`pane_seam_cap_terms()` inventory contains every charged pane class exactly
once. Because visible, history, and saved-primary cells share one grid bound,
`GridVisible` carries that cap while `GridHistory` and `GridAlternate` carry
zero. `ParserCapture` carries both parser caps, `ProtocolMetadata` carries the
hyperlink registry cap plus `MAX_PROGRAM_METADATA_BYTES`, and PTY input carries its queue
cap once:

```text
PANE_SEAM_CAP_SUM_BYTES = sum(pane_seam_cap_terms().bytes)
PANE_COMMITTED_BUDGET_BYTES = 2 × PANE_SEAM_CAP_SUM_BYTES
```

The factor of 2 leaves room for allocator capacity, amortized overshoot, and the
newest-image residual. It is a backstop for a seam that stopped bounding or
under-reported its retention, not a second normal allocation policy. Each
retention pass settles existing charges through failure-atomic `try_resize`,
including mixed bytes/items changes. Admission checks the final replacement
amount, not an intermediate peak. Any growing axis requires open ancestors;
reductions can settle during close. A refused sample keeps the old charge, so
accounting may lag retained memory until another successful sample. Snapshots
are observational, not a globally linearizable total.

### What is counted

One pane report contains nine disjoint seams:

| Field | Owned memory |
| --- | --- |
| `grid_visible_bytes` | Current screen rows, prompts, rare attributes and grid containers. The shared view counter, viewport slots, rows held only by views and the following slices add bytes, not rows. The UI’s presented stamp slice covers the live prefix, including holes. The coalesced queued clearance slice and any slice taken by the producer each hold one ceiling slot per live screen row at allocation. Each allocation counts once, including across handoff. |
| `grid_history_bytes` | retained history, including packed directories, codes, stored cells and rare payloads |
| `grid_alternate_bytes` | saved primary screen while the alternate screen is active |
| `parser_bytes` | in-flight escape and media-capture buffers |
| `hyperlink_bytes` | interned OSC 8 strings — one allocation per distinct URI and one per client id under it — and the lookup tables |
| `inline_media_bytes` | decoded image pixels retained by the pane |
| `pty_output_bytes` | ring memory pinned by queued PTY output |
| `pty_input_bytes` | input-side memory: queued input vectors, the message the writer is writing, and the reply spool's resident ring (spilled replies are on disk and not counted). Panes that were sent the same broadcast input or paste share one buffer, and each counts all of it |
| `program_metadata_bytes` | OSC 7501 status records and OSC 1337 user variables (vector capacity, record blocks and string capacity), plus frozen display metadata. Both count toward `ProtocolMetadata` alongside hyperlinks, not `parser_bytes`. Cancelling a stalled capture releases only capture bytes. |

`MAX_PROGRAM_METADATA_BYTES` bounds the records and variables only. Frozen facts add bytes, not items.
Each distinct payload counts its color block, title, icon title, strict path and authority buffers,
a separate display path only when it owns one, and the estimated buckets of its nonempty link table.
The parser counts each table header with both reference counts and the capacity of its weak table
index. Capture and sampling prune expired entries and free an empty index. The index never holds
weak references to strings. Each OSC 8 URI or client id allocation counts in `hyperlink_bytes`
while interned. After reclamation or reset, sampling counts it once in `program_metadata_bytes`
across all frozen tables still holding it. A surviving client can keep the URI interned without
keeping another client's id. Reinterning equal text does not merge distinct allocations.
The first payload with owned heap also creates one counter per parser, including its two reference
counts. Empty payloads need no counter of their own.
A pending or committed payload counts once even with multiple readers. Hiding or moving a pane does
not release a reader's copy. The charge ends when the last reference drops, including for discarded
builds. Samples cover registered panes only; a surviving reader does not keep a retired owner open.

`total_bytes` is their sum. `largest_seam` names the largest part. A
`session retention` line sums the same fields across sampled panes.

Each tab bar caches its current alert list on demand, with one entry per marked
tab in display order and no heap allocation for an empty list. A mark edit, visit
or tab layout change (insert, move or remove) drops the list. A visible strip that
lists alerts counts marked windows once per pass. Strip and reader inputs copy
only their own window's list. The cache belongs to the tab bar, not the reader.

The status line's accessibility state is not a pane seam. While a screen reader is
connected, each terminal window keeps its exposed segments, the announcement text,
at most one queued announcement per segment, the last text each segment said, and
the request targets of the exposed segments, all bounded by the segment count. It
keeps no formatted copy of the strip and no record of tab marks: the tab bar counts
each mark a tab newly gets, and the window keeps only the count it last read. Each
tab itself keeps three fixed-size stamps of when it last newly got each kind of mark,
which a visit does not clear; a connect summary still owed keeps only the stamp
current at the connection, and reads those stamps when it is said. That
model is charged as `AccessibilityTree` to the window's owner as allocated storage,
hash tables through the shared table estimate; when the reader disconnects the
model is freed and the charge ends, as it does when the window closes. accesskit's
own mirror of the tree is third-party, outside the ledger, and bounded by the same
node count.

While the agent control server runs it has one `Mcp` owner below the process
root. Each retention pass charges it, as `ControlConnection`, the bytes every
connection holds at that moment (partial request lines, the running call's
arguments and replies being written) with one item per live connection. Both are bounded: `[mcp] max_connections` connections (4 by default, at most 16),
and a request line of at most 1 MiB. Stopping the server releases the charge and
closes the owner. No pane carries this class.

OSC 52, OSC 1337 `Copy=:` and OSC 5522 writes reserve every buffer before allocating it from one
process-wide clipboard staging budget of `max(128 MiB, 2 × clipboard_write_limit_bytes)` at
startup: the decoded bytes, the Windows U+FFFD expansion of a non-UTF-8 payload, and one native copy
per destination (`CF_UNICODETEXT` on Windows, the UTF-8 length elsewhere; an arboard `cp` write on Linux
reserves two, because CLIPBOARD and PRIMARY keep separate copies). An OSC 5522 commit of several types
reserves fixed capacities for planning before allocating the tables. The lease stays charged through
alias disposal and retains the actual capacities of both output vectors, each kept buffer and
one native copy per type before the job is posted: on
Windows the `CF_UNICODETEXT` block (two bytes per UTF-8 byte and a terminator), the CF_HTML block
with its header and wrapper (and the transient header string), `PNG` and custom blocks at their
size, and a `CF_HDROP` list with space for the decoded strings, their descriptors and the final UTF-16 block. URI preflight scans borrowed lines without allocation, with a limit of 256 items. On macOS each URI list reserves four times its byte length plus 4 KiB per item for pasteboard staging; this is an allowance for native objects, not a measurement of AppKit heap usage. X11 reserves the
atom and buffer-index tables, the format-32 property buffer and eight INCR cursors before staging.
Text targets and aliases share the staged bytes, except that a non-ASCII `STRING` uses the reserved text copy for Latin-1; INCR sends slices rather than allocating chunk
buffers. The owner keeps the lease after publication. Losing a selection stops admission there;
the lease is released after the last selection is lost and admitted readers finish or time out
(five seconds per chunk), or when the still-owned offer expires after one hour. A commit the budget cannot
cover answers `EBUSY`. Each retention pass charges what
live leases hold, as `ClipboardStaging`, to the tracking-only process owner, with one item per
posted program write (at most 8), so a large write never trips a pane backstop. Apart from the X11 owner, a lease is
released or split when the native clipboard call returns; on Linux and Windows that call runs on the
clipboard worker, so the lease moves into the worker's job. On Linux each selection keeps its own
share covering arboard's copy, charged until arboard synchronously replaces it on a later write to that selection, or the application exits. Clearing CLIPBOARD only relinquishes ownership; it does not release this charge. A nonempty CLIPBOARD-only write replaces only CLIPBOARD's share. When one
selection refuses a write, the other's share is still kept; when a native call fails after it may
have stored the text, the larger of the old and new shares stays charged.
A Windows write armed for reassertion keeps its lease, plus its snapshot of the replaced value
(at most 512 KiB, reserved before the read), until the reassertion runs or a newer job cancels
it. A write the budget cannot cover is refused busy.

OSC 52 clipboard reads reserve from their own 64 MiB reply budget before the native read starts:
the largest raw text one destination may return (8 MiB, or 4 MiB per destination for `cp`) plus
its largest reply, and for `cp` two more replies, because appending the second reply can move the
first while the second destination's text is alive. Conversions to UTF-8 are built into a buffer
reserved at the measured length, and an X11 property's value moves into the text. Once the replies are built the reservation shrinks to them, and it
is released when the PTY writer has written them and freed their bytes, or when they are dropped. A read the budget
cannot cover is answered empty. An OSC 5522 read job reserves 21 MiB from the same budget: the
reply built so far plus, for the type being read, its 8 MiB of raw bytes and the larger of their
conversion (8 MiB) and the reply regrown to at most 12 MiB. Types are read one at a time, and
another is read only while the reply so far leaves that much of the reservation, so at most three
jobs run at once and a
fourth answers `EBUSY`. The retention pass adds these bytes to the same
`ClipboardStaging` charge. At most 8 reads hold tickets at once, one per pane; a read whose
reader is past its deadline keeps its reservation until its native call returns. On macOS the
pasteboard's own copy of the value is AppKit's and is not counted.

A `memory snapshot` line taken for a perf checkpoint carries the same fields plus
four tags: `checkpoint_index`, `checkpoint_label`, `checkpoint_attempt`, and
`checkpoint_complete` (no pane contended and every pane sampled). Taking it
changes nothing the periodic sample does: no retention pass, reclamation, trim,
or reset of the sampling cadence. In a build with the trim hook it also carries
`trimmed`, `trim_source` and `trim_seq`.

Renderer memory is separate because it is window-owned rather than pane-owned:

- `glyph_atlas_bytes`: CPU glyph atlas pixel capacity plus its dirty-rect list's capacity. The 16,384-entry limit applies to resident keys, not pending writes. Eviction can leave writes for slots that are not reused. The renderer resets the glyph atlas before upload if eviction invalidates the frame;
- per renderer, after `total=`: `glyph_atlas_dim`, `glyph_atlas_packed_pixels`, `glyph_atlas_growths`, `glyph_atlas_evictions`, `glyph_atlas_fit` and `glyph_atlas_max_tile`. The fit is the smallest of 256, 512, 1024 and 2048 that holds the resident tiles with a quarter of its height free. Otherwise it is `no_headroom` (every tile packs at 2048 but no size leaves that quarter free), `does_not_fit` (some tile cannot be placed even at 2048) or `evicted` (the atlas has evicted, so its resident set is no longer its working set). `glyph_atlas_growths` counts the renderer's doublings since it was built; a reset does not clear it;
- `image_atlas_bytes`: CPU inline-image atlas capacity;
- `row_glyph_cache_bytes` / `row_glyph_cache_items`: the payload of cached glyph
  records, underline runs, tofu boxes and missing characters, plus tracking
  storage (tables, slot vectors and pin lists), and the cached row count. Payload
  stays within 448 MiB and tracking within 64 MiB per renderer;
- `row_quad_cache_bytes` / `row_quad_cache_items`: hash-table backing, cached
  background/decoration quad vectors, and row count;
- `software_frame_bytes`: Windows CPU/GDI frame, zero elsewhere;
- `row_ink_bytes` / `row_ink_items`: the renderer's `RowInk` part, counted in
  `renderer_total_bytes`: one ink record per visible row (where it last drew) plus
  one frame's staging. Records of closed panes and vanished rows are pruned when a
  frame presents, and the table is shrunk once under a quarter full. The class is
  reported, never charged, with a 144 MiB envelope (twice the maximum visible
  cells in bucket-rounded table entries, plus one frame's staging);
- missing-glyph records are not a reported class: per pane and row slot whose
  presented row drew tofu, at most 64 distinct characters plus the row's key and
  font tag, and one frame's staged records. A record is pruned when its frame's
  slots settle and its slot shows another row, its pane is released or the fonts
  change, so at most one exists per visible row. The fallback notice keeps the
  unresolved and lookup-failed sets, each at most 4,096 codepoints;
- `vertex_scratch_bytes` / `vertex_scratch_items`: the renderer's `UploadStaging`
  part, counted in `renderer_total_bytes`. It is the presentation pipeline's
  reused CPU vertex-assembly buffer plus, for each of the glyph and image atlas
  uploads, one dirty-rect list and one staging buffer. The CPU vertex buffer
  keeps the queued prefix for exact reuse and drops the unused tail. After a frame, a capacity over four times
  that frame's vertices and over 1 MiB is shrunk to twice its use; a frame
  that emits no vertices releases a buffer over 1 MiB entirely. Each upload
  merges rectangles in place, clears the list after each sync and shrinks its
  capacity to 64 if it exceeds 1,024 rectangles.
  During a sync the staging buffer holds at most one whole atlas; after each
  wgpu sync it follows the vertex buffer's rule using the largest staged write.
  Coverage bytes borrowed directly from the atlas count toward uploaded bytes,
  not staging use. A covered-window trim releases the lists and staging buffers.
  On an Apple silicon Mac, a sync also gathers its tiles in one temporary list. The
  list is freed when the sync ends and is not reported.
  The item count is 1 while the vertex buffer holds an allocation, otherwise 0.
  Dropping the renderer frees all of them. The class's 34.5 MiB upload envelope
  allows two 16 MiB staging buffers plus 2.5 MiB for rect capacity during sync
  (2 uploads × 4 × 16,384 rectangles × 20 bytes). This includes headroom;
  live bytes count actual capacities. The vertex buffer is reported alongside
  them and has no fixed ceiling because it follows the frame's vertex count;
- `frame_scratch_bytes` / `frame_scratch_items`: the renderer's `FrameScratch`
  part, counted in `renderer_total_bytes`. It holds the per-frame draw vectors
  one assembly pass fills (glyphs, quads, overlay glyphs and quads, pane fills, images, the
  inline-image allocation order and emitted draws, the kitty placeholder index,
  row spans, underlines,
  underline owners, staged ranges, tofu, pane rects, column edges and row keys),
  kept between assembled frames. Selection, search and IME preedit borrow the
  active pane's glyph column edges. If clipping skipped that pane, assembly
  fills the slot using current geometry. Backgrounds keep separate slots.
  The lease returns the edges even on retry or unwinding. Every restoration clears
  each vector and holds it within its cap: glyphs and quads 4 MiB each; overlay
  glyphs, overlay quads, images, emitted image draws, row spans, underlines and
  tofu 1 MiB each; pane fills, pane rects and staged ranges 64 KiB each; underline owners,
  row keys and the image allocation order 256 KiB each; the two kitty placeholder
  index maps 64 KiB each, a map past its cap dropped when the pass ends; the media
  revision list, which keeps each pane's image-store revision between frames, 1 KiB
  (64 panes; a window with more keeps none and recomputes every frame); column edges 1 MiB in total, dropping the largest slots first. Only a
  completed assembly also shrinks a vector to twice its use once its capacity is
  over four times that use and over 1 MiB, and drops the column-edge slots above
  its peak. A failed or retried frame's use understates the frame, so it keeps
  its warm capacity. Unchanged and `Noop` frames skip the draw lease but still
  use the planner. Each renderer keeps up to 1 MiB of cleared pane identities,
  geometry, damage parts and per-pane dirty rows, slots, ink rectangles and masks.
  It drops vanished slots and discards the whole set if its capacity exceeds that
  limit. It can also keep one empty layer slot (4 KiB allowance) and an empty
  receipt vector up to 64 KiB. The class ceiling is 19,010,560 bytes. Only held
  storage counts. The planner set, layer slot, receipt vector and media revision
  list each count as one item when allocated, in addition to the draw buffers;
- `chrome_cache_bytes` / `chrome_cache_items`: the renderer's `ChromeCache`
  part, counted in `renderer_total_bytes`: the 64-slot tab-title table and the
  32-slot chrome-run table (allocated on first use), each kept title's key text,
  drawn text and glyphs, each kept chrome run's one text and its glyphs, and the
  kept UI palette's color strings. A title or run is kept only within 256 text
  bytes and 512 glyphs. A palette is kept only while its color strings total at
  most 4 KiB; a theme whose strings total more is derived again on every
  request and never kept, so the kept strings never pass that allowance. The class's coverage
  figure, 1,626,560 bytes, is both tables full of maximal entries plus that 4 KiB.
  Items are the kept titles and runs.

These are host-memory copies. GPU textures and buffers are not included because
the driver owns them and wgpu does not expose their sizes. Row-cache reports use
allocated table and nested-vector capacity, not live length. Table capacity is
sticky across ordinary clear/retain operations; when a pane leaves a renderer,
SonicTerm removes that pane's glyph rows and then quad rows in one event-loop
operation, preserves peer entries, and requests table compaction. Nested payload
and item counts fall immediately, while the table allocator may retain its
current bucket class. Every visible and warm renderer is listed.
`live_renderers` comes from an independent process-wide counter; a count larger
than the listed renderer set indicates a live renderer that is no longer
reachable from window topology.

These fields are not a whole-renderer heap census. The per-frame draw vectors
the renderer keeps in its frame scratch are retained and reported under
`frame_scratch`. The assembly view borrows two slices: the source panes and
the planned panes. Pairing them on demand needs no temporary per-frame list
and adds no retained memory charge. The live frame key and certificate, the
in-flight plan, per-row and per-run shaping buffers, and other unlisted host allocations
remain outside `renderer_total_bytes`; the OS process reading
includes memory beyond the charged classes.

The App keeps at most one empty frame-entry buffer per window, for up to
256 visible panes. It holds no publication handles between frames. Each window
can also keep an empty scrollbar opacity map. In debug builds each tab tree can
keep empty leaf and rectangle vectors for independent layout checks. The map and
each vector have a capacity limit of 256 entries. Tab-width rollback is separate:
a single tab fits inline, and two or more tabs use a temporary list. These App
buffers are outside the renderer's `frame_scratch`.

Frame plans share two static row masks, one for `Full` and one for `Noop`,
each `MAX_GRID_AXIS` rows long. `Partial` plans and panes taller than that
limit use masks owned by the transient plan. Only cleared capacity can return
to the planner, never the previous frame's row decisions.

While search is open, `SearchState` keeps the prepared matcher, including the
compiled regex in regex mode. Changing the query, mode or case setting replaces
the matcher. Search reads each wrapped line in parts of at most 127 rows. A
literal search stores the first row of each part that matched, one `u32` each,
not another copy of the text or match ranges. It drops this index for an empty
query or a regex search. Both kinds store one `u32` for each retained row that
continues the row above it. A regex search also keeps the character on each side
of every place where a long line can be cut, two entries per 64 rows, so `^`, `$`
and `\b` see past the cut. Each list is trimmed when its capacity exceeds twice
its length. After each scan or refresh, including history eviction, it trims the
match buffer if its capacity exceeds twice the remaining match count.
Closing search releases the matcher and these lists. The resource governor
charges none of them.

Search shares immutable rows with the grid. One offscreen loan holds at most
64 row handles and 16,384 cells. View retention charges the handle buffers and
any displaced rows until the last reader releases them. The small-input path
can hold several loans together, up to 512 rows and 32,768 cells including the
viewport. It also charges the segment list. Large scans release each loan before
taking the next. A pending scan retains its matcher, row scratch, viewport hits,
ordered results, candidate parts and the list of continued rows, not a second
copy of the history text.

Incremental search refresh streams changed and appended rows in document order
without listing them. When a row changed, or history was evicted while lines are
wrapped, it builds a renumbered copy of the list of continued rows, then the
replacement list, and moves the matches and candidate parts below the first
change into temporary buffers while it merges them. Literal scans size four temporary
buffers from the first scanned row's lead cells, excluding wide continuations.
They reuse the buffers for that scan, growing them as needed for later rows,
combining marks or lowercase expansions. Match buffers can still allocate.

Outside the pane seams, the App's foreground-probe map holds at most one entry and
one stored result per live pane, released with the pane, and at most one worker
thread, reported as `live_fg_probe_workers`.

Desktop debug logging collects frame totals without allocating raw guard logs
or a span store. Thus closing a pane leaves no raw trace buffers in the desktop
app. Direct `App` consumers with counters enabled, including the performance
harness, retain records until they take them. In that mode guard correlation
holds an estimated 789,248 B per pane log: 32,768 section records (768 KiB), 64 abandoned entries and 64 loss
intervals, plus 256 B for the log itself inside its `Arc` (pane id, mutex and
state, measured on 64-bit macOS). Each App holds an estimated 525,464 B span
store: 16,384 spans (512 KiB), 64 loss intervals and 152 B for the store inside
its `Rc` (`RefCell` borrow state included). The estimates exclude the registry
vector's capacity, the handles each pane keeps, and allocator overhead. A take
allocates a replacement set before it swaps, so the taken buffers and their
replacements coexist until the caller drops the transfer. A closed pane's log is
freed once a take has pruned it and its worker has dropped its handle. A counting
collection keeps 32 individual guard slots and an overflow summary on the stack
(824 B in total on 64-bit macOS). A `perf-counters` build adds one optional
pointer to each log and the span store (264 B and 160 B of metadata respectively).
Opted-in S13 release diagnostics preallocate up to 128 triples of 64-bit numbers
for each of at most 32 panes, plus 256 six-word UI rows: 108 KiB of record slots
per set. A take can hold two sets plus metadata and temporary JSON. The first
three takes each write at most 32 worker lines, one UI line and one binding line.
None of it is charged
to a ledger owner or reported in a memory sample. With counters off, no recording
buffer is allocated and no correlation clock or lock is taken, but the `Option`
fields and the larger custody and source types still cost their layout. The
harness transport serializes a take's buffers in place, so while a sidecar is
written the process holds the take's buffers, the App's replacements and one
64 KiB write buffer, with no copy of the records.

Renderer retention is charged to no ledger owner. When the idle image atlas is
released, the renderer's `retained_amounts().image_atlas` drops from what it held (16 MiB on macOS, 1
to 16 MiB elsewhere) to 4 B at once; the aggregate `renderer_total_bytes` shows the drop at the next
memory sample, every 30 s, and each pane's `InlineMediaRetained` charge is
unchanged.

Font files are not a counted class. Ordinary fonts stream from disk and are not
held whole. A font with an `SVG `, `COLR` or `hvgl` table is opened whole once, as one
shared buffer, while any FreeType face or HarfBuzz blob uses it; faces and
blobs on it share that buffer instead of FreeType copying those tables per face. A HarfBuzz blob on any
other font uses such a buffer too.
On macOS and Windows a buffer of at least 1 MiB is mapped from the file. On macOS a font on the
read-only system volume is mapped directly, and any other font from a private copy-on-write clone that no
path names, so a later change to the font cannot reach it. Windows maps an installed font and lets no
program write it meanwhile. The system reads a mapping's pages
as needed and can drop them again. Every other buffer, including one whose font
cannot be mapped, is heap memory and lands in `DIFFERENCE`. See
[Rendering and Fonts](Rendering-and-Fonts).

A font without placement rules for a combining mark has its marks placed by glyph size. Each open
face keeps the sizes it measured, for at most 896 glyphs in about 25 KiB of heap, so the same text
is placed again without reading the font file. A new text size or resolution drops them, a full
table starts again, and a face that never places a mark this way keeps nothing.

### Graphics memory

Graphics memory is reported two ways, and the two answer different questions.

**Requested bytes, per renderer.** Each renderer keeps a graphics ledger
(`crates/sonicterm-gpu/src/graphics_ledger.rs`) of what it asked the device for,
by class: the surface (width x height x bytes per pixel x drawable count), the
retained frame texture, the glyph atlas texture, the image atlas texture, and
the present pipeline's vertex, index and uniform buffers. The uniform buffer
remains allocated when the pipeline reuses its projection. Skipping a queue
write does not change the requested bytes. On an Apple silicon Mac the vertex figure
counts each of the window's mapped vertex buffers beside the small one the queue would write, and
is updated after each submission (see [below](#driver-held-memory-while-presenting)).
On other devices the counter-enabled upload slices use
existing vertex capacity. Each active buffer has at most three leases sharing a
busy mask. A callback retains only that mask, not the buffer. Queue writes
use wgpu staging; these counters do not measure physical residency.
The ledger is updated where those
resources are created, rebuilt, resized, trimmed and dropped, so a
covered-window trim moves it by exactly what it gave back, and a dropped
renderer's ledger reads zero. A hidden Metal spare on the shared device has no
surface request until adoption or recovery configures its drawables. Its frame
texture, atlas textures and buffers are counted at creation.
The drawable count follows the configured frame
latency as the backend applies it. It is exact on Metal, where wgpu clamps
latency to `1..=2` and sets `maximumDrawableCount` to latency + 1 (latency 2
means 3 drawables, latency 1 means 2), and on DX12, which uses latency + 1 back
buffers, at most 16. It is an **estimate** elsewhere, and marked as one: Vulkan
clamps latency to the surface's image-count range, which wgpu does not expose,
and may create more images than it requests, so the ledger records latency + 1;
GL ignores latency, so the ledger records double buffering, 2, whatever the
latency.

Each live renderer's ledger also keeps the bytes and resources it has created
and released per class, which the `memory snapshot` line reports. When a
renderer drops, it logs one `renderer graphics teardown` record with its live,
created and released totals before releasing its ledger, so a closed window's
history stays in the log.

These are **requests**. The driver decides physical residency: it may pad,
compress, defer the release of a dropped resource, or keep drawables in the
compositor. The ledger does not count the temporary buffers of a painted
atlas upload or the test-only frame readback buffer.

**What Metal has allocated.** On macOS, the Memory Usage report shows
`metal_current_allocated_bytes` when the app's shared wgpu device can report
`MTLDevice.currentAllocatedSize`. This is one reading for the device, not a
per-window sum, resident memory or the process footprint. Do not add it to the
OS ledgers or requested bytes. Opening or refreshing the report reads it on
demand. A missing, stopped or non-Metal device supplies no row, not a zero.
[The MCP server](MCP-Server) also exposes this reading on request.

**What the OS charges the process.** Each platform's figure is labelled as what it is:

| Platform | Source | Figures |
| --- | --- | --- |
| macOS | `task_info(TASK_VM_INFO)`, revision 3 and later | `ledger_tag_graphics_footprint` (graphics memory charged to the physical footprint) and `ledger_tag_graphics_nofootprint` (tagged to the process, not charged to it). These are the kernel's ledgers, not necessarily the split the `footprint` tool prints; IOSurface mappings appear in neither. |
| Windows | `IDXGIAdapter3::QueryVideoMemoryInfo` on the renderer's DXGI adapter | `LOCAL` (dedicated) and `NON_LOCAL` (shared) current usage, separately. Only when the renderer presents through DX12; under the GDI software presenter there is no adapter to ask. wgpu identifies its adapter by PCI vendor and device id, which name a GPU model, so when two adapters share those ids the figure is not available, with that reason, rather than possibly another GPU's usage. |
| Linux | none | not available |

The macOS structure is declared by hand, so it is checked twice. The header
declares it under `#pragma pack(push, 4)`, so the declaration is packed to four
bytes, and its size (372 bytes, `TASK_VM_INFO_COUNT` 93) and the offsets of the
fields read are asserted at compile time against figures measured from the SDK
header. At run time a field is read only when the count the kernel returns
covers its last byte. An older kernel leaves the field `unsupported`, never a
wrong number or a zero.

A gap between the OS figure and the requested total is not by itself a missing
resource: driver padding, deferred release and compositor-held surfaces all land
in it.

#### Driver-held memory while presenting

On Metal, the driver holds graphics memory for the process while frames are being
presented, and releases it some time after presentation stops. It keeps a much
larger pool when frames record any copy command, however small. Queue writes to a
buffer or a texture are copies; drawing is not.

On an Apple silicon Mac the CPU and the GPU share memory, so an ordinary frame
records no copy (`crates/sonicterm-gpu/src/mapped_upload.rs`):

- **Vertices.** Each frame writes all its vertices into a mapped buffer that the GPU
  is not reading, and draws from it. A window keeps at most three of these buffers
  between frames. Each is sized to a frame, with a quarter to spare, in steps of
  64 KiB. The next frame drops a buffer far larger than it needs.
- **Indices and projection.** When they change, a new buffer is created with its
  contents.
- **Glyph and image tiles.** A render pass paints the new tiles into the atlas texture
  from mapped buffers that are freed afterwards.

This needs a device that can draw from mapped buffers. Every other device, including
an Intel Mac, uses queue writes. An MCP screenshot still records a copy, because it reads the
frame back.

Every window shares one device and queue. An added window brings its own frame
texture, atlas textures and present buffers.

The Memory Usage report's `GPU (OS)` row and the `graphics_os_*` snapshot
fields read the kernel's per-task graphics ledgers. `GPU requested` shows only what
SonicTerm asked for. The two have different coverage, and their difference
does not measure driver-held memory.

### Aggregate snapshot

Set the log level to `info` for one `memory snapshot` at most every 30 s:

```toml
[logging]
level = "info"
```

This is a sequential diagnostic sample, not a linearizable point-in-time
snapshot. Each pane's parser, inline media, and PTY queues are read separately;
panes, renderers, the shared allocator, and OS memory are then sampled in turn.
Even `panes_contended=0` does not make those readings simultaneous or turn
sampled charges into allocation-time admission limits.

The line combines:

- `process_private_committed_bytes`, `process_resident_bytes`, and
  `process_virtual_bytes` from the OS, with deltas;
- the session total and all nine pane seams (`program_metadata_bytes` after the graphics fields);
- `panes_total`, `panes_sampled`, and `panes_contended`;
- renderer totals, roles, and `live_renderers`;
- `live_fg_probe_workers`, the App's foreground-probe worker threads;
- one shared-device allocator reading.

`process_virtual_bytes` is reserved address space, not consumption. GPU
processes can reserve hundreds of gigabytes without holding that much resident
memory. Compare resident/private figures with `session_total_bytes` and
`renderer_total_bytes`.

Absence states are explicit:

| Value | Meaning |
| --- | --- |
| `unsupported` | the platform or backend does not expose this figure |
| `unavailable` | no previous comparable sample exists |
| `panes_contended=N` | N panes were skipped because a parser or inline-image lock was busy; the session total is partial |
| `allocator_state=none` | no renderer exists, so no allocator was queried |

On macOS, private/committed is `unsupported`; SonicTerm reports resident and
virtual memory but does not substitute an invented value for `phys_footprint`.
On Windows, private/committed is `PrivateUsage` and resident is
`WorkingSetSize`. Linux and other platforms without a process-memory sampler
report all three OS figures as `unsupported`; pane, renderer, and allocator
accounting still runs.

The allocator is sampled once per shared device/context, from the main renderer
or a deterministic visible/warm fallback. Every window, including one opened with
New Window, renders through that device, so the one reading covers them all. A
measured report includes:

```text
allocator_allocated_bytes
allocator_reserved_bytes
allocator_allocations
allocator_blocks
allocator_largest_block_bytes
```

Software adapters use wgpu 30 `MemoryHints::MemoryUsage`; hardware adapters use
`MemoryHints::Performance`. On D3D12, the software policy changes initial
allocator blocks from 128 MiB device / 64 MiB host to 8 MiB device / 4 MiB host.
Those are placement and block-sizing hints, not allocation caps; larger
resources still allocate.

Direct3D 12 reserves a descriptor for every binding a device may have, when the device is created.
SonicTerm asks for 16,384 (1 MiB on the software rasterizer) instead of wgpu's default of a million.
A Windows window the CPU draws on a host without a GPU opens no graphics device at all; see
[Rendering Modes](Rendering-Modes#adapter-classification-and-selection).

### Memory Usage report

The command palette's **Memory Usage** command (`show_memory_usage`, unbound by
default) opens a report window, or focuses and refreshes it when one is already
open. The report is plain text in a pane with no PTY, so it can be selected,
searched, scrolled and copied like terminal output, and typing never reaches a
shell. It is a point-in-time sample: it never refreshes on its own. The OS
figures arrive a moment after the counted ones; if a selection, a mouse press or
drag that may start one, or READONLY mode holds the report pane when they do,
the shown text stays as it is and the new figures appear once the button is
released with nothing selected, the selection clears, or READONLY ends, so a
selection is never wiped while you make or copy it. Pressing `R` always shows a fresh sample.

| Section | What it shows |
| --- | --- |
| `PROCESS (from the OS)` | The figure the platform's own monitor shows, with its peak, plus resident, private committed and virtual figures. macOS reports physical footprint and lifetime peak footprint; Windows reports private commit and peak commit; Linux reports resident set (`VmRSS`) and peak RSS (`VmHWM`). A figure the platform does not expose prints `not available`, never `0`. `GPU (OS)` shows the OS graphics figure under its own name (macOS kernel graphics ledgers, Windows DXGI dedicated and shared usage), or says no query applies; `GPU requested` is every renderer's requested total, labelled as a request (see [Graphics memory](#graphics-memory)). |
| `ACCOUNTED BY SONICTERM` | Renderer and pane totals SonicTerm counts itself, from the same sampling cycle as the `memory snapshot` log line. |
| `DIFFERENCE` | The OS footprint minus SonicTerm's counted capacity, signed and never clamped. It is a diagnostic, not a reconciliation: allocator slack, GPU memory, fonts and untracked allocations land here, and the figures can overlap. |
| `SAMPLE` | Panes measured and panes skipped because their lock was held (`busy, skipped`), so a partial total is never shown as the whole session. |
| `WINDOWS / RENDERERS` | Each window's renderer by part (glyph atlas with size, entries and fit, row caches, scratch buffers), the report window's own renderer, and any warm renderer. Under each renderer, `GPU requested` lists its requested GPU bytes and resource count by class: surface, frame texture, glyph atlas, image atlas and present buffers. |
| `PANES` | Each pane by tab title, split into grid visible, history and alternate, parser, hyperlinks, inline media, PTY output and input, and program status / user vars. The per-pane rows sum to the pane total. |
| `PTY QUEUES` | Every pane's PTY queues summed: bytes in memory (input waiting in the channel, the message the writer is writing, and the resident reply tier's allocation, which a drain keeps) and reply spill on disk, shown apart. A `reply spill files` line shows the process budget's charged file bytes against its size, and a `reply spill compactions` line their count, the longest, and the longest wait for a spool lock. Then the reaper's synchronous teardown fallbacks: how many, how many blocked past 50 ms, the longest and the total, and once any ran, their blocked times in power-of-four microsecond buckets. Each pane's figures are read without taking its queue's lock. |
| `THREADS` | Thread count and names. Threads share the process's memory and hold none of their own. |
| `CHILD PROCESSES` | Each pane shell and its descendants with the OS figure for each (`footprint`, `private` or `RSS`), at most 64 descendants per pane. These are separate processes, not part of SonicTerm's footprint. A process that left its shell's tree, such as a daemonized tmux server, is not listed, and WSL or remote processes are not visible. |

Counted figures are read on the UI thread with the same `try_lock` rule as the
log line. The OS figures, thread list and process walk run on a
`sonicterm-memory-report` thread; the window shows the counted figures with
`sampling the OS figures...` until it answers. At most one walk runs at a time:
a refresh cancels the running walk, which checks for cancellation before each
pane shell and between processes, and the newest refresh's walk starts when it
answers; intermediate refreshes are dropped. On macOS and Linux a child list is
parsed as it is read and reading stops at the 64-process limit. Windows reads one
system-wide process snapshot, which the parent lookup needs, and takes at most 64
children per pane from it. A pane shell is checked against the start time recorded when
its pane spawned it, before and again after its tree is read: a different start
time is reported as exited, and a start time that cannot be read is reported as
`not available (shell identity unverified)`, so a reused pid is never described
as the pane's shell. Tab titles and process names are stripped of control characters before
they reach the report. The report pane keeps 10,000 history rows regardless of
`[terminal] scrollback`, and copy-all copies the rendered text, not the wrapped
grid. Keys and window behavior are on [Keybindings](Keybindings) and
[Runtime Lifecycle](Runtime-Lifecycle).

### Warm spares under memory pressure

On macOS, a memory warning pauses refill of the hidden window pool. Existing
spares remain available for adoption. Critical pressure also releases unused
spares on the next safe maintenance pass, including spares returned while
pressure stays critical. It never closes a live window, tab, pane or PTY.

A burst keeps its highest pressure and its last level. If macOS combines
critical and normal in one callback, the pool drops its spares first. The
30-second cooldown starts on the monotonic clock when maintenance processes
the return to normal. Once monitoring starts, maintenance still processes
signals while the pool is disabled. Re-enabling the pool does not restart the
cooldown. Repeated normal signals do not extend it. A new warning or critical
signal cancels it until normal returns. Expiry does not wake the app; ordinary maintenance refills the
pool. See [Runtime Lifecycle](Runtime-Lifecycle) for the maintenance gates.

A native warning can reclaim one covered background owner; critical pressure can
reclaim two. The allowance is shared over 30 seconds: escalation spends only the
difference. Linux memory-stall notifications are pulses; each starts the normal
refill cooldown. The covered trim never deletes scrollback, PTY data or live views.

For an isolated macOS S12 diagnostic with `perf-hook-checkpoint-memory`, the
`physical recovery checkpoint` log records current physical footprint and the
process lifetime peak before GO and after each phase, including print and the
covered idle hold. A lifetime peak can predate GO. Cover alone is not evidence
of OS pressure; correlate the native event before claiming pressure recovery.

On all platforms, the 30-second retention pass also checks the governor's process
bytes plus the CPU storage of live and spare renderers. At 256 MiB it pauses
refill and releases unused spares on safe maintenance turns. Refill needs two
samples at or below 192 MiB at least 30 seconds apart, with no higher sample
between them. Native pressure can still block refill. These are soft thresholds,
not a quota or a measurement of physical memory returned.

### Covered-window trim

While above the low mark after crossing the high mark, each sample may also
release unused projected-entry and reset buffers and trim one background window under
native cover before the age threshold. In-flight, deferred, parked and stopped
owners are excluded from this extra pass. It does not evict history or change
media, capture or PTY limits.

A window natively occluded for 30 s gives back what its renderer can rebuild.
The retention pass checks every window once per 30 s interval, so the trim lands
30–60 s after the cover, with no timer or wake of its own. It runs before
charging and the snapshot and outside every logging gate, so it happens at the
default log level. It skips a window already trimmed in this covered stretch, a
parked one, one whose device is stopped or refuses work, and a warm spare.
Backend-only occlusion never starts the 30 s count.

The trim releases, inside the device gate: the retained frame texture, down to
1×1 on the GPU presenter (the software presenter's is already 1×1); both present
buffers, back to their initial 4,096 quads (mapped vertex buffers are all dropped), and the vertex scratch; the row
glyph, row quad and row ink caches; both atlas uploads' staging buffers and rect
lists; the held frame scratch (a lent one is dropped when its lease returns);
the chrome title and run tables, keeping the palette; and a promoted image atlas
when no media is visible. A grown glyph atlas can shrink to the scale start on
its first covered trim. After a shrink at that scale start, wait for 600 successful
presents and keep at least the resident tiles' smallest fit with 25% shelf-height
headroom. No such fit, a past eviction or pending uploads prevent a repeat shrink.
A shrink drops every tile on the CPU and replaces the GPU presenter's texture.
The next frame rasterizes
only what it shows. On macOS an atlas buffer of 1 MiB or more is an anonymous
memory mapping that is unmapped when the atlas grows or shrinks, because the
system allocator keeps a freed large block's pages in the footprint as
"Malloc Large (empty)". On other platforms the buffer starts with at most 1 MiB and gets longer in
1 MiB steps as tiles reach its later rows, because Windows charges a process for all of a buffer when
it is made. The atlas is kept while an atlas retry or a growth's timing
is still pending, and is never grown toward the start. The trim keeps a pending
atlas retry and its eviction state, the Windows software frame and the preedit
composition. A device that refuses the work changes nothing. The next frame
is a full first frame, and everything regrows on its normal path; returning to
view clears the trim mark.

A window that stays visible but in the background, such as a stacked or tiled
terminal window that is never fully covered, gives back only its retained frame
texture. The same retention pass releases it when the window is visible, not
frontmost and not a warm spare, has nothing deferred, in flight or pending, and
has presented nothing, and gained or lost no focus, for 60 s. The texture goes
down to 1×1 and the next frame is a full frame that rebuilds it; the row caches,
atlases, drawables and preedit composition stay. The software presenter's
texture is already 1×1, so there it releases nothing. A window that is later
covered still gets the covered-window trim.

Renderer parts are reports, not ledger entries, so the trim lowers
`renderer_total_bytes` in the same pass's snapshot and never a pane charge.
Each renderer entry also reports `renderer_trimmed` and
`renderer_gpu_released_requested_bytes`:
the frame texture, present buffers and installed glyph texture bytes a shrink
removed, as request sizes, not residency, and outside the total.

While a window is visible, the present buffers shrink too: at the end of each
600-draw window, empty draws included, if their capacity exceeds four times that window's peak use
and the initial 4,096 quads, both are recreated at twice the peak rounded up to
a power of two, never below 4,096 quads. On an Apple silicon Mac this resizes the index
buffer and drops the mapped vertex buffers, which also follow each frame's size.

### Detailed retention and reclamation

Set `debug` for per-pane and per-renderer lines:

```toml
[logging]
level = "debug"
```

The 30 s pass uses `try_lock`; it never waits for a pane parser or inline-image
lock. Registration, reconciliation, charging, stalled-capture cancellation, and idle-media
reclamation run at every log level. Only emission is gated. A sampling-only
wake does not request a redraw.

Two reclamations remove user-visible content and therefore log on the
`memory::reclaimed` target even at the default `warn` level:

```sh
grep 'memory::reclaimed' ~/.sonicterm/logs/sonicterm.log*
```

| Message | Meaning |
| --- | --- |
| `cancelled a media capture that stopped receiving` | no bytes arrived for two 30 s intervals; staging was released and the image will not appear |
| `discarded inline images from idle panes` | older images were removed from panes that held a share sized for fewer live panes |

A large single snapshot is not evidence of growth. Compare several consecutive
samples. Rising `grid_history_bytes` points to scrollback; rising
`inline_media_bytes` points to images; `parser_bytes` that remains high across
samples points to an in-flight transfer. A nonzero `panes_contended` means the
aggregate understates the session.

### Sampling a running process

`python3 scripts/soak-harness.py --live` samples the harness itself. To sample
one external process, also pass `--target-pid PID --target-start TOKEN`.
Use the creation token captured at launch: seconds and six fractional digits on
macOS, start ticks on Linux, or creation `FILETIME` on Windows. The target cannot
be the harness. The sampler does not launch a workload or include descendants.

`--duration` counts observations, not seconds. The first observation is at tick
zero. `--cadence` is the positive interval in milliseconds. Leave at least two
observations after `--warmup`. Target mode does not support `--canonical`.
Its `soak-harness/3` report identifies each sample by PID and creation token.
macOS and Linux report resident bytes and thread count. Windows reports working
set, private usage and handle count. Unavailable metrics are `null`.

Only target reports include `physical_footprint_bytes`. On macOS this is the
target's current physical footprint from `proc_pid_rusage`
(`RUSAGE_INFO_V0`), not RSS, Windows private usage or a lifetime peak. The
sampler checks the PID and creation token before and after the probe, even if
the metric is unavailable. On other platforms or when the probe is unavailable,
the value is `null` and the capability is false. Target `--print-schema` lists
the field; its analysis uses the same post-warmup samples as other metrics.

A missing interval, a change in metric availability or process identity, or a
target exit prevents success. The report retains only verified samples up to
that point. A successful collection alone does not prove an uninterrupted
eight-hour workload. Synthetic and self-sampling reports use `soak-harness/1`.

**Offline footprint recovery (macOS).** Use one complete `soak-harness/3`
target report with `--cadence 10000`. Supplying the bounds to
`perf_memory.footprint_recovery` attests that you independently verified the
workload and quiet periods on the sampler's elapsed clock. The report alone
cannot establish either. Use the launch PID and creation token, not values
copied from the report. If you cannot verify the run, clock alignment or
quiet periods, do not claim recovery.

For example, from a trusted repository root, with a verified workload from 130 to
160 seconds, quiet from sampler start until the workload and again from its
end through the final reading, use at least 29 observations (ticks 0–28).
Replace the example identity with the one recorded at launch:

```sh
python3 -I -B - <<'PY'
import json, sys
from pathlib import Path

sys.path.insert(0, str(Path('scripts').resolve()))
from perf_memory import footprint_recovery

trace = json.loads(Path('target.json').read_text(encoding='utf-8'))
print(footprint_recovery(trace, expected_pid=4321, expected_start="1700000000.000042",
                         workload_start_ms=130000, workload_end_ms=160000))
PY
```

Both bounds must fall on 10-second ticks. The first pre-load tick must follow
at least 60 seconds of quiet, so start at 130 seconds or later. Each sample
must finish at its scheduled tick or less than 10 seconds late. The reader
uses raw physical footprint, not RSS, a lifetime peak or the harness's trend
analysis. `pre` covers seven ticks from 70 to 10 seconds before start; `post`
covers seven from 60 to 120 seconds after end. `peak_bytes` is the largest
**observed** value from start inclusive to end exclusive, not a continuous peak.

Each window retains `values_bytes` in order, `median_bytes` and `spread_bytes`
(maximum minus minimum). Both spreads must be at most 5% of their respective
medians. For `ok`, `residual_bytes` is post minus pre using the medians.
`recovered_fraction` is `(peak − post) / (peak − pre)` without clipping, or
`None` if peak does not exceed pre. `stable_from_ms` and `confirmed_ms` are the
actual elapsed times of the first and seventh scheduled post observations,
not the true onset of stability. `unstable` retains both windows and the peak.
`invalid`, `incomplete` and `unavailable` also give a reason, not a recovery
claim. Keep the original trace. Marginal bytes per pane require separate
workload and pane-count evidence; this reader does not compute them.

**Marginal footprint per added pane (macOS).** `marginal_footprint` compares
one matched trial from two independent launches. Use adjacent counts in order:
1→2, 2→4, 4→8, 8→16 or 16→32. Supply exactly the following keys for **each**
launch from trusted records, not from the sampled JSON:

- `expected_pid` and `expected_start` identify the launch. The pair must differ;
  a reused PID with a different creation token is valid.
- `pane_count`, `window_count` and `trial` are positive integers. `revision` is
  the full 40-digit lowercase hexadecimal commit ID. `runner`, `workload` and
  `config` are nonblank identifiers. All except `pane_count` must match.
- `workload_start_ms` and `workload_end_ms` must match. Both traces must use
  the same cadence, duration and warmup and pass the recovery checks above.
- Set `attested=True` only after independently verifying each launch, its
  revision, runner, workload, configuration, trial, bounds and quiet periods,
  and that pane count, window count and layout stayed fixed throughout each
  run. A trace cannot establish these facts or prove the cause of a difference.

For example, from a trusted repository root, replace both example records with
verified values for the two launches:

```sh
python3 -I -B - <<'PY'
import json, sys
from pathlib import Path

sys.path.insert(0, str(Path('scripts').resolve()))
from perf_memory import marginal_footprint

smaller = dict(expected_pid=4321, expected_start="1700000000.000042", pane_count=2,
               workload_start_ms=130000, workload_end_ms=160000, window_count=1, trial=1,
               revision="a" * 40, runner="mac-host", workload="typing", config="fixed-grid", attested=True)
larger = dict(expected_pid=5432, expected_start="1700000500.000043", pane_count=4,
              workload_start_ms=130000, workload_end_ms=160000, window_count=1, trial=1,
              revision="a" * 40, runner="mac-host", workload="typing", config="fixed-grid", attested=True)
two, four = (json.loads(Path(name).read_text(encoding='utf-8')) for name in ('two.json', 'four.json'))
print(marginal_footprint(two, four, smaller=smaller, larger=larger))
PY
```

For `ok`, `pre_mib_per_pane` and `post_mib_per_pane` each subtract the smaller
run's median footprint in bytes from the larger run's corresponding median,
then divide by the added pane count and 1,048,576. Zero and negative values
are retained. These are signed process differences for one trial, not per-pane
allocations, an aggregate or a timing verdict. Missing, extra or invalid metadata,
nonadjacent counts, reused launches, mismatches or a non-`ok` reading give
`invalid` with a reason and no per-pane figures. When recovery is evaluated,
`smaller` and `larger` retain both readings, even if one fails.

### Code locations

| Topic | Primary paths |
| --- | --- |
| Governor, ledger, reservations | `crates/sonicterm-resource/src/{ledger,owner,reservation}.rs` |
| Resource contracts and owner kinds | `crates/sonicterm-types/src/resource.rs` |
| Pane limits and owner registration | `crates/sonicterm-app/src/app/{mod,owners}.rs` |
| Pane measurement, charging, reclamation | `crates/sonicterm-app/src/app/retention.rs` |
| Aggregate snapshot | `crates/sonicterm-app/src/app/memory_snapshot.rs` |
| Memory Usage report model, rendering and action routing | `crates/sonicterm-app/src/app/memory_report.rs` |
| Memory Usage report window, refresh and OS sampling worker | `crates/sonicterm-app/src/app/memory_report_window.rs` |
| OS footprint, peak, threads and child-process walk | `crates/sonicterm-logging/src/process_report.rs` |
| OS graphics figure (macOS kernel ledgers, Windows DXGI usage) | `crates/sonicterm-logging/src/graphics_memory.rs` |
| Per-renderer requested GPU bytes by class | `crates/sonicterm-gpu/src/graphics_ledger.rs` |
| Uploads without copies | `crates/sonicterm-gpu/src/mapped_upload.rs` |
| Inline-media limits | `crates/sonicterm-app/src/app/media.rs` |
| Grid and hyperlink limits | `crates/sonicterm-grid/src/{grid,hyperlink}.rs` |
| Row forms, what a row remembers, history packing | `crates/sonicterm-grid/src/{line,line_tail,line_packed,history}.rs` |
| Parser capture limits | `crates/sonicterm-vt/src/vt.rs`, `crates/sonicterm-vt/src/vt/staging.rs` |
| PTY queue limits | `crates/sonicterm-io/src/pty.rs` |
| Renderer retention and allocator report | `crates/sonicterm-gpu/src/core.rs` |
| Guard-correlation records (raw recording only) | `crates/sonicterm-app/src/app/guard_correlation.rs` |
