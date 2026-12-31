# sonicterm-app

## Purpose
Cross-platform application glue and the single authority for live application
state. This crate owns the winit `ApplicationHandler`, window lifecycle, keymap dispatch,
PTY thread wiring, redraw scheduling, explicit config reload, overlays, tab
drag/tear-out, and the platform shell abstractions.

## Key files
- `src/app/mod.rs` - `App` and the window-registration
  chokepoint. `App`'s state is split across six owners, visible only inside `app`:
  `WindowRegistry` (`registry`, `window_registry_state.rs`; its `WindowMap` has no public insert or
  remove, so windows come and go only through the checked `insert_window`/`remove_window`; each
  window's `panes` is a `PaneMap`, `window_registry_panes.rs`, whose panes join only through
  `attach`/`attach_new` and leave only as a `DetachedPane` that `retire_pane` or `attach` must
  consume), `RuntimeServices` (`services`,
  `runtime_services.rs`), `InteractionState` (`interaction`, `interaction.rs`),
  `DiagnosticsState` (`diagnostics`, `diagnostics.rs`), `FontState` (`fonts`, `font_state.rs`: font
  sizes, families, catalog) and `ReportWindows` (`reports`, `report_windows.rs`: Memory Usage,
  About). `user_event.rs` owns typed events and `application_handler.rs` forwards callbacks.
  Window, pane, session, and input orchestration live in
  `window_state.rs`, `window_registry.rs`, `pane_state.rs`, `session.rs`, and
  `input_dispatch.rs`.
- `src/app/window_event.rs` - `WindowEvent` dispatch, main redraw, shared pointer/wheel helpers.
- `src/app/window_keyboard.rs` - source-window keyboard, IME, focus, search, READONLY routing.
- `src/app/field_input.rs`, `field_pointer.rs` - source-field clipboard/selection commands and press-owned query dragging; field IME uses presented renderer caret geometry.
- `src/app/window_pointer.rs` - main-window cursor, wheel and left-button handlers.
- `src/app/splitter_input.rs` - main and child pane-divider hit-tests, hover and drag.
- `src/app/mouse_report.rs` - the five DECSET mouse encodings, the pane-local 1016 pixel, and the
  rule that drops an identical 1016 motion; every pointer, wheel and secondary report encodes here.
- `src/app/pointer_cursor.rs` - the one native cursor writer: each window's owners (palette,
  splitter, scrollbar, tab, band edge, link, selection) else the hovered pane's OSC 22 shape,
  decided once per `about_to_wait` for the window under the pointer only and written only on
  change; only an enter or an in-client move claims the pointer (a captured out-of-client move
  does not); a closed palette, a leave, an ended scrollbar drag, a resize, a scale or focus
  change reclassifies the hidden splitter, scrollbar and band-edge owners from the current
  pointer and geometry first.
- `src/app/keymap_dispatch.rs` - action execution and READONLY whitelist.
- `src/app/event_loop.rs` - window creation and window-ready hooks; `event_loop_wait.rs` owns
  due-work deadlines and wait servicing.
- `src/app/spawn_pane.rs` - pane launch, the VT batch and redraw coalescing. `spawn_pane_worker.rs` owns the
  VT worker: one locked owner whose turns run on its thread, or on the PTY reader for a short chunk. Take a
  chunk from the queue only while holding it, or output is parsed out of order.
- `src/app/history_backlog.rs` - when the VT worker packs history rows a flood left unpacked.
- `src/app/echo_watch.rs` - the per-pane S2 echo watch the perf harness arms and takes.
- `src/app/reaper_driver.rs` - one App-owned native PTY teardown driver and retained transport custody.
- `src/app/path_target.rs` - contextual target resolution, openability probes, and direct-open workers.
  `path_target/unix.rs` is the command runner the macOS and Linux openers share;
  `path_target/macos.rs`, `path_target/linux.rs` and `path_target/windows.rs` hold each
  platform's probes and direct-open.
- `src/app/tab_transfer.rs` - `App::transfer_tab`, which moves a tab between windows and rolls back on failure.
- `src/app/tab_state.rs` - `TabState`, main-tab navigation, and production `App` tab-state attach/detach helpers for main and child windows.
- `src/app/tab_widths.rs` - the hold rule for measured tab widths: the window pointer it reads, the frame outcome that keeps or restores them, and the redraw that applies held widths after a release.
- `src/app/tab_gesture.rs` - tab-bar press, motion and release routing (`WindowState::route_tab_*`) and the `App::apply_tab_*` steps both pointer handlers share. A press on a close icon only sets `pressed_close` (a `TabId`); the release closes that tab through `request_tab_close`.
- `src/app/tear_out.rs` - native tear-out drag and child-window lifecycle; drop targets and OS
  drag handoff live in `tear_out/drag_target.rs` and `tear_out/os_handoff.rs`.
