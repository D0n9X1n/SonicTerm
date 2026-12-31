# Runtime Lifecycle

[简体中文](Runtime-Lifecycle-zh-CN)

Follow startup, tab and pane changes, then shutdown. Each section names the
object responsible and the order of work. The system map is in
[Architecture](Architecture); correctness checks are in
[Architecture Internals](Architecture-Internals).

### Process startup

```mermaid
flowchart TD
    platform["platform preflight"]
    diagnostics["panic hook, exit trace, session marker, breadcrumbs"]
    config["load sonicterm.toml<br/>collect fallback warnings"]
    logging["initialize [logging]<br/>replay warnings"]
    assets["load theme, keymap, packaged fonts"]
    shell["create platform Shell"]
    loop["ShellRunner creates EventLoop&lt;UserEvent&gt;"]
    app["create App and install bridges"]
    resumed["resumed callback"]
    early["start the first pane's program"]
    window["create native window + GpuRenderer"]
    pane["seed startup tabs<br/>the first tab takes the waiting pane"]

    platform --> diagnostics --> config --> logging --> assets --> shell
    shell --> loop --> app --> resumed --> early --> window --> pane
```

macOS and Linux install panic and exit diagnostics before config loading.
Windows first sets per-monitor-v2 DPI awareness, parses CLI options, and queues
a startup script request. `--refresh-shell-associations` returns before the
normal diagnostics path. Other Windows startup continues with the same panic,
exit, session, breadcrumb, config, and logging setup.

A missing or invalid startup config falls back to defaults and records a
warning. The binaries delay logging initialization until after `[logging]` is
available, then replay collected warnings. Logging initialization itself is
best-effort.

All three binaries arm a session marker before normal application work. They
associate crash artifacts with that session and start a non-blocking breadcrumb
writer when available. The shared shell exit policy records `CleanShutdown`,
flushes the writer, and marks the session clean only after native PTY teardown
settles. Interactive mode also requires a successful event-loop result; a smoke
failure can still mark clean when its native teardown settled.

Platform startup adds these steps:

- macOS disables AppKit automatic window tabbing for the process before any
  SonicTerm window. It installs the native menu from the first `resumed` callback;
  the one-shot window-ready hook applies `setTabbingMode: 2` to the initial window.
- Windows initializes OLE on the UI thread. DWM backdrop and the `muda` menu are
  installed after an HWND exists. Native tab drag registration uses the same
  UI thread.
- Linux forces unsupported material backdrops to opaque and preflights the
  packaged Symbols Nerd Font Mono. On every platform, `--runtime-smoke` uses
  separate scratch config/log roots, a 30-second in-app proof deadline, and a
  45-second process-tree watchdog.

The binaries load theme and keymap assets, build `MacShell`, `WindowsShell`, or
`LinuxShell`, and call `run`.

Immediately before shell construction, each native binary records one typed
`ProcessPrivilege` snapshot for the SonicTerm process. Windows opens the current
process token with `TOKEN_QUERY`, reads `TOKEN_ELEVATION`, and closes the token
handle. A failed query is logged and classified as unprivileged rather than
claiming an elevation that was not observed. macOS and Linux compare `geteuid()`
with zero. The process snapshot is not inferred from usernames, environment
variables, shell prompts, or title text.

Separately, the Windows foreground-process probe selects the deepest descendant
of every tab's active pane, queries that PID's `TOKEN_ELEVATION`, and stores the
result on the owning tab. One process-table snapshot and ancestry index serve all
stale visible tabs in a window, including inactive tabs. If UIPI denies access to
a high-integrity leaf, the same selected ancestry is checked for the actual
`gsudo.exe` broker. This state shares the existing 500 ms foreground-title cache.
Accepted PTY input fixes a sample deadline 500 ms later; output activity debounces a
pre-warning sample until 500 ms of quiet but cannot postpone that input deadline.
While any per-tab warning remains in an otherwise regular process, fixed 500 ms
samples continue until the regular shell becomes foreground again. Unchanged
probe-only wakes do not repaint, and idle or globally elevated sessions add no
foreground-probe heartbeat. The state changes no title string and invalidates tab
chrome when only elevation changes. Other platforms use only the startup process
snapshot.

### Shell and event-loop construction

Each platform shell wraps one `ShellRunner`. The runner owns the
theme, config, keymap, process-privilege snapshot, optional asset loaders, native
drag hooks, startup payload, breadcrumb recorder, and one-shot native-window
hooks. It installs the snapshot on `App` before queuing any startup payload.
`App` then passes the same value to every main- and child-window render call, so
new tabs, new windows, and torn-out windows cannot disagree about process
privilege. The value participates in retained-frame identity.

`ShellRunner::run`:

