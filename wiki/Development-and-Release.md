# Development and Release

[简体中文](Development-and-Release-zh-CN)

Before a PR, run the full local gate below. Before merging, require exact-head
platform CI; after merging, verify Wiki publication. Release tags need separate
approval and exact successful `main` CI. Local package commands are in
[Packaging](Packaging), and crate responsibilities in [Crate Reference](Crate-Reference).

Each topic has its own page:

- [Repository and Toolchain](Repository-and-Toolchain) — layout, toolchain, build entry points, code conventions, and native dependency maintenance
- [Local Gate](Local-Gate) — how the runner executes each gate step: process groups, Windows jobs, logs, timeouts, CI parity, and per-step notes
- [CI and Coverage](CI-and-Coverage) — pull-request and `main` CI jobs, what a green gate does not prove, and the workflow supply chain
- [Release Process](Release-Process) — the tag-driven release workflow, published assets, resolved-issue provenance, and manual checks
- [Wiki Publication](Wiki-Publication) — wiki source rules, the checker, and publication after every merge

## Local verification gate

`scripts/local-gate.py` is the repository's one runnable, host-aware gate
definition. Run it from the repository root, to the end:

```sh
python3 scripts/local-gate.py
```

<!-- local-gate:begin -->

| Step | Command | Local hosts | Class | Needs | CI jobs |
| --- | --- | --- | --- | --- | --- |
| `pty-close-baseline` | `cargo test -p sonicterm-app --lib pty_close_baseline -- --ignored --nocapture` | macOS, Windows, Linux | `local` | `rust`, `native` | `macos-core`, `windows-tests-runtime`, `linux-core` |
| `source-size` | `python3 scripts/check-source-size.py` | macOS, Windows, Linux | `local` | `python` | `tooling` |
| `fmt` | `cargo fmt --all --check` | macOS, Windows, Linux | `local` | `rust` | `macos-core`, `windows-checks`, `linux-static` |
| `clippy` | `cargo clippy --workspace --all-targets -- -D warnings` | macOS, Windows, Linux | `local` | `rust`, `native` | `macos-core`, `windows-checks`, `linux-static` |
| `app-library-clippy` | `cargo clippy --locked -p sonicterm-app --lib -- -D warnings` | macOS, Windows, Linux | `local` | `rust`, `native` | `macos-core`, `windows-checks`, `linux-core` |
| `perf-scenarios-counters-clippy` | `cargo clippy --locked -p sonicterm-app --example perf_scenarios --features perf-counters,perf-hook-checkpoint-memory,perf-hook-trim -- -D warnings` | macOS, Windows, Linux | `local` | `rust`, `native` | `macos-core`, `windows-checks`, `linux-core` |
| `perf-scenarios-frame-texture-clippy` | `cargo clippy --locked -p sonicterm-app --example perf_scenarios --features perf-frame-texture -- -D warnings` | macOS, Windows, Linux | `local` | `rust`, `native` | `macos-core`, `windows-checks`, `linux-core` |
| `perf-scenarios-echo-trace-clippy` | `cargo clippy --locked -p sonicterm-app --example perf_scenarios --features perf-echo-trace -- -D warnings` | macOS, Windows, Linux | `local` | `rust`, `native` | `macos-core`, `windows-checks`, `linux-core` |
| `perf-scenarios-presented-echo-clippy` | `cargo clippy --locked -p sonicterm-app --lib --example perf_scenarios --features perf-presented-echo -- -D warnings` | macOS, Windows, Linux | `local` | `rust`, `native` | `macos-core`, `windows-checks`, `linux-core` |
| `perf-scenarios-harness-api-clippy` | `python3 scripts/harness-target.py --cfgs perf_atlas_retry_api,perf_s10_attribution_api,perf_completeness_api,perf_dispatch_timeline_api,perf_echo_timeline_api,perf_guard_spans_api,perf_taskbar_progress_api -- cargo clippy --locked -p sonicterm-app --example perf_scenarios --all-targets --features perf-counters,perf-hook-checkpoint-memory,perf-hook-trim -- -D warnings` | macOS, Windows, Linux | `local` | `rust`, `native` | `macos-core`, `windows-checks`, `linux-core` |
| `perf-scenarios-harness-api-echo-trace-clippy` | `python3 scripts/harness-target.py --cfgs perf_atlas_retry_api,perf_s10_attribution_api,perf_completeness_api,perf_dispatch_timeline_api,perf_echo_timeline_api,perf_guard_spans_api,perf_taskbar_progress_api -- cargo clippy --locked -p sonicterm-app --example perf_scenarios --all-targets --features perf-counters,perf-hook-checkpoint-memory,perf-hook-trim,perf-echo-trace -- -D warnings` | macOS, Windows, Linux | `local` | `rust`, `native` | `macos-core`, `windows-checks`, `linux-core` |
| `doc` | `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps` | macOS, Windows, Linux | `local` | `rust`, `native` | `macos-core`, `windows-checks`, `linux-static` |
| `doc-resource-features` | `RUSTDOCFLAGS="-D warnings" cargo doc -p sonicterm-resource --all-features --no-deps` | macOS, Windows, Linux | `local` | `rust` | `linux-static` |
| `authored-comments` | `bash scripts/check-authored-rust-comments.sh` | macOS, Windows, Linux | `local` | `bash` | `tooling`, `windows-checks`, `linux-core` |
| `script-identifiers` | `bash scripts/check-script-identifiers.sh` | macOS, Windows, Linux | `local` | `bash` | `tooling`, `windows-checks`, `linux-core` |
| `history-references` | `bash scripts/check-history-references.sh` | macOS, Windows, Linux | `local` | `bash` | `tooling`, `windows-checks`, `linux-core` |
| `no-raw-exit` | `bash scripts/check-no-raw-process-exit.sh` | macOS, Windows, Linux | `local` | `bash` | `tooling`, `windows-checks`, `linux-core` |
| `rust-version` | `bash scripts/check-rust-version.sh` | macOS, Windows, Linux | `local` | `rust`, `bash` | `tooling`, `windows-checks`, `linux-core` |
| `window-owner` | `bash scripts/check-window-owner-registration.sh` | macOS, Windows, Linux | `local` | `bash` | `tooling`, `windows-checks`, `linux-core` |
| `workflow-supply-chain` | `bash scripts/check-workflow-supply-chain.sh` | macOS, Windows, Linux | `local` | `rust`, `bash` | `tooling`, `windows-checks`, `linux-core` |
| `macos-gate-custody` | `python3 scripts/local-gate_tests.py RunnerTests.test_a_zombie_only_group_kill_is_refused_on_macos_and_the_step_is_still_reaped` | macOS | `local` | `bash` | `macos-core` |
| `workflow-syntax` | `actionlint -shellcheck= -pyflakes= .github/workflows/ci.yml .github/workflows/perf.yml .github/workflows/pane-snapshot.yml .github/workflows/perf-adjacent.yml .github/workflows/terminal-comparison.yml` | macOS, Windows, Linux | `local` | `actionlint` | `tooling` |
| `native-dependency-delta` | `python3 scripts/native-dependency-delta.py --with-tests` | macOS, Windows, Linux | `local` | `python`, `network` | `tooling` |
| `cargo-deny` | `cargo deny --locked check` | macOS, Windows, Linux | `local` | `rust`, `cargo-deny` | `linux-core` |
| `workspace-crates` | `bash scripts/check-workspace-crates.sh` | macOS, Windows, Linux | `local` | `rust`, `native`, `bash` | `macos-core`, `windows-tests-workspace`, `linux-core` |
| `doctests` | `cargo test --workspace --doc --no-fail-fast` | macOS, Windows, Linux | `local` | `rust`, `native` | `macos-core`, `windows-tests-workspace`, `linux-core` |
| `perf-scenarios-tests` | `cargo test --locked -p sonicterm-app --example perf_scenarios` | macOS, Windows, Linux | `local` | `rust`, `native` | `macos-core`, `windows-tests-harness`, `linux-core` |
| `perf-scenarios-counters-tests` | `cargo test --locked -p sonicterm-app --example perf_scenarios --features perf-counters,perf-hook-checkpoint-memory,perf-hook-trim` | macOS, Windows, Linux | `local` | `rust`, `native` | `windows-tests-harness`, `linux-core` |
| `glyph-atlas-working-set` | `cargo test --locked -p sonicterm-app --example perf_scenarios glyph_atlas_working_set -- --ignored --nocapture` | macOS, Windows | `local` | `rust`, `native` | `macos-core`, `windows-glyph-oracle` |
| `perf-scenarios-frame-texture-tests` | `cargo test --locked -p sonicterm-app --example perf_scenarios --features perf-frame-texture` | macOS, Windows, Linux | `local` | `rust`, `native` | `macos-core`, `windows-tests-harness-features`, `linux-core` |
| `perf-scenarios-echo-trace-tests` | `cargo test --locked -p sonicterm-app --example perf_scenarios --features perf-echo-trace` | macOS, Windows, Linux | `local` | `rust`, `native` | `macos-core`, `windows-tests-harness-features`, `linux-core` |
| `perf-scenarios-presented-echo-tests` | `cargo test --locked -p sonicterm-app --lib --example perf_scenarios --features perf-presented-echo` | macOS, Windows, Linux | `local` | `rust`, `native` | `macos-core`, `windows-tests-harness-features`, `linux-core` |
| `perf-scenarios-harness-api-tests` | `python3 scripts/harness-target.py --cfgs perf_atlas_retry_api,perf_s10_attribution_api,perf_completeness_api,perf_dispatch_timeline_api,perf_echo_timeline_api,perf_guard_spans_api,perf_taskbar_progress_api -- cargo test --locked -p sonicterm-app --example perf_scenarios --features perf-counters,perf-hook-checkpoint-memory,perf-hook-trim` | macOS, Windows, Linux | `local` | `rust`, `native` | `macos-core`, `windows-tests-harness-api`, `linux-core` |
| `perf-scenarios-harness-api-echo-trace-tests` | `python3 scripts/harness-target.py --cfgs perf_atlas_retry_api,perf_s10_attribution_api,perf_completeness_api,perf_dispatch_timeline_api,perf_echo_timeline_api,perf_guard_spans_api,perf_taskbar_progress_api -- cargo test --locked -p sonicterm-app --example perf_scenarios --features perf-counters,perf-hook-checkpoint-memory,perf-hook-trim,perf-echo-trace` | macOS, Windows, Linux | `local` | `rust`, `native` | `macos-core`, `windows-tests-harness-api`, `linux-core` |
| `macos-clipboard-paste` | `cargo test --locked -p sonicterm-app --lib app::misc::clipboard::misc_clipboard_native_macos_tests::native_pasteboard_paste_action_reaches_real_pty -- --exact --ignored --nocapture` | macOS | `local` | `rust`, `native` | `macos-core` |
| `pty-feasibility` | `bash scripts/pty-backend-feasibility.sh --check` | macOS, Windows, Linux | `local` | `rust`, `bash` | `macos-core`, `windows-tests-workspace` |
| `resource-inventory` | `bash scripts/test-resource-inventory.sh` | macOS, Windows, Linux | `local` | `bash` | `tooling`, `windows-tests-workspace` |
| `resource-baseline-tests` | `bash scripts/test-resource-baseline-evidence.sh` | macOS, Windows, Linux | `local` | `bash` | `tooling`, `windows-tests-workspace` |
| `soak-harness` | `bash scripts/test-soak-harness.sh` | macOS, Windows, Linux | `local` | `bash` | `tooling`, `windows-tests-workspace` |
| `linux-packages-tests` | `bash scripts/test-linux-packages.sh` | macOS, Windows, Linux | `local` | `bash` | `linux-core` |
| `release-assets-tests` | `bash scripts/test-release-assets.sh` | macOS, Windows, Linux | `local` | `rust`, `bash` | `tooling`, `linux-core` |
| `release-notes-tests` | `bash scripts/test-release-notes.sh` | macOS, Windows, Linux | `local` | `bash` | `tooling`, `windows-tests-workspace`, `linux-core` |
| `wiki-publish-tests` | `bash scripts/test-wiki-publish.sh` | macOS, Windows, Linux | `local` | `rust`, `bash` | `tooling`, `windows-tests-workspace`, `linux-core` |
| `logic-coverage` | `scripts/rust-logic-coverage.sh` | macOS, Linux | `local` | `rust`, `native`, `llvm-cov` | `linux-coverage` |
| `macos-logic-coverage` | `scripts/macos-logic-coverage.sh` | macOS | `local` | `rust`, `llvm-cov` | `macos-core` |
| `colr-tests` | `cargo test --locked -p sonicterm-font --lib colr_` | Linux | `local` | `rust`, `native` | `tooling` |
| `windows-warp-allocator` | `cargo test -p sonicterm-gpu --test windows_warp_allocator_baseline -- --nocapture` | Windows | `local` | `rust`, `native`, `warp` | `windows-tests-runtime` |
| `windows-conpty-forms` | `cargo test --locked -p sonicterm-io -p sonicterm-app --test windows_conpty_protocol_forms --test windows_conpty_app_smoke -- --ignored --nocapture` | Windows | `local` | `rust`, `native`, `network` | `windows-tests-runtime` |
| `msi-validator-tests` | `.\scripts\validate-windows-msi_tests.ps1` | Windows | `local` | `pwsh` | `windows-tests-workspace` |
| `windows-perf-build` | `cargo build --locked -p sonicterm-app --example perf_scenarios` | Windows | `local` | `rust`, `native` | `windows-tests-runtime` |
| `windows-perf-smoke` | `python scripts/perf-compare.py --smoke` | Windows | `local` | `rust`, `native` | `windows-tests-runtime` |
| `macos-selection-build` | `cargo build --locked -p sonicterm-app --example native_split_selection` | macOS | `local` | `rust`, `native` | `macos-core` |
| `macos-selection-smoke` | `python3 scripts/native-selection-smoke.py` | macOS | `local` | `rust`, `native` | `macos-core` |
| `macos-perf-smoke` | `python3 scripts/perf-compare.py --smoke` | macOS | `local` | `rust`, `native` | `macos-core` |
| `mcp-smoke` | `python3 scripts/mcp-smoke.py` | macOS, Linux | `local` | `rust`, `native`, `display` | `macos-core`, `linux-packages` |
| `windows-mcp-smoke` | `python scripts/mcp-smoke.py` | Windows | `local` | `rust`, `native`, `display` | `windows-smoke` |
| `perf-previous-release` | `python3 scripts/perf-compare.py --check-previous-release` | macOS | `local` | `rust`, `native` | `macos-core` |
| `windows-perf-previous-release` | `python scripts/perf-compare.py --check-previous-release` | Windows | `local` | `rust`, `native` | `windows-checks` |
| `release-macos` | `cargo build --release -p sonicterm-mac` | macOS | `release` | `rust`, `native` | `macos-core` |
| `release-windows` | `cargo build --release -p sonicterm-windows` | Windows | `release` | `rust`, `native` | `windows-smoke` |
| `release-linux` | `cargo build --release -p sonicterm-linux` | Linux | `release` | `rust`, `native` | `linux-packages` |
| `windows-target` | `bash scripts/check-windows-target.sh` | macOS | `optional` | `rust`, `win-target`, `bash` | — |

Classes: `local` steps run by default; `release` steps run with `--with-release`; `optional` steps run with `--with-optional` and never run in CI.

Local hosts are the hosts where the runner selects a step. CI jobs are where CI runs it, which can cover fewer hosts, or none.

Needs:

- `python`: Python 3 on `PATH`.
- `actionlint`: `actionlint` at the version `scripts/pinned-tools.json` pins.
- `rust`: the Rust toolchain from `rust-toolchain.toml`, with rustfmt and clippy.
- `native`: the platform's native build libraries: Cairo and pkg-config on macOS (`brew install cairo pkg-config`), Cairo from `scripts/setup-windows-cairo.ps1` on Windows, and the packages the `linux-core` job installs on Linux.
- `display`: a graphical session for the release app: the desktop session on macOS and Windows, and on Linux a `DISPLAY` or `WAYLAND_DISPLAY`, or `Xvfb` on `PATH`, which `mcp-smoke.py` starts itself.
- `bash`: `bash` on `PATH`; on Windows, run the gate from Git Bash so Git's `bash` is found first.
- `pwsh`: PowerShell 7 (`pwsh`) on `PATH`.
- `llvm-cov`: `cargo-llvm-cov` at the version `scripts/pinned-tools.json` pins.
- `cargo-deny`: `cargo-deny` at the version `scripts/pinned-tools.json` pins, and network access for its advisory database.
- `network`: network access to the pinned upstream archives `scripts/native-dependencies.json` and `scripts/windows-conpty.json` list.
- `win-target`: the `x86_64-pc-windows-msvc` standard library (`rustup target add x86_64-pc-windows-msvc`).
- `warp`: a DX12 WARP adapter with allocator reporting.
- Every step also needs Git and Python 3 on `PATH`.

<!-- local-gate:end -->

[Local Gate](Local-Gate) describes how the runner executes these steps: process
groups and leftover detection, Windows job objects and preparation, output paths
and Git state, timeouts, and CI parity.

