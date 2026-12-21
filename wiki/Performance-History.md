# Performance History

[简体中文](Performance-History-zh-CN)

This page explains how SonicTerm v1.6.0 is faster than the v1.5 line. It covers
two steps: v1.5.8 to v1.5.9, then v1.5.9 to v1.6.0. Each section says what
changed in the code and how much it moved the numbers.

All numbers are medians from the hosted perf-full comparison in
[Development and Release](Development-and-Release). Each run builds both
versions and runs them in turn on the same GitHub runner. They are
CI-runner numbers, not numbers from a physical desktop. Use them to judge
direction and size, not as exact values for your machine.

## v1.5.8 to v1.5.9

### Text renders from per-pane snapshots

Before v1.5.9, the renderer locked each visible pane's terminal parser while
it built a frame. A pane that was busy parsing output could make the whole
window wait.

Now each pane's terminal worker publishes an immutable snapshot of its rows.
The renderer draws text from these snapshots and never takes a parser lock.
A busy pane keeps its last snapshot on screen and does not block the others.
Rows are shared copy-on-write, so a snapshot does not copy the whole grid.
Inline images still use their own non-blocking store check.

```mermaid
flowchart LR
    PTY[PTY output] --> Worker[Pane worker parses]
    Worker --> Snap[Publishes immutable snapshot]
    Snap --> Render[Renderer draws, no parser lock]
    Render --> GPU[GPU or software present]
```

The batch that answers your keystroke publishes at once, so the echo does not
wait for the worker's quiet timer. Streaming output still coalesces. A
foreground edit shares the display's next refresh slot, so it cannot pile up
extra presents that stall on the next drawable.

### Less memory per pane

- Cold scrollback is packed. Plain ASCII rows use a compact form.
- Short rows are packed before a snapshot pins them, so streams of short
  lines do not keep full-width rows alive.
- Memory owners reclaim together under a shared budget, and native memory
  pressure on each OS triggers reclaim.

### Faster output parsing

- A run of plain printable ASCII is written to the grid in one edit, not one
  call per byte.
- When history drops a short prefix, the remaining cells stay in place
  instead of sliding the whole row.

### Less repeated work

- Fallback fonts are opened once per frame and reused.
- Idle redraws allocate nothing, and scratch buffers survive failed frames.
- Unchanged geometry is reused, and only damaged GPU ranges are uploaded.
- Short searches finish their history scan inside a small budget on the
  worker, so the first frame shows the full result.
- Hidden and covered windows skip redraw requests.

### v1.5.9 against v1.5.8

| Area | v1.5.8 | v1.5.9 |
| --- | ---: | ---: |
| macOS typing latency p95 (S2) | 32.4 ms | 8.0 ms |
| macOS typing latency p95 under output (S2/flood) | 33.2 ms | 9.8 ms |
| macOS typing latency p95 with images (S11) | 35.0 ms | 5.2 ms |
| Grid memory per pane, long scroll (S7) | 16.0 MiB | 2.9 MiB |
| Grid memory per pane, history (S8) | 2.0 MiB | 0.6 MiB |
| macOS footprint, long scroll (S7) | 62.9 MiB | 43.9 MiB |
| Linux flood throughput (S3) | 13.9 MB/s | 18.6 MB/s |
| Linux CPU per MB of output (S3) | 0.13 s | 0.09 s |
| Windows CPU per MB of output (S3) | 0.11 s | 0.09 s |

## v1.5.9 to v1.6.0

### Startup no longer stalls after the first frame

SonicTerm keeps a warm spare window so a new window or tab opens fast. In
v1.5.9 the spare configured its Metal surface right after the first frame.
That call waits for outstanding GPU work, so the event loop stalled for about
a hundred milliseconds just after startup.

Now the spare keeps its window, renderer, fonts and atlases, but configures
its surface only when it is used. A new child at the same scale also skips a
duplicate font and atlas rebuild.

### Cheaper frames

- Background quads reuse the row key the glyph pass already staged, instead
  of hashing every cell of the row a second time.
- When a vertex slot keeps its material, only its position and texture
  corners are rewritten.

### Search after output plus an edit

A query edit replaces the old search view. An early redraw could use up the
one fast-redraw pass before the edited view existed, so the full result then
waited for normal pacing. The pass is now kept for the first edited view.

### Less code

About 2,000 lines that nothing used were removed: font helpers, test hooks,
renderer diagnostics, a replaced tab-transfer model and blanket import
allowances. Test-only redraw state is now built only for tests.

### v1.6.0 against v1.5.9

| Area | v1.5.9 | v1.6.0 |
| --- | ---: | ---: |
| macOS startup wall, rest (S6/rest) | 0.38 s | 0.22 s |
| macOS startup wall, output flood (S2/flood) | 0.39 s | 0.23 s |
| macOS startup wall, four busy panes (S13/sustained-4) | 0.28 s | 0.18 s |
| macOS search, edit to correct result, history (S8) | 16.8 ms | 1.1 ms |
| macOS search, edit to correct result, dense output (S8) | 16.8 ms | 3.3 ms |
| Windows typing frame dispatch (S2) | 2.15 ms | 1.56 ms |
| Windows flood frame dispatch (S3) | 3.12 ms | 2.52 ms |
| macOS synced-output frame dispatch (S10/sync) | 3.94 ms | 3.36 ms |
| Linux flood frame dispatch p95 (S3) | 41.3 ms | 36.4 ms |

Across 15 macOS scenarios, startup wall time fell between 22% and 43%.

## Overall

From v1.5.8 to v1.6.0, typing on macOS reaches the screen about four times
faster at the 95th percentile. Panes hold far less grid memory, and output
costs less CPU on Linux and Windows. Startup is quicker and search shows the
right result in the first frame.

See [Rendering Modes](Rendering-Modes), [Memory](Memory) and
[From Keypress to Pixel](From-Keypress-to-Pixel) for how these parts work
today.