- `src/app/shared_gpu.rs` - the committed GPU context every later renderer shares, and the GPU device-state waker.
- `src/app/gpu_recovery.rs`, `gpu_recovery_worker.rs` - event-loop recovery ownership and one persistent nonblocking request worker.
- `src/app/child_window.rs` - child-window event routing, redraw gating, and resizing.
- `src/app/child_window_redraw.rs` - child frame collection, render, IME anchor and tab-bar snapshot.
- `src/app/child_window_pointer.rs` - child pointer chrome, hover, selection, left-button and wheel routing.
- `src/app/child_tabs.rs` - child tab and pane operations and child PTY/VT wiring.
- `src/app/config_apply.rs` - explicit reload of `~/.sonicterm/sonicterm.toml`.
- `src/app/load_problems.rs` - the notification for config, theme and keymap files that did not load.
- `src/app/system_appearance.rs`, `system_appearance_linux.rs` - the theme of a light and dark `theme` pair:
  winit's `ThemeChanged` on macOS and Windows, the settings portal on Linux.
- `src/app/tab_icon_reload.rs` - publishes icon overrides and refreshes generated terminal-tab labels without changing raw/report titles or activation.
- `src/app/live_font.rs` - live font size and family changes in every window and the
  `LiveFontRequest` each renderer receives.
- `src/app/prestart.rs` - the first pane, whose program `do_resumed` starts at the configured grid before it
  builds the window, on macOS and Windows and only when the window will open at that grid. `RuntimeServices::prestarted` holds it, its output unread, until the first main-window tab
  that asks for the same launch adopts and sizes it, which starts its workers; `seed_initial_tabs` retires it
  otherwise. A queued script draft and runtime smoke start none.
- `src/app/window_setup/opening.rs` - a new window's opening size: every creation path calls
  `fit_opening_window` after its renderer exists and before a shell of its own starts.
- `src/app/window_setup/titlebar.rs`, `titlebar_macos.rs`, `titlebar_windows.rs` (the snap layouts
  subclass, its decisions in `snap_route.rs`), `src/app/titlebar_band.rs` - the integrated
  titlebar: creation attributes per `[window] titlebar`, the band read back from AppKit after each
  event and until the window settles (`BandCheck`; a bare wake asks AppKit nothing)
  (traffic-light centre, zoom-button edge, none in full screen), and band presses (window drag, the
  system titlebar double-click, Windows caption buttons and edge resize). A consumed band press owns
  its release (`band_press_consumed`); Close replays `CloseRequested`.
- `src/app/memory_report.rs`, `memory_report_window.rs` - the Memory Usage report: its text model, the
  report-window action gate and keys, the PTY-less report window, and its off-thread OS sample.
  `WindowRole::MemoryReport` never counts as a terminal window, drop target or broadcast receiver.
