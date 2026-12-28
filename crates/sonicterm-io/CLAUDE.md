# sonicterm-io

## Purpose
Terminal process IO: PTY abstraction, foreground process detection, and
process information.

## Key files
- `pty.rs` - PTY handle and platform process boundary, including `spawn_command`.
- `pty_gather.rs` - Unix master IO: the gathering reader and the waiting writer over one nonblocking
  open file.
- `pty_direct_output.rs` - short output the reader offers to the queue's consumer on its own thread.
- `pty_direct.rs` - Unix direct launches: own PTY pair, `execve`-only child, descriptor sweep.
- `command_resolve.rs` - program resolution for direct command launches.
- `foreground_proc.rs` - foreground command detection.
- `terminal_holder.rs` - whether a pane's own shell or a program it runs has the terminal, read once without waiting.
- `proc_info.rs` - process metadata helpers and the shared name-normalizer re-export.
- `proc_info_macos.rs`, `fg_select.rs` - exact-size macOS metadata/descriptor reads and pure foreground selection.
- `lib.rs` - public exports.
- `conpty_fixture.rs`, `conpty_fixture_windows.rs`, `conpty_fixture_clock.rs` - the F-ConPTY
  real-pseudoconsole protocol fixture (sentinel scanner, outcomes, packaged/system hosts, and the
  platform-free case and run deadlines, teardown and bounded child input); compiled only with
  `test-support`.

## Local gate
```bash
cargo build -p sonicterm-io
```

## Guardrails
- `PtyHandle::into_teardown` transfers owned native cleanup without native calls;
  production App retirement uses its one reaper driver. Direct fixture drops keep
  bounded inline cleanup. Orphan PTYs/conhosts are release blockers.
- `PtyTeardown` retains unfinished native values, permit wrappers and worker join
  handles. Only successful whole-phase completion and joined workers settle it.
  Explicit failures return `Failed`; wait expiry returns `TimedOut`. Neither
  outcome authorizes native destruction or premature accounting release.
- Windows `CancelSynchronousIo` runs only on workers owning actual duplicated
  thread handles. Reserved workers use a whole grant; slotless fallback uses
  `cancel_io_within` and opaque duplicate tokens. Both share one 500 ms cancel
  deadline and retain unfinished workers. `ERROR_NOT_FOUND` means no pending IO;
  other errors are failed phases. Never call cancellation on the dropping thread.
- Native process termination checks the same retained child handle, never a PID
  reopen. Failed termination leaves the leader unreaped. Drain and close run
  concurrently, with 2 s waits; failed drain admission preserves the master.
- The master-side input writer is built by `pty_writer`, never by calling
  `MasterPty::take_writer` at the spawn site. A writer's destructor is part of
  the child's input stream, so one seam decides it per platform. On Unix that
  is a `WaitingWriter` over an `F_DUPFD_CLOEXEC` duplicate of the master
  descriptor, whose close is silent; `portable-pty`'s Unix writer instead
  writes a newline and `VEOF` when dropped, which reaches the child as
  synthetic input no source produced. Destroying the writer must add nothing
  to the child's input stream; ordinary terminal input and parser-generated
  replies are unaffected. `FD_CLOEXEC` is per-descriptor and set on the
  duplicate alone. A Unix master exposing no
  descriptor is an error — never fall back to a writer that injects bytes.
  On Windows it is the console's input pipe, whose end closes silently.
- On Windows `pty_console` opens the pseudoconsole and starts its program; `portable-pty` supplies only the
  traits, `CommandBuilder` and the Unix PTY. Keep both pipes at `CONSOLE_PIPE_BYTES`, get the console calls
  only from `conpty_runtime::console_api`, which checks the packaged runtime first, and never pass
  `PSEUDOCONSOLE_INHERIT_CURSOR`: the console would hold the first program back until the terminal answers.
- On Unix the master, the reader's duplicate and the writer's duplicate share one
  open file, and `pty_gather` makes it `O_NONBLOCK`. Every read or write of any of
  them can therefore return `EAGAIN`: go through `GatherReader` or `WaitingWriter`,
  never a bare `File` or `try_clone_reader`. The child's side is a separate open
  file and stays blocking.
- `GatherReader` joins full reads (1 KiB or more, which the kernel may have cut) into
  one chunk of at most 64 KiB. A shorter read, or a bounded run of empty reads, ends
  the chunk, so an echo or a query's answer is never held for more output. With
  nothing gathered it sleeps in `poll`, never on a timer. Bytes read before an end or
  an error are returned first. `EIO` is the end of output; `EINTR` with nothing read
  is returned, so the reader thread checks for cancellation.
