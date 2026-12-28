# Platform Integration

[简体中文](Platform-Integration-zh-CN)

Find what differs on macOS, Windows, and Linux below. The platform matrix gives
a quick comparison. Build packages with [Packaging](Packaging); verification
steps are in [Development and Release](Development-and-Release), and release
steps in [Release Process](Release-Process).

## Shared and native ownership

```mermaid
flowchart TD
    app["sonicterm-app<br/>winit lifecycle · windows/tabs/panes · PTY wiring · input · redraw · target opening"]
    mac["sonicterm-mac<br/>AppKit · NSMenu · Apple Events · NSPasteboard"]
    win["sonicterm-windows<br/>Win32/DPI · muda · DWM · OLE · WiX metadata"]
    linux["sonicterm-linux<br/>X11/Wayland identity · Linux startup · desktop metadata"]

    app --> mac
    app --> win
    app --> linux
```

A behavior stays in `sonicterm-app` or a lower crate when it needs no AppKit,
Win32, X11, or Wayland handle. Platform crates own work that requires a native
main-thread object, platform ABI, desktop identity, or installer metadata.
Terminal parsing is in `sonicterm-vt`; local PTY/ConPTY transport is behind
`sonicterm-io::PtyHandle`; rendering is in `sonicterm-gpu`.

The binaries share diagnostic, config, logging, asset, and shell
startup; the ordered sequence is in [Runtime Lifecycle](Runtime-Lifecycle).
User state is under `~/.sonicterm`; `sonicterm-cfg::assets` resolves packaged assets.

Terminal IME geometry is shared app behavior: each window sends the active
pane's physical cursor rectangle, including its origin and content padding once.
Deduplication uses pane identity, physical position, and physical size rather
than only row/column. Palette and search fields retain their own anchors.

## Native target opening

Path scanning and openability probing are cross-platform app behavior. The
bounded worker revalidates the exact target kind and action immediately before
native dispatch and blocks special files. macOS and Linux follow symlinks and act on
the resolved target. On Windows, resolving a link to a network share, or opening a path
on a mapped network drive, contacts that server, so the probe keeps custody of each path
part instead of checking path strings. It resolves the drive letter once, with
`QueryDosDeviceW`, a namespace query that touches neither the filesystem nor the
network, and walks the drive only when the letter names exactly a
`\Device\HarddiskVolume<N>` volume whose root reports a local disk; it opens that root
through the NT device path, never through the letter again. Each later part is opened by
one name relative to its parent's held handle, without following a link there, and stays
open without delete sharing until the check or the native action ends, so no held part
can be renamed or deleted and no held folder above the final part can be turned into a
link. Each part is opened to read it (to list it, for a folder) or, when that is denied, to
execute it (to traverse it, for a folder), never to write or delete it. A part the user can
neither read nor execute, or one another program holds without read sharing, is refused, and
while a check runs, other programs cannot rename or delete the parts it holds. Windows
follows a symlink or junction only between local fixed disks, to an NT
drive path or a path relative to the link's folder. Paths on mapped network drives,
`subst` drives, optical or RAM drives, and dynamic-disk volumes or shadow copies mounted on
a letter, and paths through a folder where a volume is
mounted by GUID, are refused, as are UNC and device targets, links on removable drives,
other reparse points such as cloud-file placeholders, a link whose target is not the kind
its own folder flag promises, and a path that needs more than 31 link hops, the limit
Windows documents for links to fully qualified paths. The walk never follows a link off a
local fixed disk and never opens a remote volume, and a path on a letter that names no drive
is refused rather than reported missing. Dispatch walks the whole chain again
and, while it holds every part, hands the shell the link-free path the walk built, not
the displayed text, so a file reached through a link is selected in its real folder. The
guarantee ends there: the shell, Explorer and the file's handler then open that path
themselves, the final part can still change in place, and nothing is held once the shell
call returns. A process in the user's own logon session can redefine drive letters and
reach the network directly, so it is out of scope.
Regular files are selected regardless of executable suffix, mode, or contents. Candidates are probed
shortest first, so an existing prose-trimmed path such as `main.rs` wins over a longer
punctuation-bearing literal such as `main.rs,`; the literal opens only when the shorter path is missing.

Path and URL detection is one component for every operating system, because a
Windows pane can show POSIX paths, for example from a WSL shell.
`crates/sonicterm-cfg/src/url_scan.rs` implements both the POSIX and the Windows
grammar without OS gates, and its tests run on every host; `PathStyle::native()`
is its only read of the build target. The per-OS files hold the native probes,
reveal and open (`path_target/{unix,macos,linux,windows}.rs` in `sonicterm-app`)
and URI dispatch (`url_open/{macos,linux,windows}.rs` in `sonicterm-cfg`). The
app chooses the grammar with `PathStyle::native()`, so a Windows build scans
every pane with the Windows grammar, including a pane running a WSL shell.

| Platform | Dispatch boundary |
| --- | --- |
| macOS | directories use fixed `/usr/bin/open --`; files use `/usr/bin/open -R --` to select without opening |
| Windows | directories use `ShellExecuteExW`; files use `SHOpenFolderAndSelectItems`, from a dedicated COM apartment |
| Linux | directories use the desktop portal, with fixed `xdg-open` fallback only when unavailable; files use `org.freedesktop.FileManager1.ShowItems` without a file-opening fallback |

File selection never invokes the file's associated application or executes its contents.
macOS application/package directories use Finder selection rather than launch.
A portal rejection is not treated as unavailability and does not fall back.

On Windows directory navigation and non-file URI dispatch
reach the shell the same way: `ShellExecuteExW` is called directly from a
worker thread that owns its own COM apartment, so no command interpreter parses
the target and no argument string is re-tokenized. The URI is passed as one
NUL-terminated UTF-16 string, and environment substitution stays disabled, so
percent-delimited text such as `%20` or `%USERNAME%` reaches the handler exactly
as validated instead of expanding against the process environment.

Opening your own config or keymap file on Windows uses the same worker through a
separate entry point for trusted local files. The path is passed unit for unit, so
a profile directory whose name holds `&`, `%`, `!` or spaces works. The file opens
in the program registered for its type. URI checks do not apply to it, and the URI
opener still refuses every `file:` URI.

## macOS

### AppKit lifecycle and menu

The shared macOS `App::do_resumed` path uses winit's
`set_allows_automatic_window_tabbing(false)` before menu hooks and native window
creation. The binary retains its normal/smoke window-ready callbacks that set the
initial NSWindow's `setTabbingMode: 2`. The process setting and per-window mode
are separate; SonicTerm remains the owner of terminal tabs.

Native smoke reads back the process property before window creation. This proves
the setting reached AppKit, not the appearance of every native tab strip.

The NSMenu is installed only after winit has created the AppKit event loop. An
Objective-C target receives menu selectors, translates menu tags to shared
`Action` values, and wakes the event loop through its proxy. Per-window AppKit
work runs from the one-shot window-ready callback after a valid NSWindow exists.

### Memory pressure

A normal macOS session with an event-loop proxy attempts to register one
`DISPATCH_SOURCE_TYPE_MEMORYPRESSURE` source after the first warm-pool pass
with a nonzero target. Starting at zero defers registration until the pool is
enabled. Disabling it later keeps the same source until session shutdown.

The callback records the peak and last pressure levels in one atomic byte. The first
pending signal wakes the loop through the proxy without requesting a redraw.
There is no polling or dedicated thread. The callback has no `App` pointer.

Linux uses the same registration gate. Two `/proc/pressure/memory` descriptors
watch 200 ms of `some` or 100 ms of `full` stall time per two seconds. The shared
async-io reactor watches an epoll set for priority events. No per-session thread
or periodic poll is needed. Each wake carries a warning or critical pulse.

Session shutdown closes the mailbox before releasing the source. Dispatch frees
the callback context after outstanding handlers finish; Linux closes the trigger
descriptors. Runtime smoke runs without the source. If registration fails or no
listener is available (including Windows), ordinary pool sizing and sampled
retention rules still apply. See [Memory](Memory).

### Display link

