# Rendering Modes

[简体中文](Rendering-Modes-zh-CN)

SonicTerm always creates a wgpu adapter and device, then resolves whether to use
normal GPU policy or software-render degradation. On Windows, degradation also
switches final drawing to a CPU BGRA frame presented through GDI. On macOS and
Linux, degradation keeps wgpu presentation but applies the lower-cost pacing and
surface policy.

Text shaping, rasterization, and atlas ownership are described in
[Rendering and Fonts](Rendering-and-Fonts). Configuration keys are listed in
[Configuration](Configuration), and retained host memory is in [Memory](Memory).

### Adapter classification and selection

The first renderer requests a surface-compatible high-performance adapter with
`force_fallback_adapter = false`; wgpu may still return a CPU adapter. Every
later window in the process — New Window, warm-pool, and tear-out windows —
reuses its adapter/device/queue through `GpuSharedContext`, so the process holds
one device. Closing the main window while another window stays open hides it and
keeps its renderer, so that device stays live. Each window owns its surface and
rendering state; no presenter can bypass failed wgpu startup.

On Windows a window needs no graphics device when all of these hold: Windows lists no hardware
adapter, `software_render_mode` is not `off`, and `WGPU_BACKEND` is not set. The CPU then draws every
frame and GDI presents it, so SonicTerm asks Windows for its adapters first and opens wgpu's no-op
device instead of Direct3D's software rasterizer. No driver, shader compiler or swapchain is loaded,
which makes the window appear sooner and keeps their memory out of the process. The startup log then
names the adapter `noop wgpu backend` on backend `Noop`. Turning the mode `off` while the program runs
retires that device, and the ordinary device recovery opens a real one for every window. A window
whose real surface cannot blend its transparent backdrop is then drawn opaque.

Software classification is a pure function over `wgpu::AdapterInfo`. It returns
true when `device_type == Cpu`, or when the lowercased adapter name contains one
of:

```text
microsoft basic render driver
llvmpipe
swiftshader
software adapter
```

The classification selects wgpu allocation policy as well as rendering policy.
Software adapters request `MemoryHints::MemoryUsage`; hardware adapters request
`MemoryHints::Performance`.

`[appearance].software_render_mode` resolves the degradation flag:

| Value | Result |
| --- | --- |
| `auto` | follow adapter classification |
| `force` | enable degradation on any adapter |
| `off` | disable degradation on any adapter |

The setting reloads live. Resolution always starts from the monitor’s own frame
period, so switching from degradation to `off` restores the monitor cadence
instead of retaining the previous cap. On Windows, `force` also overrides any
transparent backdrop with `opaque`, because the GDI presenter cannot composite
Mica, Acrylic, or Tabbed transparency. `auto` does not change the configured
backdrop at platform startup.

```mermaid
flowchart TD
    alone{"Windows, no hardware adapter, mode not off, no WGPU_BACKEND?"} -- yes --> noop["no-op device"] --> gdi
    alone -- no --> adapter["wgpu adapter"] --> cpu{"device type is Cpu?"}
    cpu -- yes --> detected["software detected"]
    cpu -- no --> name{"name matches known software rasterizer?"}
    name -- yes --> detected
    name -- no --> hardware["hardware detected"]
    detected --> setting{"software_render_mode"}
    hardware --> setting
    setting -- auto --> follow["follow detection"]
    setting -- force --> degrade["degradation on"]
    setting -- off --> normal["degradation off"]
    follow --> platform{"resolved flag"}
    degrade --> platform
    normal --> platform
    platform -- "Windows + on" --> gdi["CPU BGRA + GDI present"]
    platform -- "macOS/Linux + on" --> wgpuSlow["wgpu + degraded policy"]
    platform -- off --> wgpuFast["normal wgpu policy"]
```

### Normal GPU policy

The hardware path follows the monitor period. A missing or zero monitor refresh
rate keeps the 60 Hz default. Surface presentation prefers `Mailbox` when the
backend offers it and otherwise uses `Fifo`. Opaque backdrops use
`CompositeAlphaMode::Opaque`; transparent backdrops use
`CompositeAlphaMode::PreMultiplied` when the window's surface offers it. On macOS they use
`PostMultiplied`, Metal's name for its only transparent mode. A surface with neither draws the window
opaque; the font's antialiasing still follows the configured backdrop. The desired maximum frame
latency is 2.
On macOS, wgpu's Metal backend offers only `Fifo` and `Immediate`, so macOS
always presents `Fifo`. There, a window whose streaming output is deferred is
admitted on a display-link tick rather than one period after its last render
(see Owner-local frame scheduling).

SonicTerm renders into a retained offscreen frame texture. A frame key covers
visible pane revisions, geometry, selection, tabs, overlays, hover, inline
media, font/style state, and other image-affecting inputs. Effective scrollbar
opacity is quantized in each keyed pane record: `Never`, panes without
scrollback, and opacity at or below the shared emit floor all map to zero.

The renderer stores pane origins and hit-test geometry in one layout buffer.
It refreshes the entries in plan order, even on unchanged and `Noop` frames.
It reuses the buffer until the pane count changes, then sizes it to the new count.