- `WaitingWriter` sleeps in `poll` while the PTY is full and retries, so a large paste
  waits for its reader; a hangup wakes it and ends the write, which
  fails except where the kernel accepts and drops it (Linux).
- A small reply is written by its sender when nothing waits for the writer (`write_directly`). Whoever writes
  holds the `DirectInput` lock, the writer from before it empties the spool until its message is written.
  The sender only tries that lock, because it already holds the spool's. `WriteNow` must never wait. The rest
  of a partial write goes before anything else and in a writer turn of its own, so a failed spool cannot keep it.
- Never hold parser/grid locks while writing to the PTY.
- The writer flushes after every message. That costs nothing on either platform: the Unix
  and Windows writers wrap a `std::fs::File`, whose `flush` is a no-op. The flush only marks a
  user-input message complete (`input_completed`), so keep it per message.
- The reply spool caps live spilled bytes at `SPILL_BUDGET_BYTES` (16 MiB). A reply past it fails
  with a `ReplyBudgetExceeded` error (`is_budget_refusal`), is dropped alone and counted (`PtyReplySender::stats`), and
  must not latch failure; every other spool error still latches. Compaction keeps the file below
  twice the budget plus one record. Every spool's file length also counts against one shared
  `SpillPool` (256 MiB, `PROCESS_SPILL_BUDGET_BYTES`), refused the same way. `Spill` owns its
  `SpillCharge`, declared last so the file closes before the refund; never add a release path
  outside it. Unit tests get a private unlimited pool from `reply_spool()`; a budget test passes
  its own to `reply_spool_with_pool`.
- Sensitive replies (OSC 52 clipboard reads) never enter the reply spool or its disk spill.
  `PtyHandle::try_send_reply` admits one at a time into the writer's one-slot channel with
  `try_lock` on the admission lock, refusing rather than waiting; the writer drops the reply's
  custody (the read ticket and its lease) only after the native write returns, and dropping the
  `ReplyReader` releases a queued one.
- `ShellSpawnOpts::input_seen` is set before any input message is admitted to the queue,
  through `send_input_nonblocking` or a `PtyInputSender`; only `send_draft_nonblocking` (a
  script draft typed without Enter), the reply spool and sensitive replies leave it clear. The parser stops
  latching a shell token once it is set, so a new input path must mark it too.
- PTY/ConPTY resize can fail, and the callback returns `anyhow::Result<()>` so
  the caller sees it. A zero column or row count is refused as an `InvalidInput`
  error before the native call. Only a successful native call caches the applied
  size, so a failed request is not deduplicated away: the next identical request
  reaches the native call again. A size is cells and pixels (`window_size`), so a new cell
  size alone reaches a Unix PTY; a pseudoconsole has no pixels, so there it is dropped before
  the cache. Nothing retries automatically. Do not discard
  the error in new code, and do not cache a size the native call rejected.
- Keep platform-specific details behind this crate so app/UI code stays
  cross-platform.
- Unix automatic shell selection is executable `$SHELL`, then the current
  user's executable passwd shell, then `/bin/sh`; explicit config still wins.
  Executable means a regular file that passes `access(X_OK)` for this user.
- `PtyHandle::spawn_command` runs a launcher's program with no shell. It
  resolves the program itself (Unix: `PATH` absolute entries from one environment
  snapshot, `/` paths against the launch cwd, a regular executable whose header is
  `#!` naming an interpreter or native magic; Windows: `.exe`/`.com` only, batch
  files refused). On Unix `pty_direct.rs` opens its own PTY pair and the child
  calls `execve` alone from the last `pre_exec` step, so libc's `ENOEXEC` shell
  retry never runs; the hook is syscalls only, marks inherited descriptors
  close-on-exec and never closes one, and the parent holds no slave after the
  spawn. The child finds them in its own table (Linux `close_range`, else its
  `/proc/self/fd`, checked to be procfs and to list a pipe it just made; macOS its table size from `proc_pidinfo`), never from a bound
  read before the fork, and refuses the launch when it cannot. Windows hands `portable-pty` an absolute path. An invalid cwd is an
  error, never a home-directory fallback, and a failure never starts a shell.
  Error text names only the program's file name; native error text is mapped.
- The exit probe records the first observed `PaneExitStatus` (code, signal
  name or unknown); a later consuming wait does not overwrite it.

## Cross-references
- Consumed by: `sonicterm-app`. Platform binaries reach it through
  `sonicterm-app`.