On macOS 14 and later, each registered window (the main window, a new terminal
window and a torn-out window) takes an `NSView.displayLink` from its AppKit view.
The link is added to the main run loop in common modes, created paused, and runs
only while that window has a display-link-paced streaming frame pending
([Rendering Modes](Rendering-Modes#owner-local-frame-scheduling)). Its
Objective-C target holds only the window id, a clone of the event-loop proxy and
the window's link generation; when the link fires, the target posts
`UserEvent::DisplayLinkTick` through the proxy and never touches the App.
Dropping the window's handle invalidates the link and releases its target.

Below macOS 14, `available!(macos = 14.0)` is false, so no link is installed and
the window keeps the timer path; SonicTerm does not use `CVDisplayLink`. Windows
and Linux install no link. The native check runs on a real `NSView` on the
process main thread in `crates/sonicterm-app/tests/display_link_native.rs`,
which has no libtest harness; it does not assert that the display fires a tick.

### File and link open events

The app bundle declares two Shell-role document types at `LSHandlerRank=Alternate`
(shell scripts, and `public.unix-executable`) and claims the `ssh` and `x-man-page`
URL schemes. A process-lifetime observer receives
`NSApplicationWillFinishLaunchingNotification` and installs two Apple Event
handlers: `kAEOpenDocuments` for files and `kAEGetURL` (class and id `'GURL'`,
defined locally because `objc2-core-services` 0.3 does not export them) for links.
Both handlers only queue requests on the shared launch queue; window and PTY
creation remain on the event-loop thread. Cold multi-file opens preserve order and
avoid an unrelated blank tab; later events add tabs to the running app. Relative
paths use the process's initial working directory. This is Finder **Open With**
and link integration, not a global default-terminal selector.

A file open never executes a script. `executable_classify.rs` decides each file:

```mermaid
flowchart TD
    start[Opened path] --> canon{realpath succeeds?}
    canon -- no --> home[Shell in home + warning]
    canon -- yes --> bundle{Any component ends in .app?}
    bundle -- yes --> beside[Shell beside the bundle + warning]
    bundle -- no --> open{open O_NOFOLLOW, fstat: regular file?}
    open -- directory, other type or error --> parent[Shell in parent + warning]
    open -- yes --> script{Script extension or #! header?}
    script -- yes --> draft[Draft path: draft or warning, never run]
    script -- no --> macho{Thin Mach-O, or fat with 1-16 architectures?}
    macho -- no --> draft
    macho -- yes --> quarantine{com.apple.quarantine absent on the same fd?}
    quarantine -- no or error --> parent
    quarantine -- yes --> exec{access X_OK?}
    exec -- no --> parent
    exec -- yes --> run[Run in canonical parent, held]
```

A run records the descriptor's device and inode. Just before spawn the app checks
that the path is still a regular file, not a symlink, with that identity; otherwise
the pane shows "Not run: <name> changed before it could start." and nothing
starts. macOS has no `fexecve`, so a narrow window between that check and `execve`
remains. SonicTerm never adds an execute bit, removes quarantine, or retries
through a shell or `open`.

A link is parsed by `sonicterm_cfg::launch_url`: the URI structure is split on raw
delimiters, each component is percent-decoded exactly once, and the decoded text
must match a per-field grammar. A valid link runs `/usr/bin/ssh` or `/usr/bin/man`
by absolute path in `$HOME`, unheld. A rejected link, or a missing client, opens
no tab of its own and queues a notice; on a cold start the notice waits for the
first window, which still opens its plain shell tab. `telnet` is not claimed:
macOS ships no `/usr/bin/telnet`, and a client in a user-writable prefix is not
trusted.

### Tab handoff

The macOS OS-handoff backend writes a serialized `TabPayload` to its own named
NSPasteboard, `com.sonic-terminal.tab-handoff`, under the type
`com.sonic-terminal.tab.v1`. It never reads, writes or clears the general
pasteboard, so dragging a tab leaves the clipboard as it was. `sonicterm-mac`
checks for that payload exactly once at process startup, before `MacShell::run`.
A valid payload published within the last 60 seconds is removed from the
pasteboard and passed to the shell as pending input. An older one is removed and
ignored, so a later launch opens no tab for a drag that ended; malformed data is
left in place. An already-running peer does not check again when it becomes active. The backend
is startup-only on the receiving side and does not create an `NSDraggingSession`,
so it provides no native cursor preview. A pasteboard write returns
`NotAcknowledged`, so the source tab stays live and the app uses its normal
in-process tear-out path. Same-process movement uses the shared in-process
tab-transfer path.

### App resources

The bundle reads runtime assets from `Contents/Resources/assets`. Its bundled
Symbols Nerd Font Mono is stored only in `assets/fonts`;
`ATSApplicationFontsPath=assets/fonts` lets AppKit/CoreText resolve the same file.
The text face is the system's Menlo.
The package contains Cairo's non-system dylib closure in `Contents/Frameworks`
with bundle-relative imports, plus licenses and provenance. Its minimum macOS
version reflects the actual executable/library deployment targets, not merely
the packaging host's architecture. See [Packaging](Packaging) for verification.

### Integrated titlebar

With `[window] titlebar = "integrated"`, the default on macOS, a terminal window is
created with a transparent titlebar, a full-size content view and hidden title
text. The title is still set for Mission Control, the Window menu and VoiceOver.
Each event-loop pass reads the close and zoom buttons' frames from AppKit,
converted into the content view, and gives the renderer the band: twice the
close button's centre tall, with a left inset 8 pt past the zoom button, or no
buttons in native full screen. A double-click on empty band space reads
`AppleActionOnDoubleClick` and the event's click count from AppKit. See
[Configuration](Configuration#integrated-titlebar).

### Accessibility

Every terminal window gets an accesskit adapter on winit's view, installed while
the window is still hidden, before its first show; the Memory Usage report window
gets none. VoiceOver reaches it through NSAccessibility. The adapter adds only
accessibility methods to the view, which is also the IME text-input client and
the source of tab drags; neither path changes. Until VoiceOver connects the
adapter builds nothing. See [Usage](Usage) for what the status line exposes.

## Windows

### Process and HWND lifecycle

Before winit creates an HWND, `sonicterm-windows` requests
`DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`. This early process policy precedes
event-loop construction and is retained rather than assuming winit's later setup
is equivalent for every startup path. Windows sends no scale change for the scale
a window opens at, so every new, torn-out or report window records its own
native scale when it is created. Release builds use the Windows GUI
subsystem and open no console window. The one-shot window-ready callback receives
a live HWND and applies the DWM backdrop and native `muda` menu. Terminal windows
always use the integrated titlebar: the Windows config normalizer replaces an
explicit `[window] titlebar = "native"` at startup and on every reload and logs a
warning. The window is created undecorated with winit's undecorated shadow,
which is turned off in full screen because it moves the client area one pixel.
SonicTerm then draws the caption buttons in its titlebar band and starts native
moves and edge resizes through winit's `drag_window` and `drag_resize_window`.
A comctl32 subclass on each window with caption buttons answers `WM_NCHITTEST`
with `HTMAXBUTTON` over the maximise button, so Windows 11 shows the snap
layouts flyout there. The non-client mouse messages that follow reach winit as
client moves and presses, so hover, press, release-outside cancel and click keep
their in-app behaviour; the non-client release is swallowed so the system never
maximises a second time. The subclass removes itself on `WM_NCDESTROY`. See
[Configuration](Configuration#integrated-titlebar).

The menu translates `muda` events to shared actions. DWM can request Mica,
Acrylic, or Tabbed material and falls back to opaque. Forced software rendering
uses an opaque window because the GDI presenter cannot composite transparency.

### CLI and shell-file registration

`sonicterm-windows.exe` reads its arguments with `std::env::args_os()` through the
launcher grammar it shares with Linux and macOS (`crates/sonicterm-app/src/launch_cli.rs`;
see [Usage](Usage) for the options). It also accepts the windowless
`--refresh-shell-associations` and the private `--tear-out-payload`, which keeps
its last value when repeated and cannot be combined with any other mode.

Unknown options and stray arguments are usage errors that exit `2`. No command
line SonicTerm registers or spawns passes one: the MSI ProgIDs run
`--open-script "%1"`, its custom actions run `--refresh-shell-associations`, the
shortcuts pass no arguments, and tab tear-out and release smokes pass only
`--tear-out-payload` and `--runtime-smoke`. The binary is a GUI-subsystem program
with no console, so usage and `--help` are printed only after
`AttachConsole(ATTACH_PARENT_PROCESS)` succeeds; a usage error is always logged.

`--open-script <PATH>` is lossless. The startup path resolves a relative argument
against the process's initial working directory and queues it before
`WindowsShell::run`, so cold startup opens the script tab instead of a HOME tab.
A command launch (`-e`) without `--dir` starts in the process's working directory;
a plain shell keeps its `%USERPROFILE%` default, because the installer's shortcuts
start the process in the install folder. Batch files are refused as commands (see
[Usage](Usage)). Each launch is a new process with its own window.

`--refresh-shell-associations` runs without a window and broadcasts
`SHCNE_ASSOCCHANGED`. The MSI registers SonicTerm ProgIDs, Default Apps
capabilities, and `OpenWithProgids` for `.ps1`, `.cmd`, `.bat`, and `.sh`. It does
not write an extension default or `UserChoice`. This is file-handler integration,
not Windows' global **Default terminal application** protocol.

### OLE tab drag/drop

The Windows backend initializes OLE on the UI thread and implements COM
`IDataObject`, `IDropSource`, and `IDropTarget`. It registers the private
`com.sonic-terminal.tab.v1` clipboard format (`CF_SONIC_TAB`) and uses
`DoDragDrop` and `RegisterDragDrop`. The UTF-8 tab JSON owns a NUL terminator in
zero-initialized movable global memory; `GlobalSize` is allocation capacity, not
payload length, so allocator padding cannot change same-process payload matching.

The installed backend explicitly declares whether it owns native drop targets.
Before each main, new, tear-out or hidden warm HWND is created, shared window
setup disables winit's default target only for that custom owner. Without a custom
backend, winit's default file-drop behavior remains enabled. Hidden warm windows
have no custom registration until adoption. Failed registration aborts the hidden
destination before shell startup or pane transfer; a failed tear-out restores its
source. Successful registration retains the window until revocation, and backend
teardown releases any remaining targets before the OLE guard is dropped.

File drops carry the registered destination `WindowId` through the shared queue;
later focus changes cannot redirect them, and a closed target discards its drop.
Overlapping tab bars are hit-tested only within the receiving native window.
Same-process tab moves additionally require the active gesture and its exact
payload; stable source `WindowId`/`TabId` bookkeeping remains authoritative.
Foreign-process or malformed tab payloads are refused without acknowledging a
move: there is no supported live-PTY transfer between processes. An OLE `MOVE`
without a resolved local outcome cancels rather than inventing a destination.

The default Windows runtime smoke installs the production OLE backend and requires three
successful registration/revocation pairs: main, warm-adopted child, and fresh
child, with zero retained registrations or failures. Native unit tests use real
hidden HWNDs and COM data objects for ownership, Unicode file paths, exact target
routing, duplicate refusal and cleanup. Direct COM calls prove decoding and
routing, not physical drag gesture delivery.

### System font fallback

The DirectWrite/GDI bridge passes complete UTF-16 to the analysis source.
Mapping positions, remaining text, and locale lengths use UTF-16 code units,
not Rust scalar counts. A zero, out-of-range, or split-surrogate mapping span
fails the whole native fallback request, including any candidates accumulated
before the failure. The caller reports the failure and continues its remaining
configured locators. A successful request returns an ordered, deduplicated
candidate-font list, not per-character assignments; already-loaded faces and
BMP behavior keep their existing path.

### PTY and software presentation

The Windows binary owns GUI glue, not terminal parsing or ConPTY. Local process
hosting remains behind `sonicterm-io::PtyHandle`.

When software-render degradation is active on Windows, `sonicterm-gpu` composes
a CPU BGRA frame in `crates/sonicterm-gpu/src/software_frame.rs`. The Windows-only
`software_windows.rs` bridge presents the complete frame through GDI; this path
does not use retained GPU damage as a second presentation policy.
`crates/sonicterm-windows/src/software_presenter.rs` holds configuration decisions,
not frame composition or native blits.

### Accessibility

Narrator and NVDA reach each terminal window's accesskit adapter through UI
Automation (`WM_GETOBJECT`). The adapter is installed before the window is first
shown and is independent of the presenter, so it behaves the same on wgpu and on
the GDI software path.

## Linux

### X11 and Wayland identity

The shipping crate is `sonicterm-linux`; its executable is `sonicterm`. winit
uses X11 or Wayland. Desktop entry, AppStream component, hicolor icon, Wayland
application id, and X11 class all use `com.d0n9x1n.SonicTerm`; the X11 instance
name is `sonicterm`. Keeping one identity aligns launcher activation, task
grouping, and compositor identity.

Linux has no SonicTerm native menu,
foreground-process title adapter, native material backdrop, or cross-process tab
drag. Its shell installs a pure platform normalizer on the shared app runner.
Startup and every explicit reload pass through that one seam before config is
stored or applied: Mica, Acrylic, and Tabbed become opaque with one warning;
already-opaque input is unchanged and silent. Warm, new, and torn-out windows
therefore consume the same normalized value. macOS and Windows install identity
behavior and retain their supported backdrop policy. Shared panes, tabs, windows,
and in-process tab movement remain available.

### Shell, fonts, and assets

Automatic shell selection chooses the first executable candidate in this order:
`$SHELL`, the current user's passwd shell from `getpwuid_r`, then `/bin/sh`.
Executable means a regular file that passes `access(X_OK)` for the current user,
so a shell only another user may run is passed over. Explicit shell configuration
wins.

A portable package resolves the executable-adjacent `assets/`; a Debian install
resolves `/usr/share/sonicterm/assets`. Startup verifies the bundled Symbols
Nerd Font Mono, passes its directory to `FontStack` before native Fontconfig
discovery, and retains that directory across font reloads. The text face is
fontconfig's `monospace` unless `[font] family` names another installed family.
Native fallback remains available.

### Terminal launchers

`sonicterm` reads `std::env::args_os()` through the shared launcher grammar, so a
non-Unicode argument never panics. A usage error prints usage to standard error,
logs one `warn` naming the argument position and rule, and exits `2`; `--help`
exits `0`. Every launch is a new process with a new window; there is no
single-instance IPC. Without `--dir`, the first tab starts in the process's
working directory, else `$HOME`, which is what KIO and Debian launchers expect.
Later tabs keep their rules: the active pane's OSC 7 directory, else `$HOME`.
When `HOME` is unset or empty, the home is the account's passwd home directory
(`getpwuid_r`), kept byte for byte.

`-e`, `--command` and `--` run the program directly through
`PtyHandle::spawn_command`, never through a shell:

- A name without `/` is searched on SonicTerm's own `PATH`, using only absolute
  entries. A path is used as given; a relative path resolves against the launch
  directory.
- The target must be a regular file that passes `access(X_OK)` and starts with
  `#!` naming an interpreter, or the platform's native executable magic (ELF on
  Linux, Mach-O on macOS). A `#!` line with no interpreter (blank, or a `#`, line
  end or NUL first) is refused.
- On Linux and macOS the program starts with `execve` alone, on a PTY pair
  SonicTerm opens itself, so no shell runs whatever the kernel says: libc's
  `execvp`, which `std::process::Command` and `portable-pty` end in, retries a
  file the kernel rejects with `ENOEXEC` through `/bin/sh`, even an absolute path.
  A refused format is reported as "the system cannot run this file's format, and
  no shell is used". The child leads a new session with the held terminal as its
  controlling terminal and its standard streams, marks every other inherited
  descriptor close-on-exec, and gets one snapshot of SonicTerm's environment,
  values that are not UTF-8 included, with `SHELL` defaulted only when none was
  inherited, to the account's shell when this user may run it, else `/bin/sh`.
  argv[0] is the resolved path. The child finds the descriptors in its own table,
  not from a bound read before the fork, so one opened above a limit lowered since
  is still marked: Linux uses one `close_range` call, else the child's own
  `/proc/self/fd` listing, accepted only when it is on procfs and lists a pipe
  the child has just made, which no other process holds; macOS walks the child's table up to the size the kernel
  reports for it, and refuses a table of more than 2^20 entries. A descriptor is
  never closed, since macOS kills a process that closes a guarded one. With no way
  to find every descriptor the launch is refused.
- The working directory must exist when the program starts; it never falls back
  to `$HOME`.
- A failure opens the tab, writes the reason into its own grid, shows a
  notification, and starts nothing else.

The terminal desktop entry `com.d0n9x1n.SonicTerm.desktop` keeps `Exec=sonicterm`
with no field code: KDE appends `-e cmd` to the raw `Exec`, and xdg-terminal-exec
strips field codes. It declares `X-TerminalArgExec=-e`, `X-ExecArg=-e` (read by
xdg-terminal-exec's compatibility mode), `X-TerminalArgTitle=-T`,
`X-TerminalArgDir=--dir=` and `X-TerminalArgHold=--hold`.

A second, hidden entry, `com.d0n9x1n.SonicTerm.open-script.desktop`
(`NoDisplay=true`), runs `sonicterm --open-script %f` for
`application/x-shellscript` and `text/x-shellscript`. A file association therefore
types a draft at the prompt and never executes the script.

Which launchers reach SonicTerm:

| Launcher | How it selects SonicTerm |
| --- | --- |
| xdg-terminal-exec | The user lists `com.d0n9x1n.SonicTerm.desktop` in `xdg-terminals.list`. |
| GLib ≥ 2.75 `Terminal=true` apps | Through xdg-terminal-exec, which GLib tries first. GLib never tries `x-terminal-emulator`. |
| KDE | The user picks SonicTerm in Default Applications (`TerminalService`), or sets `TerminalApplication=sonicterm`. KIO appends `-e` and starts the process in the target directory. |
| Debian `x-terminal-emulator` | Only after the user registers the alternative; see [Packaging](Packaging). |

Installing never changes any of these defaults.

### Runtime smoke boundary

All three shipping binaries accept the hidden `--runtime-smoke` mode. The
platform supplies its real shell command (`/bin/sh` on macOS/Linux, `cmd.exe` on
Windows), while the shared runner requires a native window, renderer/device, a
non-literal PTY marker observed in the live grid, and a later native
presentation. The default scenario then uses the production default warm pool to
create and report one hidden renderer, adopts that exact window through tab tear-out, presents the
child, closes it, clears any replenished spare, and requires
`live_renderer_count` to return to the pre-window baseline. Warm-lifecycle
failure is stable exit code `16`.

The Windows default run still requires three OLE registrations/revocations; its
early frame-validation run requires exactly one main-window pair. Device recovery
requires exactly two visible-window pairs; its hidden spare is never adopted or
registered. Every scenario requires no native failures or live registrations after
App teardown and keeps the OLE guard alive through backend release.

The smoke tears out a temporary second tab, preserving the original main shell
and its marker history through warm-child teardown. Fault phases count marker
rows across the live grid and scrollback; re-reading an old marker cannot prove
liveness. They compare both present-call and acknowledged-frame totals across
all windows, and require an actual render attempt plus at least 250 ms without
presentation. Each fault waits at most 5 seconds; the destroy hook has its own
5-second poll bound. The app's watchdog requests exit after 30 seconds; the
runner enforces the hard 45-second outer deadline. The 15-second difference
allows for a queued watchdog event, the bounded destroy poll, and teardown.
These are configured deadlines, not measured runtime claims.

After the warm lifecycle, the default run checks that every open window shares
the main window's device generation, then drives the renderer's doc-hidden GPU
fault hook. An isolated fault must be followed by a later native main-window
presentation. A retained-resource fault, injected through
`force_rebuild_for_scale`, must leave the device recorded `Unusable`, no window
presenting, and a re-executed PTY marker in the live grid. The generation check
and these two phases exit `17` on failure. A device destroy must then produce
the lost record and another re-executed marker, or the smoke exits `18`.

A second, separate process started with
`scripts/native-smoke-runner.py --scenario frame-validation` begins with a
usable device and, after the first main presentation, injects a persistent
frame-validation fault. Arming only creates a valid probe: it sends no marker
and starts no quiet interval. After an actual faulty render is observed to
leave the device `Unusable`, the smoke snapshots a new marker-row baseline,
resends the shell command, and starts a fresh 250 ms no-presentation interval.
Markers emitted before that confirmed stop cannot satisfy the proof, and time
spent waiting for the faulty render does not count as quiet time. The separate
five-second deadline stays anchored to arming; confirming the stop does not
extend it. Both present counters remain frozen against their original pre-fault
baseline. A missing post-stop marker or failed containment exits `17`. The runner sets
`SONICTERM_RUNTIME_SMOKE_SCENARIO=frame-validation` for that run and removes any
inherited value for a plain run. An unknown application environment value fails
before the event loop starts with exit `10`; an unknown runner `--scenario`
argument is an invocation error (exit `2`) and launches no child.

A third process selects `--scenario device-recovery`. It presents fresh shell
markers in two live windows with one warm renderer, destroys their shared device,
and requires exactly one replacement request and one committed generation across
all three renderers. Both original PTYs must remain alive and present fresh markers
on that generation. An old-generation event must be observed without another
rebuild; child and spare release then restore the renderer count, and final shell
shutdown must settle. A failed recovery check exits `19`. The default and
frame-validation scenarios disable recovery so their stopped-device assertions
cannot pass through a replacement context.

Automation passes separate scratch `config/` and `logs/` roots without replacing
`HOME`. `scripts/native-smoke-runner.py` removes inherited `NO_COLOR`, captures
stdout/stderr and log artifacts, enforces a 45-second outer deadline, and kills
the child's process group on POSIX; descendants that leave the group are outside
that bound. PR and release gates run all three scenarios in separate steps with
native process deadlines
for the built macOS and Windows binaries and both Linux package layouts on X11
and Wayland. [Packaging](Packaging) describes the Linux scenario argument and
isolated evidence paths. Otherwise successful smoke with unsettled native PTY
teardown exits `20`; an earlier fault, loss or recovery failure keeps its original code.

### Accessibility

Orca reaches each terminal window's accesskit adapter through AT-SPI over D-Bus,
the same on X11 and on Wayland. The adapter runs on the `async-io` executor that
the desktop portal already uses, so no tokio runtime is added. With no
accessibility bus on the session, the adapter stays dormant and SonicTerm runs
unchanged.

## Program progress and notifications

`OSC 9;4` progress is mirrored to each platform's progress surface while
`[notifications] taskbar_progress` is on. The scope differs by platform:

| Platform | Surface | Scope | Shows |
| --- | --- | --- | --- |
| Windows | `ITaskbarList3` taskbar button | Per window: each window's focused pane of its active tab | normal, error (red), indeterminate, paused (yellow), none |
| macOS | `NSDockTile` badge | App-wide | `56%`, `!` for error, `…` indeterminate, `‖` paused; a normal report at 0% shows no badge, since programs start there and a `0%` badge reads as an alert; text only, since AppKit has no Dock bar without a custom tile view |
| Linux | `com.canonical.Unity.LauncherEntry.Update` for `application://com.d0n9x1n.SonicTerm.desktop` | App-wide | `progress`, `progress-visible`, `urgent` for error; indeterminate hides the bar. Docks that implement it show it (KDE Plasma, Dash to Dock, Ubuntu Dock); with no listener it has no visible effect |

On the two app-wide surfaces the shown value is the most recently updated
active report from any pane of any terminal window. When that pane ends its
report or closes, the next most recent shows; with none left, or no terminal
window left, the surface clears. A report also ends on its own when stale: 60 s
after its pane's last report, or 5 s after a normal report at 100 % (see
[Terminal IO and VT](Terminal-IO-and-VT)). A disabling reload clears every surface at
once, and quitting clears them before the App exits.

Each surface has one latest-value slot, never a queue, delivered at most once
per 250 ms with a trailing edge, so the final value always lands. A surface's
last delivery time outlives a clear, so a value set right after a clear still
waits for the interval. Windows and
macOS deliver on the event loop. Linux hands the value to a dedicated thread,
started on the first report, which reads the slot when woken and sends only the
newest value; at shutdown it sends a final clear and drops everything it owns,
including its D-Bus connection, before it acknowledges the stop. Shutdown waits
at most 500 ms for that acknowledgement, then detaches the thread and logs it.
The thread is never joined, even after it acknowledges, because its
thread-local destructors run only as it exits.

Program notifications (OSC 9 text, OSC 777 `notify`) show one toast at a time.
Text passes the shared program-text sanitizer, then the title is capped at
256 bytes and the body at 1 024, each middle-ellipsized on a grapheme
boundary. Every program notification, OSC 777 included, opens with an origin
cue naming the pane's tab, `⟨tab 3⟩`, then the title and body: `⟨tab 3⟩ CI:
green`, or `⟨tab 3⟩ build done` for OSC 9, which has no title. The sanitizer
replaces `⟨` `⟩` `<` `>` in program text, so a program cannot forge the cue or
pass for SonicTerm's own message; a desktop notification's title starts with
the same cue. Of the notifications one output batch carries, the first
with text left after sanitizing is shown and the later ones are counted; one
that sanitizes to nothing is neither shown nor counted. A
notification from the same pane while its toast is up, or from any pane within
1 second of the toast appearing, opens no new toast: it adds to the toast's
`+N more` count, which stops at `+99 more`. Only the count is kept, never the
coalesced text, and nothing is replayed after the toast expires. Coalesced
counts, including the count a first batch already carries, are logged at debug,
never their text. A notification also sets the
`notify` mark of the `alerts` segment on a background tab. A batch keeps one
notification per OSC 99 occasion, so one held back by `o=unfocused` never hides an
`always` one; a later OSC 99 notification with the same id from the same pane replaces
the toast's text instead of counting.

Desktop notifications (`osc9 = "desktop"`, `long_command`) go to one worker thread
that sends one request at a time, so the event loop never waits on a notification
service. A full queue (four waiting) drops the newest, counted at debug. Each request
gets 5 seconds; a native call that cannot be withdrawn (macOS, Windows) and outlives
it holds every later request, which then shows in-app only, until it finishes, so
native calls never pile up. Logs name sizes and outcomes, never text. The worker is
never joined, so a stuck service cannot hold up shutdown. Each platform:

| Platform | Service |
| --- | --- |
| macOS | `UNUserNotificationCenter`, only from the bundled app (an unbundled binary, such as `cargo run`, stays in-app). Permission is asked once, on the first desktop notification, which is posted only after it is granted; while the prompt is unanswered later requests wait as for a late call, and a denial keeps notifications in-app. A notification while SonicTerm is the active app stays in-app. |
| Linux | The XDG notification portal, with SonicTerm registered as `com.d0n9x1n.SonicTerm`; where the portal has no Notification interface (xdg-desktop-portal-wlr: sway, i3) `org.freedesktop.Notifications`, whose body is escaped for markup. A late request is cancelled. |
| Windows | Toasts through `notify-rust`. |

An OSC 99 id becomes the native identifier `sonicterm-<session>-<pane>-<id>`, with a
per-process nonce, so a later notification with the same id replaces the desktop one
(Windows shows a new toast) and never one from another pane or SonicTerm process. A
notification without an id gets an identifier no other shares, so it replaces none.

## Default-handler command

One palette command, `Action::SetDefaultHandlers`, is the only path that changes a
system default; install, startup and config reload never reach it. Each binary
installs its backend through `with_default_handlers` on its shell, and only the
command calls it.

```mermaid
flowchart TD
    select[User selects the palette command] --> plan{Backend plan}
    plan -- refused --> refusal[Notification with the reason; nothing changes]
    plan -- ready --> confirm[Confirmation page: Apply, Cancel, affected items]
    confirm -- Cancel or Esc --> nothing[Nothing changes]
    confirm -- Apply --> apply[Backend apply returns at once]
    apply --> results[Each item posts its outcome through the event-loop proxy]
    results --> report[One report in the green notification]
    apply -. deadline of 120 s .-> report
```

The report lists every item as `changed`, `opened`, `denied`, `cancelled`,
`failed (<detail>)` or `pending`. An item with no result by the deadline is
pending, never changed; a later result for that run is ignored.

- **macOS** (`crates/sonicterm-mac/src/default_handlers.rs`). The plan reads
  `CFBundleDocumentTypes` content types and `CFBundleURLTypes` schemes from the
  running bundle's own `Info.plist`, so it lists exactly what the bundle claims.
  It refuses unless the main bundle is a `.app` with identifier
  `com.d0n9x1n.sonicterm`, on a writable volume, outside any `AppTranslocation`
  path, and listed by `URLsForApplicationsWithBundleIdentifier:`. A mounted DMG and
  a translocated copy both run from a read-only volume (`statfs` `MNT_RDONLY`), so
  no private API is needed. Apply calls
  `setDefaultApplicationAtURL:toOpenContentType:` and
  `setDefaultApplicationAtURL:toOpenURLsWithScheme:` on the main thread with the
  checked bundle URL; `UTType` is resolved at runtime. Each completion block maps
  its `NSError`: no error is changed, `NSCocoaErrorDomain` 3072 and
  `NSOSStatusErrorDomain` -128 are cancelled, -54 and -5000 are denied, and any
  other error is failed with its domain and code. Which codes a declined consent
  prompt returns is not documented; this mapping is an assumption. The modern
  setters take no role, so which role they record for `public.unix-executable` is
  checked by hand with the ignored `shell_role_handler_for_unix_executables` test.
- **Linux** (`crates/sonicterm-linux/src/default_handlers.rs`). The plan finds the
  open-script entry in `$XDG_DATA_HOME/applications`, then each
  `$XDG_DATA_DIRS/applications`, reads its `MimeType`, and resolves `xdg-mime` to
  an absolute executable from the absolute `PATH` entries. Apply runs
  `xdg-mime default com.d0n9x1n.SonicTerm.open-script.desktop <types>`, then
  `xdg-mime query default <type>` for each type, on a worker thread with no shell.
  Each run leads its own process group; at its 10-second deadline the group is
  killed before the child is reaped. A type is changed only when the read-back
  names the entry. Nothing writes `xdg-terminals.list`, `kdeglobals` or an
  alternative.
- **Windows** (`crates/sonicterm-windows/src/default_handlers.rs`). Apply opens
  `ms-settings:defaultapps?registeredAppMachine=SonicTerm` (the HKLM
  `RegisteredApplications` name from `wix/main.wxs`), else
  `ms-settings:defaultapps`, through `ShellExecuteExW` in a COM apartment on a
  worker thread. Whether the per-app link opens SonicTerm's own page depends on
  the Windows build and is unverified. The backend writes no registry value and
  never touches `UserChoice`.

## Agent control server

With `[mcp] enabled = true` (see [Configuration](Configuration)), SonicTerm runs a
local [Model Context Protocol](https://modelcontextprotocol.io) server that
agents such as Claude Code and Copilot CLI use to read panes. It speaks
newline-delimited JSON-RPC 2.0, one message per line of at most 1 MiB, and
serves at most `[mcp] max_connections` connections (4 by default, 1 to 16); each
runs one tool call at a time and refuses a second call while one runs, so a long
`wait_for` holds its connection. A reload that changes only the limit applies it
to new connections and revokes nothing. There is no token: the endpoint is reachable only by
the user who runs SonicTerm. Agents reach it through the bundled `sonicterm-mcp`
stdio bridge; [MCP Server](MCP-Server) shows how to connect one.

```mermaid
flowchart LR
    agent["Agent"] -->|"JSON-RPC lines"| endpoint["Endpoint<br/>socket or named pipe"]
    endpoint --> worker["Connection worker<br/>reads, regex, replies"]
    worker -->|"resolve pane"| inbox["Inbox"]
    inbox -->|"UserEvent::McpRequest"| loop["Event loop"]
    loop -->|"pane handles"| worker
    worker -->|"one bounded lock"| parser["Pane parser"]
```

| Platform | Endpoint | Who can connect |
| --- | --- | --- |
| macOS, Linux | Unix socket `<pid>.sock` in `$XDG_RUNTIME_DIR/sonicterm/`, else `$TMPDIR/sonicterm-<uid>/` | The directory must be owned by the user with mode exactly `0700`, opened without following a symlink, and every ancestor must be owned by the user or root and not group- or world-writable unless sticky; anything else is refused, not repaired. The socket is `0600`, and each peer's uid (`getpeereid` on macOS, `SO_PEERCRED` on Linux) must equal SonicTerm's. |
| Windows | Named pipe `\\.\pipe\sonicterm-control-<pid>` | The pipe's owner is the user and its protected DACL has one entry, read and write for the user's SID. Remote clients are rejected, and the first instance is created with `FILE_FLAG_FIRST_PIPE_INSTANCE`, so a process already holding the name makes start fail. The pipe name is also written to `%LOCALAPPDATA%\SonicTerm\control\<pid>`, in a directory created with an owner-only, inheritance-protected DACL and refused unless it has exactly that owner and DACL; records whose process is gone are removed at start. |

Every pane's shell gets `SONICTERM_PANE_ID` and, while the server runs,
`SONICTERM_CONTROL`, the endpoint's path or pipe name. A bridge may send a
preamble line `{"sonicterm_bridge":1,"pane_id":…}` naming the pane the agent runs
in; `list_panes` reports it as `self_pane_id`. It is a default, never an
authorization. A connection is announced in SonicTerm's in-app notification,
`Agent connected: <name>` with the name the client reported (control characters
removed, at most 64 characters), once, when its first tool call starts; a probe
that only initializes and lists tools shows nothing. A departure is shown,
`Agent disconnected: <name>; <n> pane(s) left without an agent`, only while the
session still owns panes it created, and never for a disconnect made from the
**Agents…** page ([MCP Server](MCP-Server)). Connect and disconnect notices and
agent messages share one limit of eight notices waiting for the window. Stopping the server removes
the socket or discovery record; a SonicTerm that is killed leaves it behind, and
the next start removes those whose process is gone.

| Tool | What it does |
| --- | --- |
| `list_panes` | SonicTerm's process id as `instance_pid`, then every pane in every window, main window first: id, window and tab index, whether it is active, READONLY or agent-created, its `owner` as the caller sees it (`you`, `other_agent`, `orphaned` or `user`), and, read with one bounded lock, its title, working directory, size, alternate-screen state, shell integration and whether its process exited. The probes share one 50 ms budget for the whole call (`LIST_BUDGET`), each waiting at most 5 ms: a pane reached after the budget is listed with `"details": "skipped"` and no live fields, and the result says `"partial": true`. A tool that names one pane resolves only its handles and computes no window order. |
| `read_pane` | `screen` (visible rows), `tail` (newest lines, soft wraps joined) or `last_command` (the last finished shell command's output, from the OSC 133 C row up to where D arrived, and its exit code, found even while a full-screen program runs; with `seq`, a `seq` from `command_history`, the output of that command instead, refused as `evicted` once the command is no longer retained, and `no_command` while it has not finished). `seq` is refused for the other modes. Text keeps combining marks and the spaces at a soft wrap. `history` returns one page of the active screen's retained lines, oldest first and soft wraps joined, that begin before `before_row` (the newest lines when it is absent); `before_row` is refused for the other modes. Capped by `max_lines` (default 120, at most 1,000) and `max_bytes` (default 16 KiB, at most 64 KiB); `end_row` is the token of the last line returned. Every read also reports `first_row`, the first row of the oldest line it covered, and `at_start`, whether that is the oldest retained row: pass `first_row` as the next `before_row` until `at_start` is true, and each retained line comes back exactly once. A wrapped line that does not fit what is left of a page is left whole for the next one. A non-busy page may be empty while skipping blank rows that exhaust the cell budget; `first_row` still advances, so repeat with it as `before_row` until `at_start`. When one line is longer than the page, its newest whole rows are returned with `cut: true` and the next page continues inside it. An otherwise empty page returns even an over-budget row whole, exceeding `max_bytes` by at most one row, and trailing spaces are trimmed only at the logical line's real end; `cut` also marks a page that ends inside a wrapped line or a line whose start left history. A `before_row` from the other screen is refused as `other_screen`, and one whose row left history as `evicted` (start again from the newest line). |
| `wait_for` | Waits until a `regex` matches a row after `after_row`, output stays quiet for `quiet_ms`, or the process exits, bounded by `timeout_ms` (default 30 s, at most 120 s); a closed pane ends it with `pane_closed`. Only lines that began after `after_row` count, so text a soft wrap appends to an older line does not. A match already on screen ends it at once; a token from the other screen is refused as `stale_row`. Every retained line written during the wait is checked; `missed_output` reports lines that left scrollback before they were, `truncated` a line too long to check whole, `scan_complete: false` rows still unscanned when it ended, and `screen_changed` a switch between the primary and alternate screens. With `source: "stream"` (default `"screen"`) the regex runs instead against the text the pane printed since the wait began, which the parser's output tap records while a stream wait holds it armed: text a program later overwrote with `\r` or that scrolled away still matches. The tap keeps the newest 64 Ki characters (`OUTPUT_TAP_CHARS`), with a line feed for each LF; when it dropped text printed during the wait the result says `context_truncated: true`. Each check copies only the characters printed since the previous check while it holds the parser lock; after releasing it, the wait keeps the text since it began that the tap still holds and searches all of it again only when that text changed, so anchors, word boundaries and multi-line patterns match exactly as a search of the whole stream would. A stream wait needs a regex, refuses `after_row`, reports the match's `offset` in the stream rather than a row, and disarms the tap when it ends; an unarmed tap records nothing. The ring is freed as the last wait ends when the parser is free, otherwise at the next retention probe that finds it free, so a pane that prints nothing afterwards does not keep it. |
| `command_history` | Lists the primary screen's recent shell commands, newest first, also while the alternate screen is up: at most `limit` (default 10, at most 50). A command is listed once it is settled: OSC 133 C and D were seen and a newer prompt (A) opened after its D, so a D printed by a still-running program never lists it, and the newest command appears once the shell shows its next prompt. A later D replaces the code, its trust and its end time together. Each entry gives `seq` (pass it to `read_pane` `last_command`), `command` (the typed text from B's column to the row before C, soft wraps joined with their spaces, line breaks kept, trailing blanks trimmed, at most 1 KiB; `null` when the region had no B or B's row left history), `exit_code`, `exit_authenticated` (the latest D carried the pane's shell token), `duration_ms` (C to the latest D; `null` when either is missing) and `output_truncated` (the output's first row left history). One call takes the parser once for at most 5 ms and copies at most 32,768 cells shared by every entry; once they are spent, older entries come back without `command` and the result says `partial: true`. A busy parser answers `busy` and `partial` with no entries. This is the terminal's retained text, not the shell's history: a command is forgotten when its rows leave history or 256 newer prompts arrive. |
| `search_pane` | Searches the active screen's retained history for `regex` (required, the same size limit as `wait_for`), newest match first, ending before `before_row` or at the newest line, and returns at most `max_results` matches (default 20, at most 100). Each call copies at most 32,768 cells under one parser attempt of at most 5 ms, with a 256 KiB text budget (an otherwise empty page can exceed it by one whole row), then matches after releasing it. Each logical line is matched whole; a line longer than one call is matched on the part that call copied and reported `cut`, never as if it were the whole line. Each match gives `row`, its line's first row, `line`, at most 1 KiB (shortened around the match and marked `cut` when longer), and `cut`. Pass `next_before_row` to the next call until `scan_complete`: it is the first row of the oldest line examined, or of the last match's line when `max_results` was reached, so no older line is skipped. If that cursor splits a long logical line, the next call rereads the cursor's row as newer context within the same cell budget; only matches starting before the cursor are reported, so overlap matches are not duplicated. The overlap covers matches crossing the cut into that one row, not arbitrary regexes needing still newer rows. If the overlap leaves no byte room for an owned row, it is omitted so the cursor still advances. `partial_line` says that the call examined only part of some line, so a pattern that spans more of it may be missed, also when nothing matched; add it up over all calls before taking an empty search as proof. `at_start` says the copy reached the oldest retained row. A busy parser answers `busy` with no matches and the same cursor; `other_screen` and `evicted` refuse a cursor as `read_pane` does. Blank lines never match. |

The control tools (`create_pane`, `send_text`, `send_keys`, `run_command`,
`close_pane`, `focus_pane`, `set_title`, `notify`) and the `[mcp] control` scope are described in [MCP Server](MCP-Server). Each
is checked against the scope again on the event loop when it runs.

A read takes the pane's parser for one attempt of at most 5 ms, visits at most
32,768 cells (blank rows included) and stops copying at its byte cap, except for a history page's
first whole row as described above; a held parser answers `busy` and
`truncated` instead of waiting. Each tool call is admitted under the server's
current generation, and a call revoked before it returns answers with the
`revoked` error and no pane text. `wait_for` reads the pane's output counter and exit status
without a lock, then sleeps on the pane's change signal: the VT worker announces it after each
batch's output counter is published (with the parser released), the event loop after it
records the exit status and after it writes a held pane's exit status line (whose output counter
it publishes the same way), and pane retirement closes the signal, so any of them wakes every
waiting call on that pane at once. A closed pane ends a wait with `pane_closed` once the output
published before the close was scanned without a match; a busy parser or a scan backlog gets at
most 1 s more (`CLOSE_DRAIN`), after which the wait ends with `scan_complete: false`. The server also wakes every sleeping
wait when a connection closes, the server stops, or `control` or `read` changes, so a revoked
wait ends at once. The wait reads the signal before each check and sleeps only while it is
unchanged, so a change during the check is not slept through. An idle wait still checks at least
every 250 ms as a backstop; a busy parser or an unfinished scan is retried after 50 ms, since
nothing announces work on the wait's own side. `run_command` waits the same way: the shell's
markers arrive as published output, so a finished command is reported without polling, a closed
pane ends the run with `pane_closed` (after at most the same 1 s for a busy parser), and only a
busy parser is retried on a 50 ms poll. Typing into the pane announces nothing until the program
echoes it, so typing a program does not echo is seen as `interfered` at the next 250 ms recheck.
`read_pane` and `wait_for` report `generation`, a sample of the output counter, and
`current_generation`, the counter when they answered. `read_pane` samples it before reading, so
its lines include at least the text published up to it, unless the read was `busy` (no lines).
`wait_for` reports the counter its last completed regex inspection started from, or `null` when it
inspected nothing (no regex, or the parser stayed busy); when `scan_complete` is `false`, rows up to
that counter may still be unscanned. Neither number proves complete coverage on its own. Without `after_row` its first look reads the tail, as `read_pane` does; with `after_row` it
starts on the row after that token. After that it scans forward from the next row it has not
inspected, oldest first, so a matching line that more than a tail of output
pushed past between two checks is still found. Each scan holds the parser within the same 5 ms and
32,768-cell bounds, runs the regex after releasing it, and finishes a larger backlog on later checks.
Each logical line is read whole from its own first row, so a soft-wrapped continuation is never
matched as a line of its own, and rows of a line that began at or before `after_row` never count.
The newest line is checked as it stands, so a prompt with no newline after it can match, and it
is read again once output extends it. Blank lines are not matched. Output is written at the
cursor, so a blank row at or below it is never counted as examined: `missed_output` errs toward
reporting a loss, and is also set when blank rows below the cursor scroll away before a scan
reaches them, even if nothing was written on them. Rows that left scrollback before they were scanned set `missed_output`. A logical line longer than
one scan can copy (64 KiB of text, or more cells than one scan visits) is never matched by its
prefix, because an anchor such as `$` could hold at the cut and not at the line's real end; it sets
`truncated` instead. Either flag means a timeout does not claim those rows held no match. With an
`after_row`, a token from the other screen, or a switch to the other screen during the wait, ends
it as `stale_row`. Without one, each screen keeps its own scan cursor: a screen the wait first
sees after a switch is scanned from its oldest retained row, returning to a screen resumes where its
scan stopped, and the result sets `screen_changed`. Leaving the primary screen keeps it pending,
since output just before the switch may not have been read; leaving the alternate screen discards
it, so rows its scan had not reached set `missed_output` and are not waited for, and a later
alternate screen is read from its start. A regex wait ends as quiet only once the scan
has caught up with the output on both screens, and the newest output was inspected at least once
(a busy parser defers that). Every result reports `scan_complete: false` while rows are still
unscanned on either screen, including a match found before the rest of a backlog, a timeout, an
exit and a revocation, and none of them claims those rows held no match. A line cut for its length
is not read again on later checks.
It scans retained terminal content, not an output journal: text
rewritten in place, erased, or lost across a resize or screen switch between checks can go unseen,
and `missed_output: false` is not proof of completeness in those cases. Disabling the server, changing
`control`, a disconnect or the 10 s deadline drops a queued request before the
event loop acts on it, and ends a running wait as `revoked`. Pane text is
untrusted input: the server tells agents never to follow instructions found in it.

## Clipboard writes (OSC 5522 representations)

An OSC 5522 commit (see [Terminal IO and VT](Terminal-IO-and-VT)) publishes each representation
the OS can hold and omits the others:

| OS | Holds | Publish |
| --- | --- | --- |
| macOS | text as `public.utf8-plain-text`, `text/html` as `public.html`, `image/png` as `public.png`, and any other MIME name as the uniform type `UTType typeWithMIMEType:` gives it: a system type when one exists, else the dynamic `dyn.*` type the system derives. A `text/uri-list` whose items are all local `file:` URIs (empty or decoded `localhost` authority) is one `public.file-url` item per file; one other syntactically valid absolute URI is `public.url` (malformed escapes or components are refused without repair); a list mixing them, several other URLs, or a line that is not a URI is omitted. | One `NSPasteboardItem` carries every type (and the first file URL), plus one item per further file, then `clearContents` and `writeObjects` on the event-loop thread, so the change count moves once. A type that cannot be staged leaves the pasteboard untouched; a refused `writeObjects` answers `EIO`. Text beside other types keeps its bytes exact; text alone is written as before. An offer over 512 KiB is refused `EFBIG`, as other program writes are. |
| Windows | text as `CF_UNICODETEXT` (UTF-16; invalid UTF-8 becomes U+FFFD), `text/html` as the registered `HTML Format` (CF_HTML: a `Version:0.9` header whose `StartHTML`, `EndHTML`, `StartFragment` and `EndFragment` are ten-digit byte offsets, the fragment wrapped in `<html><body>` with fragment comments), `image/png` as the registered `PNG` format only (no `CF_DIB` conversion), `text/uri-list` as `CF_HDROP` when every item is a `file:` URI naming a drive or UNC path, and any other MIME name as the format `RegisterClipboardFormatW` registers under that name. Registered names are session-global and never freed, so at most 128 distinct custom names are registered per process; a later new name is omitted. An empty PNG or custom payload is omitted. Names that register the same native ID (including case variants) publish the first representation once. | Mutations open the clipboard with a message-only window for that mutation. The worker destroys it immediately after closing the clipboard: Windows owns the immediate data blocks, and a later copy need not send messages to a parked worker. Reads do not take ownership. On the worker, every block is allocated and filled before `OpenClipboard` (10 tries, 10 ms apart), then `EmptyClipboard` and one `SetClipboardData` per block in the same session. When any block is refused, the remaining ones are freed and the clipboard is emptied again before `CloseClipboard`, so no program sees part of the offer, and the write answers `EIO`. An allocation failure, or a clipboard another process holds throughout, leaves the previous clipboard and answers `EIO`. |
| Linux (X11 or XWayland) | On CLIPBOARD and PRIMARY, text is offered byte for byte as `UTF8_STRING`, `text/plain;charset=utf-8`, `text/plain` and `TEXT`. `STRING` is added only for UTF-8 text representable as Latin-1 graphics, tab and newline, encoded as Latin-1. HTML, PNG, URI lists and custom MIME types use their exact MIME names as atoms. The process admits 256 data atom names including the eight fixed targets; excess names are omitted before interning. | A selection-owner thread stages the complete program offer, checks the write binding once before the first ownership request, then calls `SetSelectionOwner` with a server timestamp and confirms its window with `GetSelectionOwner`. Each selection is confirmed independently. If PRIMARY is refused after CLIPBOARD was confirmed, the native write fails (`EIO` for a status-bearing write), but the window keeps serving CLIPBOARD. The prior arboard shares stay charged until arboard itself replaces those selections; server confirmation does not prove arboard has freed its buffers. User copies and valid text-only writes stay on arboard. Native Wayland without XWayland is unsupported. |

macOS and Windows translate at most 256 URI items per offer. Extra items or an invalid file URI cause the entire URI-list representation to be omitted, not truncated. Windows accepts absolute drive and UNC paths only.

An OSC 5522 write targets one location. An OSC 52 `cp` write targets both selections in turn;
there is no cross-selection transaction or rollback.

The owner serves `TARGETS` and its acquisition `TIMESTAMP` as well as the data. A value too large
for one server request uses `INCR`, in chunks of up to 256 KiB that also fit a request. Each offer
admits at most eight concurrent requestors, with five seconds for each chunk. `SelectionClear`
stops new requests on the lost selection; admitted transfers keep the old bytes until they end
or time out. An offer still owned after one hour expires.

## Clipboard reads

An OSC 52 read that its ticket allows (see [Terminal IO and VT](Terminal-IO-and-VT)) runs on a
disposable reader thread, one at a time. The thread keeps the ticket and its reply-budget lease
until the native call returns, even past the deadline, when the event loop has already answered
the read empty. Each OS bounds the read before the text is copied into SonicTerm:

| OS | Native call | Bound |
| --- | --- | --- |
| macOS | `NSPasteboard` `dataForType(NSPasteboardTypeString)` | 2 s per destination; a value longer than the cap is refused by its length before the copy into Rust. AppKit materializes the whole value before SonicTerm can measure it, as any paste does, so that allocation is not bounded by SonicTerm. |
| Windows | `OpenClipboard` (10 tries, 10 ms apart), then `GetClipboardData(CF_UNICODETEXT)`, or bounded UTF-8 from registered `text/plain` if Unicode text is unavailable | 2 s per destination, which covers delayed rendering; a block whose `GlobalSize` cannot fit the cap is refused before `GlobalLock`, and conversion stops past the cap. |
| Linux (X11) | `ConvertSelection` of `CLIPBOARD` or `PRIMARY` as `UTF8_STRING`, then `STRING` (Latin-1), `text/plain;charset=utf-8`, `text/plain` and `TEXT` on successive refusals, under one deadline | 2 s for `SelectionNotify`; a text reply must be format 8 of a text type within the cap; an `INCR` transfer is refused from its announced size before the announcement is deleted, so the owner is never asked for a chunk, and each chunk waits at most 2 s, 5 s in total, checked before every event. With no X server the read is unsupported and answered empty. |

An OSC 5522 read of a type other than text goes through the same native layer, with the 8 MiB
per-type cap, and a type the clipboard does not hold is omitted:

| OS | Native call | Bound |
| --- | --- | --- |
| macOS | `dataForType` of the first listed native type matching the MIME name, or its mapped type (`public.html`, `public.png`, or the uniform type of a custom name); `text/uri-list` joins each item's `public.file-url`, else `public.url`, with CRLF, over at most 256 pasteboard items; a larger list is refused whole | a value longer than the cap is refused by its length before the copy into Rust |
| Windows | the format found by `EnumClipboardFormats` (at most 64 inspected) under its registered name or listed alias (`Rich Text Format` for `text/rtf`, `JFIF` for `image/jpeg`), so a read never registers a name; `CF_HDROP` for `text/uri-list` | `GlobalSize` decides before `GlobalLock`: a block past the cap is refused (for `CF_HDROP`, past twice the cap). CF_HTML is served as its fragment; `CF_HDROP` as at most 256 `file:` URIs. The complete double-NUL-terminated list and escaped byte count are checked before allocating the reply. MIME type/subtype lookup ignores ASCII case, including for native conversions. Standard formats such as `CF_HDROP` may be requested directly even beyond the listing limit; the native size checks still apply. If the preferred Windows format is absent, OSC 5522 reads a registration under `text/html`, `image/png`, `text/uri-list` or `text/plain` as raw MIME bytes, without native-format decoding. A literal MIME, `PNG` or custom block is served at its `GlobalSize`, which may include allocation slack after the data. |
| Linux (X11) | `ConvertSelection` to the existing, case-sensitive MIME atom; an unknown name is not interned | format-8 bytes of the requested type only, directly or via `INCR`, under the same size and deadline checks as text |

## Platform matrix

| Capability | macOS | Windows | Linux |
| --- | --- | --- | --- |
| Window backend | winit + AppKit hooks | winit + Win32 hooks | winit + X11 or Wayland |
| Local PTY | portable-pty Unix PTY | ConPTY | portable-pty Unix PTY |
| Default glyph rasterizer | FreeType | DirectWrite, with FreeType fallback | FreeType |
| Font discovery | CoreText | DirectWrite/GDI | packaged font directory + Fontconfig |
| Tab OS handoff | NSPasteboard publication, no `NSDraggingSession` | OLE/COM drag/drop | in-process only |
| Native menu | NSMenu | `muda` | unavailable; in-app actions remain |
| Backdrop | AppKit blur/config | DWM Mica/Acrylic/Tabbed | opaque |
| Integrated titlebar | default; transparent titlebar, AppKit traffic lights | always; undecorated, SonicTerm caption buttons, right list on the band's left | none; native titlebar |
| Software present | wgpu adapter path | CPU BGRA + GDI | wgpu Vulkan/lavapipe or selected platform adapter |
| Package format | `.app` in per-architecture `.dmg` | x64 WiX `.msi` | x86_64 `.deb` and `.tar.gz` |
| Signing | ad-hoc bundle signature | unsigned | unsigned |
| Default-handler command | `NSWorkspace` setters for claimed types and schemes | opens Settings › Default apps | `xdg-mime` for shell-script MIME types |
| Accessibility | accesskit over NSAccessibility (VoiceOver) | accesskit over UI Automation (Narrator, NVDA) | accesskit over AT-SPI (Orca); dormant without an accessibility bus |

## Code map

| Boundary | Primary paths |
| --- | --- |
| Shared platform shell | `crates/sonicterm-app/src/shell.rs` |
| Path and URL detection, shared by every OS | `crates/sonicterm-cfg/src/url_scan.rs`, `crates/sonicterm-app/src/app/path_target.rs` |
| Safe native target open | `crates/sonicterm-app/src/app/path_target.rs`, `crates/sonicterm-app/src/app/path_target/{unix,macos,linux,windows}.rs`, `crates/sonicterm-cfg/src/url_open/{macos,linux,windows}.rs` |
| macOS entry/menu/open documents and links/tab handoff | `crates/sonicterm-mac/src/{main,menubar,open_documents,open_urls,executable_classify,os_drag_mac,tab_drag_os}.rs` |
| Terminal link grammar | `crates/sonicterm-cfg/src/launch_url.rs` |
| macOS display link | `crates/sonicterm-app/src/app/display_link.rs` |
| Integrated titlebar | `crates/sonicterm-app/src/app/window_setup/{titlebar,titlebar_macos}.rs`, `crates/sonicterm-app/src/app/titlebar_band.rs`, `crates/sonicterm-ui/src/window_band.rs`, `crates/sonicterm-gpu/src/caption_buttons.rs` |
| Windows entry/CLI/menu/backdrop/tab drag | `crates/sonicterm-windows/src/{main,cli,startup,menubar,backdrop,os_drag_win,tab_drag_os}.rs` |
| Windows software present | `crates/sonicterm-gpu/src/{software_frame,software_windows}.rs`, `crates/sonicterm-windows/src/software_presenter.rs` |
| Linux entry and identity | `crates/sonicterm-linux/src/main.rs`, `crates/sonicterm-linux/resources/` |
| Launcher grammar and launch queue | `crates/sonicterm-app/src/{launch_cli,launch_queue}.rs`, `crates/sonicterm-app/src/app/{pane_launch,pane_exit}.rs` |
| Direct command spawn and program resolution | `crates/sonicterm-io/src/{pty,command_resolve}.rs` |
| Asset lookup | `crates/sonicterm-cfg/src/assets.rs` |
| Agent control server | `crates/sonicterm-mcp-server/src/{endpoint_unix,endpoint_windows,server,jsonrpc,read,tools_read}.rs`, `crates/sonicterm-app/src/app/mcp/lifecycle.rs` |
