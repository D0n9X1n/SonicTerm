# sonicterm-logging

## Purpose
Panic hook, crash dumps, rolling log sinks, retention cleanup, log paths,
and exit tracing. Platform binaries initialize this before most startup
work so config-load failures and panics are visible.

## Key files
- `lib.rs` - `init` and `init_in`: the filter, the rolling file appender and its bounded writer queue.
- `config.rs` - logging config schema/defaults.
- `sinks.rs` - tracing subscriber/log sink setup.
- `crash.rs` - panic hook and crash dump writing.
- `cleanup.rs` - retention cleanup.
- `exit_trace.rs` - drop-guard exit markers, `exit_with`, and the coverage matrix;
  `exit_trace/unix.rs` holds the chained fatal-signal handler.
- `path.rs` - `~/.sonicterm/logs` path helpers.
- `process_memory.rs` - the fixed OS figures the periodic `memory snapshot` line reports.
- `process_report.rs` - Memory Usage report OS figures: footprint and peak, threads, and a
  bounded, cancellable child-process walk per pane shell.
- `graphics_memory.rs` - the OS graphics figure, labelled by source: macOS `TASK_VM_INFO`
  graphics ledgers (read only where the kernel's returned count covers them), Windows DXGI
  dedicated and shared usage of the renderer's adapter, unavailable elsewhere.

## Local gate
```bash
cargo test -p sonicterm-logging
```

## Guardrails
- Do not log secrets, tokens, environment dumps, or full command payloads
  without sanitization.
- Avoid holding logging locks across PTY or renderer operations.
- The file writer's queue holds `QUEUED_LOG_LINES` (16,384) lines and is allocated whole at startup. A full
  queue drops new lines; it never blocks the thread that logs.
- Keep the fatal-signal handler async-signal-safe: it writes only through the
  pre-opened log descriptor, calls the recorded previous action at most once
  with the original `siginfo_t`, never reinstalls it, never calls `SIG_DFL` or
  `SIG_IGN`, and ends by the signal's default action. `exit_trace_tests.rs`
  pins this in fresh processes.
- Init can happen only once; preserve the current bootstrap-then-user-config
  behavior in all platform binaries. Runtime smokes use `init_in` so diagnostic
  state stays outside the user's default log tree.

## Cross-references
- Consumed by: `sonicterm-mac`, `sonicterm-windows`, `sonicterm-linux`,
  `sonicterm-app`.