1. calls idempotent tracing initialization;
2. creates `EventLoop<UserEvent>` with `ControlFlow::Wait`;
3. installs menu, OS-drag, and open-script proxy bridges;
4. constructs `App` with the event-loop proxy;
5. installs the optional hooks and backends;
6. queues any startup tab payload;
7. calls `run_app`;
8. calls idempotent `App::finish_session` on both success and error, then returns
   `ShellRunResult` with the original result and a separate teardown-settled flag.

During construction, `App` builds the closed command palette once from the
active locale and keymap. Command labels, search text, first-binding shortcuts
and display order are ready before the first open. Locale and keymap changes
refresh the same palette even while it is closed, without opening a new session.
When only command availability changes, the palette updates disabled reasons
and execution checks without reranking results or moving the highlight.

A startup tab payload cannot be installed before a `WindowState` exists.
`new_tab_from_payload` therefore stores it in `pending_os_drag_payloads`.
After `resumed` seeds the default shell tab, the app drains that queue and
creates an additional destination tab.

`App` implements `ApplicationHandler<UserEvent>`:

| Callback | Responsibility |
| --- | --- |
| `resumed` | run the one-shot resumed hook; start the first pane's program; create the first native window, renderer, owner records, and tabs with their panes |
| `user_event` | handle typed redraw, menu, open-script, drag, update, process-exit, path-probe, input-rejection, and smoke events |
| `window_event` | handle keyboard, mouse, IME, resize, focus, redraw, and close for one `WindowId` |
| `new_events` | service `WaitUntil` deadlines and request deferred frames |
| `about_to_wait` | drain pending exit; deliver the file drops `window_event` collected this turn, one list per window; maintain warm windows; sample/reclaim memory; expire notifications; choose the next wait deadline |
| `exiting` | record orderly event-loop exit |

After each `user_event`, pending window creation is drained before deferred
OS-drag teardown. This order lets a `DroppedOnEmpty` tear-out install its new
window before drag cleanup scans the live window map.

### First window and pane