The `history-references` step keeps comments, docstrings, help and log text,
workflow comments and wiki pages about what the code does, why it is needed
and how it prevents a problem. It fails on issue and pull-request numbers
(`#1234`, `issue 1234`, links to this repository's issues and pull requests)
and on CI run or job ids. Those belong in the commit message, the pull request
or the issue. In test sources and fixtures only comments and docstrings are
read, because their strings are test data; hex colours, GUIDs, versions and
links to another project's tracker are not citations. Each remaining data
exception is listed in `scripts/check-history-references.py` with its reason,
and an exception that no longer matches fails the step.

The `sonicterm-app` tests read the same text whatever `SONIC_LOCALE` or the
OS locale says on the machine that runs them. In a test build (`cfg(test)` or the
`test-support` feature, which release binaries never enable) the App's
translator serves exactly the configured `locale`, or English when it is empty,
and tests that need another language build one with `I18n::exactly`. Production
keeps its order: `SONIC_LOCALE`, then `locale`, then the OS locale. One test
reruns the accessibility and About suites under `SONIC_LOCALE` unset, `ja` and
`zh-CN`, so a test that reads the process locale fails on every machine.

## Comparing performance

`scripts/perf-compare.py` measures two revisions with the same scenario harness
on one host and prints a before/after table. Every performance pull
request posts that table, measured on its merge base and head; an estimate never
substitutes for it. The table is measured in CI, by the `Performance comparison`
workflow on a GitHub-hosted runner ([What CI measures](#what-ci-measures)), never
on a developer's Mac: a desk is in use, and its input, focus changes and load
invalidate runs or widen the noise. A local run only shows that the tooling
builds and works. Linux measurements run only on hosted runners,
never a local timing run or a launch on a user's desktop. CI's Windows table measures the
software-rendering path; numbers for a hardware GPU come from a local
comparison ([Windows comparisons](#windows-comparisons)).

### Comparing adjacent commits

To isolate one change on a same-repository pull request, put exactly one line
in its description, without indentation or backticks:

`perf-adjacent: <campaign> <parent> <candidate>`

Replace each placeholder with a full 40-character lowercase commit SHA. The
campaign is the current pull request head. The candidate must be on its
first-parent chain after the pinned `v1.5.8` commit. The parent must be the
candidate's first parent and may be `v1.5.8` itself. Add `perf-adjacent` **after**
editing the description. The label event fixes the selection. A push or body
edit alone does not start a run. For another pair, wait for the run to finish,
remove the label, update the line and add the label again.

`Adjacent commit comparison` overlays the campaign's scenario sources and two
example entries on both revisions. Each retains its own application code and
features. Each job interleaves both builds' trials on one hosted runner. The
six macOS and Windows jobs use the `full` profile. Linux runs two timed trials
per side for S2, S3 and S7 on the private software display. Read `comparison.md`
in each artifact. The aggregate verifies all seven sets of raw evidence in one
run and attempt, not the direction of the performance change. If a job fails,
rerun the **whole** workflow. A changed head needs a fresh selection. This is
separate from `perf-full` and `perf-pane-snapshot` and replaces neither.

The adjacent macOS `full-2` job keeps the full S2 control. It adds `S2/spawn`
and a private `S1/startup` checkpoint, each with five timed and two counters
runs per side. Only startup adds two debug laps runs and five allocation runs
per side. These are separate datasets, not timing samples. The seven jobs
require 119 sets and 630 accepted trials. Ordinary PR and release profiles and
budgets do not change.

`S1/startup` starts a fresh example process, not a cold OS cache or the packaged
application. The driver reads the live session leader's creation time from
`libproc`. It samples WindowServer's on-screen list by PID and native window
number, checking the same process before and after each sample. Visibility is
the first observation, not scanout. `outcome.json` holds that evidence;
`scratch/result.json` holds the Unix origin and monotonic offsets in ns.
A clock mismatch, missing observation or incomplete shell invalidates the run.

The four rows start at process creation, `NewTab`, `NewTab` followed by tear-out
into a verified prewarmed window, and `NewWindow`, respectively. Prewarming is
outside the warm interval. A tab reuses its window. Each role starts `/bin/zsh -f`
after recording its anchored session. The first content is a guarded redraw of
its role and nonce banner. The shell's own nonce prompt is observed separately
in the grid. Neither waits for the driver to poll. Input waits for both and for
session acknowledgement. The harness checks the first IME echo and a second
input in the original pane after the other launches. Check prompt, injection,
echo and retained-window latency alongside content, and S2 versus `S2/spawn`
coverage, p95 and p99 alongside `pane_create_ms`. A faster blank frame or work
shifted to input is not a gain. The aggregate checks evidence, not speed.

### Comparing with other terminals

`scripts/terminal-compare.py` (Python 3.10 or later) compares SonicTerm with Ghostty, kitty, Alacritty and
WezTerm on one Mac. `fetch` downloads the builds pinned in
`scripts/terminal-compare.json`, refuses one whose SHA-256 differs, and unpacks them
into an empty folder without installing them. `run` opens each terminal in turn with the
same grid, font and requested history and runs a small program in it. The order rotates
from round to round. `report` prints a Markdown table of medians and ranges.

```bash
python3 scripts/terminal-compare.py fetch --into /tmp/terminals
python3 scripts/terminal-compare.py run --out /tmp/terminals.json \
  --app SonicTerm=/Applications/SonicTerm.app --app Ghostty=/tmp/terminals/Ghostty.app
python3 scripts/terminal-compare.py report /tmp/terminals.json
```

Windows open and take focus during a run, so leave the Mac alone until it ends. The tool
ends only the terminal its own program ran in, never another window of the same app.
The compared terminals may write their own preference and cache files. A run whose grid
changed at any moment, or that lacks an answer or a CPU sample, is listed as failed and is not
counted. The table covers only the rounds in which every terminal finished, so a round one of
them missed decides nothing; it says so when that leaves rounds out. With no complete round it
prints no table and fails. `report` refuses a file that lost or repeats a run, and fails when a terminal
has no valid run.

The first word of an app's name says which terminal it is, so two builds of SonicTerm can run in the
same rounds: `--app SonicTerm=<path> --app "SonicTerm candidate=<path>"`. SonicTerm starts with `-e`,
the common grid and the font's own line height, which is what the others use. v1.6.3 and older take no command and open another grid than configured, so the tool
starts its program as their shell, with settings that open the common grid, and the report names them.

The `Terminal comparison` workflow (`.github/workflows/terminal-comparison.yml`) runs the
same steps for a published release on a GitHub-hosted Mac. Only a person starts it:

```bash
gh workflow run terminal-comparison.yml -f release=v<version> -f sha256=<hash> -f blocks=10
```

The hash is that of the release's `mac-aarch64` DMG, from its `SHA256SUMS.txt`. The download
is refused when it differs.

With `-f system=windows` and the hash of the release's MSI, the workflow compares SonicTerm with
Windows Terminal on a GitHub-hosted Windows machine instead. The tool works the same way there,
with these differences:

- `scripts/terminal_compare_windows.json` pins the portable build of Windows Terminal. Windows
  Installer unpacks the MSI without installing it. An `--app` is a folder.
- Both terminals draw Consolas 14 pixels tall. SonicTerm counts 72 points to the inch and Windows
  Terminal 96, so their settings hold different numbers.
- A program's output passes through ConPTY, which leaves the cursor-position query to the terminal.
  Its cost is part of every output and reply time. Its helper process is not part of CPU and memory.
- Memory is the process's private memory.
- A hosted Windows machine has no GPU, so both terminals draw in software.

A hosted Mac has no accelerated OpenGL. kitty draws with nothing else, so the workflow leaves
it out (`--left-out kitty=<reason>`). WezTerm draws through Metal there (`--wezterm-front-end WebGpu`).
The report states both.
A failed run is listed with the end of what the terminal itself printed.

While tuning on one Mac, measure SonicTerm alone and reuse the saved results of the other
terminals, for as long as their versions and the workload stay the same.

What the numbers mean:

- An output or reply time ends when the terminal answers a cursor-position query. It
  covers reading and interpreting output, not drawing it, and no key is pressed.
- CPU time and memory belong to the terminal's own process. Helper processes and the
  window server are not counted.
- Each terminal is asked for 8,000 history rows, which fits under SonicTerm's cell limit
  at this grid. Ghostty counts bytes, so it gets 20 MB and can keep more rows.
- The `screen` case rewrites rows in place on the alternate screen. It counts no frames.
- A result holds for that machine, those versions and that setup only. It is no evidence
  for a pull request; `Performance comparison` is.

### Running a comparison

On macOS or Windows, run it from the repository root:

```sh
python3 scripts/perf-compare.py --base <ref> --head <ref> --scenario <ID|ID/variant|all>... --runs 5
```

`--scenario` takes several values: an ID such as `S4`, a variant such as
`S6/flood`, or `all`. S10 has two forms, `S10` and `S10/sync`, so the full
baseline runs `--scenario all S10/sync`. `--runs` is the number of valid runs
each side needs.

| Option | Effect |
| --- | --- |
| `--short` | runs every scenario with the harness's `--short` holds (5 s) and smaller floods, for a quick comparison; the table's details say so |
| `--laps` | runs laps runs, which log at `debug` and so add the per-frame `render_timing` line; they form their own set and are never pooled with timed runs |
| `--laps-scenario ID[/variant]` | runs the separate laps set for this variant only (a bare ID is its `default`); repeatable; an error with `--laps`, or when the variant is not selected by `--scenario` or not listed |
| `--laps-runs N` | valid runs of the laps set (default: `--runs`); needs `--laps` or `--laps-scenario`; under `--short` a `run_caps` cap still applies |
| `--alloc` | reports allocations per frame from `perf_scenarios_alloc`; timed runs never use the counting allocator |
| `--counters` | when the head's `sonicterm-app` declares the `perf-counters` feature, builds each ref that declares it with that feature and runs a counters set with the frame counters forced on (the harness's `--counters`) after the timed and laps sets, on the head and on a base that declares the feature; it is never pooled with them. A head without the feature skips the set, and the table says so |
| `--counters-scenario <ID[/VARIANT]>...` | runs the counters set only for these selected variants (a bare ID is its default variant); several values or repeated flags; an error with `--counters`. A counters-only variant (S1/atlas-retry) selected but left out is refused at the command line, before either ref builds |
| `--counters-runs N` | valid runs of the counters set (default: `--runs`); needs `--counters` or `--counters-scenario` |
| `--keep` | keeps the per-ref worktrees after the comparison; by default they are removed |
| `--out <dir>` | where `comparison.md` and the raw evidence go |
| `--require-base` | holds the base to the head's standard: a base that cannot build, `--list` or fill every set's valid runs fails the comparison (exit 1), and `comparison.md` opens with `**Incomplete comparison:**` naming each gap; a counters set on a base without `perf-counters` still reads `n/a`. Every CI comparison passes it |

A local run builds both refs itself. Without `--require-base` it stays
lenient: a base that cannot build or run is reported `blocked` and the head is
still measured.

A laps run also logs the font crate's `font operation` timing records, and the
laps table adds `fallback_receive` rows for each laps variant: the waits inside
and outside the run's examined slow dispatches (count, sum and max in ms), and a
verdict per side. Each phase records its 64 longest dispatches with their start
and end (`slow_dispatches`) and `dispatch_count`; the examined ones are those at
or above the phase's p95 of `dispatch_ms`. A wait `[t − elapsed_ms, t]`, `t`
being its log stamp, matches a slow dispatch of the same run and phase when it
lies inside the dispatch widened by the stamp's resolution plus 1 ms. A side is
`supported` when one of its runs has an examined dispatch whose matched waits
sum to at least half its duration; otherwise it is `inconclusive`, for example
with no waits, no log, `unparsed` records or incomplete coverage (more
dispatches at or above p95 than were recorded). There is no refuted verdict.
The verdict cell shows the coverage, `unparsed` (malformed `fallback_receive`
records) and the `unmatched_enter` and `unmatched_return` pairing counts, which
never change the verdict.

S10's `stream` phase records `updates` in `result.json`: the logical updates its
workload played, read from the run's `Workload::Frames` count (300 with
`--short`, 1,200 at full length). No other phase writes the key. The timed table
adds the row `stream presented frames per update (ratio)` for S10/default and
S10/sync: each run's `presented_frames` divided by that run's own `updates`,
never by a constant, summarized like the other per-run rows. A side whose
harness predates the field reads `n/a` with no change shown, and a result whose
`updates` is not a positive integer is invalid.

After each phase's endpoints are latched (startup, every measured phase, and an
early finish), the harness takes the App's raw guard-correlation records once and
streams them to `guard-correlation/<phase_index>-<phase_name>.json` in the scratch:
written to `.tmp`, fsynced, then renamed, and hashed with SHA-256 as it is written
through one 64 KiB buffer. The header binds the take to its run and phase: a 32-hex
`run_nonce` minted once per process, separate from the workload sentinel's nonce;
`harness_hash`, `null` in an unmanaged run; the phase index and name; `take_seq`;
the process id; the window "phase start to counter-end observation" in nanoseconds
from the shared clock epoch, which the harness sets before the startup meter; and
`taken_at_ns`. The App's transferred buffers are serialized in place through
borrowed adapters, so the transport's peak adds only the 64 KiB buffer and the
digest to the take's own buffers. The phase record gains `guard_correlation:
{status, file, take_seq, bytes, sha256, window}`, whose status is `written`,
`unavailable` (no cfg), `gate_off`, `take_exhausted` or `write_failed`. Only
`written` names a file, size and digest, and a take_seq is named only when a take
was issued. `window` is the latched window for every status. The record also gains
`guard_correlation_transport_ns`, the transport's own time, never added to any
completion, timing, CPU or counter field. `--list` declares
`guard_correlation_schema: 1`; under it every finalized phase must carry both
fields. perf-compare keeps `guard-correlation/` in each run's evidence and
validates the takes in phase order as one chain. Every frozen sidecar field is
required, with exact integer types. The sidecar's window must equal its phase
record's window, ordered start ≤ end ≤ `taken_at_ns`; the take time must be known
and increasing; a carried pending section keeps its registration time; and no
section or span may reuse an earlier take's clock. A missing, truncated,
digest-mismatched, misbound, malformed, `write_failed`, `take_exhausted` or
status-less take makes itself and every later take incomplete. Two rules apply to
the whole run: a `null` harness hash in any take makes every take incomplete
(`harness_unbound`), and the phases' availability must be one class, the one the
build and gate decide (`unavailable` without the cfg, `gate_off` with the gate off,
a take otherwise); any other mix makes every phase incomplete. A genuine cfg-off or
gate-off run reads `n/a` and consumes no take. A validated window is incomplete
when anything in it is unlocated, pending, abandoned, lost, refused, exhausted,
open, or crosses its edge, spans included. A complete window reports the observed overlap of each pane's
worker waits with its UI guard spans (nanoseconds, sections and spans); an
incomplete one prints its reasons and no number, and an unavailable one `n/a`.
Each run's verdicts are kept as `guard-correlation-join.json`.

Valid S13 counter runs also write `guard-typing-windows.json` when all takes
validate as one bound chain, with one `typing` phase, known bounds and ordered
injection offsets. It checks up to eight full one-second intervals from the
start of typing. Each must pass the same loss and boundary checks, include an
injection strictly inside and contain both a worker record and a UI span for
the same pane. A rejected interval gives its first reason, not an overlap.
`covered_ns` counts only complete intervals. `unexamined_ns` counts the tail
outside the intervals checked. The overlap measures worker waits against UI
spans, not worker hold times or the cause of a missed frame. It never changes
the whole-phase result or the contention verdict.

The comparison driver strips inherited `SONICTERM_PERF_RELEASE_BOUNDS` and
sets it to `1` only for head S13 counters runs with the guard API, never for
smoke, timed or base runs. For a valid run with a bound typing report it writes
`guard-release-bounds.json` separately. It checks the process, take sequence,
take clock, phase, nonce, harness hash and V1 digest. Missing, duplicate or
unreadable records, UI drops and unexplained worker losses make the observation
unavailable. A full worker buffer can prove a prefix only if every retained V1
section was checked and enough sections follow the last candidate to account
for every drop. `worker_dropped` sums those drops. `worker_cutoff_ns` is the
earliest acquisition of a last retained candidate among overflowing workers,
or null without overflow. Only complete V1 intervals ending strictly before
any cutoff qualify. An attempt or retained release crossing
either edge excludes the interval. The report counts failed attempts overlapping
a same-pane worker interval of at least 2 ms through the pre-unlock read, and
lists uncertain overlaps separately. Within the confirmed long overlaps,
`long_covering_deadline` counts probes for which one such worker had already
locked at probe start and had not yet begun unlocking at the shared deadline.
It uses the remaining budget, not the time at which the wait returned.
Shorter release bounds are not retained. Separately, `worker_turnover` uses the
V1 lock records, including short sections. Each observed interval counts a
missed probe once if the same pane's worker acquired its lock at least twice
with both timestamps strictly after the probe started and before the shared
deadline. A late return does not extend that interval. A skipped probe never
counts, and incomplete intervals omit the field. This shows an intervening
release, not whether the UI thread was running or could have taken the lock.
The probes can alter scheduling. These observations do not assign a cause,
change any verdict or measure the base. See [Logging](Logging).

The harness also calls App and renderer methods that older trees lack. Each
such call sits behind a harness API cfg, one entry of `HARNESS_API_CFGS` in
`scripts/gate_harness.py`. There are seven entries: `perf_atlas_retry_api`, for the
four methods S1/atlas-retry's driver needs; `perf_s10_attribution_api`, for
the App's two S10 attribution watch methods (`arm_s10_attribution` and
`disarm_s10_attribution`); `perf_completeness_api`, for the renderer's
`completeness_checkpoint`, which S9's and S12's `end` checkpoints read;
`perf_dispatch_timeline_api`, for the App's per-sample dispatch-timeline methods
(`arm_dispatch_timeline_v1` and `take_dispatch_timeline_v1`);
`perf_echo_timeline_api`, for the App's one-shot `take_echo_timeline_v1`, which the
harness names only when it is also built with `perf-echo-trace`;
`perf_guard_spans_api`, for the App's raw guard-correlation take
(`take_guard_correlation_v1`), its record types and the shared `clock_epoch`; and
`perf_taskbar_progress_api`, for the App's counting progress surface
(`__install_counting_taskbar_progress` and `__take_taskbar_progress_deliveries`), which
S12/status-line's `program` phase installs and reads. The dispatch-timeline
prerequisite bodies record nothing. S2 arms the timeline at each typing injection, before the
injection instant is read, and takes it at every close of a sample. Each S2 sample in
`result.json` records what its timeline came to as `dispatch_timeline`:
`unavailable` without the cfg, `gate-off` or `not-recorded` from the stubs. The
harness's recorder buffers are allocated only for an armed sample and reused. The gate lints and tests the harness with **every**
entry on at once, in two steps built from the table, `perf-scenarios-harness-api-clippy`
and `perf-scenarios-harness-api-tests`; `perf-scenarios-harness-api-echo-trace-clippy` and
`perf-scenarios-harness-api-echo-trace-tests` do the same with `perf-echo-trace` as well,
the only steps that compile the S2 echo timeline's adapter ([Local gate](Local-Gate)). `scripts/harness-target.py` passes the API cfgs only to the selected example via
`cargo rustc`; tests use `--profile test` and run the exact libtest executable named by
Cargo JSON. Compilation and execution retain separate process-tree supervision under one
step deadline. Linting retains the all-targets pass and adds cfg-on normal and test
passes for `perf_scenarios`, plus the normal `perf_scenarios_alloc` target (its manifest
sets `test=false`). Both roots consume the seven API cfgs; a target/cfg inventory test
holds coverage equal to the original all-targets lint, with and without echo tracing.
Windows direct test execution restores the native runtime PATH, including the selected
vcpkg Cairo bin directory and Cargo's native/deps directories. Dependency `RUSTFLAGS` do not change, so cfg-on/off reuse codegen artifacts.
CI runs only the all-off and all-on combinations; a comparison against a base
that defines only some entries builds that subset itself. A test fails if an entry is missing from those steps or from `Cargo.toml`'s
`check-cfg` list. Before building, perf-compare looks for
each entry's methods in both trees: each must be a `pub fn` inside an inherent
`impl` block of its declared owner type (`GpuRenderer` or `App`) in its owning
crate. Comments, strings, trait impls, `*_tests.rs` files and code under
`#[cfg(test)]` or `#![cfg(test)]` do not count. A match is source evidence, not
proof that the method's signature or the build's target compiles it; the build
that follows still fails closed. An entry is on for both sides only when both
trees define all its methods, and off for both otherwise, so a base never
inherits the head's API. None is a Cargo feature, and the feature
selection does not change. The gate validates inherited compiler flags at launch: `CARGO_ENCODED_RUSTFLAGS` when
set, otherwise `RUSTFLAGS` split on spaces (never both). Unrelated inherited flags stay unchanged; agreeing inherited API cfgs move to the final target;
`--check-cfg cfg(<name>)` for every entry and `--cfg <name>` for each enabled entry
are additional final-target arguments, including comparison and previous-release builds. An inherited flag that sets an entry the decision leaves off, or sets it
to a value, refuses the build; the cfg spec is read as rustc reads it, so
`--cfg X` and `--cfg=X`, whitespace around the spec, a raw identifier and a
`X="v"` form are all recognized, in either source. The decision and the composed flags are in the
comparison's details.
The local gate reviews every feature set's builds once for each subset of the
table.

A diagnostic whose cfg is off is unavailable on both sides: S1/atlas-retry
then runs no set, and the table shows `unavailable` with the reason. Run
directly without the cfg, its harness ends `blocked` (exit 5), never invalid.

The head's harness must still build on the previous release tag, the base a
release comparison uses. `perf-compare.py --check-previous-release` (the
`perf-previous-release` gate step, in the `macos-core` and `windows-checks` CI
jobs) needs a full clone. It picks that tag with the release workflow's rule
applied to HEAD's parent, overlays the head's harness, derives the features and
cfgs a comparison would, and checks both harness examples there in its own
target directory, which it removes with its worktree. Ubuntu's example roots
exclude the probe, so Ubuntu does not run it.

S10 counters runs also attribute each presented frame to the update it shows.
The App's watch methods are the table entry `perf_s10_attribution_api`,
decided and declared like every other entry above; the harness calls them, and
the parser read it depends on, only with that cfg on. A harness lists
`capabilities.s10_attribution: 1`; a list with any other key or value is
refused. Each `result.json` records the build's cfg as `s10_attribution_api`,
and it must match the comparison's decision.

With the cfg on, before GO a counting run reads the S10 pane's
synchronized-output state, refuses the run when an update is already open, and
arms the App's watch; the `stream` phase then records `s10_attribution` with the
arming, the baseline and the presented counts around the phase. A build without
the cfg, a run without `--counters` and an App that armed nothing record it
`unavailable`, never passed. The App writes one `sonic::perf_present` line per
presented frame ([Logging](Logging)). A run is complete only when its record is
consistent (unsigned counts, a closed baseline, epoch and resets never
decreasing through every line to the final reading, and the phase's presented
count, its `seq` range and its counters' `presented` delta all equal), every
presented frame of the phase has exactly one well-formed line for the main
window, no line is overflowed or shows an open update, the fixture played
exactly its updates, and fresh − updates = non-update − never shown +
Σ max(0, presents − 1). Every other run is incomplete. S10/default has no update
identity: its lines must still be complete, and it then reports marker classes
only. `comparison.md` adds an `S10 attribution (counters runs)` table and
`attribution.json` keeps each run. A side's S10/sync verdict needs complete
runs: an update presented twice asks for a reproduction and a separate fix;
every update presented at most once, with the counters excess within ±1 of the
same comparison's timed median, holds the ratio on that platform and attributes
the timed excess under instrumentation only. A comparison whose two refs build
different perf features gives no attribution verdict.

Under `--short`, a variant whose harness `--list` entry declares a cap
(`run_caps`) takes min(requested, cap) valid runs per side in every set (timed,
laps, counters and alloc); its rows read `(runs N of M)`, and `comparison.md`
lists the capped variants. A release comparison is uncapped. Each tree builds
with exactly the perf features it supports, and each build is the local gate's own reviewed
step for that feature set: `perf-counters` when the tree declares it and has the
filtered logging API, `perf-frame-texture` when declared, and
`perf-hook-checkpoint-memory` when declared and the app source defines
`App::__perf_checkpoint_memory`, `perf-echo-trace` when declared and the tree
also supports `perf-counters`, and `perf-hook-trim` when declared and the app
source defines `App::__trim_covered_now`. The local gate reviews four build steps
for every ordered subset of the five perf features (base and head, each for the
normal and the allocation-counting example): 32 subsets, 128 steps. A comparison
builds only the subset each side supports, and only the examples its run asks
for. `run-identity.json` records each side's features.

The pane matrix has one extra reviewed build. Only the timed head example adds
`perf-presented-echo` to all five ordinary features with all harness API cfgs.
The pinned base, allocation example, ordinary comparisons and previous-release
checks do not request it. The local gate and CI lint and test the App library
and `perf_scenarios` together with `perf-presented-echo` on all three platforms.
The App supplies `arm_pane_matrix_echo` and `pane_matrix_presented`; the harness
uses them to check which echo a frame actually presented.

**Pane matrix (GitHub-hosted runners only).** `scripts/perf-compare.py` accepts
`--pane-matrix N:LOAD --base SHA --head SHA --require-base --runs 3`. Use the
commit of `v1.5.8` as the base and a distinct, full head SHA. Repeat
`--pane-matrix` for different loads at the same pane count. The driver builds
each side once and runs each cell in base, head, head, base, base, head order.
A missing or invalid trial cannot be replaced. This mode does not accept
`--short`, allocation counting, counters, laps or ordinary scenario selectors.

Counts are 1, 2, 4, 8, 16 and 32. `quiet` has no writers. `one` needs one
background pane; `multiple` needs two. `all` also loads the input pane, with
indexed PTY echoes above the scrolling output. Each typing cell injects 600
characters into role 1 in a split or role 0 alone. `1:control-S2` uses the
ordinary 200-character workload; `1:control-S3` uses the full output workload.

`legacy-guarded` requires stable observations of the target cell around one
successful main-window redraw. `committed` also checks the displayed row stamp,
cell position and matching presentation receipt. A cached reblit or a parser
observation alone does not count. The harness records omissions, writer
progress, process CPU time and peak resident bytes, not physical GPU memory.
The driver reconstructs `pane-matrix.json` from each trial's raw evidence,
including the matched builds, foreground samples and process cleanup. The
inventory check requires 63 workload cells and six controls across macOS,
Windows and Linux. It compares medians of per-trial results, not pooled inputs.

Each matrix shard writes a `comparison.md` efficiency table. The aggregate
replays the raw receipts and can also compare adjacent counts. GO uses a
machine-wide monotonic clock so sequential launches share an epoch. The
following diagnostics are `INFO`, never gates:

- `isolation_p95_ratio` and `isolation_p99_ratio`: on each side separately,
  divide the median foreground percentile under `one` or `multiple` by that
  side's median percentile under `quiet` on the same platform, count and layout.
  A ratio of 1 means no change. `all` also loads the foreground, so it cannot
  isolate background traffic.
- On macOS, `phys_footprint_end_bytes` measures the harness at the end of
  quiet typing. The aggregate pairs the same trial slot and revision across
  1→2, 2→4, 4→8, 8→16 and 16→32 panes. `marginal_phys_footprint_bytes_per_pane`
  is the signed difference in bytes divided by the number of added panes,
  summarized as median [min, max] over three pairs. This includes layout and
  window-size changes across hosted jobs, not just pane storage. Missing or
  mismatched PID, creation token, role IDs or trial data leaves the affected
  side `n/a`. RSS and private commit are not physical footprint.
- The macOS `1:control-S3` rows use the same recovery calculation as ordinary
  S3 below, with the full idle hold.

- `cpu_s_per_mb`: for each trial, divide the measured process's user plus
  system CPU seconds from GO to workload end (excluding child processes) by
  the sum of verified parsed load bytes across all loaded roles divided by
  1,000,000. Count the foreground writer in `all`, but not typing echoes.
  Include S3; omit `quiet` and S2. Report the median, minimum and maximum of
  the three ratios on each side. If any ratio is not finite and positive,
  mark the row `MISSING` and leave only the affected side blank. Raw CPU and
  peak RSS remain separate gates.
- `loaded_p95_change_pct`: for `one`, `multiple` and `all`, compare the head's
  median foreground p95 with the quiet head's median p95 on the same platform
  and layout. Show `100 × (loaded − quiet) / quiet` with its sign. Negative
  means faster. The `loaded_p95_ns` gate uses the unrounded medians: up to
  and including 115% of quiet passes. A zero quiet p95, missing evidence or
  an incomparable pair invalidates the comparison; the table shows `MISSING`.

A full comparison runs for hours with measurement windows on screen. To run one
locally, keep the host idle, on AC power, with the display awake and the screen unlocked, for
example by running the script under `caffeinate -dis`:

```sh
caffeinate -dis python3 scripts/perf-compare.py --base <ref> --head <ref> --scenario all S10/sync --runs 5
```

Display sleep, a screen saver, or a locked screen can cover the measurement
window, and an occlusion invalidates the run. The window floats above other
windows without taking keyboard focus, so the front application keeps it;
physical input to the window and focus theft also invalidate a run.

Every local run, a comparison or the smoke, also needs the main display, where
the harness opens its window, to show a desktop Space, not a full-screen app.
With a full-screen app there, the harness window opens on the hidden desktop
Space and presents no frame. A window that opens already hidden sends no
occlusion event, because winit reports occlusion only when it changes. A 10 s
bound catches it instead: when the main window presents no frame within 10 s of
opening, the harness ends the run as invalid (exit 3). The reason says that no
frame presented within 10 s, so the run is treated as a suspected occlusion,
likely caused by a full-screen app on its display; a missing frame does not
prove an occlusion. A comparison retries the run; the smoke retries it as an
occlusion and reports `BLOCKED` when no valid run results.

### Windows comparisons

On Windows, run the same command with `python` from Git Bash or PowerShell. The
`Performance comparison` workflow's Windows legs run on a GitHub-hosted runner
with no GPU, so their table measures the software-rendering path ([What CI
measures](#what-ci-measures)). Numbers for a hardware GPU come from a
comparison on an idle Windows host with no user input during the runs, and the
PR names that host; the Windows CI smoke checks the tooling only
([Windows](Local-Gate#windows)). Keep the display awake and the session unlocked
for the whole comparison. A Windows host is compared only with itself: a run on
another adapter or presenter than its set's first valid run makes the pair
invalid.

What differs from macOS:

- **Custody.** Each run executes in its own Windows job object, not a process
  group; a job member still alive after the harness exits fails the run, except
  in the deadline case, whose job must be verified empty after the job ends it.
- **Focus.** The script samples the foreground window. The first application in
  the foreground is the baseline, and any later change of the foreground process
  invalidates the run; on a GitHub-hosted runner, with no user session, a change
  is only recorded in `outcome.json`'s `foreground_changes`. For the whole run,
  from before its window opens, the harness locks foreground changes with
  `LockSetForegroundWindow`, so its window opens without taking focus. No other
  application can take the foreground while the lock is held; pressing Alt or
  clicking another window ends it. A failed lock is recorded in the result's
  `notes`. A pointer at rest under the opening window is not input: a native
  pointer move that is the window's first and arrives before GO, or that is at
  the last native position, is dropped and counted in `result.json`'s
  `native_cursor_rest_events_dropped`. Any movement still invalidates the run,
  as does a first native move after GO: the pointer entered the window then.
- **Grid.** The harness gives the main window of both builds one size, room for the
  configured grid or most of the display if that is smaller, so a run measures any
  grid, such as 281x58 at 175% scale. As on macOS, both sides of a
  pair must share one grid, and the table's `grid` row records each side's grid.
- **Variants.** S1, S5 and S11 have `gdi` and `wgpu` variants, which set
  `[appearance].software_render_mode` to `force` and `off`. On a CPU adapter the
  default presents through GDI, so only `wgpu` measures wgpu presentation. A
  `gdi` run that did not present through GDI, or a `wgpu` run that degraded, is
  `blocked`. S1's `role-exit` variant is for the smoke.
- **Table.** Each scenario gets a `presenter` row naming the presenter and
  adapter. macOS results record their presenter too, so a macOS table also has
  the row, reading `wgpu` or `wgpu, degraded`; a valid macOS result without the
  record is a schema problem. Outside the short trim experiment, S12's uncover and memory-released-while-covered
  rows read `n/a`, because Windows reports no occlusion; that experiment delivers
  its occlusion synthetically, so its uncover row is measured. Every checkpoint's footprint row
  reads `n/a`, because Windows has no `footprint`.
- **Delivery.** Before its measured runs, a comparison replays S3, S9, S10 and
  S11 through ConPTY with the head build's `--capture-delivery`, which writes
  `delivery.json`. Each check becomes a `delivery:` row shared by both sides; a
  failed check, or a record that does not agree with the replay's exit code,
  blocks every set of that scenario. A replay whose cleanup is unresolved, such
  as a job whose custody is not verified, stops the comparison with exit 1, as a
  measured run's does.
- **Delivery retry.** A replay gets up to 3 attempts, and only one failure is
  retried: the step ended `FAIL` with exit 5 and verified teardown, the record is
  schema 2, and its only failed check is `sync brackets`, whose `unseen`,
  `brackets` and `unseen_markers` fields agree with its detail and show at least
  one frame marker never found, with no bracket at all in the `default` variant.
  The attempt must also have kept its delivered text, readable, within the
  64 MiB cap and as long as the record's `bytes_kept`. Before a schema 2 S10
  record is admitted or retried it is validated whole: `schema_version` is the
  integer 2, `unseen` and `brackets` are non-negative integers, `unseen_markers`
  lists `min(unseen, 8)` strings, the detail is exactly `enclosed N, empty pair
  ahead N, absent N[, never painted N]` with numbers that agree with those
  fields, and the verdict follows from them; a malformed record blocks.
  Every other failure blocks on the attempt where it happens: another or a
  second failed check, a missing, malformed or schema 1 record, a record that
  disagrees with the step, a crash, a timeout or any other exit. Unresolved
  cleanup on any attempt still stops the comparison. Each attempt runs in a fresh
  scratch with the same deadline and keeps its record, the delivered text it
  classified and its log in the comparison's `delivery/` directory, as
  `delivery-<ID>-<variant>-attempt<N>.json` and `.txt`, and
  `NN-delivery-<ID>-<variant>-attempt<N>.log`. The row's note always
  states the attempt count, such as `passed on attempt 2 of 3`, and each retried
  attempt's detail with its missing markers. This is a rule for admitting a
  measurement, not proof that delivery has no defect: an intermittent delivery
  fault can pass a later attempt, and the disclosed attempts and kept evidence
  are where it shows.
- **Run checks.** A Windows run also judges its own delivery. A role pane whose
  program exits before the run finishes makes the run invalid, naming the pane.
  S11 is `blocked` when its image does not register within 10 s of its phase, or
  registers but the image atlas never grows. S3 is `blocked` unless exactly the
  rows its planned lines fill at the pane's width, a wrapped line counting each of
  its rows, lie between its READY row and its sentinel's row, and the retained
  lines above the sentinel, joined across wraps, match the end of `bulk.txt`. S9
  is `blocked` when the
  grid lacks a wide token its fixture printed. When no frame presents within
  10 s of the window opening, the reason names a locked or disconnected session
  as the likely cause.

### How a comparison runs

```mermaid
flowchart TD
    refs["base and head refs"] --> preparing["write comparison.md: preparing, naming each step"]
    preparing --> trees["one worktree and target directory per ref"]
    trees --> overlay["overlay the head's harness on both trees and record its hash"]
    overlay --> build["release-build and list each tree, one at a time"]
    build -- a step fails or a stop signal arrives --> stopped["the comparison stops with exit 1 and writes a partial comparison.md"]
    build --> identity["write run-identity.json and a progress comparison.md"]
    identity --> run["next run in ABBA order: a fresh harness process in a new scratch directory"]
    run --> cleanup["clean up each terminal session through its anchor"]
    cleanup --> settled{"cleanup settled?"}
    settled -- no --> stopped
    settled -- yes --> valid{"valid run?"}
    valid -- result of an unmanaged run or another harness, or an unproven teardown --> stopped
    valid -- schema failure with a settled teardown, or refusal --> ended["the variant ends, recorded incomplete"]
    valid -- timeout or non-occlusion invalid run on both sides twice each --> ended
    valid -- other invalid run, retried at most 3 times per side --> run
    valid -- yes --> enough{"each side has the requested valid runs?"}
    enough -- no --> run
    enough -- yes --> next["rewrite comparison.md after each variant"]
    ended --> next
    next -- more to measure --> run
    next -- last variant done --> table["pool the samples and print the table; exit 1 if a variant is incomplete"]
```

Each ref gets its own worktree and Cargo target directory, and the trees are
release-built one at a time. The head's harness, meaning the example directory
and its two `[[example]]` entries and never anything under `src/`, is overlaid on
both trees, so both sides run the same scenarios and measurement code.
`perf-compare.py` hashes that overlay and passes the hash to every run with
`--harness-hash`. Runs alternate between the sides in ABBA order until each side
has the requested valid runs. Every run is one fresh harness process in a new
scratch directory, started with `--managed` and with its side's worktree as its
working directory, so the App loads that ref's tracked fonts.

Git checks out Rust files under `crates/sonicterm-app/examples/perf_scenarios/`
with LF line endings on every platform. The hash covers the exact file bytes;
only the two manifest entries normalize CRLF to LF. `perf-flags.py` refuses to
combine artifacts from one run if their harness hashes differ.

A harness built with `perf-hook-checkpoint-memory` takes a memory sample at each
checkpoint, tagged with the checkpoint's index, label and attempt. A sample is
complete when no pane was skipped as contended. A partial sample is retried every
50 ms, at most ten attempts within 500 ms of the first; the window is checked
before each retry, so a late turn takes no sample. The checkpoint, managed or
not, moves on only when its footprint (managed runs) is answered and its
sampling is complete or out of attempts. `result.json` records
`checkpoint_memory` (`supported` or `unsupported`) and, per checkpoint,
`sampling`, `attempts` and `last_attempt_complete`.

The short S12 plan asks the App's covered-window trim hook about the measurement
window on the first turn the App holds `Occluded(true)`, delivered natively on
macOS or by the 2 s fallback; when the covered hold ends first, the hook is never
called. Windows reports no occlusion, so there the harness delivers
`Occluded(true)` before the hook and `Occluded(false)` on uncover itself. The hook
step neither waits nor changes the plan, so both sides run the same protocol.
`result.json` records the outcome as `hooks.trim`: `not-reached` (the plan asks
for no trim, or the hold ended first), `unsupported`, `skipped` or `trimmed`,
plus `trim_experiment` (`s12-short-trim` for that plan, else null) and
`trim_seq_after_hook` (the hook's trim number, null unless it trimmed). A build
without `perf-hook-trim` reads `unsupported`: the run is an untrimmed baseline.
`unsupported` leaves the memory reading as it is: a valid measurement stays
numeric, and `unsupported` neither invents a zero nor makes a valid reading
unavailable. A real zero, or checkpoint sampling that is unavailable for another
reason, can still appear. An older harness writes no `hooks`; a result that names
any other outcome is refused.

In that experiment the `covered` memory rows follow the trim. A side whose hook
trimmed counts only a sample that reads `trimmed=true`, names `hook` or
`scheduler` as its source, and carries a `trim_seq` at least
`trim_seq_after_hook`: an older or untrimmed sample reads `n/a: stale`, and a
missing state or another source reads `n/a: schema`. Trim tags on an
`unsupported` side read `n/a: schema`, and so does a trim tag present on the line
with an unreadable value (such as `trimmed=bogus` or `trim_seq=-1`) on any side;
only a line with no trim tags at all is an untrimmed baseline. A side whose hook was `skipped`,
`not-reached`, or not recorded reads `n/a: trim skipped`, `n/a: trim not
reached` or `n/a: trim not recorded`, never a trimmed figure; its raw reading
stays on a separate `covered renderer_total_bytes, uncredited trim` row. A result
whose `hooks.trim` is `trimmed` must carry a positive `trim_seq_after_hook`, any
other outcome must carry null, and a trim-experiment result must record `hooks`.
Its `covered` phase reports wall time, presented frames and redraws as counts,
and CPU, never a frame rate or present interval, on both hosts. A Windows result
may carry `synthetic_occlusion = true` only for this experiment.

Two kinds of run stop the comparison at once with exit 1 and are never
retried: an unresolved cleanup, and a provenance failure, a result whose
`managed` is not true or whose harness hash is not the hash the script passed
(a standalone run or another harness's). Two more end only their variant, which
is recorded incomplete with the reason while the next variant still runs: a
schema failure whose result shows a settled teardown, and a refusal.
`classify_outcome` in `perf-compare.py` checks for all of them before any
retryable reason, in this order, so a run that has one is never retried even
when it also has a retryable problem:

1. an unresolved cleanup that evidence other than the result shows, such as a
   `run_step` deadline or Ctrl-C, described below;
2. a provenance failure;
3. an unresolved cleanup that the result shows or cannot rule out: a
   `finish_session` that did not settle, whatever the exit, or a schema failure
   whose `result.json` is missing, cannot be parsed or does not record a settled
   `finish_session`, so nothing proves the run's teardown. That includes an
   exercised harness that exits invalid (3), timed out (4), blocked (5) or with
   any other code without writing `result.json`: once its App exists, every exit
   writes one after `finish_session`, so a missing one means a crash. Only a
   refusal (2) ends before the App exists;
4. a schema failure of a run whose teardown settled: a `result.json` that does
   not match the result schema. This holds however the harness ended, including
   a harness timeout (exit 4) and a block (exit 5). Once `run_step` has reported
   PASS with exit 0, so the exit can be trusted, a result whose status is not
   `valid` is a schema failure too, and a missing `result.json` (unless the
   harness printed `NOT_EXERCISED`) is one whose teardown nothing proves;
5. a refusal: the harness refused the run (exit 2), for example over an unsafe
   inherited setting or a scratch directory that already exists.

Every other invalid run is retried, at most 3 times per side. That includes a
run whose harness exits 0 while `run_step` reports a status other than PASS,
TIMEOUT, or INTERRUPTED, and one whose harness exits 4 at its own deadline, its
scenario's timeout. A head out of retries fails its variant, whose later sets
then do not run; a base out of retries is blocked and the head still runs. One
case ends sooner: when base and head both fail the same way, with a harness
timeout (exit 4) or an invalidation (exit 3) that is not an occlusion, on two
consecutive attempts each, that is after one retry a side, the variant ends at
once and its remaining runs and sets are skipped. The runner cannot cause those
two kinds, so more retries would only spend time. Every other kind, such as
focus, display, renderer, session or font, keeps the per-side budget, because
the runner can cause it. A variant whose sides fail alike has no comparison
evidence; that does not prove a harness defect. A `run_step` deadline (status TIMEOUT) or a `run_step` interrupted by
Ctrl-C (status INTERRUPTED), by contrast, is an unresolved cleanup: whatever the
harness's exit, the comparison stops with exit 1 instead of starting its next
attempt. `run_step`'s deadline is 30 s past the harness's own deadline, at or
just before the point where the harness's watchdog would abort the harness.

Failure is tracked per variant, across its timed, laps, counters and alloc
sets. `comparison.md` is written as soon as the comparison starts, opening with
`**Comparison preparing:**` and the step in flight (resolving the refs,
building and listing both refs, selecting the variants), and rewritten at each
step. `run-identity.json` follows once both refs are listed, before the first
run, because perf-flags refuses a run whose artifacts hold an incomplete
identity. Both are rewritten after every variant and written again on every
exit path: a failed step, a stop, an error, and SIGINT or SIGTERM, which a
cancelled GitHub job sends before SIGKILL. The first such signal ends the run or
build in flight as Ctrl-C does, and a later one cannot cut the report short;
each file is replaced through a sibling file, so a kill mid-write leaves the
previous copy whole. Until the last variant, `comparison.md` opens with
`**Comparison in progress:**`; after a stop it opens with
`**Stopped comparison:**` and the reason, and a stop before measuring also names
the step it stopped in. Its tables keep the format of a
complete comparison and hold only the variants measured. An `Incomplete`
section after the PR table names each variant without a complete comparison and
why: a set that ended without its runs, a failed or blocked head, a variant not
measured, and with `--require-base` every other gap. Any incomplete variant
fails the comparison, with exit 1, or exit 3 for a head that is only blocked
without `--require-base`.

The harness reports the display that shows its window: its name, refresh rate,
and scale, not its resolution. Each run's display must match the comparison's
reference display in every field both reported; a field that either left null is
not checked, and the reference takes a field it lacked from a later run. A
mismatch makes the run invalid, and the run is retried; the reason names both
displays and the fields that differ.

On macOS, `perf-compare.py` judges focus from outside the measured process, sampling the
front application with `lsappinfo`. A run in which the harness became the front
application while another application was front is invalid, and so is a run
with a failed sample. Activation is not theft on a host with no front
application. On a GitHub-hosted runner (`GITHUB_ACTIONS=true` and
`RUNNER_ENVIRONMENT=github-hosted`) no user holds focus, so the smoke and a
comparison there record the activation instead, and a failed sample still fails
the run ([Local Gate](Local-Gate#performance-scenario-smoke)). A self-hosted
runner or a desk keeps the strict check. The script's output names the focus
rule once per comparison, with the runner variables it read.

After every run, including one killed at its deadline, the script cleans up the
processes of each terminal session through a per-session anchor process. A shell
leads its own session, which a process-group kill does not reach, and the anchor
keeps the session id from being reused until every member has been signalled.
In the smoke's deadline case, the script signals the harness only while that
process still has the pid and start time recorded when the harness was
accepted. The case passes only when `run_step` itself then reaped the harness:
status FAIL, exit `-9`, and no process-group member left. Only that planned kill
skips the schema and `finish_session` checks, since its result is expected to be
missing or partial; any other outcome after the signal fails the smoke.

Cleanup ends with a final scan that revalidates every session record that was
never acknowledged, rejected ones included. A record with a valid anchor gets
the normal cleanup; otherwise the session's members are listed as survivors in
`cleanup.json`, and none is signalled. An unresolved cleanup stops the
comparison with exit 1. Evidence other than the result shows most of its
causes: survivors, session members without a valid anchor, process-group members
that outlived the harness or could not be counted, a `run_step` deadline or
Ctrl-C, and a harness exit that `run_step` never collected. At its deadline or on
Ctrl-C, `run_step` kills and reaps the harness without counting its process
group, so the reason says that either the group was not counted or a process
outside it held the output open; either way a process that outlived the harness
goes unmeasured. A harness whose exit `run_step` never collected may still run,
so its process-group count measures nothing. The result shows the
last causes: a `finish_session` that did not settle, or a schema failure whose
result cannot show a settled one. They are read after the provenance check,
whatever the exit, and before any retryable reason or a variant-local schema
failure, so such a run is never retried as an occlusion and never ends only its
variant.

### Isolation checks

A run must leave the user's SonicTerm state alone. Every comparison run and
every smoke case snapshots `~/.sonicterm` before and after the run, and a
sentinel file marks the run's start. A new, changed, or removed file there
invalidates the run, or fails the smoke. Changes that belong to another
SonicTerm instance are the exceptions:

- breadcrumb files named for another process: a breadcrumb file is
  `breadcrumbs/breadcrumbs-<session id>.log`, and the session id includes the id
  of the process that writes it;
- daily-log growth or log removals while another SonicTerm instance is running.

`.DS_Store` is ignored. The harness logs its scratch path at startup, so a log
misdirected into `~/.sonicterm` is recognized as the harness's own.

The check only reads. For a symlink under `~/.sonicterm`, it records the link's
target text and the target's size and mtime, so a write through the link counts
as a change; for a dangling link, it records only the target text. It walks
symlinked directories too, each real directory once, so a cycle ends, and it
stops at 200,000 entries or 32 levels. When a target is unreadable or the walk
stops at that bound, the check is unresolved: `home-check.json` records
`"unresolved": true`, and the run is invalid, or the smoke fails.

### Reading the table

The script prints the pull-request table, one row per scenario and metric, with
the columns Scenario, Metric (unit), Baseline, PR, and Change.

- Frame-level metrics, such as the interval between presents, pool the samples
  of all valid runs into one median and nearest-rank p95, and also show the
  min–max of the per-run medians and p95s.
- Run-level metrics, such as CPU time, show the median and min–max of the runs.
- The noise floor is that per-run spread, never the extremes of pooled frames; a
  change inside it is noise.
- `n/a` marks a field the base does not report, and `blocked` marks a scenario
  the base cannot build or run, with the error.
- `failed` marks a head out of retries. A set that ended without its runs (a
  shared failure, a schema failure, a refusal, a set skipped after its variant
  ended, or a stop) has no row; the `Incomplete` section names it and why.
- Memory at a checkpoint comes from that checkpoint's own tagged `memory
  snapshot` line, plus a macOS `footprint` reading;
  [Logging](Logging#aggregate-snapshot-at-info) describes the line. The
  authoritative sample is the complete one with the highest attempt, else the
  last partial attempt, which still counts and makes the cell add `, N partial`.
  A periodic sample is never substituted. Two complete samples of one attempt
  with different totals read `n/a: conflicting samples`, and a side whose
  harness has no hook reads `n/a: unsupported`.
  When the sample carries the grid fields, the checkpoint also gets a `grid bytes
  per pane` row: `grid_visible_bytes + grid_history_bytes + grid_alternate_bytes`
  divided by `panes_sampled`.
  When the sample carries `renderer_row_glyph_cache_bytes`, the checkpoint also
  gets that row, under the same unsupported, partial, conflicting and stale
  rules; the field is part of the totals two samples are compared by. It sums
  every renderer, so it is read against live renderers × 512 MiB and is never
  gated. A base whose lines lack it reads `n/a` while its other totals compare.
  S3's `end` checkpoint is taken 5 s after the flood in a short run (60 s in a
  full one); S7's `end` comes at least 1.5 s after the wheel stops.
  When the sample carries glyph atlas facts, each renderer it lists adds six rows
  under a logical identity, such as `end main glyph_atlas_dim (px)`:
  `glyph_atlas_dim`, `glyph_atlas_packed_pixels`, `glyph_atlas_fit`,
  `glyph_atlas_growths`, `glyph_atlas_evictions` and `glyph_atlas_max_tile`.
  A visible renderer's breakdown label is its native window id, new in every
  run, so the one the checkpoint's `atlas_readings` entry names as the main
  window is `main`; a warm renderer keeps its pool slot, `warm[slot]`; any other
  visible renderer, or every one in a run without that reading, is `visible#k`
  in label order. A `renderer_native_id` row lists each run's native id. A
  cell shows the value every run reported, or each distinct value with its run
  count, such as `evicted ×1; no_headroom ×1`. The fit is one of `256`, `512`,
  `1024`, `2048`, `no_headroom`, `does_not_fit` or `evicted`. The change
  compares medians for the four numeric facts; the fit and the largest tile have
  none. A base built before the facts reads `n/a`.
- S2 credits a keypress-to-present latency only when it can attribute the
  sample to one frame unambiguously, and reports the attribution coverage; read
  the latency together with its coverage.
- S2/default's and S2/flood's credited samples are also split at the flush publication when the
  harness is built with `perf-echo-trace` and the counter gate is on
  ([Logging](Logging#the-s2-echo-watch) defines the parts). The harness's `--list`
  declares `capabilities.latency_split_schema: 1` in every build, and its
  `latency` object then carries `split_schema: 1`, `split_count`,
  `split_reasons` and `split_coverage`. The comparison reads the capability from
  the head's list and holds both sides to it, because both run the head's
  harness; a head that predates it keeps the old latency contract. A sample that
  cannot be split names one of 22 reasons; `unsupported` means a build without
  the feature or a variant outside S2/default and S2/flood. The counters table adds S2/default
  `typing` rows: the three parts' median and p95, delivery lag p95, split
  coverage, and the reason counts with the suppressed, coalesced and `sync_open`
  counts. A base built without the feature reads `n/a (unsupported)`. The timed
  runs keep the gate off, so their samples read `arm-gate-off`.
- The harness's `--list` also declares `capabilities.echo_timeline_schema: 1` in every
  build. Every latency sample then carries `echo_timeline`: a schema-1 object for a
  credited S2/default or S2/flood sample, null for any other
  ([Logging](Logging#the-s2-echo-timeline) describes the record). The object is
  `recorded`, `unavailable` with its reason (`cfg-off`, `not-recorded`, `gate-off`,
  `no-pane` or `exhausted`) or `rejected` with its reason (`malformed-initial-permit`,
  `mismatch`, `not-taken`, `already-taken` or `no-arm-instant`). A recorded one has its
  `ordering`: `ordered`, `published_during_dispatch`, or `split_only` or `clock-order`
  with a named reason; a malformed raw record stays recorded as `clock-order`, keeps its
  identity, overflow and read information, and clears every event-dependent analysis field. An `ordered` sample splits its latency into seven integer-nanosecond parts that
  sum to it, the last split again at the App's dispatch return, with its readiness check,
  admission, permit occupancy, tick identity and flood count. The `latency` object adds
  `echo_timeline_coverage`, each population a named numerator and denominator:
  `recorded`, `ordered`, `b2`, `m4`, `m3`, `read_stamped`, `b2_of_credited` and
  `m3_of_credited`; with nothing recorded it is `unavailable`, `recorded` stays
  `0/credited`, and the analysis populations are null.
  The comparison holds both sides to the head's declaration, recomputes every population
  from the samples, and refuses a sample whose fields contradict each other, a credited
  in-scope sample with no timeline, and a timeline from a harness that does not declare
  the schema or declares it without the split schema. The counters table adds S2/default
  and S2/flood `typing` rows: each side's availability, each population's numerator,
  denominator and percentage, the change in points, and a gate row that passes when
  `ordered` is at least 80% of credited samples on each side and the sides are at most
  10 points apart, else fails, with both figures; both comparisons are exact integer
  cross-products. A side that recorded nothing reads `unavailable`, never a measured
  zero, and the gate then reads `unavailable`; a side whose harness predates the
  capability reads `n/a (no timeline)`. The timed runs keep the gate off, so their
  timelines read `unavailable` with `gate-off` when the build has `perf-echo-trace`, and
  with `cfg-off` when it does not.
- `perf-compare.py --echo-attribution DIR DIR [--echo-control NAME DIR]... [--echo-platform macos|windows]`
  applies the S2/flood echo attribution procedure, fixed before CI, to S2/flood echo timelines. It is analysis
  only: it builds and runs nothing, and takes no comparison, smoke or `--out` option. Each
  directory holds one workflow execution's downloaded perf-comparison artifacts. They are
  read through `perf-flags.py`'s validated path, the same one its flag comparison uses:
  - each artifact's `run-identity.json` (run, refs, harness, settings, capabilities) is
    validated;
  - the final set inventory is reconciled with the attempts on disk, so a side that ended
    blocked or failed accepts no run, even a valid one;
  - each accepted attempt's outcome and `result.json` are validated under the head's
    declared capabilities, and the timeline is required only when the harness declares
    `echo_timeline_schema`;
  - every classification kind must be one perf-compare writes, and each result's
    `attributed` and `total` must equal its samples' own counts;
  - every latency sample, whatever the harness declares, must be an object whose
    `latency_ms` is null or a finite number at least 0, and an integer at most 2^64 − 1, so
    NaN, infinity, a negative latency, an oversized integer or a bare number is refused
    rather than read.
  Malformed evidence is refused with exit 1. So is an identity that names no workflow
  execution: the run id must be a positive decimal GitHub Actions run id, the attempt
  positive, and `guard_api` null or a boolean. `perf-flags.py` itself still loads local
  artifacts without these. Executions that are not distinct (two directories of one
  workflow run, found by run id) or not paired are refused too: replay executions must
  share refs, harness, settings, capabilities, `guard_api` and platform, a null `guard_api`
  matching only another null. Each control, `C1` to `C5`, is given twice, paired in order
  with the replay executions. It must share the replay's base, harness, settings,
  capabilities, `guard_api` and platform, and run on its own head, different from the
  replay's and from every other control's.
  The verdict is printed as Markdown and comes from these steps in order. Timeline figures
  are exact over integer nanoseconds; step 1 reads the serialized `latency_ms`:
  - Evidence: two replay executions with identities, each side with accepted runs and
    credited samples; otherwise `inconclusive (evidence unavailable)`, naming a blocked or
    failed side.
  - Reproduction: every head run's credited-latency median above every base run's, in
    both executions; otherwise `inconclusive (not reproduced under instrumentation)`.
  - A side whose timeline recorded nothing is `inconclusive (evidence unavailable)`,
    never a zero, and an undeclared `echo_timeline_schema` is named. Keypress attribution
    and the `ordered` population must each be at least 80% per side with at most 10 points
    between the sides, else `inconclusive (population coverage)`. A
    `published_during_dispatch` share that moves by more than 10 points is named as a
    candidate.
  - Mean screen on `ordered`: Δ_total is the head's mean less the base's over the seven
    parts; zero or less is `inconclusive (mean and median disagree)`. A part is primary
    when its share of Δ_total is at least 0.5 in both executions and its median shift has
    the same sign; with none, the verdict is `distributed / inconclusive`.
  - Screens: a primary `render` is M1 (renderer work), `publication_to_frame_request` M2
    (upstream readiness). For `frame_request_to_entry`, M3 (flood competition) needs the
    mean flood services per sample to rise by at least 1.0 on `ordered ∩ m3_complete` in
    both executions. M4 (pacing) is judged in each execution on its own, on the
    tick-qualified population: the mean integrated `permit_absent_ns` must carry at least
    half of that part's Δ, and M3's condition must be false in that execution.
    `tick_to_entry_ns` is reported, but only as a description. A population below its 80%
    gate is unavailable, and where M3 is unavailable, M4 is not evaluated. Several screens
    read `combined`, each named; none reads `inconclusive (no mechanism screened)`.
  - Control confirmation: with no control runs, as on main, each mechanism reads
    `screened, unconfirmed (no control runs)`. A control's evidence and both §2 gates are
    checked before any of its figures; an empty side or an ungated one cannot confirm. C1
    to C3 confirm M1 and M2, and C4 confirms M4: a control attributes when
    R_C = 1 − Δ(control)/Δ(replay) is at least 0.5 for the part and for the total median
    shift, in both executions. M3 is at most `supporting evidence only`, because C5 is a
    broad control; support also needs every head run's samples with no flood service to
    have a lower `frame_request_to_entry` median than those with one or more.
  - Control identity is not verified: v5 V3's `sonic::perf_control` check stays in the
    experimental stack (ruling D1). A control named on the command line is trusted to be
    that control, so every attribution and support reads `control identity unverified`.
  Exit 0 means the evidence was read, not that a mechanism is confirmed.
- The harness's `--list` also declares `capabilities.phase_kinds: 1`. Every
  phase then records its `kind` (`sustained`, `transition` or `hold`); a
  transition records its `endpoint` and exactly one of `completion_ms` or
  `completion_missing`, and the other kinds carry neither. Every phase also
  records its presentation trace from main-window `RedrawRequested` dispatches:
  `first_present_ms`, `last_present_ms`, `first_present_seq` and
  `last_present_seq` (ms from the phase's start, and the presented count) when it
  presented a frame, else `present_missing: "no-presentation"`, plus
  `nonpresenting_redraws`. `first_present_ms` is the first frame presented
  after GO. The phase that releases the roles to print (a transition that ends
  on sentinels) also records two optional diagnostics:
  `go_to_first_output_ms`, from GO to the first dispatch at which a role's
  cursor has moved from where it was when GO was written, and
  `first_output_to_present_ms`, from that output to the first frame presented
  after it. Either is absent when the phase did not see it, which is never a
  schema problem; the table shows how many runs recorded each, and no flag
  reads them. GO
  releases each role without a poll: a POSIX role blocks reading its
  `go/<role>` FIFO, and a Windows program role blocks accepting on a loopback
  port it publishes in `go/<role>.port`. Every phase also records
  `dispatch_presenting_ms` and `dispatch_nonpresenting_ms`, its redraw
  dispatches split by whether they presented, held to the same duration rule;
  the table adds `presenting dispatch` and `non-presenting dispatch` rows beside
  the pooled `dispatch` rows, so a shift in the presenting share moves neither
  (a harness without them shows n/a). The counters runs' App section adds
  `status_line_full_passes` (0 while the strip is hidden and no assistive
  technology listens) and the main window's startup step times from the wgpu
  adapter to its first pane: `startup_window_ns`, `startup_adapter_install_ns`,
  `startup_renderer_ns`, `startup_load_checks_ns` and `startup_pane_spawn_ns`.
  Deferred redraws come only from the counters runs'
  admission counters. Every duration (`dispatch_ms`, `present_interval_ms`,
  `cpu_user_s`, `cpu_system_s`) must be finite and at least zero, and no phase
  may end before it starts. The comparison refuses a list whose capabilities
  hold an unknown key or value, and refuses a capable harness's result that
  breaks any of these rules; a head without the capability keeps the old phase
  contract.
- The table reports each phase by its kind. A sustained phase keeps its rates,
  intervals and dispatch rows. A scenario whose accepted runs include one from a
  harness without phase kinds cannot be read by kind: its rows move to a
  separate Unclassified (older harness) block after the table, unchanged, and
  never enter the candidate flags. A
  transition reports `<phase> completion (ms)`: the median and range of the runs
  that reached the endpoint, how many of the accepted runs did, `single
  observation` when exactly one did, then each accepted run's value or missing
  reason keyed by its attempt directory; plus its first present, presented frames
  and non-presenting redraws, and no FPS or interval percentile. A hold reports
  its hold seconds, presented frames, redraws requested and CPU seconds only.
  The counters-only variant S1/atlas-retry gets the same kind-aware rows from
  its counters runs, in a separate Counters-only workloads section that is
  never pooled with timed rows: the recovery hold's activity beside the Atlas
  retry recovery table. Counters-only runs of a harness without kinds
  go to the unclassified block, labelled `[counters]`.
- `INFO flood CPU per MB` divides process CPU seconds from GO through S2/flood
  typing, S6/flood sweep, S3 flood or S13 typing by the parsed source payload
  in decimal MB. A finite flood needs its sentinel and exact wrapped row count;
  a continuous writer contributes two bytes per complete line. These rows
  exclude child CPU, typing echoes and CR expansion, not concurrent UI work.
- On macOS, S3 records current libproc `phys_footprint` in bytes before GO,
  during flood on existing turns at least 20 ms apart, at flood end and after
  the existing idle hold (5 seconds short, 60 full; resize precedes idle in
  S3/resize). Peak is the largest observed flood or end sample, not a lifetime
  peak. Recovered bytes = peak − idle; percent = 100 × recovered / (peak − pre)
  when peak exceeds pre. Neither is clipped. Missing samples do not become
  zeros. These informational endpoints are not the stable windows of the
  [offline soak analysis](Memory). They add no workload or candidate flags.
- When a phase-kinds harness ran, a Candidate flags section follows the table.
  Each check reads the PR against the baseline's per-run range of the same
  statistic over accepted runs: the pooled median and p95 of attributed
  keypress latencies and of present intervals against the base's per-run
  medians and p95s, and the head median of per-run FPS, throughput and
  transition completion against the base's per-run values. Latency, completion
  and intervals worsen upwards, FPS and throughput downwards; a value beyond the
  range in the worsening direction is a candidate, an improvement never is, a
  transition gets no refresh-period waiver, and holds and unlisted metrics are
  never checked. Each comparison also writes `run-identity.json`: run and
  attempt, platform, both SHAs, harness hash, settings, the flag-metrics version,
  each set's final inventory (per side, its blocked or failed status and the
  attempt directories it accepted; a blocked or failed side accepts none), and
  the capabilities the head's list declared, and `guard_api`, whether both sides
  were built with the guard-correlation take's cfg. A set with any unkinded run is
  read only as unclassified: none of its runs enters the candidate flags.
- `python3 scripts/perf-flags.py <run-dir> <run-dir>` compares two runs'
  candidate flags from their downloaded `perf-comparison-*` artifacts. Before
  computing any flag it validates every artifact's `run-identity.json`: typed
  SHAs, harness hash, settings and inventory, a flag-metrics version it
  implements, one identity per run and one setting per platform. Every
  `runs/<scenario-variant>/<dataset>` directory needs its inventory entry (a set
  blocked before any run may have none), and each set's inventory must match its
  attempts on disk: every attempt is a real directory
  with a final classification for its own side, no evidence file is reached
  through a symbolic link, and a healthy side accepts exactly its attempts
  classified valid. Each accepted attempt needs a valid, exit-0 outcome of its
  scenario and variant and a `result.json` that passes perf-compare's own result
  validator under the recorded capabilities. For Linux, `perf-flags.py` requires
  the latest Linux attempt alone to supply all three timed sets, two accepted
  runs per side. It checks `linux-display.json` and rechecks each run's
  `linux-focus.json`, `cleanup.json` and `scratch/linux-{window,go,end}.json`
  against `scratch/result.json` and `outcome.json`. Missing or conflicting
  evidence, reused measurement windows or a mismatched renderer fail validation.
  An identity written before `guard_correlation_schema` existed decodes with
  only that capability, and
  `guard_api`, read as null; an unknown or malformed capability is still refused.
  Under a declared guard contract, the identity must record `guard_api`, and each
  accepted result's phase statuses must be the one availability class that cfg
  decision and the result's counter gate allow, by the same rule the live join
  applies; a genuine cfg-off run reading `unavailable` is accepted. Every
  artifact of one run must record the same `guard_api`, compared after decoding
  and before duplicate attempts are merged, so a conflicting copy is refused
  rather than dropped unread. Anything
  malformed is refused,
  never skipped and never a traceback. The latest run attempt's inventory
  replaces an earlier one's even when it accepted nothing, so its values are
  missing, never the superseded ones. Two copies of one attempt count once only
  when every evidence file agrees; otherwise they are refused. It never parses Markdown. It prints each run's
  identity, then flags in both runs, flags in one run (the other checked them
  unflagged), and evidence missing (the other has no such check). Same-head runs
  must share their base and harness. Runs of different heads are refused unless
  `--allow-different-heads` lists their flags side by side, which never waives
  the flag-metrics version or the dataset settings. Anything not comparable
  exits 2.

With `--counters` or `--counters-scenario`, two more tables follow the timed table (and the laps table,
when run). The Frame counters table shows the counters runs of the base and the
head, one row per variant that ran the counters set, phase and non-zero counter;
[Logging](Logging#frame-and-lock-counters) explains each field.

- A count is the median of the runs' per-phase deltas, with their min–max.
- A histogram's p95 and max are bucket bounds over every run's events (`≤17 ms`,
  or `>100 ms` for the overflow bucket), never exact values; its mean is the
  summed time over the event count.
- A field ending in `_ns` is summed nanoseconds. It is subtracted, compared and
  pooled as an exact integer, and shown in microseconds with two decimals only
  for display.
- Each phase also gets the renderer's pooled render-attempt split: one row for
  every attempt and one for the attempts that carried a fallback apply. Over
  the runs that report every field of a class, the matched totals are summed
  first and then divided into shaping, rasterizing and remaining shares, with
  means per attempt, so the shares always add up to 100%. A phase in which no
  side drew an attempt reads as one row, `no render attempts`, and a side
  without the fields reads `n/a`. The details block lists each run's own split
  for every phase in which any run drew a render attempt.
- Each phase also gets derived rows, each labelled with its formula and pooling
  and printed only when some side has a nonzero denominator: the row-cache hit
  ratio `hits / (hits + misses)`, counters runs pooled; the assembly mean per
  counters run, `assembly_sum_us / Σ assembly_buckets`, exact per run with the
  pooled mean (the histogram has no exact quantiles, so its p95 bound is shown
  but never thresholded); and, for context only, shape+measure requests per
  drawn frame `shape_requests / (gpu_frames + software_frames)` and the partial
  fallback ratio `partial_fallbacks / (partial_frames + partial_fallbacks)`; and
  the tab-title reuses per assembly `tab_title_reuses / Σ assembly_buckets` and
  chrome-run reuses per assembly `chrome_run_reuses / Σ assembly_buckets`,
  counters runs pooled. A side without the fields, or with a 0 denominator, reads
  `n/a`, with no change.
- The Change column compares a count's medians, or a histogram's means. The
  Baseline column, and the change, read `n/a` when the base does not declare
  `perf-counters` (the set then runs on the head only), and for a field the
  base's older contract lacks; a missing field is not a schema failure on the
  base, but it is on the head.
- A counter that was 0 in every run on both sides is left out, and the note
  above the table says how many.
- Each checkpoint whose memory sample has glyph atlas facts adds a
  `glyph_atlas_growths, snapshot/counted` row. At each memory sampling attempt
  the harness records, in the checkpoint's `atlas_readings`, the main window's
  native label, each live window's counted `glyph_atlas_growths` since it was
  created, and the closed windows' total. Per run and live window, the
  snapshot's growths (counted since the renderer was built) must equal that
  window's counted growths from the same attempt, shown as `main 2/2`; any
  difference is a mismatch. Warm renderers draw nothing and are not compared;
  closed windows' growths are listed as `closed N`. A visible window without a
  counted figure, or a run without the reading, is inconclusive and shows the
  snapshot's sum and its phases' counted sum, since startup growth and closed
  windows make an inequality between those prove nothing. A cell names the worst
  verdict, `mismatch in N of M runs`, then `inconclusive in N of M runs`, else
  `consistent`. A head-only counters set reads `n/a` on the base.

The Counters overhead table covers S2, S3 and S13 variants with both sets. It
compares the head's counters runs with its timed runs on the timed table's metrics.
These rows do not enter the S13 contention verdict. The two sets run one
after the other, not interleaved, so a small change there can come from drift
between the sets rather than from the counters.

The counters set and both tables run on macOS and on Windows. The Windows runner
presents through GDI, so its frames count as `software_frames` and `gpu_frames`
stays 0. A counters run whose frame counts contradict the presenter its
`result.json` records is named in the note above the counters table; it is never
passed silently.

Below the table come the host block, both SHAs, the harness hash, the commands,
and the raw-log paths; post them with the table. The host block names the
machine, OS, GPU, power source, and Low Power Mode, lists each display's
resolution, logical size, refresh rate, and scale, and names the measurement
display with its refresh rate and scale.

### Scenarios

| ID | Workload |
| --- | --- |
| S1 | Idle for 60 s. Every S1 variant but `atlas-retry` requests 250×40 cells instead of 250×70: the macOS runner clamps the window to its screen at 43 rows, so with 70 rows the ref drawing the status line lost one row to it and the pair-grid check rejected every run. 40 rows plus the strip fit unclamped, so both refs measure the same grid. |
| S2 | Type 200 characters at 10 per second; keypress-to-present latency with its attribution coverage, split at the flush in counters runs. |
| S3 | `yes \| head -n 2000000`, then `cat` of a 50 MB file (throughput), then 60 s idle. |
| S4 | A visible `date` loop every 10 ms for 60 s. |
| S5 | The S4 loop in a background tab while the active tab idles. |
| S6 | A pointer sweep across the tab bar and the grid for 10 s. |
| S7 | Wheel scroll through the retained scrollback: 10,000 rows configured, 4,124 retained at 250×70 cells. Then a `settle` phase, reported separately: 1.5 s with no input (also in `--short` runs), covering the scrollbar's 600 ms idle window and 300 ms fade-out. |
| S8 | Search with dense `e` matches. |
| S9 | The first emoji and CJK glyphs in a fresh window. |
| S10 | Full-screen TUI redraw streams, played without DEC 2026 synchronized-output brackets. |
| S11 | An inline Sixel image, then a switch to a media-free tab and 120 s idle. |
| S12 | Three panes with full scrollback plus the warm window, then the window covered for 90 s and uncovered. Requests 250×40 cells, as S1 does. |

| Variant | Workload |
| --- | --- |
| `S2/flood` | S3's flood runs in the first pane while S2's typing goes to a split pane's shell. |
| `S2/glide` | macOS only, one short run a side. S2's typing with `cursor_animation = "smooth"` in the scratch config, so every echo glides the cursor to its new cell. The counters set's `damage_permille_sum` over `damaged_frames` is the share of the surface a glide frame repaints. |
| `S2/keys` | Windows only, two short runs a side. S2's typing with a `WM_KEYDOWN` and `WM_KEYUP` posted to the measurement window for each character instead of committed text, so the message queue, winit's translation and the App's key handler run as for a pressed key. It does not measure the keyboard or the display. |
| `S2/spawn` | Release and adjacent comparisons on macOS only. S2's typing with a tab opened through `Action::NewTab` after every tenth character, then `Action::ActivateTab(0)` back to the typing pane, so each pane is created on the event loop while that character's echo is pending. The counters set reports each creation as `pane_create_ms`; the echo p95 and p99 against `S2`'s are what creating panes cost typing. |
| `S6/flood` | S6's pointer sweep during an S3 flood. |
| `S6/selection-drag` | On a screen of static dense text, a repeated press, move across the grid, and release for 10 s, inside the grid area only. |
| `S6/rest` | The role prints a URL and the absolute path of a file it creates, then streams `date` lines inside a scroll region (DECSTBM) that starts below those rows. The pointer rests on the path row for a 1 s `warmup` and a 10 s `rest` phase, so the hovered rows stay unchanged while other rows stream, then on a streaming row for a 10 s `tail` phase. Each parked phase starts only when the fixture is displayed on the live primary screen and the pointer resolves to its own cell (a path cell for `warmup` and `rest`, a streaming-region cell for `tail`). Each must present frames and see the streamed rows advance while its screen, viewport and fixture rows stay the ones it started on; a repaint of a fixture row, even with the same text, makes the run invalid. `tail`'s pointed row must change. With counters on, `rest` must hit the hover cache and run no detection and submit no probe after warm-up, and `tail` must run detections. The hover counters are App counters a base older than them lacks, so the comparison gives head-side counter evidence and a both-sides timing and CPU comparison, not a before/after detection delta. |
| `S8/history`, `S8/dense-stream` | On both hosts, `full` runs the head harness on both refs with timed and counters sets, capped at two short runs per side and set; `release` also runs the timed set. The dense single-edit `S8/default` stays separate. |
| `S10/sync` | S10's redraw streams with each frame wrapped in `ESC[?2026h` … `ESC[?2026l`. |
| `S1/gdi`, `S5/gdi`, `S11/gdi` | Windows only: the scenario with `[appearance].software_render_mode = "force"`, presenting through GDI. |
| `S1/wgpu`, `S5/wgpu`, `S11/wgpu` | Windows only: the scenario with `software_render_mode = "off"`, presenting through wgpu without degrading. |
| `S11/release` | The image, then a switch to a media-free tab until the first frame after the switch presents (5 s bound), a 65 s hold from that frame (never shortened), the `released` checkpoint, whose memory reading counts only from a sample at least 30 s after that frame (`fresh_after_unix_s`), then a switch back until a frame with an image atlas item presents (10 s bound). |
| `S1/role-exit` | Windows only: the role's program exits 1 right after GO, which must end the run invalid; the smoke uses it. |
| `S1/atlas-retry` | Counters set only: selected without the counters set (no `--counters`, or a `--counters-scenario` that leaves it out) it is refused at the command line, and on a head without `perf-counters` before measuring. After 70 static rows settle, 8 recovery episodes of four forced frames each: A retries an injected glyph-atlas change, B is the first presented recovery, C and D redraw the unchanged scene. `result.json` records each frame's counter deltas as `atlas_recovery`, and the comparison adds an "Atlas retry recovery" table that sums each frame's row-cache misses and hits, shaping requests and attempts over the accepted counters runs. A scene change after settling invalidates the run with a reason that names the changed field with its settled and read values (titles escaped to ASCII), or, for row text, the first differing row. Settling also waits until the App has applied two foreground samples that each name a process and were taken strictly after the final process was observed (the sentinel on Windows, a completed harness lookup naming `sleep` on macOS), the latest naming that process and the read title equal to the one it gives. A missing or cleared sample restarts the count, an unmet barrier expires the attempt at the 10 s settle bound with a reason naming the unmet condition, and a custom tab title makes the attempt invalid at once. The harness log gets one `atlas-retry evidence` line at settle and one at failure, each taken from the reading the judge saw: the compared titles and the App's applied foreground sample captured with that reading, the role's leader pid, the cumulative title and foreground counters, and the harness's own foreground lookup, labelled separately with its own time, plus the final-process lookups' count and total time and the instant the final process was observed. |
| `S1/status-line`, `S12/status-line` | The scenario's default plan with `[status_line] enabled = true` in the scratch config; `S1/status-line` instead starts with `print`, which prints 5,000 lines of 250 columns (1,443,893 bytes), one OSC 8 link per line, with `history` and `size` listed and 10,000 history rows requested. Each numbered prefix is followed by the printable ASCII range in two foreground colors. Even after cold packing, the linked cells exceed the 24 MiB byte budget before the grid reaches its cell limit. The sentinel marks `print` completion. With history counters enabled and supported, the probe allows up to 1 s from that sentinel for normal strip sync, without forcing a redraw or shortening `idle`. `History: trimmed` must appear exactly once in the strip state (`status_line_history_shows`). Strip redraws must not exceed samples plus appearances plus one. After `idle` it adds `select`, a drag that selects text, and `selected`, a hold on that selection (2 s each under `--short`, 10 s otherwise). With counters on, `select` must count the selection at least once and read at most 200,000 cells per count (`status_line_sel_counts`, `status_line_sel_cells`), and `selected` must not count again. Last, `input` types 10 characters into the shell at 10 per second and settles 1 s; with counters on, `Input: held` must never appear (`status_line_held_shows`) and the strip may redraw only for a sample, so the outstanding-work checks typing arms present nothing. Then `glyphs` clears the line and, on a POSIX role, prints U+0378 (unassigned, so no font covers it) with `printf`; a Windows role types the character. With counters on, `Glyphs:` must appear at most once (exactly once on a POSIX role, `status_line_glyph_shows`) and the strip may redraw only for a sample or that appearance. Then `held` clears the line and, on a POSIX role, runs `stty raw -echo; sleep 1; head -c 262144 >/dev/null; stty sane` and pastes 256 KiB 0.3 s later (the scratch config sets `held_after_ms = 250`), so the writer blocks behind the stalled reader; with counters on, `Input: held` must appear exactly once there and hide once `head` reads the paste. A Windows role, whose shell cannot stall its reader, only presses Enter, and any side requires `held` to appear at most once. A base without the status line ignores the table and runs the plain plan. `S12/status-line` ends with `program`, after `uncovered`: a POSIX role prints an `OSC 9;4` set to 40, then a burst of 50 and 70 printed 100 ms apart inside the 250 ms taskbar interval, then an OSC 9 and an OSC 777 notification in one write, then the clear, each step 300 ms or more after the last, and settles 0.7 s; a Windows role, whose `cmd` cannot print ESC, only presses Enter. With counters on, the strip may redraw only for a sample, each notification batch at most one toast redraw (`program_notify_events`, `program_toast_redraws`) and each progress change at most one surface delivery (`program_progress_events`, `taskbar_progress_deliveries`); on every role the windows may present at most one frame per strip redraw, strip sample and toast redraw plus six per committed step (its echo, output and prompt), with cursor blink turned off in a status-line run's config; on a POSIX role the set, the burst and the clear must reach the App, every batch must be redrawn once, and the windows must present at least as many frames as toast redraws. With `perf_taskbar_progress_api` on, the counting surface's record must hold 40, the burst's 70 (50 may be absent when the PTY merged the burst into one read), then the clear last, no two deliveries closer than the interval, and as many values as `taskbar_progress_deliveries`; with it off the phase still runs without these delivery checks. A side whose App has no program counters is checked only for the strip. With counters on, each hold phase is checked against the strip's idle contract from the App's `status_line_samples`, `status_line_wakes` and `status_line_redraws`: in `idle` and `uncovered` at most one sample per 2 s interval plus one, no wake without a sample, and no more strip redraws than samples plus one; `uncovered` takes at least one sample; `covered`, when the App received `Occluded(true)`, at most one sample and one wake. A broken contract makes the run invalid. A side whose App has no status line counters is not checked. |
| `S13/default`, `S13/sustained-4` | Multi-pane contention: role 0 runs `SustainedFlood` (`exec yes`, or the Windows program's unpaused `y` writer), which never sleeps, so its parser is busy for the whole run. Every pane spans the window's full width, stacked: `default` is that pane above one idle pane in a window two panes tall, `sustained-4` four equal rows in a window four panes tall (split down, then split each half), so the panes differ only in count. Both type 300 characters (600 full length) at 10 per second into idle role 1, then hold `tail` 5 s (10 s full) and idle to GO + 60 s. Every S13 layout, wide ones included, delays character n's deadline by (23 × n mod 53) ms past the 10 per second grid anchored at the first injection: each run of 53 characters visits every offset from 0 to 52 ms once, consecutive deadlines are 70 or 123 ms apart, and typing ends at most 52 ms later, so injections spread across presentation phases instead of repeating one phase of a frame period that divides 100 ms. Other scenarios keep the plain grid. S13 types in input order: a character due by the end of the App's `new_events` forward is typed in that turn's `new_events`, before the turn's redraw, as native input precedes it. A prompt the turn's own scan finds, a sample still open as the turn starts, or a character that comes due later is typed by `about_to_wait` as before, and S13 types at most one character per loop turn, so a late loop catches up one character per turn. Other scenarios type only in `about_to_wait`. Each S13 latency sample also records `inject_phase_ms`, the injection's ms from the typing phase's start, the same origin as `first_present_ms` and `last_present_ms`, on credited and uncredited samples alike; other scenarios' samples omit it. `result.json`'s `contention` records every role pane's actual grid as typing ended and, for `typing` and `tail`, the flooding pane's own progress: every 100 ms the harness reads its scrolled-line count, waiting at most 2 ms for the parser, and from each phase's start to its end the longest stretch with no reading that advanced (an unobserved start or end, busy-only looks and a stall all count). The comparison's S13 section reads each variant's head counters runs, and gives no verdict unless each has at least 200 samples, the miss attribution, `vt.parse_bytes` of at least 1 MiB in `typing` and in `tail`, both phases watched with no stretch over 1 s without progress, and flooding and typing panes of the same grid within one cell per axis (a split's rounding: stacked panes in a 17-row window get 8 and 7 rows). Each `typing` run needs whole-window collections. The public native adapter uses guards: count one `window.parser_lock_wait_us` sample per collection, including failures. The failure count is the sum of `contention_parser`, `contention_images` and `contention_budget_expired`. For snapshot evidence, use `snapshot_collections` instead. Failures are the sum of `snapshot_pending` (missing a compatible committed view, including a media boundary mismatch) and `snapshot_image_misses` (busy visible image store). They are disjoint subsets, not extra attempts. Older bases without the snapshot counters report them as unavailable, not zero. Snapshot runs require a complete, empty window wait histogram and zero guarded misses. Missing counts, no collections or mixed methods within a run, across runs or across variants give `no verdict`. Pool counts per variant. With valid evidence the result is `unchanged` when the 4-pane p95 is at most 110% of the 2-pane p95 and `100 × failures < collections` for four panes; otherwise it is `not unchanged`. Exactly 1% fails, regardless of display rounding. |
| `S13/wide-8`, `S13/wide-16`, `S13/wide-32` | Release comparisons only (the macOS smoke also opens `wide-8`, as a functional check). Every S13 layout's row also reports the typing phase's VT `parser_lock_wait_us` and `parse_us` p95 as bucket bounds, `n/a` for a base older than them; neither enters a verdict. Spill disk use is not sampled here: the harness also builds on the previous release, which has no spill pool; the Memory Usage report and the `pty queues` log line carry it. On macOS, role 1 sets raw mode with terminal echo off, prints `perf$ ` and runs `/bin/cat -u` so each key echoes once at the predicted cell. A shell editor can fold the line and move the echo. Both refs use this role. Compare these latencies only with other raw-echo runs, not shell runs. Windows and stacked layouts use the shell. The same flood, typing cadence and phases as `S13/default` run in an equal grid four panes wide and 2, 4 or 8 rows tall, each pane 30 columns by 5 rows in a 120-column window (40 rows at most, below the macOS runner's clamp), built only from splits and directional focus moves that end on role 1. The S13 table adds a `Scaling` row. All layouts in the report must use the same collection method or the result is `no verdict`. With valid evidence the result is `scales` unless any layout fails at least 1% of its collections by exact count or its p95 grows more than 10% per doubling; a layout that recorded other than its 8, 16 or 32 panes, panes that differ by more than one cell from any other pane of any layout (a host may size the window differently, as long as every layout gets the same pane; one macOS host gave 31x3), fewer than 200 samples or a stopped flood gives `no verdict`, so pane count is the only thing that doubles. The result is reported, never a release gate. |
| `S3/history` | Release comparisons only, on macOS. S3's flood with `[terminal] scrollback = 100000`, more than the per-pane cell budget holds, so the budget alone bounds history and every budget trim runs during the flood. Its result records `scrollback_rows_retained`, the history depth the pane kept when the flood ended. |
| `S3/resize` | Release comparisons only, on macOS. S3's flood with `[terminal] scrollback = 10000`, which the per-pane cell budget clamps (`scrollback_rows_retained` records the depth kept), then a `resize` phase: 20 native window resizes at 10 Hz, alternately 80 px narrower and back, each a real `request_inner_size` the window answers with `Resized`, so every grid resize passes over the flooded history. The counters set reports each resize's parser hold as `resize_hold_us`. |
| `S11/kitty-placeholders` | macOS only, two short runs a side. `print`: one pane transmits 128 8×8 kitty images, places each virtually four times and draws those 512 placements as four-cell Unicode placeholder runs, 24 to a row over 22 rows, so with the lines around them all fit a 125×30 grid, the smallest a macOS host clamps this window to (every command quiet). `typing`: 50 characters typed below the rows, so each typing frame decodes the rows and resolves every run against 512 placements. `cap`: a shell line adds placements 5 to 8 of every image, filling the pane's 1,024-placement cap, and one more, which the cap refuses. At the end of `print` and `cap` the run records `kitty_receipt` (images, placements, resolved runs, and whether the placements are exactly the planned pairs) and is invalid unless it holds 128, 512, 512 and then 128, 1,024, 512, all exact. On a head that times the kitty store, the counters set's `kitty_store_hold` must also count 640 commands in `print` and 513 in `cap`, the refused one included. `kitty_store_hold` exists only on a head with that instrumentation; a base before it compares `cap` by its duration and CPU. |
| `S11/burst`, `S11/burst-text` | Release comparisons only, on macOS. `burst` prints ten OSC 1337 inline PNGs of about 2.2 MiB, each followed by 100 numbered lines, on one pane; the first is 2,048 pixels wide, past the 1,024-pixel render cap, so its decode also resizes. `burst-text` prints the same lines alone. The counters set reports `media_decode_dus` and the decode counts; its print phase against `burst-text`'s mostly measures payload size (about 29.8 MB against 80 KB), so decode cost is read from `media_decode_dus`. Decoding stays on the pane's VT worker, which keeps image and text in stream order. An image past the cap pays a Lanczos3 resize there, during which only that pane parses no text; the cost grows with the source's pixels. Over ten attempts the nearest-rank p95 is the slowest one, so the oversized image always sets it. |

`S8/history` requests 80×24 cells and retains a seeded 2,048-line PTY fixture. `edit-only` extends a primed query at rest. `revision-only` releases a fixed five-line output burst without editing. After re-priming the same starting query, `revision-edit` commits the same extension after the cursor moves past the second burst’s final marker line but before a redraw can refresh the old query. The marker text alone is not enough: its newline can arrive separately and scroll the grid again. These are bounded bursts, not a continuous flood. Each case waits at most five seconds for a fresh main-window present whose painted search field matches the query and current/total badge and whose ordered row/column spans and selected match agree with the fixture. A missing result invalidates the run.

`S8/dense-stream` uses the same cases and requested size, but each of the 2,048 seed lines starts with one match and history holds 1,024 rows. Both output bursts must evict rows. The probe waits for the cursor to move past the seed sentinel and each burst marker. The final newline can arrive separately and evict another row, so marker text alone cannot start an edit or verify a burst. The active pane must follow live output on the primary screen at the actual startup grid size. The native grid can differ from the request; the two refs must agree. A revision alone keeps focus on the same text as its row moves. An edit selects the first live match. Each receipt adds the eviction delta, remaining seed matches and matches visited for rebasing. The table separates evictions and rebase work from matcher visits. See [Logging](Logging) for stamp checks.

The `edit to first correct present` rows start at the IME commit; the revision-only row starts at the PTY trigger, so it includes output delivery. Phase completion also includes setup and, for `revision-edit`, waiting for output before the edit. The table shows milliseconds, sample counts and per-run ranges, plus full scans and rows scanned on **both** refs. Counters separate parser acquisition wait, lock hold, old-query preparation, new-query application, and preparation for redraw including off-lock matcher turns; p95/max are histogram bounds with event counts. A missing base counter is `n/a`, not zero. Search receipts contain only counts, a frame sequence and relative elapsed time. The comparison records presenter, hardware and compared SHAs separately.

The pull-request perf pipeline runs `S2/flood`, `S6/flood`, `S6/selection-drag`,
`S6/rest`, `S1/atlas-retry`, `S1/status-line`, `S8/history`, `S8/dense-stream`, `S12/status-line` and `S13/sustained-4` by name on macOS and Windows: the `full` and `release` profiles run every one, and `core` runs `S2/flood`, `S6/rest` and `S13/sustained-4`; [What CI measures](#what-ci-measures) describes the profiles.

Every scenario's final memory checkpoint comes at least 60 s after GO, when the
harness releases the workloads (5 s with `--short`, which the smoke uses). Most
scenarios end with an idle phase that lasts at least until then; S4 and S5 end
instead on their 60 s stream phase, with the `date` loop still running, and S12
ends on its 10 s uncovered hold. The memory figures come from that final
checkpoint, plus S11's and S12's intermediate checkpoints. Shell workloads run
from scripts that the harness generates in the scratch directory. Generated
content, such as scrollback text, dense search text, emoji and CJK lines, TUI
redraw streams, and the Sixel image, comes from hashed fixtures, so both sides
receive the same bytes.

On macOS, short `S10` and `S10/sync` runs use one writer per stream. After GO,
the role script runs a scratch link to its own harness with no arguments and
`SONICTERM_PERF_S10_PLAYER` set to `default` or `sync` for that command only.
The writer checks each of the 300 frame files against its generated bytes,
flushes it, then waits 16 ms, including after the last frame. The script emits
its sentinel only on success. Startup and backpressure still count. Avoiding
per-frame process launches changes the offered rate, so compare both refs with
the same harness. Full-length macOS runs keep the 1,200-frame shell loop.

On Windows no shell script runs the workloads. The harness binary is every
pane's program: ConPTY starts it with no arguments and `SONICTERM_PERF_SCRATCH`
set to the run's scratch directory, and it reads the role's steps from
`program.json` there. The steps reproduce the role script's output: `yes` and
`cat` from the same fixtures, a UTC `date` line in the C locale's format, and the
same frames. S2's typing goes to `cmd.exe /d` with `PROMPT=perf$$$S`, which
renders the `perf$ ` prompt the harness waits for. Windows S11 prints its image
as an inline PNG in one OSC 1337 sequence, because ConPTY does not pass Sixel
through.

S11's image phase ends at a frame known to show the image. When the harness's
grid scan first sees the image registered, the harness clears the renderer's
retained frame identity (`invalidate_retained_frame` in
`crates/sonicterm-gpu/src/core.rs`) and requests a redraw of the measurement
window through the App's own output path, so the next frame assembles and draws
in full instead of being skipped as unchanged. The phase ends at the first frame
presented after the scan saw the image; if none presents within 1 s, the run is
invalid, with a reason saying no frame is known to show the image. Redraw
requests can coalesce, so the request need not add a presented frame. Both
sides of every comparison do this.

### Scenario harness

The scenarios live in the opt-in example `perf_scenarios`
(`crates/sonicterm-app/examples/perf_scenarios/`), which `perf-compare.py` builds
and runs; no shipping binary contains it.

```text
perf_scenarios --list
perf_scenarios --run <ID> [--variant <name>] [--managed] [--short] [--laps] [--harness-hash <hex>] <scratch>
perf_scenarios --run <ID> [--variant <name>] [--short] --capture-delivery <scratch>
```

| Option | Effect |
| --- | --- |
| `--managed` | `perf-compare.py` drives the run: it validates and acknowledges each session record, answers checkpoint requests with a `footprint` reading, and cleans up the sessions afterwards. A run without the flag acknowledges its own records and is marked unmanaged, so it never enters a comparison. |
| `--short` | every hold lasts 5 s, and S3 floods `head -n 200000` and a 5 MB file; the smoke uses it |
| `--laps` | the run logs at `debug`, which adds the per-frame `render_timing` line; laps runs form their own set and are never pooled with timed runs |
| `--harness-hash <hex>` | the hash `perf-compare.py` computed over the overlaid harness, meaning the example directory plus its two `[[example]]` entries; the harness records it in `result.json`, and a mismatch is a schema failure |
| `--capture-delivery <scratch>` | Windows only, for S3, S9, S10 and S11: instead of a measured run, start the scenario's role program under a 250x70 ConPTY, open no window, and write `delivery.json` (schema 2) into `<scratch>` with one check per delivery property, the S10 check adding `unseen`, `brackets` and the first 8 `unseen_markers`, beside `delivery.txt`, the delivered text it classified when it kept any; exit 0 when every check passed, 5 when one failed, 2 when refused, 1 when no record was written. It takes no `--managed`, `--laps` or `--harness-hash` |

- Each `--run` is one fresh process. `perf-compare.py` starts each run with the
  source tree that built its binary as its working directory: the side's
  worktree in a comparison, and the repository root for `--smoke`. The App finds
  the tracked fonts there, so each side uses its own ref's fonts. `asset_dir()`
  (`crates/sonicterm-cfg/src/assets.rs`) looks for `assets/` in the working
  directory and its ancestors after the packaged locations, so a standalone
  `--run` finds the tracked fonts only when it is started inside a checkout.
  After each build, `perf-compare.py` resolves the tree's assets the way
  `asset_dir()` does; they must resolve to the tree's own `assets/`, with a font
  in `assets/fonts`. If they do not, the smoke exits 1; in a comparison, a head
  whose assets do not resolve fails the comparison, and such a base is
  `blocked`. `<scratch>` is a new directory under the OS temporary directory for
  the run's config and logs, and `perf-compare.py` keeps the logs and evidence in
  its evidence directory. `HOME` is unchanged, so the shell and system font
  discovery see the real host.
- After a run, the line `Unable to load the configured primary font` in the
  `run_step` log or the run's logs makes the run invalid: the smoke fails at
  once, and a comparison retries the run.
- The harness refuses an inherited `NO_COLOR` or `RUST_LOG` and exits 2 before
  any window opens: `NO_COLOR` changes terminal colors, and `RUST_LOG` replaces
  the configured log level.
- It drives the real `App` with synthetic input only. Typing is `Ime::Commit`,
  which skips the keymap and key encoding, so only `S2/keys` measures them; pointer and
  wheel events are synthetic; tabs, splits, and search open through
  `App::run_action`. On macOS and Windows the window floats above others without taking
  keyboard focus, and any physical input to it, an unrequested occlusion, or
  focus theft invalidates a run. On Windows a pointer at rest under the opening
  window is not input; any pointer movement is.

| Exit | Meaning |
| --- | --- |
| 0 | valid run |
| 2 | refusal, such as an inherited `NO_COLOR` or `RUST_LOG` |
| 3 | invalid run |
| 4 | harness timeout |
| 5 | blocked: the run cannot measure what it names, such as a scenario this tree does not support, or on Windows a presenter its variant did not get, or a delivery check that failed; the table prints `blocked` |

On macOS and Windows a second example, `perf_scenarios_alloc`, runs the same
scenarios under a counting global
allocator and reports allocations per frame. An allocator is fixed when a binary
is built, so timed runs never use it: they use `perf_scenarios`, which, like
every shipping binary, declares no global allocator.

**Hosted Linux only.** The native POSIX harness accepts only managed, short
`S2/default`, `S3/default` and `S7/default` timing runs with the harness hash.
The driver requires full base and head SHAs and
`--require-base --short --runs 2 --scenario S2 S3 S7`. Unsupported run modes
(including `--smoke` and `--check-previous-release`) exit 2; unavailable host
or display prerequisites exit 3. Rust refuses unsupported runs with exit 2
before startup. There is no substitute workload.

- Both sides must use the same Mesa lavapipe software adapter (Vulkan on CPU,
  not GDI or hardware) on a private scale-1 X11 display with Xvfb and Openbox.
  Config and logs stay separate; `HOME` is unchanged. Both session and display
  cleanup must settle.
- Before GO the main window must have native focus and pass `has_focus()`.
  Any focus loss invalidates the run. At least one external X11 sample must
  fall wholly inside the monotonic GO-to-end interval. Every overlapping sample
  must identify the exact focused main window XID and harness PID, even on CI.
- Only fresh presentations in the measured phases count, never startup, idle
  or settling frames. S2 reconciles 200 `typing` samples with at least one
  attributed echo. S3 checks `flood` delivery: the exact wrapped row count
  between ready and sentinel, 5,642,880 bytes and the retained output tail.
  S7 must present `print`, then show retained history and return to live output
  in that order during `scroll`, with a presentation sequence for each.

### What CI measures

The `Performance comparison` workflow (`.github/workflows/perf.yml`) runs one
job graph for three profiles. `scripts/perf-shards.json` defines the macOS and
Windows matrices; the Linux job is fixed in the workflow:

```mermaid
flowchart LR
  plan["plan<br/>Plan the comparison"] -->|"base, head, length, matrices"| macos["compare-macos<br/>one job per partition, each builds"]
  plan -->|"base, head, length, matrices"| windows["compare-windows<br/>one job per partition, each builds"]
  plan -->|"full PR with base: base, head"| linux["compare-linux<br/>one full-software job"]
  plan --> result["perf-result<br/>Performance comparison result"]
  macos --> result
  windows --> result
```

- `plan` (`Plan the comparison`, `ubuntu-latest`) runs only for an eligible
  event: a manual run, or `perf` or `perf-full` being added to a pull request.
  A push starts nothing, because each comparison takes hours of runner time: to
  measure a new head, remove the label and add it again. It resolves the base and head
  SHAs once: a pull request's merge base with its head, in short runs, or the
  previous release tag with the selected one, at full length. A manual run on
  anything but a `v*` tag fails here, before any build. A manual run chooses the
  `release` profile, a pull request carrying `perf-full` chooses `full`, and any
  other eligible pull request `core`. `python3 scripts/perf_shards.py <profile>`
  checks the whole partition file and prints both matrices; a file
  that breaks a rule fails the plan, so no runner builds anything.
- Each `compare-macos` (`macos-15`) and `compare-windows` (`windows-latest`) job
  is one partition, named `<platform> before/after comparison (<partition>)`. It
  needs the plan and reads its SHAs, run length and partition from the plan's
  outputs, so a job that starts late never re-resolves a moving base. It builds
  both refs itself through the gate's reviewed build steps and runs them
  interleaved on its own runner, each from its own worktree, with
  `--require-base`. Windows installs Cairo from vcpkg, restoring CI's cache
  without writing it, and runs the same bash steps under Git Bash.
- `compare-linux` (`Linux before/after comparison (full-software)`,
  `ubuntu-latest`) needs only `plan`. It runs only for a `perf-full` pull request
  with a base, never for `core` or `release`. It uses the exact planned SHAs, overlays
  the head harness on the base and builds both examples on each side. Only
  `perf_scenarios` runs, in ABBA order (base, head, head, base). No allocation, counter or laps runs.
  Check this job's SUCCESS separately on the same head. Its measurements are
  informational; `perf-result` neither waits for it nor proves it passed.
- `perf-result` needs only `plan`, `compare-macos` and `compare-windows`. It runs with
  `always()` under the same eligibility, which it reads itself, so a skipped
  plan never lets it pass. It checks out nothing and uses no action: one inline
  step passes only when all three dependencies succeeded. Only an
  eligible run names it `Performance comparison result`. An ineligible run, such as any other label being added, skips every job. GitHub never
  evaluates a skipped job's `name:`, so its result check shows the raw name
  expression (which quotes both `Performance comparison result` and
  `Performance comparison result (not run)`), never the real name.
- A first release has no earlier tag: the plan resolves no base but still emits
  the release matrices. Their jobs skip comparison, summary and evidence but
  succeed, as do the plan and result. Linux is skipped.

Eligible runs of one pull request, or one release tag, share a workflow-level
concurrency group. A newer eligible pull-request run cancels the older run
whole; the older run's result job still runs under `always()` and fails, so a
superseded run never reads as success. Adding `perf-full` to a `perf` pull
request is such a run, so the full comparison replaces a running core one. Each
ineligible run has a group of its own, keyed by its run id, and cancels nothing.
A running release comparison is never cancelled: a newer run of the same tag
waits, and GitHub keeps one waiting run per group. Re-running an older eligible
run rejoins the group and cancels a newer one, so re-run only the newest
eligible run.

Merge evidence is the exact eligible run's `Performance comparison result` job:
SUCCESS, in the run whose head SHA is the pull request's exact head, read by
that run's id (`gh run view <run-id> --json headSha,jobs`). Never read it by
check name alone, as `gh pr checks` does: that view keeps the latest started
check of each name, so a superseded or unrelated run can stand in for the one
that counts. While a newer eligible run is in progress, for example, `gh pr
checks` lists the cancelled older run's result as `fail` until the live run's
result job finishes. A superseded, cancelled or skipped run is never counted as
success.

`--require-base` holds the base to the head's standard in every CI comparison:
a base that cannot build, list or fill a set's valid runs fails the job, and
its `comparison.md` opens with `**Incomplete comparison:**`; a comparison that
stops opens with `**Stopped comparison:**` instead ([How a comparison
runs](#how-a-comparison-runs)). Two gaps are allowed: a counters set on a base
that does not declare `perf-counters`, which still reads `n/a`, and a
diagnostic declared unavailable on both sides because its harness API cfg is
off, which runs nothing. Any other blocked side still fails, and a selection
with nothing runnable never passes.

| Profile | When | Compares | Comparison jobs | Runs | Release profile | Time |
| --- | --- | --- | --- | --- | --- | --- |
| `core` | `perf` is added to a pull request | the merge base with the head | 2 macOS, 3 Windows | `--short --runs 5 --counters --counters-runs 1`, no laps | LTO off, 16 codegen units, for both refs | within 25 minutes of the run's creation, queue included |
| `full` | `perf-full` is added to a pull request, or `perf` to one that carries `perf-full` | the merge base with the head | 3 macOS, 3 Windows, 1 Linux (`full-software` with base) | macOS/Windows: `--short --runs 5 --counters --counters-runs 2`, S9's laps with `--laps-runs 2`; Linux: `--short --runs 2 --scenario S2 S3 S7` | LTO off, 16 codegen units, for both refs | no budget |
| `release` | a manual run on a release tag | the previous release tag with the tag | 4 macOS, 4 Windows | full length, `--runs 3`, `--counters-scenario <listed variants> --counters-runs 2`, S9's laps with `--laps-runs 2` | the shipping profile | may take hours; each job stays under GitHub's 6-hour limit |

A pushed tag never starts the release comparison, because its jobs hold the
macOS runners the release needs. Start it after the release is published, when
a change needs full-length numbers:

```bash
gh workflow run perf.yml --ref v<version>
```

The selected tag must contain a `perf.yml` with the manual trigger.

In the macOS and Windows matrices, `core` runs the reviewed core variants: S1, S2, S2/flood, S3,
S6/rest, S9, S10/sync, S11, S12, S13 and S13/sustained-4, and S2/keys on Windows. `full` runs every
pull-request variant: the catalogue's variants except the release-only ones and
S1/gdi, S1/wgpu, S1/role-exit, S5/gdi and S5/wgpu, which no profile compares;
S2/glide and S11/kitty-placeholders run only on macOS, S2/keys, S11/gdi and S11/wgpu only
on Windows. `release` adds the release-only variants: S13's wide layouts on both
platforms, and on macOS `S2/spawn`, `S3/history`, `S3/resize`, `S11/burst` and
`S11/burst-text`. A release runs the counters set only for S1, S1/atlas-retry,
S2, S2/flood, S3, S6/rest, S10, S10/sync, S12 and every S13 variant on both
platforms, plus `S2/spawn`, `S3/resize` and `S11/burst` on macOS. These three
measure pane creation, resize lock holds and image decoding. `S11/burst-text`
is a timed control only. Each partition's `counters` list becomes
`--counters-scenario`. Its four
partitions a platform are each sized to about three hours from measured
per-variant release times. `scripts/perf-shards.json` lists each partition's variants,
balanced from measured per-variant times. Variants one report reads together
share a partition: S13 and S13/sustained-4 (the contention verdict), S13's
three wide layouts (its scaling rule), and S11/burst with S11/burst-text. In
`full` and `release` the partition holding S9 also runs its laps set, and each
platform's table gives its own `fallback_receive` verdict. A bare scenario ID
selects only its default variant, so every variant is named explicitly.
`scripts/perf_workflow_identity_tests.py` checks these rules on the file itself:
every variant is in the harness catalogue and runs once per platform per
profile, `release` holds `full` and `full` holds `core`, laps run only where
declared, and every variant has a set it may run (S1/atlas-retry runs only the
counters set, so its partition must give it one).

Under `--short`, `S7` is capped at 3 runs per side, `S2/flood` at 2,
`S11/release`, `S1/status-line`, `S12/status-line` and `S13/default` at 1,
and `S13/sustained-4`, `S2/keys`, `S11/gdi`, `S11/wgpu`, `S1/atlas-retry`,
`S6/rest`, `S8/history` and `S8/dense-stream` at 2. Each set takes min(requested, cap):
`S13/sustained-4` gets two timed runs and one counters run per side in `core`,
and two of each in `full`. Its repeated timed processes expose a per-run range,
not a confidence guarantee. The caps keep a pull-request profile within its budget;
a release comparison runs every variant in full. With `perf-frame-texture`, S11's
`end` checkpoint records `frame_texture_bytes`: 4 B under GDI on the head, `n/a`
on a base without the feature. S9's and S12's `end` checkpoints record the
renderer's glyph completeness: at each presented `Full` frame, and each narrow
Windows GDI frame, which misses no glyph, the renderer stores a certificate of that
frame's scene (its frame key without pane revisions and dirty generations), the glyph atlas's content stamp and dimensions, and the
distinct missing terminal and chrome characters. A later frame of the same scene
and atlas adds its missing characters and never removes one, so after partial
updates the counts are a conservative upper bound, not an exact census. The
reading is `certified` with the two counts only while the renderer still shows
that scene with that atlas; otherwise it is `unavailable` with the reason `scene
changed`, `atlas changed` or `no certificate`, and a build without
`perf_completeness_api` reads `api-disabled`. The certificate is kept in every
build: each successful presentation projects its frame key's scene, and each
`Full` frame builds the two character sets. perf-compare writes one row per
S9/S12 run and side to `completeness.json` (run id and `GITHUB_RUN_ATTEMPT`, the
run's attempt directory, measured SHA, side, platform, fixture, set and scale)
and lists them in `comparison.md`. These are perf-end rows only; helper and
real-renderer rows come from the working-set test. The combined gate steps
`perf-scenarios-harness-api-clippy` and `perf-scenarios-harness-api-tests` lint
and test the harness with this cfg on, together with every other entry. On macOS and Windows, every
profile adds the counters set, on the head and on a base that declares
`perf-counters`: `core` takes one counters run per scenario and side (a short
S13 run types 300 characters, above the contention verdict's 200-sample floor),
`full` two, and a release two for the variants whose counters it reads (a
full-length S13 run types 600 characters, so the verdict's floor still holds). The Windows runner has no GPU and no user session: its table
measures the software-rendering path, and a foreground change there is
recorded, not judged.

Each comparison job writes its `comparison.md` to the job summary and uploads
it, its `timing.json` and each run's logs and records as an artifact named for
the platform, the partition and the run attempt, so a rerun's evidence never
replaces the first attempt's. The table's details record the run length, any
release-profile override and the build command. The workflow is not one of the
required CI jobs; its table is the pull request's evidence. A pull request's
short runs, on a relaxed profile, are a quick check; the release comparison
measures the shipped profile at full length. A shared runner is noisier than an
idle desk, so read a change against an A/A comparison from the same runner type
and profile.

The `core` budget is 25 minutes, from the run's creation to its last job's
finish, queue time and reruns included; job time alone does not count.
`perf-full` has no budget. At most two macOS partitions of a run execute at once.
`python3 scripts/perf-critical-path.py --run <id>` accounts for it (`--fixture
<file>` reads a recorded run). It partitions the elapsed time into each attempt
and the waits between reruns, maps each rerun's inherited job rows to the one
attempt that executed them, and splits each attempt's chains of needs into
sibling wait, creation wait, runner queue and runtime classes (setup, build,
compare, evidence, check, teardown and gap; runs of the earlier layout also
show package and upload, download and extract), naming the zero-slack critical
path. In a run with `timing.json` the compare step splits further into prepare,
scenarios and report. A job whose attempt's artifact GitHub no longer keeps (it
keeps only the newest attempt's), or whose artifact has no `timing.json`
because the comparison stopped, keeps its compare step as one class with a
note; a `timing.json` that disagrees with the run still stops the report. An
older run without it is read in historical mode: each job's evidence is the
same-name artifact created inside its window, and its compare step stays one
class. A pull request's own comparison jobs name the profile whose budget applies, and
any other run is a `release`, which has none; `full` has none either.
`--profile core|full|release` overrides that. When the jobs name no profile or
more than one, the report asks for `--profile` and exits 2. The last job to finish in an attempt determines the critical
path (ties favor `perf-result`). Linux queue time counts even though the
aggregate does not wait for Linux. A skipped Linux job adds no time.

In the current layout, the report counts a comparison cancelled before runner
assignment as queue time from the later of job creation and dependency readiness
through cancellation, with zero runtime. It requires a completed cancellation,
integer runner ID zero, an empty runner name and step list, and identical creation
and start timestamps. The job stays on the dependency graph but adds no running
macOS job to the concurrency view. A matching artifact for that attempt stops
the report. The budget includes the final attempt’s `updated_at` tail after the
last job. A timing result never establishes that the workflow succeeded.
`--ci-run <id>` adds the macOS jobs' concurrency across the perf and CI runs, as
evidence of contention, not of a quota. It exits 0 within budget, 1 over it,
and 2 when the rows do not reconcile. The author runs it for a pull request's
evidence; the workflow does not.

The `macos-perf-smoke` gate step runs
`python3 scripts/perf-compare.py --smoke` in `macos-core` (Apple Silicon). It builds
the current tree's harness in debug, runs short cases with `--short` (S1,
S3, an S1 killed like a run at its deadline as soon as its session starts, and
S13/wide-8, whose receipts must show eight equal panes, a flood that advanced in
`typing` and `tail`, and 300 injections with a credited echo in the final 100;
see [Local Gate](Local-Gate)),
and checks only that the tree's assets resolve, the result schema, focus safety,
the `~/.sonicterm` snapshot, that the App loaded the configured primary font,
and that no process survives cleanup. It asserts no timing value, so a pass shows that the
tooling works, never that a change is faster. On Windows, the `windows-tests-runtime`
job builds the harness and runs `python scripts/perf-compare.py --smoke`: the
same three cases, S1 `wgpu`, S1 `role-exit`, and an S10/sync delivery replay
([Windows](Local-Gate#windows)). The hosted runner renders on a software
adapter, so this checks the tooling, the wgpu presenter and role-exit handling,
never timing. Linux has no scenario smoke. Every platform runs
`scripts/perf-compare_tests.py`, `scripts/perf-flags_tests.py` and `scripts/perf-critical-path_tests.py`
through `check-workflow-supply-chain.sh`.
[Local Gate](Local-Gate#performance-scenario-smoke) has the smoke's failure
rules.

## Coverage evidence and rebaselining

The per-crate floor is enforced only in the `linux-coverage` job's x86_64 Linux
container, and the macOS-only floor only on the macOS 15 arm64 runner. CI tracks
the stable Rust channel, so a new stable release, runner image or container
image can move measured coverage with no source change. Each coverage run therefore
keeps its evidence, and a floor changes only from a retained run's verified
evidence.

### Evidence artifact

The `Linux logic coverage` job uploads one artifact per run attempt whose
coverage step started, `rust-logic-coverage-evidence-<run id>-<attempt>`, after
success and after failure whenever the runner can still run cleanup steps. A
failure before that step (checkout, toolchain, cache, or the `cargo-llvm-cov`
install) leaves no artifact; its job log is the only diagnostic. The upload step
keeps 90-day retention (subject to repository policy) and
`if-no-files-found: error`, without a CI timeout override. The coverage step and
job also have no timeout overrides. A hung coverage step may consume the GitHub
Actions platform job limit and prevent evidence upload. Runner loss or cancellation
can also prevent upload. A run without the artifact is unavailable evidence:
never a complete measurement, and
never permission to rebaseline.

The artifact has this layout:

```text
rust-logic-coverage-evidence-<run id>-<attempt>/
  coverage-provenance.json
  measurement/coverage-summary.json
  measurement/workspace-metadata.json
```

The job uploads `target/rust-logic-coverage-evidence`. Staging and the checkout
pin live in `target/rust-logic-coverage-work/`, which is never uploaded.

### Contents and completeness

`scripts/rust-logic-coverage.sh` runs the phases `self-test`, `toolchain`,
`instrumented-tests`, `report`, `inventory`, and `publish`, then the checks
`subset-gate` (the 80% subset gate) and `floor`. The `self-test` phase first
pins the checkout once, before any record, in `checkout-pin.json` in the work
directory: the commit, its tree, the tree's path map, and the uncommitted
changes. Before each phase the script rewrites `coverage-provenance.json` as a
write-ahead record, and it adds the exit status when a phase fails, so a run
killed inside a phase still names where it stopped (`interrupted before the
phase finished`). A failure to write a record keeps the previous one. Before
`subset-gate` begins, that record marks the run incomplete; during `subset-gate`
or `floor`, it can describe a complete measurement whose check reads
`not finished`. When no record can be written at all, for
example because the provenance writer itself fails, the exit trap writes a
minimal record: `measurement: incomplete`, `failed_phase`, and a `failure` that
says no provenance record could be written.

The report and inventory are written into a staging directory. In the `publish`
phase, the record first checks that `HEAD`, its tree, and the list of
uncommitted coverage-relevant paths still equal the pin:

- **Drift:** the measurement is incomplete (`failed_phase: publish`), the record
  names the drift in `failure` and in `checkout_drift`, nothing is published,
  and the run fails with exit status 3. A build or a test that changes a clean
  tracked coverage-relevant file, or leaves an untracked one, before `publish`
  adds a path to that list, so it is drift too.
- **No drift:** one rename moves the staging directory into place as
  `measurement/`, and only then is the complete record written. That write is
  atomic: a hidden temporary file, which upload-artifact skips by default, then
  a rename. The subset gate and the floor then judge the published measurement,
  so a failing gate or floor keeps its files and the job keeps its failing
  status.

The check is bounded. It compares `HEAD`, its tree, and the list of
uncommitted coverage-relevant path names with the pin, not file bytes or
status, so a further change to a path already listed at the pin is not seen;
`--update-baseline` refuses a record whose `worktree_changes` is not empty in
any case. A change made and reverted between the pin and publication is not
seen, and the interval between the check and the rename is not checked.

The files appear together or not at all, and only a complete record whose
digests match vouches for them. An artifact whose record is not complete is
unavailable evidence, whatever files it holds. A run killed after the rename, or
inside the complete record's write, leaves both files beside the previous
record, which reads as interrupted in `publish`; that is unavailable evidence.

- **Complete:** the record says `measurement: complete`, carries the SHA-256
  digests of both files, and gives each check as `exit status N`,
  `not finished`, or `not run`.
- **Incomplete:** the record says `measurement: incomplete` with `failed_phase`
  and `failure`, and carries no digests. Incomplete evidence never initializes
  or changes a floor.

Every record also carries `target`, `runner` (`ImageOS/RUNNER_ARCH`),
`image_version`, `rustc_version` and the full `rustc_verbose` (`rustc -vV`),
`cargo_llvm_cov`, `repository`, `workflow`, `run_id`, `run_attempt`, `job`,
`event`, `ref`, `run_url`, `artifact`, `pull_request_head`, `report_sha256`,
`inventory_sha256`, and `checkout_drift`: the drift the `publish` check found,
as a list, and null in every other phase. `commit` and `tree` (GitHub's test
merge on a pull request), `worktree_changes`, and `tree_entries` (every path of
the pinned tree with its mode and object id) are the pinned values; nothing
re-reads them later.

### Retrieval and verification

Download the artifact from GitHub by run ID into a directory outside the
checkout, where an untracked file would count as an uncommitted change. Confirm
through the API that the run attempt matches the record, then bind the record's
`commit` to the run:

```bash
run=RUN_ID attempt=ATTEMPT
dir="$(mktemp -d)"
gh run download "$run" -R D0n9X1n/SonicTerm \
  -n "rust-logic-coverage-evidence-$run-$attempt" -D "$dir"
gh api "repos/D0n9X1n/SonicTerm/actions/runs/$run/attempts/$attempt" \
  --jq '[.repository.full_name, .path, .run_attempt, .event, .status, .head_sha] | @tsv'
gh api "repos/D0n9X1n/SonicTerm/actions/runs/$run/attempts/$attempt/jobs?per_page=100" \
  --jq '.jobs[] | select(.name == "Linux logic coverage") | [.conclusion, .head_sha] | @tsv'
python3 -c 'import json, sys; record = json.load(open(sys.argv[1])); record.pop("tree_entries"); print(json.dumps(record, indent=2))' \
  "$dir/coverage-provenance.json"
commit="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["commit"])' "$dir/coverage-provenance.json")"
gh api "repos/D0n9X1n/SonicTerm/git/commits/$commit" \
  --jq '[.tree.sha, (.parents | map(.sha) | join(" "))] | @tsv'
```

When the run published them, the report and inventory are in
`$dir/measurement/`. Continue only when every comparison holds:

- `.repository.full_name` equals `repository`, and `.path` equals `workflow`,
  `.github/workflows/ci.yml`.
- `.run_attempt` equals `run_attempt`, and the artifact name equals `artifact`.
- The attempt's `.status` is `completed`, and the `Linux logic coverage` job
  (the record's `job`, `linux-coverage`) exists with conclusion `success` when
  both checks read `exit status 0`, and `failure` otherwise.
- The record says `measurement: complete`.
- On a push run, `commit` equals the attempt's `.head_sha`. On a pull-request
  run, `commit` is GitHub's test-merge commit, and `.head_sha` equals
  `pull_request_head`.
- In both cases the commit's `.tree.sha` equals the record's `tree`, and on a
  pull request its parents include the record's `pull_request_head`.

A mismatch, a missing artifact, or an incomplete record makes the run
unavailable evidence. The offline check in `--update-baseline` proves only that
the record is self-consistent: the files match its digests, and its path map
hashes to its `tree`. These API checks are what bind the record to its run, its
commit, and its tree.

### Rebaselining procedure

1. Retrieve and verify the artifact as above.
2. Check out a tree whose coverage-relevant content equals the measured tree:
   the measured commit for a push run, or for a pull-request run the head once
   it is up to date with its base, when its tree equals the test merge's.
3. Update the floor, per crate under the same-host rule:

   ```bash
   python3 scripts/coverage-floor.py --update-baseline \
     --report "$dir/measurement/coverage-summary.json" \
     --metadata "$dir/measurement/workspace-metadata.json" \
     --baseline scripts/coverage-baseline.json --target x86_64-unknown-linux-gnu \
     --provenance "$dir/coverage-provenance.json" \
     --crate NAME --reason "CAUSE"
   ```

   For a host migration, run the same command without `--crate`. A full update
   may move the baseline to the record's host, and the reason it writes starts
   `Host migration from <old target> on <old runner> to <new target> on <new runner>.`
4. The tool appends the run, attempt, job, artifact, host, image, toolchain, and
   commit to the stated reason. The stated reason must give the cause: a
   toolchain or image change can cause a DROP, but that alone does not justify
   lowering a floor.
5. Review and commit the diff like any other floor change.

### macOS-only floor

The baseline's `macos` section holds per-file floors for the macOS-only logic in the
80% subset, measured on `aarch64-apple-darwin` by `scripts/macos-logic-coverage.sh`
in `macos-core`. The script pins the checkout before measuring and writes a provenance
record beside its report: the run, host, image, toolchain, `cargo-llvm-cov`, commit,
tree and the report's SHA-256. The job uploads both as
`macos-logic-coverage-evidence-<run id>-<attempt>` after success and after failure.

The section changes only from that verified record, as a crate floor does. Retrieve
the artifact and check its run and job through the GitHub API as above, with this
artifact name and the `macOS core gates` job, then rewrite the section alone; every
crate floor stays verbatim:

```bash
python3 scripts/coverage-floor.py macos-floor --update \
  --report "$dir/coverage-summary.json" --provenance "$dir/coverage-provenance.json" \
  --baseline scripts/coverage-baseline.json --target aarch64-apple-darwin \
  --source-root "$PWD" --reason "CAUSE"
```

`--file PATH` adds a file to the section. The update refuses a missing, local,
incomplete or drifted record, a record from another job or artifact, a report whose
SHA-256 differs from the record's, a `cargo-llvm-cov` other than the release
`scripts/pinned-tools.json` pins, and a measured tree whose coverage-relevant content
differs from the checkout. It takes the host from the record and appends the run,
job, artifact, host, image, toolchain and commit to the stated reason.

### Refusals

The checker works offline and checks integrity; each refusal names what
differs. `--update-baseline` refuses:

- a change to a baseline that names a CI host without `--provenance`; only a
  `--runner local` baseline, which CI never enforces, is written without one;
- a record whose `cargo-llvm-cov` is not the release `scripts/pinned-tools.json`
  pins;
- an incomplete record, naming the failed phase, or a record with a missing
  field;
- a record that names checkout drift;
- `checks` that do not hold exactly the `subset-gate` and `floor` entries, each
  with a status the gate script writes (`exit status N`, `not finished`, or
  `not run`), in a pair a run can produce;
- a `commit`, `tree`, or `pull_request_head` that is not a full lowercase object
  ID in the checkout's object format (`git rev-parse --show-object-format`);
- `tree_entries` that do not hash to `tree`: the tool rebuilds the nested Git
  trees in Git's name order, with modes `100644`, `100755`, `120000`, and
  `160000`, and names both IDs;
- a report or inventory whose SHA-256 differs from the record, or a report whose
  tool differs from `cargo_llvm_cov`;
- a `--target` or `--runner` that conflicts with the record;
- a record measured outside CI or by another job or workflow, or one whose
  artifact name, `rustc -vV` host, or `rustc_version` contradicts its other
  fields;
- a measured tree whose coverage-relevant source or policy differs from this
  checkout's `HEAD`, uncommitted changes in the measured checkout, uncommitted
  coverage-relevant changes in this checkout, or a baseline outside a Git
  checkout.

Coverage-relevant means every tracked path except
`scripts/coverage-baseline.json`, Markdown files, and the `wiki/` and `docs/`
trees, so only a tree that differs in the baseline or documentation is accepted.
These offline checks prove only that the record is self-consistent, not where it
came from; the API checks under Retrieval and verification bind it to its run,
its commit, and its tree.

### DROP findings and proposals

A DROP still fails CI and never produces a proposal of its own; a proposal that
another finding prints in the same run keeps the dropped floor. In CI, the DROP
message names the run's evidence artifact, the run URL, and this section. Other
findings can still print a proposed baseline, but only as a preview: floor
numbers change only through the procedure above, while not-measured
declarations and their reasons stay reviewed hand edits.