- `src/app/about.rs`, `about_window.rs` - the About window: its pure content model (rows laid out
  for the pane's width, copy text, accessible rows) and the window that opens, fills, copies and
  closes it. A Copy click is hit-tested on the drawn row through the current view. `WindowRole::About`
  shares the report window builder, pane, gate and exclusions (`WindowRole::is_report`) and has its
  own accessibility tree (`build_about_tree`). `build.rs` stamps `SONICTERM_BUILD_COMMIT` and
  `SONICTERM_BUILD_DATE` from Git, watching the paths `src/build_watch.rs` lists.
- `src/app/redraw.rs` - owner-local causes, pre-lock output snapshots, outcome settlement,
  structural/device suppression, and typed due-owner service.
- `src/app/visible_frame.rs` - validated visible display leases, projected settlement and owner retries.
- `src/app/frame_projection.rs` - draw-time media, scrollbar geometry and the shared snapshot lend.
- `src/app/viewport_anchor.rs` - scrolled-back viewport anchor rebased across history eviction.
- `src/app/selection_gesture.rs` - local selection gestures bound to their press pane and anchor, click counting, and
  the pointer-gesture types. Shift extends the selection from its own anchor, Alt selects a block.
- `src/app/selection_drag.rs` - the drag both window roles share, and its scroll past the pane's edge. The step is a
  deadline inside the gesture's anchor, so whatever drops the gesture drops the wake; never keep it elsewhere.
- `src/app/selection_clipboard.rs` - `copy_on_select` and the Linux middle-button paste of the primary selection.
  The release only tries the parser; a busy one is tried again at `DueCause::SelectionCopy`, for the same pane and epoch.
- `src/app/close_confirm.rs` - the `confirm_close` question before the user's own closes and Quit. New ways for the
  user to close something call `ask_before_close`; an exited pane and an agent's `close_pane` never do.
  Only evidence of an idle interactive shell suppresses it (`PaneState::interactive_shell`, `interactive_shell.rs`).
- `src/shell.rs` - shared shell runner with thin macOS, Windows, and Linux builders.
- `src/launch_cli.rs` - the frozen launcher grammar (`-e`/`--command`/`--`, `-T`, `--dir=`,
  `--hold`, `--open-script`) shared by the Linux, macOS and
  Windows binaries; usage errors exit 2.
- `src/launch_queue.rs` - the one queue platform boundaries use for terminal launches and
  script drafts; requests wait until a main window exists.
- `src/default_handlers.rs`, `src/app/default_handlers.rs` - the "set as default" palette
  command: the backend trait, plan, outcomes and report, and the confirmation page, run and
  120 s deadline. Only Apply on that page calls a backend; startup and reload never do.
- `src/app/pane_launch.rs`, `pane_exit.rs` - per-pane launch (shell, script draft or direct
  command, cwd, hold, title) and the exit policy with its local status line.
- `src/app/mcp.rs`, `src/app/mcp/` - the App's side of the MCP control server: starting and
  stopping it, draining its inbox, checking scopes against live panes, and typing, pointer input,
  resizes, pane creation and captures. The server itself is `sonicterm-mcp-server`, which cannot
  depend on this crate; a type both sides use belongs there.

## Local gate
```bash
cargo build -p sonicterm-app
```

## Guardrails
- A new `__test_*` hook or `test_*` App field that only tests read carries
  `#[cfg(any(test, feature = "test-support"))]`. `sonicterm-mac` and `sonicterm-windows` enable the
  feature in their dev-dependencies, so their tests and examples may call gated hooks. One this
  crate's examples (the perf harness builds against older bases), another crate's production
  code, or this crate's production code calls stays ungated and is listed in
  `UNGATED_HOOKS`/`UNGATED_FIELDS` (`src/app/mod_test_support_tests.rs`). Check `cargo clippy -p sonicterm-app --lib` too: only
  that build has the feature off.
- All pane destruction uses `retire_pane`; transfers preserve the PTY and its
  `ReapSlot`. Reserved native waits run only through the one `ReaperDriver`.
  Admission refusal retries once, then logs/counts synchronous fallback.
- Retired native custody owns one process-root `PtyTransport` and `ReaperWork`
  item until actual settlement or process-exit sink retention, independent of
  the former window/pane lifetime. `QueueFull` may last until process exit.
- `finish_session` retires every window's panes, including hidden main, before
  shutdown control. The shared shell calls it on both run outcomes. Preserve the
  original result; only actual teardown settlement permits a clean-session marker.
- Native main and child `RedrawRequested` events use `admit_installed_redraw` then
  `draw_projected`. Never acquire or probe a parser anywhere in that dispatch. Test builds
  enforce this even with counters off. `HeldFrameSource` is a test comparator only.
- The VT worker publishes immutable text, terminal facts, viewport and prepared overlays.
  It releases parser sections fairly. Stage selection, search, copy, focus, geometry and
  status-policy changes outside redraw. Local producers use nonblocking service turns.
- Validate unique live leaves, active/zoom agreement and every visible installed key before
  assembly. Missing text waits for publication. Invalid topology parks the whole window with
  a bounded warning. Never substitute a partial layout or inspect hidden stores.
- At draw time, take each visible image list and revision once with `try_snapshot`. A busy
  store alone arms the contention floor. A newer incompatible image batch waits for matching
  text across Sync, screen and size transitions. Never put media in the text publication.
- `render_snapshot_releasing` lends the frame once and releases media before presentation.
  Settle typed outcomes once. Validate presented receipts against the exact publication and
  damage ticket. Producers clear only acknowledged rows up to their dirty ceilings. Post
  local `LocalViewReleased` tickets via the event-loop proxy after the draw; never drain inline.
- Keep PTY redraw coalescing burst-aware; never redraw per byte. OSC 52 and OSC 1337
  `Copy=:` writes (`osc52_stream.rs`) reserve every buffer from `ClipboardStaging` before
  allocating it and take a program slot before posting. On Linux and Windows they reach the
  native clipboard only on the one clipboard worker (`clipboard_worker.rs`), which runs program
  writes and user copies strictly in the event loop's posting order (at most 4 user copies wait).
  Each job carries its `WriteBinding` (`osc52_read_ticket.rs`: the policy generation its OSC 52
  stream or OSC 5522 transaction opened under, passed to `admit_write`; for an approved write also
  the pane, PTY incarnation, owner and command epochs, and `WriteApproval`: the READONLY epoch at
  Apply and the ticket's 120 s lifetime end), checked at the commit point: on Windows inside one `OpenClipboard` acquisition, after the
  snapshot or comparison and before `EmptyClipboard` (`WindowsOffer::write_text`/`reassert_text`
  over the `Win32Clipboard` seam), elsewhere immediately before the native call. A stale binding
  drops the write with no status, and an OSC 5522 status goes out only while the PTY and command
  that asked still own the pane (`write_status_owed`). The lease moves into the job and is
  released or transferred when the native call returns; on Linux each arboard selection keeps its own retained share
  (`osc52_stream_retained.rs`). The event loop writes a user copy itself only when nothing is in
  flight and it is at most 512 KiB. macOS has no worker and refuses program writes over 512 KiB.
  Clipboard reads and `osc52 = "ask"` writes need a consent ticket (`osc52_read_ticket.rs`), taken
  in the VT worker before any event is posted: one read and one asked write per pane, 8 per
  process, else empty ST replies at once (a write is refused busy); `deny` is silent. An asked
  write's ticket holds its job and lease; Apply hands it to the worker's ordering domain, and the
  event loop refuses any unapproved write under `ask`. A
  ticket binds the pane, PTY incarnation, owner and command epochs and the policy generation, and
  `osc52_read_pipeline.rs` revalidates it before the native read and before every delivery
  attempt. OSC 5522 writes (`kitty_clipboard_tx.rs`) keep one open transaction per pane in the VT
  worker, reserved from the same `ClipboardStaging` before every buffer grows; a commit resolves
  aliases over every staged type and plans a native offer (`kitty_clipboard_offer.rs`): names the
  platform cannot hold are omitted (all omitted is `ENOSYS`), text alone routes like an OSC 52
  write, and text beside other types reserves its native copies (`native_copy_bytes`), then stages
  every buffer before one publish: `clearContents`/`writeObjects` on the event loop on macOS
  (`kitty_clipboard_offer_macos.rs`), one `OpenClipboard` session on the clipboard worker on
  Windows (`kitty_clipboard_offer_windows.rs` over the `Win32Clipboard` seam,
  `kitty_clipboard_offer_win32.rs`), which empties the clipboard again when any
  `SetClipboardData` fails. X11 publishes program MIME and raw text through its selection-owner
  thread (`kitty_clipboard_offer_x11_native.rs`): reserve tables first, check the binding once before
  the first `SetSelectionOwner`, and confirm each selection with `GetSelectionOwner`. A later refusal
  reports failure but keeps the window serving confirmed selections. Arboard shares stay charged until arboard replaces its buffers. Keep the lease through admitted INCRs
  after `SelectionClear`. User copies remain on arboard. `DONE` only when all published, `EIO` otherwise; the job's
  `KittyReply` is answered on the source PTY when it settles. The worker's `select!` also wakes on
  the staging's policy wakeup and the write's 30 s idle / 10 min absolute deadline. A `wdata` or
  `walias` packet (`KittyClipboardTx::step`) checks both deadlines before it refreshes
  `last_packet`, `begin` and `step` check and stamp with one admission clock
  (`now.max(Instant::now())`), and an overflow or invalid-value packet on an expired write answers
  `EBUSY` (`error_status`), and a commit rechecks the absolute deadline after planning, adding the time it
  took, and stamps an asked write's consent ticket with that admission clock. Each ready
  chunk first settles the intake (`PaneVtHandles::take_ready_output`): an OSC 52 stream or OSC 5522
  write past its deadline, or whose recorded policy generation moved, ends before the chunk is
  parsed, so a queued terminator or commit never lands on it. The terminator or commit then reads
  the clock itself (`now.max(Instant::now())`) and the OSC 5522 commit rechecks the generation, so
  one section timestamp never carries a write past its deadline. `publish_clipboard_policies`
  bumps the generation before `wake_policy_workers`, whose wake carries the generation it
  announces. An `ask` ticket is approved only by Apply on its own palette confirm session
  (`osc52_read_consent.rs`), opened in the source window while it is frontmost and the palette is
  closed, never raising, focusing, reusing or replacing a palette; the title names the tab and
  pane by position only. Apply also requires the palette still hosted by that window; Deny,
  Escape, an outside click or expiry answer empty, and a lost page cancels silently, except that an
  OSC 5522 write answers `EPERM` while its PTY and command are unchanged; a stopped clipboard
  worker answers its unreported 5522 writes `EIO`. OSC 5522 reads (`kitty_clipboard_read.rs`)
  take the same read ticket (`admit_kitty_read`), reserve 21 MiB from the reply budget and build
  one OK/DATA/DONE reply on the reader thread, bounded before anything grows; each type is read
  with the cap `type_allowance` leaves (twice the frame so far, the raw bytes and their packets
  must fit the reservation, at most 8 MiB), and conversions build into buffers reserved first. Non-text types go through `ClipboardTextSource::read_type_bounded` (8 MiB each, one alive
  at a time). Session grants
  (`osc52_read_grants.rs`) are created only by the consent page's Always/Ban rows for a ticket
  whose program sent a nonempty `name` and `pw`, keyed by pane, PTY incarnation, owner and RIS
  epochs, operation, location and `pw`; the pump purges stale ones and a policy change clears all.
  DECSET 5522 paste events (`misc_clipboard.rs`) choose recipients before any clipboard read: a
  pane with the mode (`PaneState::paste_events_mode`, lock-free), not READONLY and not under
  `osc52_read = "deny"` gets OK/listing/DONE with a one-time `pw` through `try_send_reply`; its
  recipients and their `PasteBinding` are fixed at the gesture, and the offer's version and listing
  are read on a disposable capture thread (`osc52_read_paste.rs`, one at a time within the reader's
  deadline, at most 4 waiting, else unlisted with no grant), never the event loop; each event goes
  only to a recipient whose identity is unchanged when the capture settles. The gesture binds the
  pasted offer (`OfferBinding`): `ClipboardTextSource::gesture_offer` reads macOS `changeCount` or
  Windows `GetClipboardSequenceNumber` on the event loop; X11 (`RoundTrip`) cannot observe the
  offer at the gesture, so an X11 paste event is `Unbound` and carries no grant. Each gesture takes a
  paste generation per recipient (`PasteCapture::newest`), so a newer paste supersedes a capture in
  progress, and each capture stamps `completed_at`, so a late result is unlisted with no grant. Its
  `PasteGrant` exists only after that admission, binds the recipient identity, the 5522 word and
  the offer version (`ClipboardTextSource::offer_version`), and one named read consumes it into a
  `PasteApproval` its `ReadBinding` carries to delivery: revalidation checks the recipient and the
  grant's `expires_at` (its 60 s end); the reader thread reads through `GrantBoundSource`, which
  checks `expires_at` against the clock before each source operation (`read_plain_bytes`
  included; a Windows read retrying `OpenClipboard` finishes that operation), and again after
  its offer-version read; `deliver_read_reply` revalidates at `now.max(Instant::now())`, retries
  included, and gives a paste-approved reply the grant's end as `SensitiveReply::valid_until`,
  which `try_admit_sensitive` checks under the admission lock immediately before queuing; an
  `Expired` refusal is handled as `PasteRevoked` (`answer_revoked`). A reply refused as `PasteRevoked` returns its ticket from its typed `ReadCustody` to
  `waiting`; a changed offer drops the data the same way. A reply with no ticket is a deadline
  status with no data (`requeue_revoked` hands it back), sent without the grant: an abandoned
  reader still gets its deadline answer once. Only replies carrying data hold a ticket.
  A reply dropped after its delivery retries leaves an OSC 5522 read one `EBUSY` packet. Native reads run one at a time on a disposable reader thread that keeps the ticket and
  its reply-budget lease until the native call returns; a result completed at or past its deadline
  (`ReaderDone::completed_at`) is answered as an overdue read. The X11 protocol runs over the
  `SelectionPort` seam (`osc52_read_x11.rs`), and the Windows text read over `Win32Clipboard`
  (`GlobalSize` before `lock_text`). Every tab position change (a reorder, or a tab closed,
  detached or inserted before it) bumps the owner epoch of every pane whose tab position changed
  (`WindowState::revoke_tab_positions`). Replies go only to the source PTY through
  `PtyHandle::try_send_reply`, never the reply spool, a broadcast receiver or a log.
- Main and child keyboard, IME, focus and modifier events share source-WindowId
  ownership. Search input has priority over READONLY; quick-select retains its
  hint keys. In READONLY, only the explicit safe action whitelist may execute.
- Select the native drop owner before every main, warm, tear-out or new window
  is created. Failed registration must precede PTY startup or pane transfer. Only the first
  pane (`prestart.rs`) starts before a window exists.
- Every window after the first uses `App::shared_gpu_context`, including warm-pool
  and tear-out windows. Recovery owns the committed context; a discarded partial
  rebind must never become the context for another window.
- Recovery prepares and commits all live/warm renderers in one callback, retires
  failed candidates before dispatch resumes, and never joins its request worker.
- Do not add unconditional heartbeat redraws at the tail of event handling.
- The retention pass also gives back the retained frame texture of a visible background window that
  has presented nothing and changed focus not at all for `IDLE_FRAME_TRIM_AFTER` (60 s)
  (`trim_idle_background_frames`, rule `idle_frame_trim_due`): not frontmost, not warm, and quiescent
  by `image_atlas_release_collectable`. Every native focus edge stamps `redraw.focus_changed_at` on
  the dispatch clock.
- The retention pass trims each window natively covered for 30 s through `trim_window_if_eligible`,
  before charging and the snapshot and outside every logging gate. `App::__trim_covered_now` (feature
  `perf-hook-trim`, doc-hidden) runs the same body without the age rule; it runs no retention pass,
  reclaim or charge. `occluded_since` is stamped only by native occlusion, on the dispatch clock.
- The echo watch exists only while the frame-counter gate is on (`PaneFrameCounters.echo`).
  Lock order is parser, then watch slot; `arm_echo_watch` and `take_echo_watch` take only the
  slot. It records the appearance, publication and token decision; it never changes the token
  decision or the send, and it reads the flush path's clock only on the armed, eligible path.
- Synchronized output (DEC 2026): a pane runs exactly one VT worker, which publishes
  `sync_word` (resets, epoch, set bit) and the epoch-tagged `sync_deadline_word` under
  the parser lock; lock-free readers use `read_published_sync` and treat an untagged
  deadline as not yet published. The worker holds output events while an update is open,
  flushes once after the batch that resets it is published, and releases at 150 ms
  (`sync_timeouts`). Windows hold by `DeferRule::Sync` for at most 150 ms per stretch;
  only first frame, Visibility, DeviceRecovered, `resize_pending` and
  `surface_recovery_pending` force a frame. Both roles recheck frozen Sync against the
  published epoch before drawing. A held frame is unsettled and its display link paused.
- Every text write into a pane's parser publishes through `publish_grid_change` (generation, then
  the pane's `PaneSignal`): the VT worker after each complete batch, the app after a held pane's
  exit status line. A pane still being built (launch failure) writes before anyone can read it.
  `retire_pane` closes the signal first; transfers never do. MCP waits register on `McpShared`, which
  wakes them on stop, `control`/`read` changes and every connection close (`close_connection`).
- Pane output generations publish after complete batches. A native receipt credits only
  complete coverage of its installed generation, never uninstalled or hidden output.
  `last_render` is the attempt clock. On hardware, streaming is paced from `stream_clock`,
  which a settled input attempt that presented nothing does not advance. Timeout, contention,
  software and every other outcome stay paced by attempts. On macOS hardware, streaming admission
  is per display-link tick, with a two-period fallback, except at once when nothing waits for a tick
  and a period passed since the pacing clock; the pacing mode is fixed per deferral; the
  link runs only while a `Link` admission is pending; ticks carry a generation, and a frame may
  still wait in `nextDrawable`. After a wait of half a period or longer the next tick draws nothing, at most
  once a second, so the drawables drain. A local matcher edit on macOS hardware may bypass streaming once
  for the active search owner. A verified foreground terminal edit in an installed live
  publication can also lead streaming. With a display link it leads only an idle one, at most once
  per monitor period. Without one (`timer_paced`: software everywhere, hardware on Windows, Linux and
  older macOS) it takes the next streaming slot early, at most once per period: once presented, it is
  paced from that slot (`borrowed_slot`), so it adds no frame. None bypasses Sync or retries.
  `request_redraw(&self)` stays native-only.
  Structural parking excludes every frame deadline; Output maintains commands but cannot
  unpark. Device-stop reporting runs before this suppression. Native evidence is separate
  from the fake-clock and source-contract tests.
- A scrolled-back viewport is anchored to history identity. Writers repin through
  the pane's anchor setter with a baseline read under the lock that chose the row;
  the producer reconciles the anchor before freezing the viewport. Both render roles read
  that projection. A pending thumb requires the owning window's approval before installation.
- A local selection drag belongs to its press pane: motion maps through that pane's
  rendered column edges and clamps to its addressable cells, a contended press or one
  on a cell the held grid lacks starts no gesture, and ownership is checked before any
  layout lookup, so a removed pane or tab, any tab switch, a screen change, an evicted
  anchor, or any real resize of the press pane's grid (`Grid::size_generation`) cancels
  the drag instead of retargeting it.
- Prompt click-to-move (`prompt_click.rs`) latches the press identity and the semantic anchor,
  never intercepts a terminal-owned release, writes only to the source pane, and never runs under
  READONLY, overlays or a contended parser.
- Per-pane budgets do not impose a process quota; process and window owners
  are tracking-only. Inline media has a 256 MiB process target plus a possible
  4 MiB newest-image residual per live pane. Decode-time trimming and the
  idle-pane walk enforce distinct parts of that policy; tests must identify
  the mechanism they exercise, not just assert an aggregate bound.
- Reclamation that destroys something the user can see logs on
  `memory::reclaimed`, which is admitted at every level including the
  default. Diagnostics belong on `memory`, which is off unless someone is
  investigating.
- Both roles measure tab widths in the shared adapter right before
  `render_snapshot_releasing`; pointer, drag, tear-out and snapshot paths read stored
  widths. A title, badge, privilege or program-status marker change is held while any window's
  `holds_tab_bar` is true (a pressed or dragged tab, or a held close icon), or while that window's own pointer rests on the bar; the dispatcher
  records the pointer (`record_window_pointer`) on every move and leave before any
  overlay or handler. A redraw whose frame does not present restores the widths and
  limits still on screen (`settle_tab_widths`). Startup (`session.rs`) and live reload
  (`config_apply.rs`) set `tab_min_width` and `tab_max_width` as the process-wide
  limits; each measurement pass records them on the bar, and layout reads the bar's.
  Config apply hands both limits to their setters on every reload, which ignore invalid
  values. A test that reloads them runs inside `with_scoped_tab_width_limits`, which
  keeps them on its thread. Both pointer handlers route tab-bar presses, moves and releases
  through `WindowState::route_tab_press`, `route_tab_motion` and `route_tab_release`, and
  `App::apply_tab_*` carries the result out; the handlers supply only the bar layout and,
  for a tear-out, the event loop.
- Window-ready hooks fire once, immediately after winit creates the window.
- Agent targeting (`pane_target.rs`) never falls back to the active or frontmost pane: a
  missing pane id fails and changes nothing. `create_pane_at` keeps the user's focus (a new
  tab goes in through `Tabs::insert_inactive`), sizes a pane in a hidden tab from that tab's
  own layout (`compute_tab_pane_rects`), and marks the pane `agent_owned`. `write_agent_input`
  refuses a pane whose window is in READONLY, frontmost or not.
- A command launch runs through `PtyHandle::spawn_command` only: a failure writes its
  sanitized reason into the pane's own grid and notifies, and never starts a shell. Launch
  logs carry the kind, program file name, argument count and byte lengths, cwd source and
  hold, never an argument value, a path or a title. Only `Code(0)` without hold closes a
  pane; a held pane gets one local status line, written once (`exit_reported`).
- `UserEvent::PaneProcessExited` keeps `was_clean` beside the typed `status`, because the
  perf harness also builds against trees whose event has only that field.
- Every terminal window enforces the shared 30-column by 10-row native inner-size
  floor from live renderer geometry and refreshes it after metric/DPI changes.
- Local-target hover never performs filesystem I/O on the event-loop thread.
  Clickability requires a current epoch-keyed typed navigation-or-reveal result.
  All platforms navigate directories and select files in their containing folder;
  local OSC 8 destinations must use the same probes, never the URI opener.
  Unverified bare names neither preview nor trigger failure notifications or clipboard writes.
  Explicit filepath failures show the path and reason on modifier-click without copying;
  a second modifier-click on the same failed path while its error is visible copies and
  reports the actual clipboard result. Only current validated targets dispatch native actions.
  File type, executable mode, and content never prevent reveal-only selection. macOS package
  directories are selected rather than launched. Hover never copies; native failures return
  only to the originating window/pane. Native dispatch revalidates identity and kind,
  retaining locality and special-file protections. macOS and Linux follow symlinks.
  Windows resolves each drive letter once with `QueryDosDeviceW`, walks only an exact
  `\Device\HarddiskVolume<N>` whose root reports a local disk, opens each later part by one
  name below its held parent (`OBJ_DONT_REPARSE`, no delete sharing; `FILE_READ_DATA`, or
  `FILE_EXECUTE` only when reading is denied, never write or delete access), and holds every
  part until the check or the shell call ends. It follows a symlink or junction only between
  local fixed disks and never opens a remote volume; it refuses mapped-network, `subst`,
  optical, RAM-disk, dynamic-disk, shadow-copy, unmapped-letter, volume-GUID, UNC and device
  targets before opening anything they name,
  and other reparse points and paths needing more than 31 link hops. It hands the shell the
  walked link-free path; the shell then opens that path itself, the final part can still
  change in place, and a process in the user's own logon session is out of scope.
- Contextual terminal candidates, including names containing ordinary spaces,
  resolve only against the exact pane's trustworthy local OSC 7 CWD, after OSC 8,
  URI, and explicit-path precedence; never fall back to process CWD, another pane,
  or HOME. Candidate enumeration and background probes stay explicitly bounded.
- Path detection is one component for every operating system, because a Windows
  pane can show POSIX paths, for example from a WSL shell. Grammar code in
  `path_target.rs` branches on a `PathStyle` value, never on `cfg`; the native
  probes, reveal and open live in `path_target/{unix,macos,linux,windows}.rs`.
  Every place the app chooses a grammar uses `PathStyle::native()`, so a Windows
  build scans a WSL pane with the Windows grammar.
- Wrapped plain-text local targets join recorded automatic wraps and, on the alternate
  screen, inferred pane-edge continuations, at most 32 visible rows
  (`MAX_WRAPPED_PATH_ROWS` = `MAX_HOVERED_URL_SPANS`) and 16 KiB of logical-line text
  (`MAX_LOGICAL_LINE_BYTES`), so a 1024-character target fits at ordinary widths. The
  hard-wrap bracketed URL body stays at 4 KiB (`MAX_LOGICAL_PATH_BYTES`), as does the
  scanner's per-target cap.
  Authorization binds every row hash/wrap bit, ordered absolute spans, pointed cell,
  viewport, screen epoch, eviction generation, and pane CWD; hard lines on the primary
  screen, incomplete chains, unsafe cells, or any identity change fail closed.
- Path candidates longer than `clickable_path_max_chars` Unicode scalars (default 1024,
  clamped to 1..=1024) are dropped. `probe_candidates` orders the rest shortest first by
  scalar count of the displayed candidate, ties to the earlier start; a tier whose
  candidates are all missing is skipped, and in the first tier with any present candidate
  a blocked one refuses (`path-error-blocked`) while otherwise the earliest actionable one
  wins. No candidate depends on a longer literal being absent. Only the selected path is
  highlighted. Auto-detected text whose candidates all name no file leaves a modifier-click
  as an ordinary terminal click (debug log only); OSC 8 and file-URI destinations still
  report missing. The open worker repeats the selection over every candidate at or before
  the selected tier (`open_request_still_selected`) and opens only on the same path and
  decision; `key_preserves_selection` drops authorization when a new candidate appears at
  or before that tier. Reloading a changed cap revokes path results.
- Hover detection is memoized per window (`path_target/hover_cache.rs`). Reuse requires the same
  nonzero grid identity, pane, pointed cell, viewport, `rows_below`, eviction, screen epoch, size
  generation, alternate screen, CWD revision, `clickable_*` settings and every read row's stamp.
  If the scan queried an OSC 8 ID, check that it still resolves or still fails: a reset can clear
  the registry without touching scrollback. Plain text skips the registry. Content stamps are only
  a fast path for the cached `CellTargetSnapshot`; probe
  identity is unchanged, the cache gates the scan and never `apply_target_hover`, and a click
  always computes its own fresh target. Clear it wherever `invalidate_path_hover` runs.
- On the alternate screen a multiplexer places each pane row with a cursor move. The
  plain-target scan reads only the pointed pane's columns of each row, so a pane border
  ends every name as the grid's edge does. A recorded wrap happens only at the grid's
  edge and joins only one pane's text: the pane reaching the right edge to the pane
  starting at the left edge, when either row is unsplit (`wrap_joins_one_pane`). Because
  a pane-edge wrap leaves no recorded bit, `inferred_continuation_below`/`_above` also
  join a segment whose last column holds text to the next visible row's segment with the
  same pane edges when it starts with text, unless a recorded wrap between those rows
  joins different panes. One loop grows both ends (`ChainStep`, `admit_chain_step`), so a
  row reached by inference is still checked for its own recorded wrap and an incomplete
  chain fails closed; chains stop at 32 rows and the view edges. Detection reads rows only
  through `FrameRows` (`path_target/frame_rows.rs`), which never serves a row outside the
  displayed frame; a scrolled-back view's bottom-row segment that reaches the grid's edge is
  `Incomplete`, never decided by reading the row below. These joins carry URIs as
  well as paths, because tmux separates rows with CR LF when it redraws; unrelated rows
  that exactly fill a pane edge can join into a longer URI, and the modifier-hover
  preview shows the full destination before activation. `spans_reach_cut_pane_edge` checks against the joined chain
  rows: when the pointed unspaced run reaches a stopped pane edge the scan is refused, and
  any other candidate that reaches one is filtered out individually. The primary screen
  joins only recorded wraps. A bracketed URL never joins two rows across a pane border that
  both rows draw. `numbered_box_uri_in` (`path_target_hardwrap_markdown.rs`), tried after the
  edge-reaching bracketed rule, rebuilds one line of Claude Code's numbered diff/markdown box (the
  box cut is its widest text column; text starts at gutter end + 1 in markdown, + 2 in a diff,
  whose sign column every continuation repeats; a box is markdown when any row holds other text
  at gutter end + 1) and finds the URL under the pointer in it,
  whatever wraps it. `BoxEvidence` reads every displayed row of the box: its cut is their widest
  column. A box is proven by one line removed then added, or by consecutive line numbers in a
  proven diff or with every cut-reaching row followed by a possible continuation (`cut_wrapped`);
  in an unproven box only a URL opened by a markdown `](` is this rule's (else `NotApplicable`
  before any refusal, or `Incomplete` when a narrower gutter nearby shows the head was misread),
  read under the same layouts; a `](`-opened URL not closed by `)` (a link title) is `Incomplete`.
  Text after a gutter proves markdown; a replaced line, or context rows beside a signed row
  markdown rarely writes (`diff_only_sign`: any `+` but `+++`; a `-` that is no list item or
  `---` rule), proves a diff; otherwise both layouts are read and `agreed` opens a URL only when
  both find the same one. A line whose continuation no diff row could be (another character in the
  sign column, `diff_contradicted`) is markdown whatever other rows prove; when its head is
  signed, a URL it breaks across rows is `Incomplete` and one on a single row stays its own; a `](` target the diff
  reading joins stands (`markdown_target`), as the padded markdown rule read signed lines. A URL
  the pointed row holds whole (`row_local_uri`: a blank or opener before its scheme, a closer or a
  blank before more text after it) is decided first, so no refusal for wrapped URLs reaches it. `delimited_url` (`path_target_hardwrap_delimited.rs`)
  gives the URL under the pointer that `(`, `](`, `[`, a quote, a backtick or `<` opens the
  extent its matching closer fixes, checked whole with `url_scan::is_url`; an opener whose closer
  is another character or a doubled quote, or a prose-bracket URL ending in `!`/`?`, is
  `Incomplete`, and a delimited URL in a wrapped token is this rule's even on one row. Once the URL token under the pointer spans two rows
  the rule owns it: it opens whole or is `Incomplete` (past the displayed or rebuilt rows, the
  caps, an unsafe cell, or a later-row second scheme), never `NotApplicable`, so no single-row
  rule opens its prefix; caps bound the URL, not the source line. The bracketed rule keeps
  `closer_tail_ends_token`. On the alternate screen, `hyperlink_hover_cells` continues one OSC 8
  link's fragment into the next row's fragment of the same link when, inside one pane, at
  most `LINK_CONTINUATION_MARGIN` (2) blank cells follow the upper fragment before the
  pane's right edge and only blank indentation of at most `LINK_CONTINUATION_INDENT` (8)
  cells precedes the lower one (blank means a space, not a rule or border glyph), covering multiplexer pane edges and hanging-indent wraps
  such as Claude Code's; repeated short links on consecutive rows stay separate. On the
  primary screen only a recorded soft wrap continues an OSC 8 underline. This changes
  only the underline, because activation opens the stored destination, not
  joined text. Relative and contextual targets get no OSC 7 CWD on the alternate screen
  (`relative_text_cwd`): a multiplexer relays only its active pane's directory, and its
  pane borders may be box drawing, ASCII or blank, or look like a program's own rule, so
  the screen cannot show which pane holds the text.

## Cross-references
- Consumes: `sonicterm-vt`, `sonicterm-grid`,
  `sonicterm-io`, `sonicterm-cfg`, `sonicterm-mcp-server`, `sonicterm-render-model`,
  `sonicterm-ui`, `sonicterm-gpu`.
- Consumed by: `sonicterm-mac`, `sonicterm-windows`, `sonicterm-linux`.