On macOS and Windows `do_resumed` starts the first pane's program before it builds the window. A
shell's startup needs neither the window nor the renderer, and its size is the configured grid.
If the window may open at another size, the program starts with its tab instead, so it never reads
a size the window does not have. That is so when the grid does not fit the primary screen's free
area (without the taskbar, menu bar or Dock, and less the window's own frame), when it is below the
window's 30x10 minimum, and on Linux, where a window manager may tile the window. The
configured font is measured to find out, and the renderer then uses the font loaded here.
The agent control server starts first, when it is enabled, so this shell gets `SONICTERM_CONTROL`
like every other one. The platform has delivered what the launch should open by then, so opening a
file from Finder starts one shell, not a default one as well.

The pane runs the first queued terminal launch, or the default shell when none is
queued. If a script draft comes first in the queue, no pane starts early, because a draft is typed into a
pane that has a tab. Runtime smoke starts no pane early.

The program's output, and any question it asks the terminal, waits in the pane's queue. Nothing
parses it yet, because an image moves the cursor by cells whose pixel size only the renderer
knows. The first main-window tab that asks for the same launch takes the pane, sizes it like any
other, and only then starts the workers that parse its output. A pane that no tab took is retired.

`do_resumed` first runs the one-shot `on_resumed` hook and starts that program. It bounds the configured
cell geometry, creates the native window, enables IME, applies the native
background, and reads the monitor refresh period.

Normal startup treats native window or renderer creation failure as fatal and
panics because there is no terminal window in which to report the failure.
Native runtime smoke records `Display` or `Gpu` failure and exits instead.

`GpuRenderer::new` creates the native surface on the event-loop thread. On
macOS a scoped worker negotiates the adapter and device while the event-loop
thread builds the font stacks and resolves cell metrics. Each configured
CoreText family lookup parses a collection once even if several descriptors
name it. The font picker enumerates installed families only when opened.
If the worker cannot start, negotiation runs inline, as on Windows and Linux.
Both jobs finish before surface configuration. The app resolves software
rendering and frame pacing after the adapter is known.

A new window or warm spare can reuse immutable presentation pipelines, their
layouts and the blitter from a completed renderer on the same device and
format. Each window owns its uniform, vertex and index buffers, atlas bindings,
retained frame, caches and fonts. A replacement device builds new programs.
A new tab uses its window's renderer. Every PTY launch except the early first pane
waits for the final cell geometry and successful native registration; no setup work
waits for first input.

The app then:

1. registers native drag hooks for the window;
2. runs `on_window_ready` for platform work that needs a real handle;
3. creates the main `WindowState`;
4. inserts it with a `Window` resource owner;
5. creates the tabs the launch queue asks for, or one default shell tab, and retires an
   early pane no tab took;
6. replays queued OS-drag payloads;
7. records `Ready` breadcrumbs.

The performance harness starts `startup` just before building the App. First
present ends when the first successful main redraw returns. Startup wall time
also includes the first `about_to_wait` after that presentation, including any
warm-pool work in that pass. That barrier does not prove
usable content or warm reuse.

### Window, tab, and pane ownership

```mermaid
flowchart TD
    app["App"] --> windows["HashMap&lt;WindowId, WindowState&gt;"]
    app --> process["ResourceGovernor Process owner"]
    windows --> window["WindowState"]
    window --> native["Arc&lt;Window&gt; + GpuRenderer"]
    window --> tabs["TabBar + Vec&lt;TabState&gt;"]
    window --> panes["HashMap&lt;PaneId, PaneState&gt;"]
    window --> winowner["Window owner guard"]
    tabs --> tab["TabState<br/>PaneTree + active pane + search + command"]
    panes --> pane["PaneState"]
    pane --> parser["Arc&lt;Mutex&lt;Parser&gt;&gt;<br/>Parser owns Grid"]
    pane --> pty["Option&lt;PtyHandle&gt;"]
    pane --> redraw["Arc&lt;Mutex&lt;Option&lt;WindowId&gt;&gt;&gt;"]
    pane --> media["inline images + media charge"]
    pane --> paneowner["AppPane owner + class charges"]
```

The main window is one entry in the window registry. `main_window_id` identifies it.
Torn-out windows use the same `WindowState` type and the same event map.

`TabBar` stores tab identity, title, order, and active index. The parallel
`Vec<TabState>` stores one `PaneTree` per tab. Tree leaves are pane ids.
`WindowState::panes` stores the live `PaneState` objects for every tab in that
window.

`PaneState` owns the parser and optional PTY handle. The parser owns the grid.
The pane also owns terminal-mode atomics, command events, inline images, its
shared redraw target, resource reservations, and owner guard.

Process-wide state stays on `App`. This includes the command palette and its
attached window, broadcast state, resource governor, warm-window
pool, native drag backends, and event-loop scheduling flags.

### Creating tabs and splits

Ordinary new tabs and splits in main and child windows use the source pane's
validated local OSC 7 CWD when no explicit CWD is supplied. Only empty authority,
`localhost`, or the exact local hostname with a native absolute path of at most
4,096 decoded UTF-8 bytes qualifies. Explicit CWD wins; new windows do not inherit
pane CWD. OSC 133 `B` ends the prompt without starting timing; `C` starts execution,
and `A`/`D` retain their existing regions. See [Terminal IO and VT](Terminal-IO-and-VT).

A main-window tab allocates a pane id, creates parser/grid state, attempts to
spawn a PTY, starts worker threads on success, inserts one `Tab`, and inserts a
single-leaf `PaneTree`. It immediately reconciles the new pane's `AppPane`
owner.

Before creating a pane or PTY, both split helpers verify that the active tab's
focused id is a tree leaf with a live `PaneState`. A refused split preserves the
tree, zoom, and focus. A live child consumes its split request even when refused,
so neither action route can fall through to the main window. A main-window split
then creates another `PaneState`,
replaces the active tree leaf with a horizontal or vertical split, exits zoom on
success, and focuses the new visible leaf. It immediately reconciles its owner,
resizes each visible grid and PTY to its own rectangle, flashes focus, and
requests redraw. The active pane therefore participates in the next visible
layout and coherent parser-guard collection.

Main and child operations share `WindowState::complete_topology_change`.
Each operation chooses its focus, zoom, and tab placement; completion validates
the parallel tab collections and active/visible pane identity, derives visible
grid/PTY geometry, registers ownerless panes, resets the IME anchor cache,
invalidates hover, removes stale selection/scrollbar state, marks damage, and
requests redraw. Split, close, focus, tab navigation/reorder, merge, attach, and
tear-out reach this common boundary. Departing panes release both renderer row
caches through `remove_pane`; rollback preserves the source graph rather than
running success-only resize or focus effects.

If PTY spawn fails, the pane remains in the topology with `pty: None`. It has a
parser and grid but no reader, writer, VT worker, or child process.

### Pane process exit

A pane closes automatically only when its child has a known clean exit: status
zero and no terminating signal. The VT worker classifies the exit and sends
`UserEvent::PaneProcessExited { pane_id, was_clean }`.

| Classification | Result |
| --- | --- |
| `Some(true)` | close the pane; close its tab if it was the sole leaf; close or hide the window according to normal empty-window policy |
| `Some(false)` | keep the pane and its scrollback visible |
| `None` | keep the pane and its scrollback visible |

The worker, not the event loop, waits for exit status. PTY EOF and child status
becoming observable are unordered. `observe_child_exit_status` polls for
at most 250 ms with a 10 ms interval. It reports `PaneExitStatus::Unknown`, sent
as `None`, on timeout or probe failure.

Unix and Windows discover exit differently.

On macOS and Linux, the PTY reader reaches EOF and drops the output sender. The
VT worker sees channel disconnection. Its receive timeout is one hour, so an idle
pane has no periodic exit poll.

On Windows, the pane's own `HPCON` keeps the output channel open until
`PtyHandle` drops. The VT worker polls `PtyChildExitProbe` every 500 ms. That is
two wakeups per second per idle pane.

Before reporting Unix exit, the probe uses `waitid(..., WNOWAIT)` and kills the
child's process group/session descendants. It preserves status long enough to
classify clean versus unclean exit.

### Resource ownership and retention

The GUI's live resource tree is:

```text
Process
  Window
    AppPane
```

`App` creates the `Process` root. Inserting a window creates its `Window`
owner. Registering a window also reconciles panes already inside it. A failed
window registration logs a warning and leaves the window usable, but the window
and its panes stay outside hierarchy accounting for that window's lifetime.

Pane owners use `PANE_COMMITTED_BUDGET_BYTES`, which is twice the sum of the
charged seam caps. Process and window owners use tracking-only limits. The
per-seam caps remain the real memory limits; the pane budget is a total-ledger
backstop.

`about_to_wait` calls `sample_pane_retention`. The first call samples
immediately. Later calls run every 30 seconds. A dedicated memory deadline wakes
an otherwise idle event loop. A memory-only wake does not request a frame.

Each due pass runs in this order:

1. cancel captures whose progress was unchanged for two consecutive samples;
2. trim idle panes if process inline media exceeds 256 MiB;
3. repair pane-owner parentage and register ownerless panes;
4. measure each pane and resize its live charges;
5. emit aggregate, pane, session, and renderer diagnostics when their log levels
   are enabled;
6. record non-blocking resource breadcrumbs when a recorder exists.

Reclamation and charging are independent of log level. `measure_pane` uses
`try_lock` for the parser and inline-image store. A contended pane is skipped and
keeps its previous charge.

Charges resize in place; skipped or refused samples keep the prior charge and
may lag memory. Transfers move all charges atomically before guard replacement
or source reaping; refusal restores source custody. Unregistered destinations
accept no nonzero charge. Renderer storage is measured outside the governor.
See [Memory](Memory) for `try_resize`, `transfer_many`, and `transfer_batch`
accounting rules.

Release order is leaf-first:

1. drop or clear pane `CommittedReservation` values;
2. drop the pane `OwnerGuard`;
3. drop the window `OwnerGuard` after all pane guards.

A governor owner refuses to close while it has charges or open children.
`OwnerGuard::drop` logs a warning and leaves a refused record retained. It does
not retry.

### Input state changes

Keyboard ownership and terminal-byte encoding are summarized in
[From Keypress to Pixel](From-Keypress-to-Pixel). Native input reaches
`write_to_pane` after local routing and encoding. The pane's bounded queue and
rejection diagnostics are the only admission path.

```mermaid
flowchart TD
    source["native input or lifecycle code"]
    live["App / WindowState mutation"]
    boundary["bounded PTY, redraw, or side-channel operation"]

    source --> live --> boundary
```

`App`'s typed owners hold all live state: windows, geometry and focus in the
window registry (its `WindowMap`, `main_window_id` and `frontmost_window`) and
native focus; tabs in each window's `TabBar` and parallel `TabState` vector;
panes in each `TabState`'s `PaneTree` and the window's `PaneMap`; pointer
gestures, cursor and selection in each window; tab search and the palette's
attached window in the interaction state, which also holds broadcast scope; and
live pane process observations. No second model mirrors them.

Window keys start at one, are monotonic, and are removed on closure without
reuse. Missing, removed, and zero keys do not mean main or frontmost. Native
window close, tab and pane actions, and the exit that follows the last window
closing decide from live topology only; an explicit Quit (menu, palette or the
repeated chord) exits whatever is open, once the question before a close, if any, is
answered.
Source-less menu actions may select the current window, but an explicitly named
missing source never falls through to a different terminal.

### Redraw and wait lifecycle

Outside a synchronized-output hold, the pane VT worker checks pending output
after each batch. The latest keyboard or IME write to the foreground hardware
terminal can flush the first nonempty batch read on the active pane strictly after
that write and less than 150 ms later, without waiting for quiet. A focus transfer,
cover or hide revokes this hint.
Otherwise it flushes at 128 KiB, at 8 ms or on a quiet timeout.
The worker requests at most 3 ms per wait, capped by the time left in the 8 ms
since it received the first pending nonempty batch.
This bounds the requested wait, not when the worker wakes or an echo appears.
At most one `UserEvent::PaneOutput` is outstanding per pane.

Each pane owns an `Arc<AtomicU64>` output generation and a plain observed
generation; both travel with its `PaneState` on transfer. The worker publishes a
Release increment only after a nonempty batch has returned from parser, media,
and host-event processing. The event-loop thread acknowledges the pane in the window that holds it now,
runs that owner's command maintenance even when hidden or stopped, then marks
Output only when its visible output advanced, or Chrome when only command chrome
changed. Transfer changes the shared target without replacing the generation.

Desktop shells track pending command queues across all windows. A worker marks
its pane under the queue lock before publishing output. A drain clears the mark
under the same lock. The mark moves with the pane; the last owner releases any
undrained mark on retirement. With no pending queues, output service and redraw
skip the queue sweep. Otherwise they lock only marked queues in tab and leaf
order. A directly constructed `App` still polls every queue because callers can
write to the public queues themselves.

Each window owns cause generations, input immediacy, its raw monitor period,
last actual present, and suppression state. The public `last_render: Instant`
is the last-attempt clock. On hardware, streaming is paced from `stream_clock`,
which a settled input attempt that presented nothing does not advance; timeout,
contention, software and every other outcome stay paced by attempts. Without a
display link, a presented early echo is paced from the streaming slot it took.
`request_redraw(&self)` remains a native pass-through. Software degradation is resolved from global policy at decision time.
Visible output controls burst pacing. Each attempt captures its window's cause
generations and the synchronized-output reset counts from the projected views.
Completion cannot spend another window's causes or credit a later publication.

`RedrawRequested` can still be delayed to the next frame boundary. Hardware
uses the monitor period. Resolved degradation uses 25 ms, or 50 ms during
IME composition. Pure user input bypasses pacing on hardware; degradation can
coalesce it. Without a display link, on either renderer, a verified echo can take
the next streaming slot early.

The event loop combines these deadlines into one `ControlFlow::WaitUntil`:

- pending main-window redraw;
- pending child-window redraws;
- cursor blink;
- notification expiry;
- per-window command-badge transitions while the tab bar is visible;
- five-second quit confirmation;
- scrollbar idle-hide;
- Windows OSC 52 clipboard reassertion when pending;
- Windows foreground-process sampling when armed;
- pending pointer-motion retries;
- status line samples and transient segment deadlines;
- 30-second memory sampling.

The fold keeps each deadline's owner and kind in `DueWork`; it services only entries
whose deadline has arrived and coalesces multiple reasons for the same owner into
one native request. A child-only wake never redraws main. Main cursor blink and
main/child scrollbar and notification expiry keep explicit owners. Foreground
sampling redraws only changed windows, including main. Quit confirmation, memory,
pointer motion, OSC 52, and smoke maintenance do not suppress a coincident repaint.
If no entry is due, servicing leaves the list intact. The next complete fold
reuses storage for up to 256 entries and discards larger allocations before
rebuilding. This does not limit how many deadlines can be armed. Command badge
transitions feed the list directly. With no deadline, `ControlFlow::Wait` parks the loop. The system can still
wake it for its own reasons, as macOS does while it measures an app's launch. A turn that
brings no event before the armed deadline ends at once and leaves the wait as it is.

A visible sibling or an active accessibility client can keep status line sampling
running. A sample is not a redraw. `status_line_redraws` counts strip content
changes that request a frame for an eligible window, not changes held for reveal
or frames actually presented.

Command badges use the existing six-second threshold for inactive running tabs and
three-second lifetime for completed commands, including the active tab. Each timer
captures its window, stable tab id, and command identity; a close, transfer, status
replacement, or activation cannot spend another tab's old deadline. The attempt
also captures future badge transitions before rendering samples them;
the wait fold consumes due entries before replacing them. A transition crossed
during rendering or an unrelated event therefore still schedules its owner, without
re-arming a past deadline. Each transition marks only its owner's
chrome and coalesces with an in-flight request. A hidden tab bar adds no badge wake;
a suppressed window keeps pending dirt without requesting a frame. No periodic
badge heartbeat is added, and memory-only wakes still do not repaint.

Settled Unchanged/Noop/NoPanes outcomes consume the captured request without
claiming a grid acknowledgement or arming a dirty-row heartbeat. CachedReblit
also records an actual presentation. Every renderer call updates `last_render`
once and spends captured input immediacy, including failures and presenter-owned
retries. The same completion, shared by main and child windows, moves
`stream_clock` too, except for a hardware Settled attempt for new input with no
timeout or contention floor. Timeout is app-paced and backend Occluded suppresses frames with a
macOS-only slow availability probe; atlas and other surface reasons retain renderer
retry ownership. App-hidden windows, native cover and zero-size clients contribute
no frame deadlines. Reveal invalidates the retained frame key and restores demand
for the latest visible views. Switching tabs or zooming a pane drops idle scrollbar
deadlines for panes no longer shown, without waiting for a successful frame.
See [Rendering Modes](Rendering-Modes).
Device-stop reporting runs before visibility/topology suppression through an assembly-free one-time report seam;
a stopped generation contributes no frame deadlines.

Main and child windows validate the visible layout and project installed text
snapshots without probing a parser. They use `try_snapshot` only for visible
image stores. A missing text view or images ahead of the matching text leave
the frame pending without a contention retry. A busy image store defers the
whole frame and sets `retry_not_before` to the attempt time plus the window's
effective frame period. This floor is separate from normal pacing. Early input
or redraw events cannot bypass or extend it. Another miss when due rearms it.
A complete projection clears it before renderer-specific retries; removing the
window discards it. Hidden image lists are not visited during redraw.

`GpuRenderer::render_snapshot_releasing` releases image snapshots after assembly,
before presentation. Only a newly presented frame can acknowledge drawn rows.
The app checks receipts against the submitted views and passes per-row dirty
generation limits to the producer. The producer checks the live owner and screen
before clearing rows. Newer writes remain dirty. No blocking redraw lock or
unconditional heartbeat is needed.

### Config reload and save

Configuration is loaded at startup and re-read only by
`Action::ReloadConfig`. There is no filesystem watcher or periodic reload.

Reload strictly parses `sonicterm.toml`. A parse failure keeps the active config
and writes a warning; it does not show a user notification. A successful base
parse clears the warm-window pool, then applies the new settings to all live
windows and panes.

Theme and keymap files are loaded separately. A theme or keymap load failure
writes a warning and retains the previously loaded asset. Other valid config
fields still apply, and the new base config becomes active. `[logging]` changes
cannot replace the installed tracing subscriber; they take effect on the next
process launch.

Depending on changed fields, reload can:

- update theme colors and parser palette replies;
- rebuild fonts and resize grids and PTYs when metrics change;
- update locale, cursor, padding, opacity, scrollbar, and panel layout;
- switch resolved software-render policy and surface settings;
- update scrollback, tab width, notification settings, and key hints;
- clear and later rebuild the warm-window pool.

**Save Current Settings** writes the live `[font].size` and effective
`[font].weight_scale`, and each `[status_line]` key (`enabled`, `hide_sensitive`, `clickable`, `position`, `font_scale`,
`left`, `center`, `right`) whose session value differs from the file on disk. It
does not save theme, locale, tabs, panes, or other runtime state. The values are
already live, so save does not reload or reapply them; the written `[status_line]`
becomes the baseline that session status line choices reconcile against.

Save behavior is:

1. validate finite font size and `weight_scale` in `0.5..=5.0`;
2. create the commented starter config if the file is absent;
3. resolve a destination symlink;
4. take an in-process path lock and a cross-process sidecar lock;
5. strict-parse the current file and preserve LF or CRLF convention;
6. patch the two numeric values and each `[status_line]` key whose resolved
   value differs from the session, while preserving comments, unknown keys,
   order, decoration, and permissions; the result must parse, validate and
   resolve to exactly the session's status line, or nothing is written;
7. write and `sync_all` a unique same-directory temporary file;
8. reject an external edit detected before replacement;
9. atomically rename or replace the destination.

The operation does not claim directory-fsync or power-loss durability. Success
updates both reset baselines and the status line baseline and shows an Info notification. Failure leaves the
file, live settings, and baselines unchanged and shows an Error notification.

### Tab movement and tear-out

Mouse-down activates the pressed tab. Mouse-up may reorder, merge, or tear out
only when the cursor is at least 5 raster pixels from its press position.
Below that threshold it remains a click, even if another window's tab bar
overlaps the release point or the cursor slips just outside the source bar.
Main and child windows share this decision; keyboard tab navigation bypasses it.
The gesture captures `WindowId` and `TabId` at press time, and native handoff
retains the same stable identity. Reorder, merge, tear-out, and completion resolve
its current index immediately before mutation. Closing or reordering an earlier
tab cannot change the source; closing the captured tab or window cancels the
move. A drag chip uses the captured tab's current title and index.

A press on a tab's close icon only holds the icon: it activates no tab, starts no drag
and reaches no pane. The window keeps the pressed `TabId`. Mouse-up closes that tab only
when the pointer is on the same tab's icon in a visible bar. Losing focus, a cancelled
drag, or the tab leaving for another window lets go of the icon without closing.

For a genuine drag, a foreign tab bar takes precedence over source-bar reorder
or cancellation. Otherwise, in-process tear-out requires an inclusive 40-raster-
pixel vertical gap from the live bar's top or bottom edge. Horizontal exit alone
is insufficient. The shared detector uses the actual bar offset and font/scale-
derived height; this rule does not change native OS drag-handoff policy.

In-process reorder, merge, and tear-out move live `Tab`, `TabState`, and
`PaneState` values. `PtyHandle` is not cloned or respawned. Each successfully
attached pane gets the destination `WindowId` in its shared redraw target.
Attachment inserts and activates the tab before computing the destination's live
pane rectangles. Each visible grid and PTY receives only its final pane size,
never an intermediate whole-window resize. Zoom-hidden siblings keep their prior
valid sizes until unzoom resizes them to split rectangles before presentation.

`transfer_tab` validates source identity and destination readiness before
detaching. Direct `merge_child_into_target` and `merge_main_into_child` use the
same transaction. Attachment verifies pane custody, active/zoom identity, and
destination identity collisions before committing accounting. Refusal returns
`TabAttachmentError` with every live object; the transaction restores source
position and prior active-tab identity without resizing, changing redraw targets,
or releasing charges. Source hiding/reaping and destination focus occur only
after successful attachment.

The hidden warm-window pool reduces tear-out latency:

- default target: 1;
- zero disables the pool;
- normal hardware target: at most 5;
- an actual software adapter or resolved degradation caps every nonzero target
  at 1.

`about_to_wait` enforces pool limits even before the first frame. It creates
at most one missing spare per eligible pass, and only if a live terminal window
has successfully presented a frame. A child can qualify even if the main window
was hidden before its first frame. Skipped or failed frames and presentations by
About or Memory Usage windows do not count. No extra timer or thread is needed.
Adoption is last-in, first-out. Warm windows stay
outside the window registry and have no resource owner until promoted.

On macOS Metal, a spare on the shared device builds its window, surface, fonts,
atlases and renderer without configuring drawables. Configuring them can wait
for the active window’s GPU work. Adoption configures the accepted size before
commit, even when the size did not change. Device recovery configures every
replacement surface, including pooled ones. A fresh child keeps its initial
metrics at the same scale; a scale change or promotion forces a rebuild.

The first pass and runtime smoke use ordinary sizing. On macOS, a zero target
defers first registration but does not stop an existing monitor. Later passes
apply pending [memory pressure](Memory) only when the device accepts work and
the GPU coordinator is in `Active`, not waiting for a replacement. Warning pauses
refill; critical also drops unused spares. The configured and software caps
still apply. After 30 seconds at normal pressure, a later maintenance pass can
replace missing spares without a dedicated timer.

New-window tear-out holds the detached tab, tab state, panes, source index, and
prior active-tab identity in one transaction. Native window creation, renderer
initialization, and renderer configuration are the three fallible preparation
stages. Fresh and pooled destinations remain hidden throughout preparation. A
failure disposes of its partial destination before restoring the source: fresh
window and renderer objects drop while still unregistered, and a pooled renderer
that was mutated during failed adoption is retired rather than returned to the
pool. The transaction is then reinserted at its original source index and the
prior active tab is restored. Rollback does not resize grids or PTYs, rewrite
redraw targets, reattribute owners, clear charges, hide the main window, or reap
a child window.

After native preparation succeeds, native drop-target registration must succeed
before accounting admission. Registration failure drops the hidden destination
and restores the source transaction before any ownership transfer. The app then
prepares destination owners and transfers all pane charges before changing redraw
targets, inserting the live window into the window registry, or sizing its panes. An
accounting refusal revokes the native registration, drops the hidden artifacts,
and restores the source transaction. Success reveals the destination once and
requests its first frame; only then may source neighbour activation, hiding, or
reaping run.

Native drag support differs by platform:

- Windows OLE supports an in-process drag gesture and same-process drop routing.
  A drop onto empty desktop becomes in-process tear-out.
- macOS publishes a payload on its own named pasteboard, never the clipboard, but starts no `NSDraggingSession` and
  receives no destination acknowledgment. The sink returns
  `DragAck::NotAcknowledged`, so the source stays local and falls back to
  in-process tear-out.
- Linux installs no native drag backend. In-process window merge and tear-out
  remain available.

The startup CLI and pasteboard paths can seed a serialized payload when a new
process launches; the pasteboard one only within 60 seconds of its publication.
The Windows OLE destination accepts tab data only for an active
same-process gesture whose payload matches exactly and parses successfully;
foreign or malformed payloads are refused without enqueueing a transfer or
acknowledging a move. The macOS gesture has no native destination acknowledgment.
Native drag therefore does not complete an acknowledged cross-process transfer.
A source tab is never detached solely on an unacknowledged payload publication.

### Pane and window closure

Closing a pane removes it from its `PaneTree` and pane map, then `retire_pane`
hands its owned PTY and pre-reserved slot to the App's bounded reaper. Native
I/O cancellation, child termination, master close, and reap run off the event-loop
thread for reserved closes. A slotless close retries admission once, then takes
an explicitly reported bounded synchronous fallback. Live window transfers keep
the same PTY and reservation instead of retiring them. Exact platform deadlines
and incomplete-custody rules are in [Architecture Internals](Architecture-Internals).

What the user closes first passes `ask_before_close`: the close actions, a tab's close
icon, the native close button and Quit. With `confirm_close = "running"` it reads local
process metadata once for the panes that would end and asks when one is not an idle
shell. The answer page is the palette's confirm page. Its pending close names a pane,
tab or window by stable id and belongs to that palette session, so an answer never
closes something that took its place. A pane whose process exited and the MCP
`close_pane` tool do not pass it.

If a pane was the only leaf, closing it closes the tab. Child windows are reaped
when their last tab closes. The main window can become hidden while child
windows remain. Its `WindowState` remains the identified main entry until a
later policy shows or replaces it.

The Memory Usage report window is a `WindowRole::MemoryReport` entry in the same
window map, created at the next `drain_pending_window_creates` after
`show_memory_usage` and focused instead of duplicated when it is already open. It
shares the live GPU device, takes no window number, is never a tab drop target,
tear-out source or broadcast receiver, and is not a native drop target. It never
keeps the app alive: the last-window check counts only terminal windows, so
closing the last terminal window exits and `finish_session` retires the report
with every other window. Closing the report window never quits. Every path that
removes it (the close action, the native close button, its tab's close icon)
runs one teardown that cancels any unfinished OS sample, drops the report text,
and returns focus to a terminal window; `finish_session` cancels the sample too.

The About window is a `WindowRole::About` entry built the same way: created at the
next `drain_pending_window_creates` after `show_about`, focused instead of
duplicated, with one PTY-less pane. `WindowRole::is_report` covers both report
roles, so it has the same exclusions: no window number, never a tab drop target,
tear-out source, broadcast receiver or native drop target, and it never keeps the
app alive. Every path that removes it drops its text and returns focus to a
terminal window. It runs no background work. It gets an accessibility adapter before it
is first shown; while a screen reader is connected, its tree has one node per row and
the Copy button, sent again only when the rows change. The Memory Usage report has no
adapter.

When an action sets `pending_exit`, `about_to_wait` clears it and calls
`ActiveEventLoop::exit`. With no active terminal window, normal last-window
policy also reaches this path.

On macOS, the Cmd+Q chord uses a two-press guard. The first non-repeat press shows
`Press ⌘Q one more time to quit`. A second press within five seconds exits.
Auto-repeat is ignored. The explicit native Quit command can request exit
without this key-chord guard. When the question before a close opens, it replaces the
guard: one answer quits.

A queued redraw from a closed pane contains only `WindowId`. If that window
still exists, it may request one harmless extra frame. If the id is stale, the
event loop ignores it. The removed pane can no longer contribute a `FramePane`.

### Clean process exit

After `run_app` returns, `ShellRunner` calls `App::finish_session` before dropping
`App`, including when the event loop returned an error. `finish_session` retires
all panes in every `WindowState`, including a hidden main window, and waits for
the App-owned reaper's bounded shutdown. Repeated calls return its cached
settlement result without retiring panes or starting shutdown again.

`ShellRunResult` keeps the event-loop or smoke result separate from native
teardown settlement. The three binaries use `finish_session_diagnostics` in
`sonicterm_app::shell`: when the exit policy permits it, the function records
`CleanShutdown`, shuts down the breadcrumb writer, and marks the armed session
clean. Otherwise it still flushes the writer, leaves the session marker in
place, and records no `CleanShutdown`. Diagnostic writes remain best effort.
An interactive error or unsettled teardown prevents a clean marker; unsettled
teardown does not change the interactive result or its process exit code.

Every native runtime smoke maps each failed boundary to a stable nonzero exit
code: warm creation/reporting/adoption/release is code `16`, GPU fault
containment is code `17`, GPU device loss is code `18`, and shared-device recovery
is code `19`. Otherwise successful smoke with unsettled native PTY teardown is
`NativeTeardown`, code `20`.
An earlier smoke failure keeps its original code. A smoke result, whether
passing or failing, permits clean-session evidence only when teardown settled.
Panic, exit, session-state, and breadcrumb records let the next launch classify
the previous session without claiming a cause.

### Source map

| Lifecycle | Primary paths |
| --- | --- |
| Platform startup | `crates/sonicterm-{mac,windows,linux}/src/main.rs` |
| Shell runner | `crates/sonicterm-app/src/shell.rs` |
| Winit callbacks and waits | `crates/sonicterm-app/src/app/{event_loop,window_event}.rs` |
| App, window, tab, and pane ownership | `crates/sonicterm-app/src/app/{mod,window_state,tab_state,pane_state}.rs` |
| Main and child pane creation | `crates/sonicterm-app/src/app/{spawn_pane,child_tabs,misc}.rs` |
| Pane exit policy | `crates/sonicterm-app/src/app/pane_exit.rs` |
| Resource charging | `crates/sonicterm-app/src/app/retention.rs` |
| Config reload and save | `crates/sonicterm-app/src/app/config_apply.rs`, `crates/sonicterm-cfg/src/config.rs` |
| Tab transfer and tear-out | `crates/sonicterm-app/src/app/{tab_transfer,tear_out,child_tabs,child_window_pointer,child_window_redraw}.rs`, `crates/sonicterm-app/src/app/tear_out/{drag_target,os_handoff}.rs` |
| Native drag backends | `crates/sonicterm-{mac,windows}/src/{os_drag_*,tab_drag_os}.rs` |
| PTY teardown | `crates/sonicterm-io/src/pty.rs` |