The planner reuses cleared buffers, not decisions. Each attempt reads the current
pane identities, damage and any required ink records. An explicit presentation
mask overrides captured dirt even when empty. The App recomputes scrollbar
opacity in draw order; debug builds still check cached layout against a fresh
layout. Neither check relies on values left in a spare buffer.

Assembly releases the source before presentation. Only the empty layer slot
returns to the renderer when its payload moves to the presenter. After checking
and consuming the receipts, the App returns their empty vector. The completeness
certificate stores up to two pane identities inline and keeps larger lists in
order; it ignores only pane revision and dirty generation when comparing scenes.

Every frame plans one of three modes. `Noop` rebuilds and submits no draw data: the
frame key is unchanged, the only change is pane revisions whose dirt is all
scrolled out of view, or the key changed with empty damage and no dirty live
row. Any other frame is `Partial` or `Full`. A hardware frame is `Partial` when
its damage is narrower than the surface and nothing forces a full repaint: it is
not a first frame, has no full-class change, no overlay before or after, and a
valid ink record for every clean visible row. A pane that only scrolled while it
follows live output is no full-class change beside a pane that stands still, so
output in one split leaves the others' pixels in place. A `Partial` frame
assembles every row of such a pane, every dirty slot, every row whose ink-padded strip meets the damage, and every row
whose valid ink record meets the damage, the drawn cursor cell or the last
presented recolor bounds ([Rendering and Fonts](Rendering-and-Fonts)). Every
other frame is `Full`. The degraded path is `Partial` only on
[Windows CPU presentation](#windows-cpu-presentation), for edited rows, a scrolled
pane, the cursor and an IME preedit.

The private production `FramePlan` owns that key together with final mode,
damage, pane full/content clips, resolved viewport rows, and expected revisions.
It receives metadata without grids or GPU objects; cell shaping and atlas
mutation remain in `GpuRenderer`. The same planner drives deterministic tests
and both presenters. Pane padding may leave an empty image-content clip even
though the existing cell layout retains its one-cell floor.

For panes up to `MAX_GRID_AXIS` rows, `Full` and `Noop` borrow a prefix of a
static row mask: all rows for `Full`, none for `Noop`. Taller inputs use an
owned mask of the requested length. `Partial` owns its mask so a fallback to
`Full` can mark every slot in place. Fully clipped panes draw nothing.

Surface-acquisition paths that do not successfully present clear the cached
frame key. `Outdated` and `Suboptimal` reconfigure the surface; `Lost` recreates
and configures it, and a later frame acquires from it only while the device
still accepts work; a `Validation` result stops the device (see Stopped GPU
device below). A `SurfaceTexture` is dropped before reconfiguration. The next
frame therefore cannot treat a blank or replaced swapchain as already rendered.

A normal renderer's glyph atlas starts at 1024×1024 at scale 1 (up to 1.5) and
at 512×512 above it, and doubles up to 2048×2048 when a glyph does not fit; a
warm spare starts at 256×256. On the GPU path the glyph texture has the same
size as the CPU atlas, so instead of 16 MiB in each, a scale-1 window starts
with 4 MiB and a scale-2 window with 1 MiB. Both starts are what the sizing
rule in `sonicterm-text`'s `start_size_inputs` selects over CI measurements of
the S9 and S12 working sets. At scale 1, where the perf scenarios run, the
helper's largest S9 and S12 working set fits 1024. At scale 2 the real
renderer's working set fits 512, and a window that draws more, such as many CJK
or emoji glyphs, doubles on demand; a frame that grows the atlas, once or more,
is retried once.

### Windows LCD subpixel policy

LCD eligibility and blending are documented in [Rendering and Fonts](Rendering-and-Fonts).

### Software-render degradation

Degradation replaces the monitor period with an exact 25,000 µs period, about
40 fps. This is an override, not `max(monitor_period, 25 ms)`: even a slower
30 Hz monitor resolves to 25 ms. While an IME composition is active, the period
is 50,000 µs, 20 fps. Text composed at the cursor redraws only itself, but text
composed in the search field or the palette, or over output that scrolls, still
repaints the whole window, so those frames run at half the ordinary software
rate. Ending composition immediately restores 25,000 µs.
The hardware path ignores the IME cap.

| Path | Frame period |
| --- | --- |
| hardware | monitor period |
| degraded software | 25,000 µs (~40 fps) |
| degraded software with IME composition | 50,000 µs (20 fps) |

On the degraded path, all redraws—including input redraws—are coalesced to the
resolved period because every frame is CPU-expensive. A verified echo of typed
input can move the next frame forward, but adds none
([frame scheduling](#owner-local-frame-scheduling)). Scrollbar auto-hide snaps
immediately to visible after activity and snaps hidden at the 600 ms idle
boundary. Accelerated windows keep the 150 ms fade-in and 300 ms fade-out. On
both paths, a settled scrollbar requests no frames until its idle deadline
(`last_active` + 600 ms). That deadline belongs to its window, fires once and is
re-armed by new activity. On the accelerated path it starts the 300 ms
fade-out. Edge hover and a thumb drag hold the bar and arm no deadline. The
first fade step after a target change is capped at one 60 Hz frame, so a late
wake still fades over several frames. The wgpu surface uses `Fifo`,
opaque compositing, and desired maximum frame latency 1.

Dragging a scrollbar never waits for a parser. On a miss the window keeps one
pending target. A producer wake or reader release supplies the projection; the
window checks the press identity before installing it. No retry timer runs for
the parser. The active and per-pane viewports use the same projection.

The hidden warm-renderer pool defaults to one. A configured value of `0`
disables it. Hardware honors targets through 5; degradation caps every nonzero
target at 1.

### Owner-local frame scheduling

Window input and output causes never share an application-wide dirty latch.
Hardware pure input may bypass pacing only for its live source window. Input with
visible output normally stays paced, including terminal echo. On macOS hardware,
input that changes the search matcher can bypass streaming pacing once, even
while output advances. The same pane and search must still be active without
an intervening tab switch or newer input. Until the edited view is installed,
redraws follow ordinary pacing. The first admitted attempt with that view
spends the priority, even if it fails. Synchronized output, contention and surface
timeouts still take precedence. On both renderers, the foreground pane's next output
after a keyboard or IME write is published without a quiet wait. Repeats of one held
key keep that. A key sent to a
program asks for no frame before its echo, unless it clears a selection, leaves
history or finds the cursor hidden by its blink. Input method events over a
pane ask for a frame only when a visible preedit appears, changes or goes away, or
when they find the cursor hidden by its blink, so committed text waits for its echo.

A scrolled-back frame can satisfy pacing for its installed output generation
without acknowledging hidden live rows. Its receipt must cover all visible live
damage and name no hidden rows. An empty row mask counts only when the entire
view is history. While the pane stays scrolled back, further wheel input alone
does not wait for another display-link tick. New output still follows the streaming rules.

A foreground terminal can also spend one early streaming attempt on a
verified local edit, on both renderers. The active pane must still own the exact request and tab
activation. Its installed view must show the edit at a newer output generation,
without inline images. Priority expires after 150 ms. A normally admitted matching
frame also consumes the edit.
With a display link, an edit can lead only when no paced frame is pending and
no frame has presented within one monitor period. Otherwise the next paced
frame carries the latest edit and sibling output together. Early attempts there are
at least one monitor period apart.

Without a display link—degraded software rendering on every platform, and hardware
on Windows, Linux and macOS before 14—the timer paces streaming, and an early frame
takes the next streaming slot instead of adding a frame. The period is the monitor's
on hardware and 25,000 µs in software. If the edit is installed before
that slot is due, its frame draws at once. After that frame ends, the next streaming
frame waits one period plus the time the early frame was ahead of its slot, so the
frame cap holds. That wait is less than two periods, and the early frame also shows
the other panes' output. An early attempt starts at least one period after
the previous one ended. A second echo inside that period wakes the window at its end,
or at the next streaming slot if that is sooner. An echo whose
slot is already due is an ordinary frame. An early attempt that does not present
takes no slot. On hardware, a pure input frame before the slot leaves that wait in
place. A frame that must be retried ends it. Cover, synchronized output, contention, surface timeouts, IME
composition, scrolled-back views and stale views keep their usual rules.

Monitor periods are refreshed for each window on
creation/adoption, move, scale, resize, focus gain and un-occlusion; an unavailable
or zero rate keeps the last period. The exact 25,000 µs degraded and 50,000 µs
IME periods still come from global degradation policy, not a per-window copy.

Each window keeps two pacing clocks. `last_render` is the attempt clock: every
renderer call moves it. `stream_clock` paces streaming output on the hardware path.
It moves with every attempt except one: a hardware attempt for a new input
generation that settled without presenting (`Skipped`), with no surface timeout or
contention floor pending. A keypress frame that found no echo yet therefore does
not delay the echo by a period; the echo is still streaming work, paced from the
previous non-exempt attempt. The surface-timeout retry waits from `last_render`,
the degraded software path paces every attempt from `last_render`, and presented,
cached, retried, failed and stopped attempts move both clocks. Without a display
link, pacing counts from the slot an early echo took when that is later than the
clock. The armed Frame
deadline uses the same clock choice as admission. The window counter
`stream_clock_exempt` counts the attempts that kept `stream_clock`.
Owner-addressed wake entries service only due windows; maintenance does not wake
unrelated windows or suppress a coincident repaint. A native frame request already
in flight suppresses only duplicate Frame deadlines: notification and scrollbar
idle expiration remain armed, clear once when due, and coalesce their repaint
with that existing request. A scrollbar expiry requests a frame only when it
changed the bar; activity or a hold after the deadline was collected makes it a
no-op.

On macOS 14 and later, window registration installs a per-window
`NSView.displayLink`, created paused, whose preferred rate is the window's monitor
period and follows every refresh that changes it. A hardware deferral that the
streaming rule wins stores the pacing mode `Link` when the window has a link;
a surface-timeout or contention deferral, and a streaming deferral on the
degraded software path or in a window with no link, store `Timer` and keep the
rules above. A `Sync` deferral stores no mode and keeps one already stored; it
pauses the link until admission re-evaluates the hold. The stored mode holds until the frame is admitted; link invalidation
clears a stored `Link` but never a stored `Timer`. The link runs only while a
`Link` admission is pending: the wait fold starts it after collecting deadlines
and pauses it when nothing link-paced is pending or the window cannot schedule
frames. Each start bumps the window's link generation, and a tick is accepted
only for the running generation and a pending `Link` admission; an accepted tick
authorizes one frame. Native and backend occlusion, device stop, park, hide and
software degradation turning on invalidate link pacing at the writer, which bumps
the generation and drops an unused tick. If no tick comes, the Frame deadline is
a fallback ceiling two periods after the pacing clock. A streaming frame waits
for a tick only within one period after the pacing clock, or while a `Link`
admission is already pending: after an unused refresh it is admitted at once. Input fast paths, the
surface-timeout retry, the contention floor, the 25,000 µs and 50,000 µs periods,
earlier macOS, Windows and Linux install no link and pace from the timer.

A display-link-paced frame can still wait for a drawable. Admission and the
synchronous present call run in the same `RedrawRequested` handler, so a frame
is never admitted before the previous present call returned, but a returned
present does not release its drawable. wgpu-hal's Metal surface sets
`maximumDrawableCount` to the frame latency plus one (3 on the hardware path),
disables `allowsNextDrawableTimeout` and ignores the acquire timeout, so when
three frames are still outstanding the next acquisition waits in `nextDrawable`.
A key press draws between two ticks, so a busy pane beside it can fill all three;
with a frame for each tick they would stay full, and each later frame would block for
most of a refresh. The renderer times the acquisition. When the last presented frame
waited for half a refresh or longer, the next accepted tick passes without a frame, at
most once a second, and the queue drains. The timer path has the same exposure and no
such rule. Metal System Trace in Instruments shows the waits.

Output events are serviced per pane. A VT worker keeps at most one `PaneOutput`
outstanding for each pane. The event loop acknowledges it in the window that holds
the pane now, runs that window's command maintenance, and marks `Output` only
when the window's active tab, or its zoomed pane, has unseen output.
If only output is pending and streaming is already deferred, another ordinary
flush to the same owner can share its scheduled frame. The armed deadline must
still match that window's future timer deadline or live display-link fallback.
The flush advances the pending generation without moving the deadline or asking
for another native redraw. A key that asked for no frame of its own changes nothing
here, because its echo is output too. Other input, changed chrome, transfers, synchronized updates
and unpresented resets on the sending pane, retries and forced frames keep the
normal request path.
When only a tab's command badge or its frame-key command status changed, it
requests a `Chrome` frame instead. Otherwise it requests nothing, so output in a
background tab costs no frame: it stays in its pane's grid and output generation,
and switching to that tab dirties every pane and draws the latest content.
`RequestRedraw`, which harnesses and tests send, still requests an `Output` frame
unconditionally. When no desktop pane has queued command markers, the event loop
skips command queue locks and tab status snapshots. It still checks for expired
badges, since a completed command can return to idle without further output.

StructuralInvalid consumes the captured attempt's causes and parks the window.
Parked windows contribute no frame, retry, pacing, cursor, scrollbar, notification,
or badge deadline. Only Topology, Input, Visibility, or DeviceRecovered causes
unpark; worker Output still runs command maintenance but does not unpark. A missing
closing layout is silent. Device-stop reporting precedes parking and collection;
no parser/media lock is needed to report the stop once. Clearing device-stop
suppression additionally requires the installed renderer to be usable, not marked
for destruction, and on a different generation; a recovery cause alone is not proof.
This scheduling adapter does not rebuild devices; the shared recovery coordinator
below installs the replacement before the owner-local adapter admits a frame.

Synchronized output (DEC 2026) adds the `Sync` deferral rule, after the surface-timeout
and contention rules and before streaming. A pane holds its window while it is in the
active tab's visible set, its published update is open, its 150 ms deadline has not
passed, and every reset it has published has reached a successful frame. The window
holds for at most 150 ms from the first `Sync` deferral of a stretch, whatever pane
caused it; a `Presented`, `Cached` or `Settled` outcome ends the stretch and a failed
outcome keeps it. A held window wakes at its earliest held deadline or its cap, and
its display link neither runs nor accepts ticks. The first frame, a pending
`Visibility` or `DeviceRecovered`, a changed surface size and a reconfigured or
recreated surface (`Outdated`, `Suboptimal`, `SurfaceLost`) force the frame through
the hold; only a presented frame clears the last two. A cleared retained key, such as
on a focus change, does not. Both adapters compare the frozen update with the
published epoch and deadline before drawing. A held frame changes no clock,
retry floor, receipt or cause. A changed surface can request one matching refit
while the update is open. Returning its credit does not release further output.

The scheduler checks for new visible output and synchronized holds by visiting the
active tab's leaves directly, or just the zoomed pane. It does not build a temporary
list of IDs. Admission records provisional reset counts in `attempt_sync_resets`.
The installed projections replace them with their own reset counts, never
crediting newer live output. A failed or abandoned attempt
discards its counts without crediting any pane. Each window reuses a reset buffer
with capacity for up to 256 entries. Larger attempts still track every visible pane
and release the oversized buffer when the attempt ends.

### Occlusion and surface availability

Native `Occluded` events are handled per window on macOS and X11, before either
main or child collection. A resize to zero width or height also counts as cover,
including when minimization sends no `Occluded` event. A positive size cannot
cancel a separate cover report, nor can a visible report restore an empty surface.
An empty size leaves the surface and pane grids at their last real size and sends
no PTY resize. While empty, the window stores the latest DPI scale without
requesting a minimum size. The first nonempty resize applies that scale before
fitting the panes. With a positive size, resize and DPI changes update geometry
even under cover, without asking for a frame. Cover releases any outstanding
redraw request because the OS may
not deliver it. Reveal asks afresh and the resize uses that same frame.
Occluded windows retain pending input/output identities and grid dirt, but
contribute no frame, cursor, scrollbar, or notification
deadlines and collect no parser/media state. PTY output and command maintenance
continue. App-hidden main windows and unadopted warm windows remain separate.
The device-refusal boundary, including smoke-only evidence and its one-time error
report, runs first; suppression changes neither pacing clock nor the contention
retry floor. A transition back to visible clears the retained renderer frame key,
marks one Visibility cause, and requests at most one frame on a usable device.
Duplicate visible events add nothing; visibility cannot revive a stopped device.

On macOS hardware, if the window’s first surface retry reports occlusion before
any presentation, the next visibility frame may bypass streaming pacing once.
Admission spends that opportunity even if no snapshot is ready. A second cover
does not renew it. Software pacing, timeouts, contention and sync gates still apply.

While a window is hidden or occluded, the status line and integrated titlebar
keep the strip, separate name band, caption buttons and pending damage current
without requesting a frame. Strip settings, titlebar switches and the resulting
pane refits still apply. The visibility frame uses the latest layout and views,
including any title change from a background program.

A window covered for 30 s is trimmed ([Memory](Memory)); on the GPU presenter its
frame texture drops to 1×1. The next GPU present first rebuilds it at the surface
size, before the device gate admits the frame's upload work; a refused rebuild
returns rendering-unavailable before any size check and keeps the dirt for a
later frame. A resize, a degrade switch or a recovery commit installs a
surface-sized texture itself, so the present after it rebuilds nothing.

Typed `SurfaceRetry(Timeout)` belongs to the app at the owner's next effective
frame period, retaining dirt without a native self-retry loop. Typed
`SurfaceRetry(Occluded)` suppresses frames. Atlas, Outdated, Suboptimal, and
SurfaceLost retain their presenter retry ownership. The public `render -> Result`
adapter restores the legacy native retry only for Timeout and Occluded; it does
not double-request the other reasons. DeferStop and Stop keep their prior behavior.

Only backend-only occlusion on macOS arms an exceptional one-second surface
availability probe. Native occlusion/visibility events cancel it, and app-hidden,
parked, or stopped owners do not contribute it. The method admits GPU work through
the device gate and rejects non-Metal adapters before acquisition: pinned Metal
can discard an acquired texture, while Vulkan's discard is a no-op. It acquires
and drops without encoding, uploading, submitting, presenting, or acknowledging.
Success clears retained identity and schedules one Visibility frame; Timeout and
Occluded rearm after one second. Outdated/Suboptimal reconfigure, SurfaceLost
recreates, and all rearm only after rechecking the gate. A suboptimal texture is
dropped before configure. Refused gates stop probing. Surface-recreation errors
are logged and rearm the one-second probe only while the device remains usable
and the owner remains backend-occluded, visible, and unparked. They do not assemble
a frame or consume dirt. Native acquire/configure may block; this is a slow
exceptional check, not a nonblocking guarantee or normal heartbeat.

`__occlude_next_surface_acquire` is a test fault seam for the real typed retry
exit at the wgpu presenter's acquire step, without a Space switch or a covered
window. It applies on every platform's wgpu presenter; the Windows software
presenter has no surface acquire, so an armed fault waits for a wgpu frame. The
Windows release-order test drives the compatibility wrapper through it and checks
that a surface retry keeps the grid's dirt. Fake-clock owner tests and source contracts
cover the policy, but do not replace same-window full-app CPU measurements or
native proof of the first full presented frame.

### Lock-contention retry

Main and child redraws read installed text without probing or locking a parser.
A busy sibling can keep its last complete view while the foreground advances.
A missing or mismatched view waits for publication. After checking the
layout and synchronized output, each draw probes each visible image store once. A busy
store defers the entire window through the same retry floor, never a draw without
that pane's images. No damage ticket, presentation or echo credit results. Both
assembly passes share the acquired lists. A retry or device rebind takes fresh lists.
A newer image list across a screen, size or Sync boundary waits for compatible
text instead. This is a pending publication, not an image-lock miss.

Each window keeps `retry_not_before` separate from its last-frame timestamp.
Only a visible image-store miss enters this path. Neither role visits inactive-tab
or zoom-hidden stores. Text and media are separate snapshots. Invalid topology
skips the entire assembly without arming this floor, and a closing tab with no
layout skips silently.

A failed due image probe sets that deadline to the attempt time plus
the effective frame period. The retry is a floor over normal pacing, including
degraded IME pacing. Earlier input or redraw events cannot bypass or postpone
it. A due failure rearms it; coherent collection clears it before atlas/surface
retry policy runs. Closing the window discards it. No unconditional redraw
heartbeat or blocking lock is introduced. On GPU and GDI, the renderer borrows
all visible panes together for assembly and releases the image lists before
presentation. The retry floor stays one full frame period.

The frame stores up to eight visible entries inline. Each window can reuse
one empty buffer for 9–256 entries. It drops larger lists after the draw and
always reads the current publication for each visible pane.

Before measuring the tab bar, both roles save its displayed widths and limits.
A single tab's record fits inline. If the frame does not present, the bar
restores the saved geometry by tab ID and keeps the latest measurements.

S13's wide variants place 8, 16 and 32 panes beside one flood. The `Scaling` row
reports how the cost grows with the panes that stand still beside it.

### Windows CPU presentation

When degradation is active on Windows, `software_frame::SoftwareFrame` composes
the same producer-built quads, text glyphs, color glyphs, and inline-image instances
into a complete premultiplied BGRA buffer. The Windows-only `software_windows`
bridge borrows the validated frame and presents it to the HWND with GDI
`SetDIBitsToDevice`. The window still shows the frame before, so the transfer covers
only the whole rows that the CPU wrote. It covers the whole frame for a first or resized frame,
for an unchanged frame that is shown again, after a failed transfer, and after Windows uncovered any
part of the window. A window subclass in `software_exposure` reads that from the update region of each
`WM_PAINT` before winit validates it, so a paint that is put off is not forgotten.

When only rows, a pane that scrolled beside a still one, the cursor, or text that
an input method composes at the cursor changed, the CPU clears and replays one rectangle of the retained buffer. The plan is
`Partial` by the hardware path's rules: the same damage, the same records of what
rows drew and the same choice of rows, in any number of panes. The rectangle
covers the planned damage, the old and new ink of every changed row, both
cursor recolors, and the old and new composed text, padded one pixel on each side because CPU glyphs snap to whole
pixels. The clip limits writes, not texture coordinates. Typing in one split
therefore rewrites a few rows of that pane, and output in one of several stacked
panes rewrites that pane; two changes far apart rewrite the rectangle around both.

Composed text counts with everything drawn for it: its background, every glyph
and the cursor inside it, measured from the drawn shapes and not from the
estimated text width. A step that grows, shrinks, replaces, cancels or commits the
text therefore rewrites little more than one line of it. Another overlay beside
the text, or a pane that scrolls while it is composed, repaints everything.

After assembly the renderer computes the final rectangle. If a row it did not
assemble can draw in it or one pixel beyond it, or the rectangle cannot be proven,
it assembles every row in the same call, before composing anything. The renderer
requires a matching atlas, no missing glyph, unchanged ink in every clean row and
a previously presented buffer of the same size. It repaints everything on
uncertainty, and for selection, focus, tab, status line and scrollbar changes,
copy mode, hovered links, media, other overlays, resize, font changes and presenter
switches. A failed transfer invalidates the key so the next expose rebuilds the
frame.

CPU composition contains no native-window or GDI imports and forbids unsafe code.
Frame composition compiles for Windows production and every host's unit tests; its shared
color encoder and source-over function also serve GPU upload and outline inspection on every host. The flat sibling
`software_frame_tests.rs` keeps the pixel assertions; its existing GPU-parity
cases also require a headless wgpu adapter. `cargo test -p sonicterm-gpu` runs
these tests on macOS, Windows, and Linux. Native GDI capability, selection
presentation, and smoke checks remain Windows-only. Compiling the CPU compositor
for tests does not add a software presenter on macOS or Linux.

The software frame is limited to 16,384 pixels on either axis and 160 MiB total.
Construction or resize beyond either limit fails without replacing the existing
valid allocation. A frame-key hit can re-present the existing CPU frame without
recomposing it.

CPU atlases supply software drawing; GPU mirrors remain 1×1 placeholders.
Returning to GPU rebuilds full textures, resets UV-bearing caches, and forces
a full redraw. Pixel conversion and sampling are shared with GPU drawing and
are specified in [Rendering and Fonts](Rendering-and-Fonts).

The wgpu frame texture is unused while the GDI presenter is active, so it is
1×1 (4 B) then and the surface size otherwise. `build_frame_texture` sizes it at
construction, resize, recovery and the degrade switch; leaving GDI allocates
the full texture once and forces a full next frame. A stopped device keeps the
old texture, and recovery builds it from the current mode. The texture is GPU
memory outside `retained_amounts`; `GpuRenderer::frame_texture_extent` reports
its size.

### Stopped GPU device

A Validation, OutOfMemory, or Internal wgpu error, or a device loss, stops
rendering in every window, because the windows share one device; the
containment rules are in
[Architecture Internals](Architecture-Internals). Both presenters obey the stop:
the wgpu path submits and presents nothing, and the Windows CPU presenter
neither composes nor presents a frame, nor reblits an unchanged one. The windows stay open, and whether their
last presented pixels stay visible is up to the OS and driver. Dirty rows stay
unacknowledged, while shells, input, sessions, and window lifecycle keep
working. A software-render policy change made while the device is stopped is
recorded without configuring the surface or rebuilding GPU atlas textures.
An `Unusable` device without a recorded loss remains stopped. A `Lost` committed
device starts shared-context recovery; the `sonic::gpu` records on
[Logging](Logging) name the operation and error that stopped it.

### Shared-device recovery

The application owns one committed context and one recovery coordinator. A loss
creates a new instance, adapter, device, and queue using startup's feature and
allocation policy. One persistent worker requests the adapter/device without
blocking the event loop; a timed-out worker is never replaced or joined.

There are at most five attempts per budget. Their delays are 0, 250 ms, 1 s,
4 s, and 16 s, with a 10 s request deadline. An attempt due while an older
request still runs consumes its budget without starting another worker. A late
result is discarded and its candidate destroyed on the event-loop thread. A
new generation starts a fresh budget only if a later loss occurs at least 30 s
after its first acknowledged presentation; merely creating a device is not
stability evidence. Exhaustion leaves rendering stopped and keeps PTYs alive.

The event loop first prepares every live and warm renderer on the candidate,
then commits all of them in one callback. Surfaces, retained frame textures,
pipelines and atlas uploads are rebuilt, even when dimensions match. CPU
atlases and UV-bearing caches reset; fonts, cell metrics, terminal state and
frame counters remain. The current software-render policy is re-read, while
existing windows keep their native backdrop. A partial commit closes and
destroys the candidate before event dispatch resumes. A successful commit
retires the old device and admits each rebound owner through its validated
replacement snapshot. Hidden or natively occluded owners retain dirt without a
frame request; each renderable owner coalesces one recovery frame. Grid dirt is
acknowledged only after a real `Presented` outcome.

Generation-tagged callbacks cannot revive retired devices or start recovery
for them. A closed requesting window does not invalidate its owned in-flight
surface, and surviving windows are re-evaluated when the result arrives.
Recovery-only timers do not request redraws. Pending results are checked at
100 ms intervals, reduced to 1 s after exhaustion, solely to dispose them if a
completion hint was missed; an idle coordinator has no such timer.

The request deadline bounds the decision to abandon an attempt, not native
driver destruction or surface configuration. Normal result disposal runs on
the event loop. After application shutdown, a detached worker's late result
has ownership-safe best-effort disposal, which may block on native main-thread
destruction; shutdown never waits for that worker. Startup device failure still
follows the ordinary startup path, and recovery adds no new renderer backend.

### Retained pixels and damage

Damage and draw order are documented in [Rendering and Fonts](Rendering-and-Fonts).

Each wgpu presentation pipeline writes its projection uniform on the first draw
that emits vertices and whenever the surface width or height differs from the
last write. Empty draws leave it untouched. Content and overlay changes, or
replacing the vertex and index buffers, do not require a write at the same size.

The GPU path skips primitives that miss the damage scissor by more than one
pixel. It tests the actual bounds, so ink crossing a pane edge can still draw.
At each remaining position in draw order, matching corner coordinates, texture
coordinates, colors, primitive kind and shader parameters reuse the quad the CPU
already encoded. If only positions or texture coordinates change, the CPU updates those
fields in place.
This saves vertex work, not presentation: a frame that must draw still uses
the retained attachment and blits it to the acquired surface. Only a successful
presentation retires damage. Software composition does not use this buffer.

#### Vertex and atlas uploads

The device decides once how data reaches the GPU:

| Device | Vertices | Indices and projection | New glyph and image tiles |
| --- | --- | --- | --- |
| Apple silicon Mac that can draw from mapped buffers | the whole frame, into a mapped buffer the GPU is not reading | a new buffer created with its contents | painted into the atlas texture by a render pass |
| Any other | a queue write of each changed range | a queue write | a queue write of each merged rectangle |

On the first path an ordinary frame records no copy command, which keeps the Metal
driver's memory pool small ([Memory](Memory#driver-held-memory-while-presenting)). The
frame never waits for a buffer: it takes one the GPU has finished with, or creates one.

On the queue path a changed quad is written whole. Changed slots form at most
four vertex writes; further gaps are included in the last write. A replacement
vertex buffer needs the entire used prefix.

With frame counters on, the queue path tests three reusable slices in the
last three quarters of its vertex buffer. One nonempty batch fits a slice if
it uses at most a quarter of the buffer. A queue completion releases the slice;
cancellation drops the reservation. Growth, reset and device replacement isolate
late callbacks. A full set or a larger batch uses the ordinary queue-ordered
path at offset zero. An unchanged batch can draw in place without a reservation.
The CPU copy tracks one destination. At that offset only changed ranges are
written. Switching offsets writes the whole used range, including unchanged gaps.
Neither choice maps memory, waits for completion or adds a submission. Timed runs
with counters off keep the ordinary path.

#### Dirty rows and overlays

Grid dirty rows index the live buffer, so the frame plan maps each one to the
viewport slot that draws it. Live row `r` is absolute row `scrollback_len + r`.
A primary view scrolled back by `k` rows draws it at slot `r + k`, and draws it
nowhere when `r + k` is past the last row. Primary-screen damage covers only
those slots; the alternate screen keeps no scrollback and still damages its
whole pane. On every assembled frame, `Full` or `Partial`, the background-quad
cache drops absolute row `scrollback_len + r` for every dirty live row of each
pane on the surface, whether that row is on screen or not. The glyph cache drops
nothing for dirt: it keys rows by content, so unchanged content stays eligible
for reuse at another position. Reuse still needs a retained complete entry,
matching keyed inputs and atlas identity, and valid software-block dimensions.

A `Partial` frame assembles only the rows listed above. A row it does not emit
keeps its retained pixels and its ink record, and a dirty live row whose slot the
frame did not draw keeps its dirt bit. Any frame that does not present (a surface
retry, an atlas retry, or a stopped device) commits no record or receipt and
clears the frame key, so the next frame is a whole-surface `Full`.

A frame whose only change is pane revisions, with every changed pane's dirt
scrolled out of view, presents nothing on either path: the plan is `Noop` with
empty damage and acknowledges no dirt. The rows stay dirty until a frame that
shows them, which is a whole-surface `Full` because scrolling changes the
viewport, or a `Partial` when one pane of several scrolled with live output. While an overlay is active (IME preedit, search, palette,
notification, link preview, drag chip, or focus flash) in the old or new key, any
change to the frame key repaints the whole surface instead, because where the
overlay drew is not known. The exception is an IME preedit with no other overlay on
the Windows CPU path: the frame key records the cell it starts at, even while no
cursor is drawn, and the renderer keeps where it drew. A
revision change with no dirty live row and no other damage, such as one from
`set_autowrap`, also plans `Noop` on both paths.

Copy mode, quick-select hints, search and viewport changes are part of the
frame key. A cursor move in copy mode or a change of search match can trigger
a repaint without marking terminal rows dirty. Copy-mode highlights and glyph
recoloring walk only selected rows in the viewport, without building a temporary
rectangle list. Both include the endpoint cells. Scrolling an endpoint out of
view does not shorten an interior row at the viewport edge.

Cursor, focus, tab-band, selection and scrollbar changes damage only their own
areas ([Rendering and Fonts](Rendering-and-Fonts)). Selection damage compares
two ordered streams of visible highlight rectangles in one pass. When a highlight
is added, removed, moved or resized, the planner adds that row's clipped damage
once, without a temporary row list. Damage tracking, highlight drawing and
selected-glyph recoloring use the same geometry without
building temporary rectangle lists. Degraded plans retain whole-surface damage and
assemble every row, except that Windows GDI narrows both assembly and CPU writes
for edited rows, a scrolled pane, the cursor and an IME preedit; selection, focus, tab and scrollbar changes still
require full composition.

### Diagnostics

The status line's `frame` segment (only in the `diagnostics` preset) counts presented content frames per window while it is listed. At settlement, before the observed generations move, an attempt carries content when it captured a cause other than `StatusLine`, `Cursor`, `SurfaceRetry` or `AtlasRetry` that was not yet observed; a failed or retried attempt passes that on to the retry that presents. Each counted frame adds its CPU-side time, from snapshot to settlement on the real clock. Strip-only and blink-only frames, cached and settled outcomes are never counted, and with `frame` unlisted nothing is recorded. The presenter reads `GDI` only on Windows with the software degrade on. A frame whose only unsettled cause is `StatusLine`, with no forced resize or surface frame and no content retry, sets no foreground-process probe demand, so a probe result can never repaint the strip into another frame.

Startup logs the adapter backend, name, device type, and
`software_rendering=true|false`. When degradation resolves on, the app logs:

```text
software-render degrade engaged
```

with `detected`, `mode`, and `frame_period` fields. On Windows, breadcrumb
renderer identity distinguishes CPU/GDI software presentation from wgpu.

For frame phase timing, set `[logging].level = "debug"` and read the
`render_timing` target; it times the phases of each frame that completes. For
what it cannot see, read the `frame_counters` target at the same level
([Logging](Logging#frame-and-lock-counters)): redraws that were deferred or found
a lock busy, retries and other outcomes, present intervals, parser lock waits and
holds, flush-to-redraw delay, and dispatch stalls. Use `render_timing` when a
frame is slow, and `frame_counters` when frames are late, missing, or contended;
it writes at most one line a second per window. Memory snapshots and allocator-state interpretation are
owned by [Logging](Logging) and [Memory](Memory). On Metal the driver holds extra graphics memory while
frames are presented; see [Driver-held memory while presenting](Memory#driver-held-memory-while-presenting).

### Code locations

| Topic | Primary paths |
| --- | --- |
| Adapter classification and surface policy | `crates/sonicterm-gpu/src/core.rs` |
| Config-to-degradation decision | `crates/sonicterm-app/src/app/{frame_pacing,event_loop,config_apply}.rs` |
| Frame pacing | `crates/sonicterm-app/src/app/{mod,frame_pacing,redraw,display_link}.rs` |
| Retained frame and damage | `crates/sonicterm-gpu/src/core.rs` |
| Device error containment | `crates/sonicterm-gpu/src/{device_errors,core,present}.rs` |
| Shared-device recovery | `crates/sonicterm-app/src/app/{gpu_recovery,gpu_recovery_worker}.rs`, `crates/sonicterm-gpu/src/{recovery,recovery_context,rebind}.rs` |
| GPU draw and uploads | `crates/sonicterm-gpu/src/{wezterm_pipeline,wezterm_pipeline_buffers,mapped_upload}.rs` |
| Retained-frame blit | `crates/sonicterm-gpu/src/core.rs` |
| CPU composition and Windows bridge | `crates/sonicterm-gpu/src/{software_frame,software_windows}.rs` |
| Windows backdrop override | `crates/sonicterm-windows/src/{main,software_presenter}.rs` |
