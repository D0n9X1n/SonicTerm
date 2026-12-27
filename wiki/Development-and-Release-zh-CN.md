# 开发与发布

[English](Development-and-Release)

提交 PR 前运行下方完整本地 gate；合并前要求准确 head 的各平台 CI 成功，合并后验证
Wiki 发布。Release tag 另需授权和精确成功的 `main` CI。本地打包见[打包](Packaging-zh-CN)，
crate 职责见[Crate 参考](Crate-Reference-zh-CN)。

每个主题各有一页：

- [仓库与工具链](Repository-and-Toolchain-zh-CN) — 仓库布局、工具链、构建入口、代码约定与原生依赖维护
- [本地 gate](Local-Gate-zh-CN) — runner 如何执行每个 gate 步骤：进程组、Windows job、日志、超时、CI 一致性与各步骤说明
- [CI 与 Coverage](CI-and-Coverage-zh-CN) — pull-request 与 `main` CI job、通过的 gate 不能证明的内容，以及工作流供应链
- [发布流程](Release-Process-zh-CN) — tag 驱动的 release workflow、发布资产、已解决 issue 的来源证据与手工检查
- [Wiki 发布](Wiki-Publication-zh-CN) — Wiki 源码规则、检查器与每次合并后的发布

## 本地验证 gate

`scripts/local-gate.py` 是仓库唯一可运行、区分主机的 gate 定义。请在仓库根目录运行，并完整运行到最后：

```sh
python3 scripts/local-gate.py
```

<!-- local-gate:begin -->

| 步骤 | 命令 | 本地主机 | 类别 | 前置条件 | CI job |
| --- | --- | --- | --- | --- | --- |
| `pty-close-baseline` | `cargo test -p sonicterm-app --lib pty_close_baseline -- --ignored --nocapture` | macOS、Windows、Linux | `local` | `rust`、`native` | `macos-core`、`windows-tests-runtime`、`linux-core` |
| `source-size` | `python3 scripts/check-source-size.py` | macOS、Windows、Linux | `local` | `python` | `tooling` |
| `fmt` | `cargo fmt --all --check` | macOS、Windows、Linux | `local` | `rust` | `macos-core`、`windows-checks`、`linux-static` |
| `clippy` | `cargo clippy --workspace --all-targets -- -D warnings` | macOS、Windows、Linux | `local` | `rust`、`native` | `macos-core`、`windows-checks`、`linux-static` |
| `app-library-clippy` | `cargo clippy --locked -p sonicterm-app --lib -- -D warnings` | macOS、Windows、Linux | `local` | `rust`、`native` | `macos-core`、`windows-checks`、`linux-core` |
| `perf-scenarios-counters-clippy` | `cargo clippy --locked -p sonicterm-app --example perf_scenarios --features perf-counters,perf-hook-checkpoint-memory,perf-hook-trim -- -D warnings` | macOS、Windows、Linux | `local` | `rust`、`native` | `macos-core`、`windows-checks`、`linux-core` |
| `perf-scenarios-frame-texture-clippy` | `cargo clippy --locked -p sonicterm-app --example perf_scenarios --features perf-frame-texture -- -D warnings` | macOS、Windows、Linux | `local` | `rust`、`native` | `macos-core`、`windows-checks`、`linux-core` |
| `perf-scenarios-echo-trace-clippy` | `cargo clippy --locked -p sonicterm-app --example perf_scenarios --features perf-echo-trace -- -D warnings` | macOS、Windows、Linux | `local` | `rust`、`native` | `macos-core`、`windows-checks`、`linux-core` |
| `perf-scenarios-presented-echo-clippy` | `cargo clippy --locked -p sonicterm-app --lib --example perf_scenarios --features perf-presented-echo -- -D warnings` | macOS、Windows、Linux | `local` | `rust`、`native` | `macos-core`、`windows-checks`、`linux-core` |
| `perf-scenarios-harness-api-clippy` | `python3 scripts/harness-target.py --cfgs perf_atlas_retry_api,perf_s10_attribution_api,perf_completeness_api,perf_dispatch_timeline_api,perf_echo_timeline_api,perf_guard_spans_api,perf_taskbar_progress_api -- cargo clippy --locked -p sonicterm-app --example perf_scenarios --all-targets --features perf-counters,perf-hook-checkpoint-memory,perf-hook-trim -- -D warnings` | macOS、Windows、Linux | `local` | `rust`、`native` | `macos-core`、`windows-checks`、`linux-core` |
| `perf-scenarios-harness-api-echo-trace-clippy` | `python3 scripts/harness-target.py --cfgs perf_atlas_retry_api,perf_s10_attribution_api,perf_completeness_api,perf_dispatch_timeline_api,perf_echo_timeline_api,perf_guard_spans_api,perf_taskbar_progress_api -- cargo clippy --locked -p sonicterm-app --example perf_scenarios --all-targets --features perf-counters,perf-hook-checkpoint-memory,perf-hook-trim,perf-echo-trace -- -D warnings` | macOS、Windows、Linux | `local` | `rust`、`native` | `macos-core`、`windows-checks`、`linux-core` |
| `doc` | `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps` | macOS、Windows、Linux | `local` | `rust`、`native` | `macos-core`、`windows-checks`、`linux-static` |
| `doc-resource-features` | `RUSTDOCFLAGS="-D warnings" cargo doc -p sonicterm-resource --all-features --no-deps` | macOS、Windows、Linux | `local` | `rust` | `linux-static` |
| `authored-comments` | `bash scripts/check-authored-rust-comments.sh` | macOS、Windows、Linux | `local` | `bash` | `tooling`、`windows-checks`、`linux-core` |
| `script-identifiers` | `bash scripts/check-script-identifiers.sh` | macOS、Windows、Linux | `local` | `bash` | `tooling`、`windows-checks`、`linux-core` |
| `history-references` | `bash scripts/check-history-references.sh` | macOS、Windows、Linux | `local` | `bash` | `tooling`、`windows-checks`、`linux-core` |
| `no-raw-exit` | `bash scripts/check-no-raw-process-exit.sh` | macOS、Windows、Linux | `local` | `bash` | `tooling`、`windows-checks`、`linux-core` |
| `rust-version` | `bash scripts/check-rust-version.sh` | macOS、Windows、Linux | `local` | `rust`、`bash` | `tooling`、`windows-checks`、`linux-core` |
| `window-owner` | `bash scripts/check-window-owner-registration.sh` | macOS、Windows、Linux | `local` | `bash` | `tooling`、`windows-checks`、`linux-core` |
| `workflow-supply-chain` | `bash scripts/check-workflow-supply-chain.sh` | macOS、Windows、Linux | `local` | `rust`、`bash` | `tooling`、`windows-checks`、`linux-core` |
| `macos-gate-custody` | `python3 scripts/local-gate_tests.py RunnerTests.test_a_zombie_only_group_kill_is_refused_on_macos_and_the_step_is_still_reaped` | macOS | `local` | `bash` | `macos-core` |
| `workflow-syntax` | `actionlint -shellcheck= -pyflakes= .github/workflows/ci.yml .github/workflows/perf.yml .github/workflows/pane-snapshot.yml .github/workflows/perf-adjacent.yml .github/workflows/terminal-comparison.yml` | macOS、Windows、Linux | `local` | `actionlint` | `tooling` |
| `native-dependency-delta` | `python3 scripts/native-dependency-delta.py --with-tests` | macOS、Windows、Linux | `local` | `python`、`network` | `tooling` |
| `cargo-deny` | `cargo deny --locked check` | macOS、Windows、Linux | `local` | `rust`、`cargo-deny` | `linux-core` |
| `workspace-crates` | `bash scripts/check-workspace-crates.sh` | macOS、Windows、Linux | `local` | `rust`、`native`、`bash` | `macos-core`、`windows-tests-workspace`、`linux-core` |
| `doctests` | `cargo test --workspace --doc --no-fail-fast` | macOS、Windows、Linux | `local` | `rust`、`native` | `macos-core`、`windows-tests-workspace`、`linux-core` |
| `perf-scenarios-tests` | `cargo test --locked -p sonicterm-app --example perf_scenarios` | macOS、Windows、Linux | `local` | `rust`、`native` | `macos-core`、`windows-tests-harness`、`linux-core` |
| `perf-scenarios-counters-tests` | `cargo test --locked -p sonicterm-app --example perf_scenarios --features perf-counters,perf-hook-checkpoint-memory,perf-hook-trim` | macOS、Windows、Linux | `local` | `rust`、`native` | `windows-tests-harness`、`linux-core` |
| `glyph-atlas-working-set` | `cargo test --locked -p sonicterm-app --example perf_scenarios glyph_atlas_working_set -- --ignored --nocapture` | macOS、Windows | `local` | `rust`、`native` | `macos-core`、`windows-glyph-oracle` |
| `perf-scenarios-frame-texture-tests` | `cargo test --locked -p sonicterm-app --example perf_scenarios --features perf-frame-texture` | macOS、Windows、Linux | `local` | `rust`、`native` | `macos-core`、`windows-tests-harness-features`、`linux-core` |
| `perf-scenarios-echo-trace-tests` | `cargo test --locked -p sonicterm-app --example perf_scenarios --features perf-echo-trace` | macOS、Windows、Linux | `local` | `rust`、`native` | `macos-core`、`windows-tests-harness-features`、`linux-core` |
| `perf-scenarios-presented-echo-tests` | `cargo test --locked -p sonicterm-app --lib --example perf_scenarios --features perf-presented-echo` | macOS、Windows、Linux | `local` | `rust`、`native` | `macos-core`、`windows-tests-harness-features`、`linux-core` |
| `perf-scenarios-harness-api-tests` | `python3 scripts/harness-target.py --cfgs perf_atlas_retry_api,perf_s10_attribution_api,perf_completeness_api,perf_dispatch_timeline_api,perf_echo_timeline_api,perf_guard_spans_api,perf_taskbar_progress_api -- cargo test --locked -p sonicterm-app --example perf_scenarios --features perf-counters,perf-hook-checkpoint-memory,perf-hook-trim` | macOS、Windows、Linux | `local` | `rust`、`native` | `macos-core`、`windows-tests-harness-api`、`linux-core` |
| `perf-scenarios-harness-api-echo-trace-tests` | `python3 scripts/harness-target.py --cfgs perf_atlas_retry_api,perf_s10_attribution_api,perf_completeness_api,perf_dispatch_timeline_api,perf_echo_timeline_api,perf_guard_spans_api,perf_taskbar_progress_api -- cargo test --locked -p sonicterm-app --example perf_scenarios --features perf-counters,perf-hook-checkpoint-memory,perf-hook-trim,perf-echo-trace` | macOS、Windows、Linux | `local` | `rust`、`native` | `macos-core`、`windows-tests-harness-api`、`linux-core` |
| `macos-clipboard-paste` | `cargo test --locked -p sonicterm-app --lib app::misc::clipboard::misc_clipboard_native_macos_tests::native_pasteboard_paste_action_reaches_real_pty -- --exact --ignored --nocapture` | macOS | `local` | `rust`、`native` | `macos-core` |
| `pty-feasibility` | `bash scripts/pty-backend-feasibility.sh --check` | macOS、Windows、Linux | `local` | `rust`、`bash` | `macos-core`、`windows-tests-workspace` |
| `resource-inventory` | `bash scripts/test-resource-inventory.sh` | macOS、Windows、Linux | `local` | `bash` | `tooling`、`windows-tests-workspace` |
| `resource-baseline-tests` | `bash scripts/test-resource-baseline-evidence.sh` | macOS、Windows、Linux | `local` | `bash` | `tooling`、`windows-tests-workspace` |
| `soak-harness` | `bash scripts/test-soak-harness.sh` | macOS、Windows、Linux | `local` | `bash` | `tooling`、`windows-tests-workspace` |
| `linux-packages-tests` | `bash scripts/test-linux-packages.sh` | macOS、Windows、Linux | `local` | `bash` | `linux-core` |
| `release-assets-tests` | `bash scripts/test-release-assets.sh` | macOS、Windows、Linux | `local` | `rust`、`bash` | `tooling`、`linux-core` |
| `release-notes-tests` | `bash scripts/test-release-notes.sh` | macOS、Windows、Linux | `local` | `bash` | `tooling`、`windows-tests-workspace`、`linux-core` |
| `wiki-publish-tests` | `bash scripts/test-wiki-publish.sh` | macOS、Windows、Linux | `local` | `rust`、`bash` | `tooling`、`windows-tests-workspace`、`linux-core` |
| `logic-coverage` | `scripts/rust-logic-coverage.sh` | macOS、Linux | `local` | `rust`、`native`、`llvm-cov` | `linux-coverage` |
| `macos-logic-coverage` | `scripts/macos-logic-coverage.sh` | macOS | `local` | `rust`、`llvm-cov` | `macos-core` |
| `colr-tests` | `cargo test --locked -p sonicterm-font --lib colr_` | Linux | `local` | `rust`、`native` | `tooling` |
| `windows-warp-allocator` | `cargo test -p sonicterm-gpu --test windows_warp_allocator_baseline -- --nocapture` | Windows | `local` | `rust`、`native`、`warp` | `windows-tests-runtime` |
| `windows-conpty-forms` | `cargo test --locked -p sonicterm-io -p sonicterm-app --test windows_conpty_protocol_forms --test windows_conpty_app_smoke -- --ignored --nocapture` | Windows | `local` | `rust`、`native`、`network` | `windows-tests-runtime` |
| `msi-validator-tests` | `.\scripts\validate-windows-msi_tests.ps1` | Windows | `local` | `pwsh` | `windows-tests-workspace` |
| `windows-perf-build` | `cargo build --locked -p sonicterm-app --example perf_scenarios` | Windows | `local` | `rust`、`native` | `windows-tests-runtime` |
| `windows-perf-smoke` | `python scripts/perf-compare.py --smoke` | Windows | `local` | `rust`、`native` | `windows-tests-runtime` |
| `macos-selection-build` | `cargo build --locked -p sonicterm-app --example native_split_selection` | macOS | `local` | `rust`、`native` | `macos-core` |
| `macos-selection-smoke` | `python3 scripts/native-selection-smoke.py` | macOS | `local` | `rust`、`native` | `macos-core` |
| `macos-perf-smoke` | `python3 scripts/perf-compare.py --smoke` | macOS | `local` | `rust`、`native` | `macos-core` |
| `mcp-smoke` | `python3 scripts/mcp-smoke.py` | macOS、Linux | `local` | `rust`、`native`、`display` | `macos-core`、`linux-packages` |
| `windows-mcp-smoke` | `python scripts/mcp-smoke.py` | Windows | `local` | `rust`、`native`、`display` | `windows-smoke` |
| `perf-previous-release` | `python3 scripts/perf-compare.py --check-previous-release` | macOS | `local` | `rust`、`native` | `macos-core` |
| `windows-perf-previous-release` | `python scripts/perf-compare.py --check-previous-release` | Windows | `local` | `rust`、`native` | `windows-checks` |
| `release-macos` | `cargo build --release -p sonicterm-mac` | macOS | `release` | `rust`、`native` | `macos-core` |
| `release-windows` | `cargo build --release -p sonicterm-windows` | Windows | `release` | `rust`、`native` | `windows-smoke` |
| `release-linux` | `cargo build --release -p sonicterm-linux` | Linux | `release` | `rust`、`native` | `linux-packages` |
| `windows-target` | `bash scripts/check-windows-target.sh` | macOS | `optional` | `rust`、`win-target`、`bash` | — |

类别：`local` 步骤默认运行；`release` 步骤需加 `--with-release`；`optional` 步骤需加 `--with-optional`，且从不在 CI 中运行。

本地主机是 runner 会选择该步骤的主机。CI job 是 CI 运行它的位置，可能覆盖更少的主机，或一个也没有。

前置条件：

- `python`：`PATH` 中的 Python 3。
- `actionlint`：`scripts/pinned-tools.json` 固定版本的 `actionlint`。
- `rust`：`rust-toolchain.toml` 指定的 Rust 工具链，包含 rustfmt 与 clippy。
- `native`：平台原生构建库：macOS 上的 Cairo 与 pkg-config（`brew install cairo pkg-config`），Windows 上由 `scripts/setup-windows-cairo.ps1` 安装的 Cairo，以及 Linux 上 `linux-core` job 安装的软件包。
- `display`：供 release 应用使用的图形会话：macOS 与 Windows 上的桌面会话；Linux 上的 `DISPLAY` 或 `WAYLAND_DISPLAY`，或 `PATH` 上的 `Xvfb`（由 `mcp-smoke.py` 自行启动）。
- `bash`：`PATH` 上的 `bash`；在 Windows 上请从 Git Bash 运行 gate，使 Git 的 `bash` 优先被找到。
- `pwsh`：`PATH` 上的 PowerShell 7（`pwsh`）。
- `llvm-cov`：`scripts/pinned-tools.json` 固定版本的 `cargo-llvm-cov`。
- `cargo-deny`：`scripts/pinned-tools.json` 固定版本的 `cargo-deny`，以及用于其 advisory 数据库的网络访问。
- `network`：可访问 `scripts/native-dependencies.json` 与 `scripts/windows-conpty.json` 列出的固定上游归档的网络。
- `win-target`：`x86_64-pc-windows-msvc` 标准库（`rustup target add x86_64-pc-windows-msvc`）。
- `warp`：支持 allocator report 的 DX12 WARP adapter。
- 每个步骤还需要 `PATH` 上的 Git 与 Python 3。

<!-- local-gate:end -->

[本地 gate](Local-Gate-zh-CN) 说明 runner 如何执行这些步骤：进程组与残留进程检测、Windows Job Object 与准备阶段、
输出路径与 Git 状态、超时与 CI 一致性。

`history-references` 步骤让注释、docstring、帮助与日志文字、工作流注释和 wiki 页面只说明代码做什么、为什么
需要，以及如何防止问题。它在出现 issue 与 pull request 编号（`#1234`、`issue 1234`、指向本仓库 issue 与 pull
request 的链接）以及 CI run 或 job ID 时失败。这些内容属于 commit 信息、pull request 或 issue。测试源码与
fixture 只读取注释与 docstring，因为其中的字符串是测试数据；十六进制颜色、GUID、版本号以及指向其他项目问题
追踪器的链接都不算引用。其余每个数据例外都在 `scripts/check-history-references.py` 中列出并说明原因，
不再匹配的例外会使该步骤失败。

无论运行机器上的 `SONIC_LOCALE` 或系统 locale 是什么，`sonicterm-app` 的测试读到的文字都相同。在测试构建中
（`cfg(test)` 或 `test-support` feature，正式二进制从不启用），App 的翻译器只使用配置的 `locale`，为空时使用英语；需要其他语言的测试用 `I18n::exactly` 构建翻译器。
正式构建保持原有顺序：`SONIC_LOCALE`、`locale`、系统 locale。有一个测试会在 `SONIC_LOCALE` 未设置、`ja` 与
`zh-CN` 下重新运行无障碍与关于窗口的测试集，因此读取进程 locale 的测试在任何机器上都会失败。

## 性能对比

`scripts/perf-compare.py` 在同一台主机上用同一个场景 harness 测量两个版本，并输出前后
对比表。每个性能 pull request 都贴出这张表，数据取自其 merge base 与 head 的实测，不能用估算代替。
这张表在 CI 中由 `Performance comparison` 工作流在 GitHub 托管的 runner 上测量（见[CI 能测量什么](#ci-能测量什么)），
从不在开发者的 Mac 上测量：桌面主机正在被使用，其输入、焦点变化与负载会使运行无效或放大噪声。本地运行只说明
工具能够构建并正常工作。
Linux 只在托管的 runner 上测量，不在本地计时，也不在用户桌面上启动。
CI 的 Windows 对比表测量软件渲染路径；硬件 GPU 的数字来自本地对比（见[Windows 对比](#windows-对比)）。

### 对比相邻提交

要在同仓库的 pull request 中单独测量一次改动，请在描述里写入下面这一行。
只能写一次，行首不留空格，也不加反引号：

`perf-adjacent: <campaign> <parent> <candidate>`

将每个占位符替换为完整的 40 位小写提交 SHA。`campaign` 是当前 pull request 的 head。
`candidate` 必须在这个 head 的第一父提交链上，且晚于固定的 `v1.5.8` 提交。
`parent` 必须是 `candidate` 的第一父提交，可以是 `v1.5.8` 本身。
**先修改描述，再添加** `perf-adjacent` 标签。添加标签时就确定了本次选择。
单独推送或编辑描述不会启动测量。要更换提交对，请等本次运行结束，移除标签，修改这一行，再添加标签。

`Adjacent commit comparison` 将 `campaign` 的场景源码和两个示例声明应用到两个版本，
各版本保留自己的应用代码和功能声明。每个任务在同一台托管 runner 上交错测量两个版本。
macOS 和 Windows 的六个任务使用 `full` 配置。Linux 在隔离的软件渲染显示环境中
对 S2、S3 和 S7 每侧各计时两次。请查看各产物中的 `comparison.md`。
汇总任务检查七个任务的原始证据是否来自同一次运行的同一次尝试，不判断性能变化的方向。
如有任务失败，请重新运行**整个**工作流。head 变更后须重新选择。
此对比独立于 `perf-full` 和 `perf-pane-snapshot`，不能替代其中任何一项。

相邻提交对比的 macOS `full-2` 任务保留完整的 S2 对照，并增加 `S2/spawn` 和专用的
`S1/startup` 检查点。每个变体每侧计时五次、运行计数器两次。仅启动检查点每侧另跑两次
调试 laps 和五次分配统计。这些数据集互相独立，不混入计时样本。七个任务共需 119 组数据和
630 次有效试验。普通 PR 和发布的配置与预算不变。

`S1/startup` 启动新的示例进程，不清空系统缓存，也不启动打包应用。驱动从 `libproc`
读取存活会话首进程的创建时间，以 PID 和原生窗口编号采样 WindowServer 的屏幕窗口列表，
在每次采样前后核对进程身份。可见时间是首次观测时间，不是屏幕扫描输出时间。
`outcome.json` 保存外部证据；`scratch/result.json` 保存 Unix 时间原点和单调时钟的纳秒偏移。
时钟不符、缺少观测或 shell 未完成都会使试验无效。

四种情况分别从进程创建、`NewTab`、`NewTab` 后拆出到已验证的预热窗口，以及 `NewWindow`
开始计时。预热本身不计入复用耗时。新标签页复用原窗口。每个角色先记录带锚点的会话，
再启动 `/bin/zsh -f`。首个内容帧必须通过重绘核验，包含角色编号和本次随机标记。
单独在网格中观察 shell 自己输出的带标记提示符。二者都不等待驱动轮询。
仅当二者均已出现且会话已确认后才输入。测试工具核验首次 IME 回显，并在其他启动完成后
再次向原窗格输入。对照内容、提示符、注入、回显和原窗口延迟；结合 `pane_create_ms`
查看 S2 与 `S2/spawn` 的覆盖率、p95 和 p99。空白帧更快或将工作移到输入阶段不算改进。
汇总只查证据，不判断速度。

### 与其他终端对比

`scripts/terminal-compare.py`（需要 Python 3.10 或更高版本）在一台 Mac 上把 SonicTerm 与 Ghostty、kitty、Alacritty 和 WezTerm
作对比。`fetch` 下载 `scripts/terminal-compare.json` 中固定的版本，SHA-256 不符就拒绝，并解包到一个
空文件夹，不安装任何东西。`run` 依次打开每个终端，使用相同的网格、字体和请求的历史行数，在其中运行一个小程序。
每一轮的先后顺序都会轮换。`report` 输出包含中位数与范围的 Markdown 表格。

```bash
python3 scripts/terminal-compare.py fetch --into /tmp/terminals
python3 scripts/terminal-compare.py run --out /tmp/terminals.json \
  --app SonicTerm=/Applications/SonicTerm.app --app Ghostty=/tmp/terminals/Ghostty.app
python3 scripts/terminal-compare.py report /tmp/terminals.json
```

运行期间窗口会打开并获得焦点，因此结束前不要使用这台 Mac。工具只结束自己的程序所在的那个终端，绝不结束
同一应用的其他窗口。被对比的终端可能写入各自的偏好设置和缓存文件。网格在任何时刻发生变化、没有回复或缺少 CPU 采样的
运行会列为失败，不计入结果。表格只包含每个终端都完成的轮次，因此某个终端缺席的轮次不决定胜负；有轮次因此被排除时
会注明，没有任何完整轮次时不输出表格并报告失败。文件缺少或重复某次运行时，`report` 会拒绝；某个终端没有任何有效运行时，它会失败。

应用名称的第一个词说明它是哪个终端，因此两个 SonicTerm 版本可以在同一轮次中运行：
`--app SonicTerm=<path> --app "SonicTerm candidate=<path>"`。SonicTerm 用 `-e`、共同的网格和字体自身的行高启动，其他终端也使用字体自身的行高。v1.6.3 及更早版本
不接受命令，打开的网格也与配置不同，因此工具把自己的程序作为它们的 shell 启动，用能打开共同网格的设置，并在报告中注明。

`Terminal comparison` 工作流（`.github/workflows/terminal-comparison.yml`）在 GitHub 托管的 Mac 上对已发布的
版本执行同样的步骤。它只能由人手动启动：

```bash
gh workflow run terminal-comparison.yml -f release=v<version> -f sha256=<hash> -f blocks=10
```

该哈希是此版本 `mac-aarch64` DMG 的哈希，取自其 `SHA256SUMS.txt`。下载内容不符时会被拒绝。

加上 `-f system=windows` 并给出此版本 MSI 的哈希时，该工作流改为在 GitHub 托管的 Windows 机器上把 SonicTerm 与
Windows Terminal 作对比。工具在那里的工作方式相同，区别如下：

- `scripts/terminal_compare_windows.json` 固定 Windows Terminal 的便携版本。Windows Installer 只解包 MSI，不安装。
  `--app` 是一个文件夹。
- 两个终端都以 14 像素高绘制 Consolas。SonicTerm 按每英寸 72 点计算，Windows Terminal 按 96 点，因此两者设置中的数字不同。
- 程序的输出经过 ConPTY，它把光标位置查询留给终端回答。每个输出与回复时间都包含它的开销，CPU 与内存不包含它的辅助进程。
- 内存是该进程的专用内存。
- 托管的 Windows 机器没有 GPU，因此两个终端都用软件绘制。

托管的 Mac 没有硬件加速的 OpenGL。kitty 只能用它绘制，因此该工作流不包含 kitty（`--left-out kitty=<原因>`）。WezTerm 在那里通过
Metal 绘制（`--wezterm-front-end WebGpu`）。报告中会注明这两点。失败的运行会附上该终端自己输出内容的结尾。

在同一台 Mac 上调优时，只测量 SonicTerm，并复用其他终端已保存的结果，前提是它们的版本和测试内容都没有变化。

这些数字的含义：

- 输出与回复时间在终端回答光标位置查询时结束。它包含读取和解释输出，不包含绘制，也没有按下任何按键。
- CPU 时间和内存只属于终端自身的进程，不计入辅助进程和窗口服务器。
- 每个终端都请求 8,000 行历史，在此网格下低于 SonicTerm 的单元格上限。Ghostty 按字节计数，因此给它 20 MB，
  它可以保留更多行。
- `screen` 场景在备用屏幕上原地重写各行，不统计帧数。
- 结果只对该机器、这些版本和该设置成立。它不能作为 pull request 的证据；`Performance comparison` 才是。

### 运行对比

在 macOS 或 Windows 上，从仓库根目录运行：

```sh
python3 scripts/perf-compare.py --base <ref> --head <ref> --scenario <ID|ID/variant|all>... --runs 5
```

`--scenario` 接受多个值：场景 ID（例如 `S4`）、变体（例如 `S6/flood`）或 `all`。S10 有 `S10`
与 `S10/sync` 两种形式，因此完整基线运行 `--scenario all S10/sync`。`--runs` 是每侧需要的有效
运行次数。

| 选项 | 作用 |
| --- | --- |
| `--short` | 用 harness 的 `--short` 保持时长（5 s）与更小的输出量运行每个场景，用于快速对比；对比表的细节会注明 |
| `--laps` | 运行 lap 运行：它们以 `debug` 记录日志，因此增加逐帧的 `render_timing` 行；lap 运行自成一组，从不与计时运行合并统计 |
| `--laps-scenario ID[/variant]` | 只为该变体运行独立的 lap 组（裸 ID 指其 `default`）；可重复；与 `--laps` 同用，或该变体未被 `--scenario` 选中、未被列出时报错 |
| `--laps-runs N` | lap 组的有效运行次数（默认取 `--runs`）；需要 `--laps` 或 `--laps-scenario`；在 `--short` 下 `run_caps` 上限仍然适用 |
| `--alloc` | 通过 `perf_scenarios_alloc` 报告每帧分配次数；计时运行从不使用计数分配器 |
| `--counters` | 当 head 的 `sonicterm-app` 声明 `perf-counters` feature 时，以该 feature 构建每个声明它的 ref，并在计时组与 lap 组之后运行强制开启帧计数器的计数器组（harness 的 `--counters`）：在 head 上运行，base 也声明该 feature 时也在 base 上运行；它从不与这些组合并统计。不声明该 feature 的 head 会跳过该组，对比表会注明 |
| `--counters-scenario <ID[/VARIANT]>...` | 只为这些已选中的变体运行计数器组（裸 ID 是其默认变体）；可给多个值或重复该选项；与 `--counters` 同用是错误。只在计数器组中运行的变体（S1/atlas-retry）被选中却不在其中时，在任一 ref 构建之前就在命令行被拒绝 |
| `--counters-runs N` | 计数器组的有效运行次数（默认取 `--runs`）；需要 `--counters` 或 `--counters-scenario` |
| `--keep` | 对比结束后保留每个 ref 的 worktree；默认会删除它们 |
| `--out <dir>` | `comparison.md` 与原始证据的输出位置 |
| `--require-base` | 让 base 与 head 适用同样的标准：base 无法构建、无法 `--list` 或无法凑满每组的有效运行时，对比失败（退出码 1），`comparison.md` 以 `**Incomplete comparison:**` 开头并列出每个缺口；base 未声明 `perf-counters` 时其计数器组仍显示 `n/a`。每个 CI 对比都传入它 |

本地运行自己构建两个 ref。不传 `--require-base` 时保持宽松：无法构建或运行的 base 被报告为 `blocked`，head 仍会被测量。

lap 运行还会记录字体 crate 的 `font operation` 计时记录，lap 表为每个 lap 变体增加 `fallback_receive` 行：运行中被检查的慢分发
之内与之外的等待（次数、总和与最大值，单位 ms），以及每一侧的结论。每个阶段记录其最长的 64 次分发及其开始与结束时刻
（`slow_dispatches`）和 `dispatch_count`；被检查的是不低于该阶段 `dispatch_ms` p95 的那些。一次等待 `[t − elapsed_ms, t]`（`t`
为其日志时间戳）落在同一运行、同一阶段的某次慢分发内（该分发两端放宽时间戳精度加 1 ms）时与之匹配。某一侧有一次运行中，某次被检查
的分发所匹配的等待之和不少于其时长的一半时，该侧为 `supported`；否则为 `inconclusive`，例如没有等待、没有日志、有 `unparsed` 记录
或覆盖不完整（不低于 p95 的分发多于所记录的）。不存在“被否定”的结论。结论单元格写明覆盖情况、`unparsed`（格式错误的
`fallback_receive` 记录）以及配对计数 `unmatched_enter` 与 `unmatched_return`，配对计数从不改变结论。

S10 的 `stream` 阶段在 `result.json` 中记录 `updates`：其工作负载播放的逻辑更新数，取自该次运行的 `Workload::Frames`
次数（`--short` 时 300，完整长度时 1,200）。其他阶段都不写这个键。计时表为 S10/default 与 S10/sync 增加
`stream presented frames per update (ratio)` 行：每次运行的 `presented_frames` 除以该次运行自己的 `updates`，从不除以常数，
并像其他按运行统计的行一样汇总。harness 早于该字段的一侧显示 `n/a`，不显示变化；`updates` 不是正整数的结果无效。

每个阶段的端点锁定之后（启动、每个测量阶段以及提前结束），harness 提取一次 App 的原始守卫关联记录，
并把它流式写入 scratch 中的 `guard-correlation/<phase_index>-<phase_name>.json`：先写入 `.tmp`、fsync，再重命名，
写入时经由同一个 64 KiB 缓冲区计算 SHA-256。头部把这次提取绑定到其运行与阶段：每个进程只生成一次的 32 位十六进制
`run_nonce`（与工作负载哨兵的 nonce 相互独立）；`harness_hash`，非托管运行时为 `null`；阶段序号与名称；`take_seq`；
进程 id；以共享时钟纪元为起点的纳秒窗口 “phase start to counter-end observation”，harness 在启动计量开始前设定该纪元；
以及 `taken_at_ns`。App 转移出的缓冲区通过借用适配器原地序列化，因此传输的峰值只在提取自身的缓冲区之外增加
64 KiB 缓冲区与摘要。阶段记录新增 `guard_correlation: {status, file, take_seq, bytes, sha256, window}`，其状态为
`written`、`unavailable`（无该 cfg）、`gate_off`、`take_exhausted` 或 `write_failed`。只有 `written` 给出文件、大小与摘要，
只有确实发出了提取时才给出 take_seq；`window` 在每种状态下都是锁定的窗口。记录还新增 `guard_correlation_transport_ns`，
即传输本身的耗时，从不计入任何完成、计时、CPU 或计数器字段。`--list` 声明 `guard_correlation_schema: 1`，在其约束下
每个已结束的阶段都必须带有这两个字段。perf-compare 在每次运行的证据中保留 `guard-correlation/`，并按阶段顺序把各次提取
作为一条链来验证。旁路文件的每个冻结字段都必须存在，整数类型必须精确。旁路文件的窗口必须等于其阶段记录的窗口，并满足
start ≤ end ≤ `taken_at_ns`；提取时间必须已知且递增；被延续的待定分段保持其登记时间；任何分段或跨度都不得复用更早提取
的时钟。缺失、截断、摘要不符、绑定错误、格式错误、`write_failed`、`take_exhausted` 或缺少状态的提取会使其自身及之后的
每次提取都不完整。有两条规则作用于整个运行：任一次提取的 harness 哈希为 `null` 时，每次提取都不完整（`harness_unbound`）；
各阶段的可用性必须属于同一类，即构建与门控所决定的那一类（无该 cfg 时为 `unavailable`，门控关闭时为 `gate_off`，否则为
提取），其他任何组合都使每个阶段不完整。真正关闭 cfg 或门控的运行读作 `n/a`，不消耗提取。已验证的窗口中只要有未定位、
待定、放弃、丢失、拒绝、耗尽、未关闭或跨越边界的内容（包括跨度），就不完整。完整的窗口报告每个窗格的工作线程等待与其 UI 守卫跨度的
观测重叠（纳秒、分段数与跨度数）；不完整的窗口打印原因而不给出数字，不可用的窗口打印 `n/a`。每次运行的判定保存为
`guard-correlation-join.json`。

有效的 S13 计数器运行还会写入 `guard-typing-windows.json`，前提是所有提取均通过同一条绑定链的验证、
只有一个 `typing` 阶段、边界已知且输入时间偏移有序。从输入开始，最多检查八个完整的一秒区间。
每个区间必须通过相同的丢失和边界检查，严格在区间内部有输入，且同一窗格既有工作线程记录又有 UI 守卫跨度。
被拒绝的区间只给出第一个原因，不给出重叠值。`covered_ns` 只统计完整区间，`unexamined_ns` 统计检查范围以外的尾段。
重叠值衡量工作线程等待与 UI 守卫跨度的交集，不代表工作线程持锁时间，也不能说明错过一帧的原因。
它不改变整个阶段的结果或争用判定。

比较驱动会移除继承的 `SONICTERM_PERF_RELEASE_BOUNDS`，只在具备守卫 API 的 head 侧 S13 计数器运行中将其设为 `1`，
不在冒烟、计时或 base 运行中启用。有效运行有绑定的输入报告时，另写 `guard-release-bounds.json`。
它核对进程、提取序号、提取时间、阶段、随机标识、harness 哈希和 V1 摘要。诊断记录缺失、重复、不可读，
或 UI 丢弃记录、工作线程的丢失原因不明时，观测不可用。工作线程缓冲区写满后，只有已检查所有保留的 V1 分段，
且最后一个保留的候选分段之后还有足够的分段来解释全部丢弃数，才能验证前段区间。`worker_dropped` 汇总这些丢弃数。
`worker_cutoff_ns` 取所有溢出工作线程各自最后一个保留候选分段的最早取锁时间；没有溢出时为 null。
只有完整且结束时间严格早于截止时间（若有）的 V1 区间才符合条件。若尝试或保留的释放时间段跨过任一边界，该区间也会被排除。
报告统计与同一窗格的工作线程从取锁读数到解锁前读数已达 2 毫秒的时间段重叠的失败尝试，另列不确定的重叠。
在确认的长时间重叠中，`long_covering_deadline` 统计以下探测次数：同一个工作线程在探测开始时已持锁，
到共享截止时间时仍未开始解锁。这里使用剩余预算，不以等待返回的时间为准。
释放时间上界小于 2 毫秒的记录不保留。`worker_turnover` 另用 V1 取锁记录，包含短分段。在每个已观测的
区间中，如果同一窗格的工作线程至少两次取得锁，且这两次取锁各自的两个时间戳都严格晚于探测开始、
早于共享截止时间，则该次失败的探测计一次。延迟返回不会延长这个区间。跳过的探测不计入，区间不完整时
省略该字段。这表明期间发生过释放，但不能说明 UI 线程当时是否正在运行或能否取得锁。
探针可能改变调度。这些观测不判定原因、不改变任何结论，也不测量 base。详见[日志](Logging-zh-CN)。

harness 还会调用较旧的树所没有的 App 与渲染器方法。每个这样的调用都位于一个 harness API cfg 之后，即
`scripts/gate_harness.py` 中 `HARNESS_API_CFGS` 的一项。共有七项：`perf_atlas_retry_api`，对应 S1/atlas-retry
驱动所需的四个方法；`perf_s10_attribution_api`，对应 App 的两个 S10 归属监视方法（`arm_s10_attribution` 与
`disarm_s10_attribution`）；`perf_completeness_api`，对应渲染器的 `completeness_checkpoint`，S9 与 S12 的 `end` 检查点读取它；`perf_dispatch_timeline_api`，对应 App 的逐样本调度时间线方法（`arm_dispatch_timeline_v1` 与 `take_dispatch_timeline_v1`）；`perf_echo_timeline_api`，对应 App 的一次性 `take_echo_timeline_v1`，harness 只在同时以 `perf-echo-trace` 构建时才调用它；`perf_guard_spans_api`，对应 App 的原始守卫关联提取（`take_guard_correlation_v1`）、其记录类型与共享的 `clock_epoch`；以及 `perf_taskbar_progress_api`，对应 App 的计数进度显示位置（`__install_counting_taskbar_progress` 与 `__take_taskbar_progress_deliveries`），S12/status-line 的 `program` 阶段安装并读取它。调度时间线在前置 PR 中的实现不记录任何内容。S2 在每次输入注入时、读取注入时刻之前装备时间线，并在样本的每一种关闭路径上取回。`result.json` 中每个 S2 样本以 `dispatch_timeline` 记录其时间线的结果：没有该 cfg 时为 `unavailable`，存根返回 `gate-off` 或 `not-recorded`。harness 的记录缓冲区只为已装备的样本分配，并在样本之间复用。关卡在两个由该表生成的步骤 `perf-scenarios-harness-api-clippy` 与
`perf-scenarios-harness-api-tests` 中，一次开启**全部**项来检查与测试 harness；
`perf-scenarios-harness-api-echo-trace-clippy` 与 `perf-scenarios-harness-api-echo-trace-tests` 在此之上再加
`perf-echo-trace` 做同样的事，是仅有的编译 S2 回显时间线适配器的步骤（见[本地 gate](Local-Gate-zh-CN)）。`scripts/harness-target.py` 通过 `cargo rustc` 仅向选中的 example 传入 API cfg。
测试使用 `--profile test`，运行 Cargo JSON 指明的精确 libtest 可执行文件。编译与执行在同一步骤
期限内分别监管进程树。Lint 保留 all-targets 检查，并增加 `perf_scenarios` 的 cfg-on 普通及
测试目标，以及 `perf_scenarios_alloc` 的普通目标（其 manifest 设置 `test=false`）。两个根都
消费七项 API cfg；目标/cfg 清单测试保证带或不带 echo trace 时，覆盖范围等同于原 all-targets
检查。Windows 直接执行测试时恢复原生运行时 PATH，包括所选 vcpkg Cairo bin 及 Cargo 原生/deps 目录。
依赖的 `RUSTFLAGS` 不变，因此 cfg-on/off 可复用 codegen artifact。CI 只运行全部关闭与全部开启两种组合；与只定义了部分项的 base
比较时，该比较自己会构建那个子集。若某项未出现在这两个步骤或 `Cargo.toml` 的 `check-cfg` 列表中，有一个测试会失败。构建之前，perf-compare 在两棵树中查找每一项的方法：每个方法都必须是其所属 crate 中、所声明的所有者类型（`GpuRenderer`
或 `App`）的固有 `impl` 块内的 `pub fn`。注释、字符串、trait impl、`*_tests.rs` 文件以及位于 `#[cfg(test)]` 或 `#![cfg(test)]`
之下的代码都不计入。匹配只是源码证据，不能证明该方法的签名或构建的目标会编译它；随后的构建仍会失败关闭。只有两棵树都定义了某项的全部方法，该项才对两侧开启，否则对两侧都关闭，因此 base 永远不会继承 head
的 API。这些 cfg 都不是 Cargo 特性，特性选择也不变。关卡在启动时验证继承的编译器标志：设置了
`CARGO_ENCODED_RUSTFLAGS` 时用它，否则按空格拆分 `RUSTFLAGS`（从不同时使用两者）。无关的继承标志保持不变；一致的继承 API cfg 移到最终目标；每项的 `--check-cfg cfg(<name>)` 及开启项的
`--cfg <name>` 仅追加到最终目标参数，比较构建及上一发布版本检查也相同。若继承的标志设置了决定为关闭的项，或把某项设为某个值（cfg 规格按 rustc 的方式读取：`--cfg X` 与 `--cfg=X`、规格两侧的
空白、原始标识符以及 `X="v"` 形式，在两种来源中都会被识别），
该构建会被拒绝。该决定与组合后的标志记录在对比的详情中。本地关卡为每个
特性组合、对该表的每个子集各审阅一次构建。

cfg 关闭的诊断在两侧都不可用：此时 S1/atlas-retry 不运行任何组，表中显示 `unavailable` 及原因。不带该 cfg 直接运行时，
其 harness 以 `blocked`（退出码 5）结束，而不是无效。

head 的 harness 必须仍能在上一个发布标签上构建，那正是发布比较所用的 base。`perf-compare.py --check-previous-release`
（关卡步骤 `perf-previous-release`，在 CI 的 `macos-core` 与 `windows-checks` 作业中运行）需要完整克隆。它按发布工作流的
规则对 HEAD 的父提交选出该标签，叠加 head 的 harness，推导比较会使用的特性与 cfg，并在自己的目标目录中检查两个 harness
示例，结束时连同其工作树一起删除该目录。Ubuntu 的示例根排除了 probe，因此 Ubuntu 不运行它。

S10 的计数器运行还会把每个呈现的帧归属到它显示的更新。App 的监视方法是表项 `perf_s10_attribution_api`，与上面的其他表项一样
被判定和声明；只有该 cfg 开启时，harness 才调用它们以及它所依赖的解析器读取。harness 列出 `capabilities.s10_attribution: 1`；
含其他键或值的列表会被拒绝。每个 `result.json` 以 `s10_attribution_api` 记录该构建的 cfg，它必须与比较的决定一致。

开启该 cfg 时，计数运行在 GO 之前读取 S10 窗格的同步输出状态，若已有打开的更新则拒绝该次运行，然后布置 App 的监视；
`stream` 阶段随后记录 `s10_attribution`，含布置编号、基线以及阶段前后的已呈现计数。未带该 cfg 的构建、未带 `--counters`
的运行以及没有布置任何监视的 App 都记录为 `unavailable`，从不算作通过。App 为每个呈现的帧写一行 `sonic::perf_present`
（见[日志](Logging-zh-CN)）。只有当记录自洽（计数为无符号、基线已关闭、epoch 与 resets 从基线经过每一行到最终读数都不减少，
且阶段的已呈现计数、其 `seq` 区间与其计数器的 `presented` 增量三者相等）、阶段内每个呈现的帧恰好有一行主窗口的格式正确
的行、没有行溢出或显示打开的更新、夹具恰好播放了它的更新数，并且 fresh − updates = non-update − never shown +
Σ max(0, presents − 1) 成立时，该次运行才完整；其他运行都不完整。S10/default 没有更新身份：它的行仍必须完整，之后只报告
标记类别。`comparison.md` 增加 `S10 attribution (counters runs)` 表，`attribution.json` 保留每次运行。一侧的 S10/sync
结论需要完整的运行：某个更新呈现两次，要求复现并单独修复；每个更新至多呈现一次，且计数器超出量在同一次比较计时中位数的
±1 以内，则该平台上比率成立，计时超出量只被视为在插桩下得到归属。两个 ref 构建不同性能特性的比较不给出归属结论。

在 `--short` 下，harness 的 `--list` 条目声明了上限（`run_caps`）的变体在每个组（计时、lap、计数器与分配）中每侧取
min(请求次数, 上限) 次有效运行；其行显示 `(runs N of M)`，`comparison.md` 列出被限制的变体。release 对比不受限制。
每棵树都恰好以它支持的 perf feature 构建，每次构建都是本地
门禁为该 feature 组合审阅过的步骤：声明了 `perf-counters` 且有带过滤器的日志 API 时用 `perf-counters`，声明了
`perf-frame-texture` 时用它，声明了 `perf-hook-checkpoint-memory` 且 app 源码定义了
`App::__perf_checkpoint_memory` 时用它，声明了 `perf-echo-trace` 且该树也支持 `perf-counters` 时用它，
声明了 `perf-hook-trim` 且 app 源码定义了 `App::__trim_covered_now` 时用它。本地门禁为五个 perf feature 的
每个有序子集各审阅四个构建步骤（base 与 head，各自针对普通示例与分配计数示例）：32 个子集，128 个步骤。一次
对比只构建每侧支持的那一个子集，且只构建其运行所需的示例。`run-identity.json` 记录每一侧的 feature。

窗格矩阵另有一个经过审阅的构建。只有 head 的计时示例在全部五个常规特性和所有 harness API cfg
的基础上启用 `perf-presented-echo`。固定的 base、分配计数示例、常规对比和上一发布版本检查均不要求它。
本地 gate 和 CI 在三个平台上都启用 `perf-presented-echo`，一起对 App 库与 `perf_scenarios` 做 lint 和测试。
App 提供 `arm_pane_matrix_echo` 和 `pane_matrix_presented`，harness 用它们核对帧实际呈现的回显。

**窗格矩阵（仅限 GitHub 托管的运行器）。** `scripts/perf-compare.py` 接受
`--pane-matrix N:LOAD --base SHA --head SHA --require-base --runs 3`。base 必须是
`v1.5.8` 对应的提交，head 必须是另一个提交的完整 SHA。可以重复使用 `--pane-matrix`，
为同一窗格数指定不同负载。驱动程序每侧只构建一次。每个组合按 base、head、head、base、base、head
的顺序运行。缺失或无效的试验不能替换。此模式不接受 `--short`、分配计数、计数器、laps 或常规场景选择器。

窗格数为 1、2、4、8、16 和 32。`quiet` 没有持续输出。`one` 需要一个后台窗格，`multiple`
需要两个。`all` 还让输入窗格持续输出，在滚动区域上方显示带序号的 PTY 回显。每个输入组合注入
600 个字符。分屏时输入到角色 1，单窗格时输入到角色 0。`1:control-S2` 使用常规的 200 字符负载，
`1:control-S3` 使用完整的输出负载。

`legacy-guarded` 要求一次成功的主窗口重绘前后对目标单元格的观测保持一致。`committed` 还核对
已显示行的内容标记、单元格位置和匹配的呈现回执。仅重放缓存帧或仅在解析器中读到回显都不计入。
harness 记录未归因的输入、输出进度、进程 CPU 时间和峰值驻留字节数，不测量物理 GPU 内存。
驱动程序根据各次试验的原始证据重建 `pane-matrix.json`，核对配对构建、前台采样和进程清理。
清单检查要求 macOS、Windows 和 Linux 合计有 63 个负载组合和 6 个对照。对比使用各次试验结果的
中位数，不合并各次输入样本。

每个窗格矩阵分片都在 `comparison.md` 中写入效率表。汇总任务重放原始回执，还可比较相邻的窗格数。
GO 使用全机单调时钟，使依次启动的进程共用时间基准。以下诊断均标为 `INFO`，不作为门槛：

- `isolation_p95_ratio`、`isolation_p99_ratio`：分别计算两侧的比值。用 `one` 或 `multiple` 下的
  前台延迟百分位数中位数，除以同侧、同平台、同窗格数和同布局的 `quiet` 对应值。1 表示无变化。
  `all` 也向前台输出，不能单独衡量后台流量的影响。
- macOS 的 `phys_footprint_end_bytes` 在 `quiet` 输入结束时测量测试进程。汇总任务按相同的试验序号和
  版本配对 1→2、2→4、4→8、8→16、16→32 个窗格。`marginal_phys_footprint_bytes_per_pane` 是带符号的
  字节差除以新增窗格数，报告三对结果的中位数 [最小值, 最大值]。其中包含托管任务间布局和窗口大小的
  变化，不只是窗格存储。PID、创建标记、角色窗格 ID 或试验数据缺失或不匹配时，受影响的一侧显示
  `n/a`。不以 RSS 或私有提交量代替物理内存占用。
- macOS 的 `1:control-S3` 使用下文常规 S3 的回收算法，采用完整的空闲等待期。

- `cpu_s_per_mb`：每次试验将所有有负载角色中经核实的已解析负载字节数相加，再除以
  1,000,000，得到十进制 MB 数。用被测进程从 GO 到负载结束的用户态与系统态 CPU 秒数之和
  （不含子进程）除以该值。`all` 计入前台输出，不计入输入回显。包括 S3，不包括 `quiet` 和 S2。
  分别列出每侧三次比值的中位数、最小值和最大值。任一比值不是有限正数时，该行标为 `MISSING`，
  仅将受影响的一侧留空。原始 CPU 时间和峰值 RSS 仍各自判定。
- `loaded_p95_change_pct`：对 `one`、`multiple` 和 `all`，将 head 的前台 p95 中位数与
  同平台、同布局下 `quiet` 的 head p95 中位数比较。显示带符号的 `100 × (负载值 − 空闲值) / 空闲值`，
  负数表示更快。`loaded_p95_ns` 使用未舍入的中位数判定：不超过空闲值的 115% 即通过。
  空闲 p95 为零、证据缺失或配对不可比都会使对比无效，表中显示 `MISSING`。

一次完整对比要运行数小时，期间测量窗口一直显示在屏幕上。在本地运行时，请让主机保持空闲、接通交流电源、
显示器保持唤醒且屏幕不锁定，例如在 `caffeinate -dis` 下运行脚本：

```sh
caffeinate -dis python3 scripts/perf-compare.py --base <ref> --head <ref> --scenario all S10/sync --runs 5
```

显示器休眠、屏幕保护程序或锁屏都可能遮住测量窗口，而遮挡会使该次运行无效。窗口浮在其它
窗口之上但不获取键盘焦点，前台应用保留焦点；对该窗口的物理输入以及焦点抢占同样会使运行无效。

每次本地运行，无论是对比还是 smoke，还要求主显示器（harness 打开窗口的显示器）显示桌面 Space，
而不是全屏应用。若那里有全屏应用，harness 窗口会打开在被隐藏的桌面 Space 上，不呈现任何帧。一打开就被
隐藏的窗口不会发出遮挡事件，因为 winit 只在遮挡状态变化时报告遮挡。10 秒上限负责发现这种情况：主窗口
打开后 10 秒内没有呈现任何帧时，harness 把该次运行判为无效并结束（退出码 3）。原因会说明 10 秒内没有帧
呈现，因此该次运行被视为疑似遮挡，可能是其显示器上的全屏应用所致；没有帧并不能证明发生了遮挡。对比会
重试该次运行；smoke 把它作为遮挡重试，没有得到有效运行时报告 `BLOCKED`。

### Windows 对比

在 Windows 上，从 Git Bash 或 PowerShell 用 `python` 运行同一命令。`Performance comparison` 工作流的 Windows
分支运行在没有 GPU 的 GitHub 托管 runner 上，因此其对比表测量软件渲染路径（见[CI 能测量什么](#ci-能测量什么)）。
硬件 GPU 的数字来自一台空闲 Windows 主机上的对比，运行期间没有用户输入，并由 PR 写明该主机；Windows CI smoke 只检查工具（见[Windows](Local-Gate-zh-CN#windows)）。整个对比期间保持显示器唤醒、
会话不锁定。Windows 主机只与自身对比：某次运行所用的适配器或呈现器与该组第一次有效运行不同时，这一对
运行无效。

与 macOS 的不同之处：

- **托管。** 每次运行在自己的 Windows Job Object 中执行，而不是进程组；harness 退出后 job 中仍有存活
  成员时该次运行失败，截止时间用例除外，其 job 在被结束后必须经验证为空。
- **焦点。** 脚本采样前台窗口。第一个位于前台的应用是基线，之后前台进程的任何变化都会使该次运行无效；
  在 GitHub 托管的 runner 上没有用户会话，变化只记录在 `outcome.json` 的 `foreground_changes` 中。
  在整个运行期间（从其窗口打开之前开始），harness 用 `LockSetForegroundWindow` 锁定前台切换，因此其窗口打开时
  不会获得焦点。锁定期间其它应用都无法获得前台；按下 Alt 或点击其它窗口会结束锁定。锁定失败时记录在结果的
  `notes` 中。窗口打开时静止在其下方的指针不算输入：窗口在 GO 之前收到的第一个原生指针移动，或位置与上一个原生
  位置相同的移动，会被丢弃并计入 `result.json` 的 `native_cursor_rest_events_dropped`。任何移动仍会使该次
  运行无效；GO 之后的第一个原生移动也是如此，因为指针是在那时进入窗口的。
- **网格。** 测试工具给两个构建的主窗口同一尺寸：容得下配置的网格，显示器较小时则取其大部分，因此一次
  运行可以测量任意网格，例如 175% 缩放下的 281x58。与 macOS 一样，一组对比的两侧必须使用同一网格，对比表的 `grid` 行记录每一侧的网格。
- **变体。** S1、S5 与 S11 有 `gdi` 和 `wgpu` 变体，分别把 `[appearance].software_render_mode` 设为
  `force` 与 `off`。在 CPU 适配器上默认通过 GDI 呈现，因此只有 `wgpu` 测量 wgpu 呈现。没有通过 GDI 呈现
  的 `gdi` 运行，或发生降级的 `wgpu` 运行，为 `blocked`。S1 的 `role-exit` 变体用于 smoke。
- **对比表。** 每个场景有一行 `presenter`，写出呈现器与适配器。macOS 结果也记录呈现器，因此 macOS 对比表
  也有这一行，内容为 `wgpu` 或 `wgpu, degraded`；有效的 macOS 结果缺少该记录属于模式问题。在短裁剪实验之外，S12 的 uncover 与遮挡期间释放内存两行
  为 `n/a`，因为 Windows 不报告遮挡；该实验以合成方式发送遮挡，因此其 uncover 行有实测值；每个检查点的 footprint 行为 `n/a`，因为 Windows 没有 `footprint`。
- **交付。** 在测量运行之前，对比用 head 构建的 `--capture-delivery` 通过 ConPTY 回放 S3、S9、S10 与 S11，
  写出 `delivery.json`。每项检查成为双方共用的一行 `delivery:`；检查未通过，或记录与回放的退出码
  不一致，都会使该场景的每一组为 `blocked`。回放的清理未解决时（例如 job 的托管未经验证），对比以退出码 1
  停止，与测量运行相同。
- **交付重试。** 一次回放最多尝试 3 次，且只重试一种失败：步骤以 `FAIL`、退出码 5 结束且清理已验证，记录为
  schema 2，唯一未通过的检查是 `sync brackets`，其 `unseen`、`brackets` 与 `unseen_markers` 字段与其 detail
  一致，并表明至少有一个帧标记从未找到；在 `default` 变体中还要求完全没有括号。该次尝试还必须保留了其交付文本，
  可读、不超过 64 MiB 上限，且长度等于记录的 `bytes_kept`。schema 2 的 S10 记录在被接纳或重试之前会被整体
  验证：`schema_version` 为整数 2，`unseen` 与 `brackets` 为非负整数，`unseen_markers` 列出 `min(unseen, 8)`
  个字符串，detail 恰为 `enclosed N, empty pair ahead N, absent N[, never painted N]` 且其数字与这些字段一致，
  结论也由它们得出；格式错误的记录会阻塞。其他任何失败都在发生的那次尝试
  上阻塞：其他检查或第二项检查未通过，记录缺失、格式错误或为 schema 1，记录与步骤不一致，崩溃、超时或任何其他
  退出码。任何一次尝试的清理未解决时，对比仍会停止。每次尝试使用新的 scratch 与相同的期限，并保留其记录、
  所分类的交付文本与日志，保存在对比的 `delivery/` 目录中，分别为 `delivery-<ID>-<variant>-attempt<N>.json`、
  `.txt` 与 `NN-delivery-<ID>-<variant>-attempt<N>.log`。该行的备注始终写明尝试次数，例如 `passed on attempt 2 of 3`，
  以及每次被重试的尝试的 detail 及其缺失的标记。这是一条接纳测量的规则，而不是交付没有缺陷的证明：间歇性的交付
  故障可能在之后的尝试中通过，所披露的尝试与保留的证据就是它显现的地方。
- **运行检查。** Windows 运行还会判断自身的交付。某个角色 pane 的程序在运行结束前退出时，该次运行无效，
  原因指出该 pane。S11 的图像在其阶段开始后 10 秒内没有注册，或已注册但图像图集始终没有增长时，为
  `blocked`。S3 的 READY 行与其 sentinel 行之间不恰好是计划的各行按 pane 宽度占据的行数（换行的行按其
  占据的每一行计数），或 sentinel 上方保留的、跨换行拼接的各行与 `bulk.txt` 的结尾不一致时，为 `blocked`。S9 的网格缺少其 fixture 输出的某个宽字符 token 时，为 `blocked`。窗口打开
  后 10 秒内没有帧呈现时，原因会把锁定或断开的会话列为可能的原因。

### 对比的执行过程

```mermaid
flowchart TD
    refs["base 与 head ref"] --> preparing["写入 comparison.md：preparing，并写明每个步骤"]
    preparing --> trees["每个 ref 一个 worktree 与 target 目录"]
    trees --> overlay["把 head 的 harness 覆盖到两棵树上并记录其哈希"]
    overlay --> build["逐个对每棵树做 release 构建并列出场景"]
    build -- 某个步骤失败或收到停止信号 --> stopped["对比以退出码 1 停止并写出部分 comparison.md"]
    build --> identity["写入 run-identity.json 与进行中的 comparison.md"]
    identity --> run["按 ABBA 顺序进行下一次运行：新的 harness 进程与新的 scratch 目录"]
    run --> cleanup["通过锚进程清理每个终端会话"]
    cleanup --> settled{"清理已完成？"}
    settled -- 否 --> stopped
    settled -- 是 --> valid{"运行有效？"}
    valid -- 非托管运行或其它 harness 的结果，或无法证明的清理 --> stopped
    valid -- 清理已完成时的 schema 失败，或拒绝运行 --> ended["该变体结束，记为不完整"]
    valid -- 两侧各连续两次超时或非遮挡的无效运行 --> ended
    valid -- 其它无效运行，每侧最多重试 3 次 --> run
    valid -- 是 --> enough{"两侧都达到要求的有效运行次数？"}
    enough -- 否 --> run
    enough -- 是 --> next["每个变体结束后重写 comparison.md"]
    ended --> next
    next -- 仍有待测项 --> run
    next -- 最后一个变体完成 --> table["汇总样本并输出对比表；有不完整变体时退出码为 1"]
```

每个 ref 使用独立的 worktree 与 Cargo target 目录，逐个做 release 构建。head 的 harness，即 example
目录及其两个 `[[example]]` 条目（`src/` 下的任何内容都不包括），会覆盖到两棵树上，因此两侧运行相同的
场景与测量代码。`perf-compare.py` 对这份覆盖内容计算哈希，并通过 `--harness-hash` 传给每次运行。两侧
按 ABBA 顺序交替运行，直到每侧都达到要求的有效运行次数。每次运行都是一个新的 harness 进程，使用新的
scratch 目录，以 `--managed` 启动，并以本侧的 worktree 为工作目录，因此 App 加载的是该 ref 的已跟踪字体。

在所有平台上，Git 都以 LF 换行符检出 `crates/sonicterm-app/examples/perf_scenarios/` 下的 Rust 文件。
哈希计算使用文件的原始字节，只有清单中的两个条目会将 CRLF 统一为 LF。若同一次运行的产物中
harness 哈希不一致，`perf-flags.py` 会拒绝合并这些产物。

以 `perf-hook-checkpoint-memory` 构建的 harness 会在每个检查点取一次内存样本，并标注检查点的序号、标签与
尝试次数。没有窗格因锁被占用而跳过时，样本即完整。不完整的样本每 50 毫秒重试一次，自首次起 500 毫秒内最多
十次；每次重试前都会先检查时限，因此迟到的轮次不会取样。无论是否受管，检查点只有在其 footprint（受管运行）
已应答、且取样已完整或次数用尽时才继续。`result.json` 记录 `checkpoint_memory`（`supported` 或
`unsupported`），并为每个检查点记录 `sampling`、`attempts` 与 `last_attempt_complete`。

短 S12 计划在 App 收到 `Occluded(true)`（macOS 上来自原生事件或 2 秒回退）后的第一轮，向 App 的遮挡窗口
裁剪钩子询问测量窗口；如果遮挡保持阶段先结束，则从不调用钩子。Windows 不报告遮挡，因此 harness 在那里自行
在钩子之前发送 `Occluded(true)`，并在取消遮挡时发送 `Occluded(false)`。这一步既不等待也不改变计划，因此两侧
运行同一套流程。`result.json` 把结果记为 `hooks.trim`：`not-reached`（计划不请求裁剪，或保持阶段先结束）、
`unsupported`、`skipped` 或 `trimmed`，另记 `trim_experiment`（该计划为 `s12-short-trim`，否则为 null）与
`trim_seq_after_hook`（钩子的裁剪编号，未裁剪时为 null）。未启用 `perf-hook-trim` 的构建记为 `unsupported`：
该运行是未裁剪的基线。`unsupported` 不改变内存读数：有效的测量仍是数值，`unsupported` 既不会凭空产生 0，
也不会让有效读数变为不可用。真实的 0，或因其他原因不可用的检查点取样，仍可能出现。较旧的 harness 不写
`hooks`；给出其他结果的 result 会被拒绝。

在该实验中，`covered` 内存行遵循裁剪规则。钩子已裁剪的一侧只计入读数为 `trimmed=true`、来源为 `hook` 或
`scheduler`、且 `trim_seq` 不小于 `trim_seq_after_hook` 的样本：较早或未裁剪的样本为 `n/a: stale`，缺少状态或来源
为其他值时为 `n/a: schema`。`unsupported` 一侧带有裁剪标注时为 `n/a: schema`；任何一侧的行上出现值无法读取的裁剪标注（例如 `trimmed=bogus` 或
`trim_seq=-1`）时也为 `n/a: schema`；只有完全不带裁剪标注的行才是未裁剪的基线。钩子为 `skipped`、`not-reached` 或未记录
的一侧分别为 `n/a: trim skipped`、`n/a: trim not reached` 或 `n/a: trim not recorded`，从不作为已裁剪的数值；其原始读数
保留在单独的 `covered renderer_total_bytes, uncredited trim` 行中。`hooks.trim` 为 `trimmed` 的结果必须带有正整数的
`trim_seq_after_hook`，其他结果必须为 null，裁剪实验的结果必须记录 `hooks`。其 `covered` 阶段在两个平台上报告
墙钟时长、以计数表示的已呈现帧与重绘请求以及 CPU，从不报告帧率或呈现间隔。Windows 结果只有在该实验中才可以
带有 `synthetic_occlusion = true`。

有两类运行会使对比立即以退出码 1 停止，且从不重试：未解决的清理，以及来源失败，即 `managed` 不为 true
或 harness 哈希不是脚本所传哈希的结果（独立运行或其它 harness 的运行）。另有两类只结束所属变体：结果表明
清理已完成的 schema 失败与拒绝运行，该变体连同原因记为不完整，下一个变体照常运行。`perf-compare.py` 中的
`classify_outcome` 在任何可重试的原因之前按以下顺序检查它们，因此带有其中之一的运行即使同时有可重试的问题，
也从不重试：

1. 由结果之外的证据表明的未解决清理，例如 `run_step` 的截止时间或 Ctrl-C，见下文；
2. 来源失败；
3. 由结果表明或无法排除的未解决清理：`finish_session` 未完成（无论以哪种退出码结束），或 `result.json`
   缺失、无法解析或未记录 `finish_session` 已完成的 schema 失败，此时没有任何证据证明该运行的清理已完成。
   这也包括已实际运行、以无效（3）、超时（4）、阻塞（5）或其他退出码结束却未写出 `result.json` 的 harness：
   App 一旦存在，每条退出路径都会在 `finish_session` 之后写出该文件，因此缺少它即表示崩溃。只有拒绝（2）
   发生在 App 存在之前；
4. 清理已完成的运行的 schema 失败：不符合结果 schema 的 `result.json`。无论 harness 如何结束都是如此，
   包括 harness 超时（退出码 4）与当前树不支持该场景（退出码 5）。`run_step` 报告 PASS 且退出码为 0、
   因而退出状态可信时，结果状态不是 `valid` 也属于 schema 失败，而缺少 `result.json`（除非 harness 输出了
   `NOT_EXERCISED`）则属于无法证明清理的 schema 失败；
5. 拒绝运行：harness 拒绝了该次运行（退出码 2），例如因为继承了不安全的设置，或 scratch 目录已经存在。

其它无效运行都会重试，每侧最多 3 次。其中包括 harness 以退出码 0 结束、但 `run_step` 报告 PASS、TIMEOUT 与
INTERRUPTED 以外状态的运行，以及 harness 在自己的截止时间（即其场景的超时）以退出码 4 结束的运行。用尽重试的
head 使其变体失败，该变体之后的组不再运行；用尽重试的 base 被标为 blocked，head 仍继续运行。有一种情况会更早
结束：base 与 head 以相同方式失败，即 harness 超时（退出码 4）或非遮挡的无效运行（退出码 3），且各自连续
两次，也就是每侧重试一次之后，该变体立即结束，其余运行与组都被跳过。运行环境无法造成这两类失败，更多重试
只会耗费时间。其它各类失败，例如焦点、显示器、渲染器、会话或字体，保留每侧的重试预算，因为运行环境可能
造成它们。两侧以相同方式失败的变体没有对比证据；这并不证明 harness 有缺陷。相比之下，
`run_step` 的截止时间（状态 TIMEOUT）或被 Ctrl-C 中断的 `run_step`（状态 INTERRUPTED）属于未解决的清理：
无论 harness 的退出码如何，对比都会以退出码 1 停止，而不是开始下一次尝试。`run_step` 的截止时间比 harness
自己的截止时间晚 30 秒，正好在 harness 的 watchdog 将要中止 harness 的时刻或之前。

失败按变体跟踪，贯穿其 timed、laps、counters 与 alloc 组。`comparison.md` 在对比开始时即写入，以
`**Comparison preparing:**` 与正在进行的步骤（解析 ref、构建并列出两个 ref、选择变体）开头，并在每个步骤
重写。`run-identity.json` 在两个 ref 都列出场景之后、首次运行之前写入，因为任一 artifact 带有不完整的身份时
perf-flags 都会拒绝整次运行。两者在每个变体结束后重写，并在每条退出路径上再次写入：失败的步骤、停止、错误，
以及 SIGINT 或 SIGTERM（被取消的 GitHub job 会在 SIGKILL 之前发送）。第一个这样的信号像 Ctrl-C 一样结束
正在进行的运行或构建，之后的信号无法打断报告的写入；每个文件都通过同目录的临时文件替换，因此写到一半被杀死时
会留下完整的上一版。在最后一个变体之前，`comparison.md` 以 `**Comparison in progress:**` 开头；停止之后以
`**Stopped comparison:**` 与原因开头，测量之前的停止还会写明停在哪个步骤。
其中的表格保持完整对比的格式，只包含已测量的变体。PR 表之后的 `Incomplete` 部分列出每个没有完整对比的
变体及原因：未凑满运行就结束的组、失败或被阻止的 head、未测量的变体，以及在 `--require-base` 下的其它
所有缺口。任何不完整的变体都会使对比失败，退出码为 1；不传 `--require-base` 且 head 仅被阻止时退出码为 3。

harness 报告显示其窗口的显示器：名称、刷新率与缩放，不包括分辨率。每次运行的显示器必须在双方都报告的
每个字段上与对比的参考显示器一致；任一方为 null 的字段不检查，参考显示器缺少的字段取自之后的运行。
不一致会使该次运行无效并重试；原因会列出两个显示器以及不同的字段。

在 macOS 上，`perf-compare.py` 在被测进程之外判断焦点，用 `lsappinfo` 采样前台应用。另一个应用在前台时
harness 成为前台应用，该次运行即无效；采样失败的运行同样无效。在没有前台应用的主机上，激活不算抢占。
在 GitHub 托管的 runner 上（`GITHUB_ACTIONS=true` 且 `RUNNER_ENVIRONMENT=github-hosted`）没有用户持有焦点，
因此那里的 smoke 与对比都只记录这次激活，采样失败仍会使运行失败（[本地 gate](Local-Gate-zh-CN#性能场景-smoke)）。
自托管 runner 或桌面主机保持严格检查。脚本的输出会在每次对比中列出一次焦点规则，以及它读取的 runner 变量。

每次运行之后，包括在截止时间被终止的运行，脚本都会通过每个会话的锚进程清理各终端会话的进程。
shell 是自己会话的首进程，进程组终止无法触及它；锚进程保证会话 id 在会话中每个成员都收到信号
之前不会被复用。在 smoke 的截止时间用例中，脚本只在该进程仍具有 harness 被接受时记录的 pid 与启动
时间时，才向 harness 发送信号。该用例只有在 `run_step` 随后自己回收了 harness 时才通过：状态为 FAIL、
退出码为 `-9`，且没有残留的进程组成员。只有这次计划内的终止会跳过 schema 与 `finish_session` 检查，
因为它的结果本就预期缺失或不完整；发出信号之后的任何其它结果都会使 smoke 失败。

清理以一次最终扫描结束：它重新验证每条从未被确认的会话记录，包括被拒绝的记录。有有效锚进程的记录按
正常方式清理；否则该会话的成员作为残留进程列入 `cleanup.json`，且不向任何成员发送信号。未解决的清理会使
对比以退出码 1 停止。结果之外的证据表明了它的大多数原因：残留进程、没有有效锚进程的会话成员、比 harness
存活得更久或无法计数的进程组成员、`run_step` 的截止时间或 Ctrl-C，以及 `run_step` 从未收集到的 harness
退出。在截止时间或 Ctrl-C 时，`run_step` 终止并回收 harness，但不对其进程组计数，因此原因会说明：要么进程组
没有被计数，要么进程组之外的某个进程占用了输出；无论哪种情况，比 harness 存活得更久的进程都无从测量。
`run_step` 从未收集其退出的 harness 可能仍在运行，因此其进程组计数说明不了什么。最后几个原因由结果表明：
`finish_session` 未完成，或结果无法表明其已完成的 schema 失败。它们在来源检查之后、任何可重试的原因与只结束
变体的 schema 失败之前读取，无论以哪种退出码结束，因此这样的运行从不作为遮挡重试，也从不只结束其变体。

### 隔离检查

运行不得改动用户的 SonicTerm 状态。每次对比运行和每个 smoke 用例都在运行前后为 `~/.sonicterm`
做快照，并用一个哨兵文件标记运行开始。其中出现新增、修改或删除的文件，会使该次运行无效，
或使 smoke 失败。属于另一个 SonicTerm 实例的改动是例外：

- 以其它进程命名的 breadcrumb 文件：breadcrumb 文件为
  `breadcrumbs/breadcrumbs-<session id>.log`，session id 包含写入它的进程的 id；
- 另一个 SonicTerm 实例运行期间，按天日志的增长或日志的删除。

`.DS_Store` 会被忽略。harness 在启动时记录自己的 scratch 路径，因此误写入 `~/.sonicterm` 的日志
能被识别为 harness 自己的日志。

该检查只读取。对于 `~/.sonicterm` 下的符号链接，它记录链接的目标文本以及目标的大小与 mtime，因此
经由链接的写入也算改动；对于悬空链接，它只记录目标文本。它也会遍历符号链接指向的目录，每个真实目录只
遍历一次，因此循环会结束；遍历在 200,000 个条目或 32 层处停止。目标无法读取或遍历在该上限处停止时，
检查无法得出结论：`home-check.json` 记录 `"unresolved": true`，该次运行无效，在 smoke 中则失败。

### 读取对比表

脚本输出 pull request 用的对比表，每个场景与指标一行，列为 Scenario、Metric (unit)、Baseline、
PR 与 Change。

- 帧级指标（例如两次呈现之间的间隔）把所有有效运行的样本合并为一个中位数与 nearest-rank p95，
  并给出各次运行中位数与 p95 的最小–最大值。
- 运行级指标（例如 CPU 时间）给出各次运行的中位数与最小–最大值。
- 噪声下限就是这一逐次运行的离散范围，而不是合并后帧样本的极值；落在其中的变化视为噪声。
- `n/a` 表示 base 不报告该字段，`blocked` 表示 base 无法构建或运行该场景，并附带错误。
- `failed` 表示 head 用尽了重试。未凑满运行就结束的组（共同失败、schema 失败、拒绝运行、变体结束后被跳过的组，
  或停止）没有对应的行；`Incomplete` 部分列出它及其原因。
- 检查点的内存取自该检查点自己带标注的 `memory snapshot` 行，再加上 macOS `footprint` 读数；
  该日志行见[日志](Logging-zh-CN#info-级别的聚合快照)。权威样本是尝试次数最高的完整样本；没有完整样本时取
  最后一次不完整的尝试，它仍计入，单元格会加上 `, N partial`。从不以周期性样本替代。同一次尝试的两个完整样本
  总量不同时显示 `n/a: conflicting samples`，harness 没有该钩子的一侧显示 `n/a: unsupported`。
  该样本带有网格字段时，检查点还会多一行 `grid bytes per pane`：
  `grid_visible_bytes + grid_history_bytes + grid_alternate_bytes` 除以 `panes_sampled`。
  该样本带有 `renderer_row_glyph_cache_bytes` 时，检查点还会多出这一行，遵循相同的 unsupported、partial、
  conflicting 与过时规则；该字段属于比较两个样本时使用的总量。它是所有渲染器之和，因此按存活渲染器数
  × 512 MiB 解读，从不作为门槛。行中缺少该字段的 base 显示 `n/a`，其他总量照常比较。短运行中 S3 的
  `end` 检查点在洪泛结束 5 秒后取样（完整运行为 60 秒）；S7 的 `end` 至少在滚轮停止 1.5 秒后取样。
  该样本带有字形图集事实时，其中列出的每个渲染器以逻辑身份各多出六行，例如
  `end main glyph_atlas_dim (px)`：`glyph_atlas_dim`、`glyph_atlas_packed_pixels`、`glyph_atlas_fit`、
  `glyph_atlas_growths`、`glyph_atlas_evictions` 与 `glyph_atlas_max_tile`。可见渲染器在分解中的标签是原生
  窗口 id，每次运行都不同，所以检查点 `atlas_readings` 条目指名为主窗口的那个记作 `main`；预热渲染器保留其池
  槽位 `warm[slot]`；其他可见渲染器，以及没有该读数的运行中的所有可见渲染器，按标签顺序记作 `visible#k`。
  `renderer_native_id` 行列出每次运行的原生 id。所有运行一致时单元格给出该值，
  否则给出每个不同的值及其运行次数，例如 `evicted ×1; no_headroom ×1`。fit 取值为 `256`、`512`、`1024`、
  `2048`、`no_headroom`、`does_not_fit` 或 `evicted`。四个数值事实的变化比较中位数；fit 与最大字形块没有变化。
  早于这些事实构建的 base 显示 `n/a`。
- S2 只在能把样本无歧义地归属到某一帧时才计入按键到呈现的延迟，并报告归属覆盖率；阅读延迟时
  要同时看覆盖率。
- 当测试工具以 `perf-echo-trace` 构建且计数器开启时，S2/default 与 S2/flood 被记功的样本还会在 flush 发布处拆分
  （各部分的定义见[日志](Logging-zh-CN#s2-回显监视)）。测试工具的 `--list` 在每种构建中都声明
  `capabilities.latency_split_schema: 1`，其 `latency` 对象随之带有 `split_schema: 1`、`split_count`、
  `split_reasons` 与 `split_coverage`。对比从 head 的列表读取这一能力，并以它约束两侧，因为两侧运行的
  都是 head 的测试工具；早于该能力的 head 沿用旧的延迟约定。无法拆分的样本给出 22 种原因之一；
  `unsupported` 表示未启用该特性的构建，或 S2/default 与 S2/flood 之外的变体。计数器表增加 S2/default `typing` 行：
  三个部分的中位数与 p95、投递滞后的 p95、拆分覆盖率，以及原因计数与 suppressed、coalesced、
  `sync_open` 的计数。未启用该特性构建的 base 显示 `n/a (unsupported)`。计时运行保持计数器关闭，因此
  其样本记为 `arm-gate-off`。
- 测试工具的 `--list` 在每种构建中还声明 `capabilities.echo_timeline_schema: 1`。此时每个延迟样本都带有
  `echo_timeline`：被记功的 S2/default 或 S2/flood 样本为 schema 1 对象，其他样本为 null（记录的说明见
  [日志](Logging-zh-CN#s2-回显时间线)）。该对象为 `recorded`、带原因的 `unavailable`（`cfg-off`、`not-recorded`、
  `gate-off`、`no-pane` 或 `exhausted`），或带原因的 `rejected`（`malformed-initial-permit`、`mismatch`、
  `not-taken`、`already-taken` 或 `no-arm-instant`）。已记录的对象带有 `ordering`：`ordered`、
  `published_during_dispatch`，或带具名原因的 `split_only` 或 `clock-order`；格式错误的原始记录仍记为已记录的
  `clock-order`，保留其身份、溢出与读取信息，并清空每个依赖事件的分析字段。`ordered` 样本把其延迟拆成七个整数纳秒部分，其和等于延迟，最后一部分在 App
  的分发返回处再次拆分，并附有其就绪检查、准入、许可占用、tick 身份与洪流计数。`latency` 对象增加
  `echo_timeline_coverage`，每个总体都给出具名的分子与分母：`recorded`、`ordered`、`b2`、`m4`、`m3`、
  `read_stamped`、`b2_of_credited` 与 `m3_of_credited`；什么都未记录时为 `unavailable`，`recorded` 仍为 `0/被记功数`，各分析总体为 null。
  对比以 head 的声明约束两侧，从样本重新计算每个总体，并拒绝字段相互矛盾的样本、没有时间线的被记功范围内样本，
  以及来自未声明该 schema、或未声明拆分 schema 就声明它的测试工具的时间线。计数器表增加 S2/default 与 S2/flood
  `typing` 行：每侧的可用性、每个总体的分子、分母与百分比、以百分点表示的变化，以及一行关卡：当两侧 `ordered`
  都至少占被记功样本的 80% 且两侧相差不超过 10 个百分点时通过，否则失败，并给出两侧数值；两项比较都是精确的
  整数交叉相乘。什么都未记录的一侧显示 `unavailable`，绝不是测得的零，此时关卡也为 `unavailable`；测试工具早于
  该能力的一侧显示 `n/a (no timeline)`。计时运行保持计数器关闭，因此构建带有 `perf-echo-trace` 时其时间线记为带 `gate-off` 的 `unavailable`，不带时记为带 `cfg-off` 的 `unavailable`。
- `perf-compare.py --echo-attribution DIR DIR [--echo-control NAME DIR]... [--echo-platform macos|windows]`
  对 S2/flood 回显时间线应用在 CI 之前固定的 S2/flood 回显归因流程。它只做分析：不构建、不运行，也不接受对比、smoke 或 `--out`
  选项。每个目录存放一次工作流执行下载的 perf-comparison 制品。它们通过 `perf-flags.py` 的验证路径读取，与其
  标记比较使用同一条路径：
  - 校验每个制品的 `run-identity.json`（运行、引用、测试工具、设置、能力）；
  - 将最终的集合清单与磁盘上的尝试核对，因此以 blocked 或 failed 结束的一侧不接受任何运行，有效运行也不例外；
  - 在 head 声明的能力下校验每个被接受尝试的 outcome 与 `result.json`，只有测试工具声明了
    `echo_timeline_schema` 时才要求时间线；
  - 每个分类种类都必须是 perf-compare 会写出的种类，且每个结果的 `attributed` 与 `total` 必须等于其样本自身
    的计数；
  - 无论测试工具声明了什么，每个延迟样本都必须是对象，且其 `latency_ms` 为 null 或不小于 0 的有限数，整数不得
    超过 2^64 − 1，因此 NaN、无穷大、负延迟、过大的整数或裸数字都会被拒绝，而不会被读取。
  格式错误的证据以退出码 1 拒绝。不指向任何工作流执行的身份同样被拒绝：运行 id 必须是正的十进制 GitHub Actions
  运行 id，尝试次数必须为正，`guard_api` 必须为 null 或布尔值。`perf-flags.py` 本身仍可在没有这些条件时加载本地
  制品。不是不同执行（同一工作流运行的两个目录，按运行 id 识别）或未配对的执行也被拒绝：重放执行必须共享引用、
  测试工具、设置、能力、`guard_api` 与平台，null 的 `guard_api` 只与另一个 null 匹配。对照组 `C1` 至 `C5` 各给
  两次，按顺序与重放执行配对；它必须共享重放的 base、测试工具、设置、能力、`guard_api` 与平台，并运行在自己的
  head 上，与重放的 head 以及其他对照的 head 都不同。
  结论以 Markdown 输出，依次由以下步骤得出。时间线数值是整数纳秒上的精确计算；第 1 步读取序列化的
  `latency_ms`：
  - 证据：两次带有身份的重放执行，每侧都有已接受的运行与被记功的样本；否则为
    `inconclusive (evidence unavailable)`，并指出以 blocked 或 failed 结束的一侧。
  - 复现：两次执行中，每个 head 运行的被记功延迟中位数都高于每个 base 运行的；否则为
    `inconclusive (not reproduced under instrumentation)`。
  - 时间线什么都未记录的一侧为 `inconclusive (evidence unavailable)`，绝不当作零；未声明的
    `echo_timeline_schema` 会被指出。按键归因与 `ordered` 总体都必须每侧至少 80% 且两侧相差不超过 10 个百分点，
    否则为 `inconclusive (population coverage)`。`published_during_dispatch` 占比变化超过 10 个百分点时，
    作为候选列出。
  - `ordered` 上的均值筛查：Δ_total 是七个部分上 head 均值减去 base 均值；零或更小为
    `inconclusive (mean and median disagree)`。某部分在两次执行中占 Δ_total 的比例都至少为 0.5，且其中位数
    偏移同号时，它是主要部分；没有主要部分时结论为 `distributed / inconclusive`。
  - 筛查：主要部分为 `render` 时是 M1（渲染工作），为 `publication_to_frame_request` 时是 M2（上游就绪）。
    对 `frame_request_to_entry`，M3（洪流竞争）要求两次执行中在 `ordered ∩ m3_complete` 上每样本的平均洪流
    服务数都上升至少 1.0。M4（节拍）在每次执行中单独判断，基于 tick 合格总体：积分得到的 `permit_absent_ns`
    均值必须至少占该部分 Δ 的一半，且该次执行中 M3 的条件不成立。`tick_to_entry_ns` 仅作描述性报告。低于 80%
    关卡的总体不可用；M3 不可用的执行中不评估 M4。多项筛查成立时为 `combined`，逐一列出；一项都不成立时为
    `inconclusive (no mechanism screened)`。
  - 对照确认：没有对照运行时（如在 main 上），每个机制为 `screened, unconfirmed (no control runs)`。在计算对照
    的任何数值之前，先检查其证据与 §2 的两项关卡；一侧为空或未通过关卡的对照不能确认。C1 至 C3 确认 M1 与
    M2，C4 确认 M4：当两次执行中 R_C = 1 − Δ(对照)/Δ(重放) 对该部分与总中位数偏移都至少为 0.5 时，该对照完成
    归因。M3 至多为 `supporting evidence only`，因为 C5 是宽泛的对照；支持还要求每个 head 运行中没有洪流服务的
    样本的 `frame_request_to_entry` 中位数低于有一次或以上洪流服务的样本。
  - 对照身份未经验证：v5 V3 的 `sonic::perf_control` 检查留在实验分支（裁定 D1）。命令行上指定的对照被信任为
    该对照，因此每项归因与支持都标注 `control identity unverified`。
  退出码 0 表示证据已读取，不表示某个机制已确认。
- 测试工具的 `--list` 还声明 `capabilities.phase_kinds: 1`。此时每个阶段记录其 `kind`（`sustained`、
  `transition` 或 `hold`）；transition 阶段记录其 `endpoint`，并且恰好带有 `completion_ms` 与
  `completion_missing` 之一，其他种类两者都不带。每个阶段还记录来自主窗口 `RedrawRequested` 派发的呈现
  轨迹：呈现过帧时记录 `first_present_ms`、`last_present_ms`、`first_present_seq` 与
  `last_present_seq`（自阶段开始的毫秒数，以及呈现计数），否则记录 `present_missing: "no-presentation"`；
  另外记录 `nonpresenting_redraws`。`first_present_ms` 是 GO 之后呈现的第一帧。释放各角色开始打印的阶段
  （以哨兵结束的 transition）另外记录两项可选诊断：`go_to_first_output_ms`，从 GO 到某个角色的光标离开写入 GO
  时位置的首次派发；`first_output_to_present_ms`，从该输出到其后呈现的第一帧。阶段没有观察到时该项缺失，
  这从不是模式问题；表格显示有多少次运行记录了每一项，且没有标记读取它们。GO 释放各角色时不轮询：POSIX 角色阻塞读取自己的 `go/<role>` FIFO，Windows 程序角色
  阻塞在它写入 `go/<role>.port` 的回环端口上等待连接。每个阶段还记录 `dispatch_presenting_ms` 与
  `dispatch_nonpresenting_ms`，即按是否呈现拆分的重绘派发，适用同样的时长规则；表格在合并的 `dispatch`
  行旁加入 `presenting dispatch` 与 `non-presenting dispatch` 行，因此呈现占比的变化不会移动其中任何一行
  （没有这两项的测试工具显示 n/a）。计数器运行的 App 部分加入 `status_line_full_passes`（状态栏隐藏且没有
  辅助技术监听时为 0），以及主窗口从 wgpu 适配器到第一个窗格的启动步骤时间：`startup_window_ns`、
  `startup_adapter_install_ns`、`startup_renderer_ns`、`startup_load_checks_ns` 与 `startup_pane_spawn_ns`。
  延迟的重绘只来自计数器运行的准入计数器。列表的能力含有未知键或值时，
  对比拒绝该列表；每个时长（`dispatch_ms`、`present_interval_ms`、`cpu_user_s`、`cpu_system_s`）都必须
  有限且不小于零，且阶段不能在开始之前结束；具备该能力的测试工具的结果违反上述任一规则时，对比拒绝该
  结果；不具备该能力的 head 沿用旧的阶段约定。
- 表格按种类报告每个阶段。sustained 阶段保留其速率、间隔与派发行。若某场景的已接受运行中有一次来自不
  具备阶段种类的测试工具，就无法按种类读取：其各行原样移到表格之后单独的 Unclassified (older harness)
  一节，且从不进入候选标记。transition 阶段报告 `<phase> completion (ms)`：到达终点的运行的中位数与范围、已接受运行中有多少次
  到达、恰好一次时标注 `single observation`，随后按尝试目录列出每次已接受运行的值或缺失原因；另外报告
  首次呈现、呈现帧数与未呈现的重绘，不报告 FPS 或间隔百分位。hold 阶段只报告保持秒数、呈现帧数、请求的
  重绘与 CPU 秒数。仅计数器的变体 S1/atlas-retry 从其计数器运行得到同样按种类的行，
  位于单独的 Counters-only workloads 一节，从不与计时行合并：recovery 保持阶段的活动数据与 Atlas retry
  recovery 表并列。不具备种类的测试工具的仅计数器运行进入
  未分类一节，标注 `[counters]`。
- `INFO flood CPU per MB` 用 GO 到 S2/flood 输入、S6/flood 扫动、S3 输出或 S13 输入结束时的
  进程 CPU 秒数除以已解析源负载的十进制 MB 数。有限输出必须读到哨兵并核对换行后的准确行数；
  连续输出每个完整行计两个字节。不计子进程 CPU、输入回显和额外的 CR，包含并发的界面工作。
- macOS 的 S3 在 GO 前、输出期间间隔至少 20 毫秒的已有事件轮次、输出结束和现有空闲等待期结束时
  读取 libproc 的当前 `phys_footprint` 字节数（短模式 5 秒，完整模式 60 秒；S3/resize 在空闲前调整
  窗口大小）。峰值取输出期间和结束时的最大观测值，不取进程生命周期峰值。回收字节数 = 峰值 − 空闲值；
  峰值高于起始值时，回收百分比 = 100 × 回收字节数 /（峰值 − 起始值）。两者均不截断。缺失的样本
  不计为零。这些信息性读数不同于[离线长测分析](Memory-zh-CN)的稳定窗口，不增加负载或候选标记。
- 运行了具备阶段种类的测试工具时，表格之后有 Candidate flags 一节。每项检查以已接受运行为准，把 PR 与
  base 同一统计量的逐次运行范围比较：已归属按键延迟与呈现间隔的合并中位数和 p95，分别对照 base 的逐次
  运行中位数与 p95；逐次运行 FPS、吞吐量与 transition 完成时间的 head 中位数，对照 base 的逐次运行值。
  延迟、完成时间与间隔越高越差，FPS 与吞吐量越低越差；在变差方向超出范围的值是候选，改进永远不是，
  transition 没有刷新周期豁免，hold 与未列出的指标从不检查。每次对比还写出 `run-identity.json`（运行与
  尝试、平台、两个 SHA、测试工具哈希、设置、标记指标版本，以及每组的最终清单：每一侧的 blocked 或
  failed 状态与它接受的尝试目录；blocked 或 failed 的一侧不接受任何尝试）、head 的列表声明的能力，以及
  `guard_api`，即两侧是否都以守卫关联提取的 cfg 构建。
  含有任何未分类运行的组只作为未分类读取：其所有运行都不进入候选标记。
- `python3 scripts/perf-flags.py <run-dir> <run-dir>` 从两次运行下载的 `perf-comparison-*` 产物比较其候选
  标记。计算任何标记之前，它先校验每个产物的 `run-identity.json`：SHA、测试工具哈希、设置与清单的类型，
  它实现的标记指标版本，每次运行只有一个身份，每个平台只有一种设置。每个 `runs/<scenario-variant>/<dataset>`
  目录都需要其清单条目（在任何运行之前就被阻止的组可以没有目录），且每组的清单都必须与磁盘上的尝试一致：
  每个尝试都是真实目录并带有本侧的最终分类，任何证据文件都不经由符号链接到达，健康的一侧恰好接受其分类为
  valid 的尝试。每个已接受的尝试都需要其场景与变体的 valid、退出码为 0 的结果，以及在所记录能力下通过
  perf-compare 自身结果校验的 `result.json`。对 Linux，`perf-flags.py` 要求最新一次 Linux attempt 独立提供全部三个
  计时组，每组每侧两次有效运行。它检查 `linux-display.json`，并对照 `scratch/result.json` 与 `outcome.json`
  复核每次运行的 `linux-focus.json`、`cleanup.json` 及 `scratch/linux-{window,go,end}.json`。证据缺失或冲突、
  重复使用测量时间窗或渲染器不匹配都会导致校验失败。
  在 `guard_correlation_schema` 出现之前写出的身份照常解码，只有该能力与
  `guard_api` 读作 null；未知或格式错误的能力仍被拒绝。在声明了守卫契约时，身份必须记录 `guard_api`，且每个已接受
  结果的阶段状态必须属于该 cfg 决定与结果计数器门控所允许的同一可用性类别，规则与实时连接相同；真正关闭 cfg 的运行
  读作 `unavailable` 时会被接受。同一次运行的每个产物都必须记录相同的 `guard_api`，在解码之后、合并重复尝试之前比较，
  因此不一致的副本会被拒绝，而不是未经读取就被丢弃。任何格式错误都会被拒绝，从不跳过，也从不产生回溯。最新一次重跑
  尝试的清单取代较早尝试的清单，即使它未接受任何运行：其值为缺失，从不沿用被取代的值。同一尝试的两份副本
  只有在每个证据文件都一致时才计一次，否则被拒绝。它从不解析
  Markdown。它先打印每次运行的身份，再列出两次运行都有的标记、只有一次运行有的标记（另一次检查过但未
  标记），以及缺失证据（另一次没有该检查）。head 相同的运行必须有相同的 base 与测试工具。head 不同的运行
  会被拒绝，除非 `--allow-different-heads` 把它们的标记并排列出，但这从不豁免标记指标版本或数据集设置。
  任何不可比较的情况都以退出码 2 结束。

使用 `--counters` 或 `--counters-scenario` 时，计时对比表（以及运行了 lap 组时的 lap 表）之后还有两张表。Frame counters 表
给出 base 与 head 的计数器运行，每个运行了计数器组的变体、阶段与非零计数器一行；各字段的含义见[日志](Logging-zh-CN#帧与锁计数器)。

- 计数是各次运行该阶段增量的中位数，并附最小–最大值。
- 直方图的 p95 与 max 是所有运行事件合并后的桶边界（`≤17 ms`，溢出桶为 `>100 ms`），从不是精确值；
  其 mean 是总耗时除以事件数。
- 以 `_ns` 结尾的字段是累加的纳秒。它作为精确整数相减、比较与汇总，只在显示时换算为保留两位小数的微秒。
- 每个阶段还有渲染器的渲染尝试汇总拆分：全部尝试一行，携带回退应用的尝试一行。在报告该类全部字段的运行中，
  先对匹配的总和求和，再分为塑形、光栅化与其余部分的占比，并给出每次尝试的平均值，因此占比之和总是 100%。
  任何一侧都没有绘制尝试的阶段显示为一行 `no render attempts`；缺少这些字段的一侧显示 `n/a`。详情块为
  任何运行绘制了渲染尝试的每个阶段列出各次运行自己的拆分。
- 每个阶段还有派生行，每行标明其公式与汇总方式，只在某一侧的分母非零时列出：行缓存命中率
  `hits / (hits + misses)`，汇总所有计数器运行；每次计数器运行的组装均值
  `assembly_sum_us / Σ assembly_buckets`，按运行精确计算并给出汇总均值（直方图没有精确分位数，因此只显示
  其 p95 边界，从不设门槛）；以及仅供参考的每个已绘制帧的塑形与测量请求数
  `shape_requests / (gpu_frames + software_frames)` 和部分帧回退比例
  `partial_fallbacks / (partial_frames + partial_fallbacks)`；以及每次组装的标签标题复用数
  `tab_title_reuses / Σ assembly_buckets` 和每次组装的界面文本段复用数 `chrome_run_reuses / Σ assembly_buckets`，
  汇总所有计数器运行。缺少这些字段或分母为 0 的一侧显示 `n/a`，没有变化。
- Change 列比较计数的中位数，或直方图的 mean。base 不声明 `perf-counters` 时（该组只在 head 上运行），
  以及 base 较旧的契约缺少某个字段时，Baseline 列与变化为 `n/a`；缺少字段在 base 上不算 schema 失败，
  在 head 上算。
- 两侧每次运行都为 0 的计数器不列出，表上方的说明给出不列出的个数。
- 内存样本带有字形图集事实的每个检查点多出一行 `glyph_atlas_growths, snapshot/counted`。每次内存采样尝试时，
  harness 在检查点的 `atlas_readings` 中记录主窗口的原生标签、每个存活窗口自创建起计数的 `glyph_atlas_growths`，
  以及已关闭窗口的总数。每次运行中每个存活窗口，snapshot 中的增长数（从渲染器构建起计数）必须等于同一次尝试中
  该窗口计数的增长数，显示为 `main 2/2`；任何差异都是不一致。预热渲染器不绘制，不参与比较；已关闭窗口的增长
  列为 `closed N`。没有计数数字的可见窗口，或没有该读数的运行，结论不定，并显示 snapshot 之和与各阶段计数之和，
  因为启动增长和已关闭窗口使两者之间的不等式什么也证明不了。单元格给出最差的结论：`mismatch in N of M runs`，
  其次 `inconclusive in N of M runs`，否则 `consistent`。只在 head 上运行的计数器组在 base 一侧显示 `n/a`。

Counters overhead 表覆盖同时具备两组运行的 S2、S3 和 S13 变体，按计时对比表的指标比较 head 的计数器运行与
它的计时运行。这些行不参与 S13 争用判定。这两组
先后运行而不是交错运行，因此其中的小变化可能来自两组之间的漂移，而不是来自计数器。

计数器组及两张表在 macOS 与 Windows 上都会运行。Windows runner 通过 GDI 呈现，因此其帧计入
`software_frames`，`gpu_frames` 保持为 0。若某次计数器运行的帧计数与其 `result.json` 记录的呈现器相矛盾，
计数器表上方的说明会点名该运行，绝不会静默通过。

表格下方是主机信息、两个 SHA、harness 哈希、命令与原始日志路径；把它们与对比表一起贴出。
主机信息给出机型、操作系统、GPU、电源与低电量模式，列出每个显示器的分辨率、逻辑尺寸、刷新率
与缩放，并给出测量显示器的名称、刷新率与缩放。

### 场景

| ID | 负载 |
| --- | --- |
| S1 | 空闲 60 秒。除 `atlas-retry` 外，S1 的每个变体请求 250×40 个单元格而不是 250×70：macOS 运行器会把窗口限制在屏幕内的 43 行，因此请求 70 行时，绘制状态栏的那一侧会少一行，成对网格检查拒绝了每次运行。40 行加上状态栏不会被限制，因此两侧测得相同的网格。 |
| S2 | 以每秒 10 个字符输入 200 个字符；按键到呈现的延迟及其归属覆盖率，在计数器运行中于 flush 处拆分。 |
| S3 | `yes \| head -n 2000000`，再 `cat` 一个 50 MB 文件（吞吐量），然后空闲 60 秒。 |
| S4 | 每 10 毫秒刷新一次的可见 `date` 循环，持续 60 秒。 |
| S5 | S4 的循环在后台标签页中运行，活动标签页保持空闲。 |
| S6 | 指针在标签栏与网格上扫动 10 秒。 |
| S7 | 用滚轮滚动整个保留的回滚历史：配置 10,000 行，250×70 单元格时保留 4,124 行。随后是单独报告的 `settle` 阶段：1.5 s 无输入（`--short` 运行也一样），覆盖滚动条 600 ms 空闲窗口和 300 ms 淡出。 |
| S8 | 在密集的 `e` 匹配中搜索。 |
| S9 | 新窗口中首次出现的 emoji 与 CJK 字形。 |
| S10 | 播放全屏 TUI 重绘流，不带 DEC 2026 同步输出括号。 |
| S11 | 一张内联 Sixel 图像，然后切换到没有媒体的标签页并空闲 120 秒。 |
| S12 | 三个带完整回滚历史的窗格加上预热窗口，然后窗口被遮挡 90 秒后再取消遮挡。与 S1 一样请求 250×40 个单元格。 |

| 变体 | 负载 |
| --- | --- |
| `S2/flood` | S3 的输出洪流在第一个窗格中运行，同时 S2 的输入发往一个分屏窗格的 shell。 |
| `S2/glide` | 仅在 macOS 上运行，每侧一次短运行。S2 的输入，临时配置中设置 `cursor_animation = "smooth"`，因此每次回显都让光标滑动到新单元格。计数器组的 `damage_permille_sum` 除以 `damaged_frames` 就是滑动帧重绘的表面占比。 |
| `S2/keys` | 仅 Windows，每侧两次短运行。S2 的输入，但每个字符向测量窗口投递 `WM_KEYDOWN` 与 `WM_KEYUP`，而不是提交文本，因此消息队列、winit 的转换和 App 的按键处理都与真实按键相同。它不测量键盘或显示器。 |
| `S2/spawn` | 仅在 macOS 上用于发布对比和相邻提交对比。S2 的输入，每输入十个字符就通过 `Action::NewTab` 打开一个标签页，再以 `Action::ActivateTab(0)` 回到输入窗格，因此每个窗格都在该字符回显待定时于事件循环上创建。计数器组以 `pane_create_ms` 报告每次创建；回显 p95 与 p99 相对 `S2` 的差，就是创建窗格给输入带来的代价。 |
| `S6/flood` | 在 S3 的输出洪流期间进行 S6 的指针扫动。 |
| `S6/selection-drag` | 在一屏静态密集文本上反复按下、在网格上移动并释放，持续 10 秒，只在网格区域内进行。 |
| `S6/rest` | 角色打印一个 URL 和它创建的一个文件的绝对路径，然后在从这些行下方开始的滚动区域（DECSTBM）内持续输出 `date` 行。指针先在路径行上停留，经过 1 秒 `warmup` 与 10 秒 `rest` 阶段，使悬停所依赖的行保持不变而其他行持续输出；再在一行持续输出的行上停留 10 秒 `tail` 阶段。每个停留阶段只有在固定内容显示于实时主屏幕、且指针解析到该阶段自己的单元格时才开始（`warmup` 与 `rest` 为路径单元格，`tail` 为滚动区域内的单元格）。每个阶段都必须呈现帧并看到输出行前进，同时其屏幕、视口与固定内容行保持为开始时的状态；固定内容行被重绘（即使文字相同）会使本次运行无效。`tail` 指向的行必须发生变化。开启计数器时，`rest` 必须命中悬停缓存，并且在预热之后不运行检测、不提交 probe；`tail` 必须运行过检测。悬停计数器是 App 计数器，更早的 base 没有它们，因此对比给出 head 一侧的计数器证据和两侧的耗时与 CPU 对比，而不是检测次数的前后差值。 |
| `S8/history`、`S8/dense-stream` | 两个平台的 `full` 配置都用 head 的 harness 运行两侧的计时组和计数器组；短运行每侧每组最多两次。`release` 也运行计时组。密集匹配、仅编辑一次的 `S8/default` 仍单独测量。 |
| `S10/sync` | S10 的重绘流，每一帧都包在 `ESC[?2026h` … `ESC[?2026l` 之间。 |
| `S1/gdi`、`S5/gdi`、`S11/gdi` | 仅 Windows：该场景使用 `[appearance].software_render_mode = "force"`，通过 GDI 呈现。 |
| `S1/wgpu`、`S5/wgpu`、`S11/wgpu` | 仅 Windows：该场景使用 `software_render_mode = "off"`，通过 wgpu 呈现且不降级。 |
| `S11/release` | 显示图像后切换到没有媒体的标签页，直到切换后第一帧呈现（上限 5 秒），从该帧起保持 65 秒（从不缩短），记录 `released` 检查点，其内存读数只采用该帧之后至少 30 秒的样本（`fresh_after_unix_s`），然后切换回来，直到呈现一个图像图集含有条目的帧（上限 10 秒）。 |
| `S1/role-exit` | 仅 Windows：角色程序在 GO 之后立即以 1 退出，该次运行必须以无效结束；smoke 使用它。 |
| `S1/atlas-retry` | 只在计数器组中运行：被选中却没有计数器组（没有 `--counters`，或 `--counters-scenario` 未包含它）时在命令行被拒绝，head 未声明 `perf-counters` 时在测量前被拒绝。70 行静态文本稳定后，运行 8 个恢复回合，每回合四个强制帧：A 重试一次注入的字形图集变更，B 是第一次呈现的恢复帧，C 与 D 重绘不变的画面。`result.json` 以 `atlas_recovery` 记录每帧的计数器增量，对比增加一张 "Atlas retry recovery" 表，在被接受的计数器运行上汇总每帧的行缓存未命中与命中、塑形请求和尝试次数。稳定后画面一旦变化，运行即判为无效，原因写明变化的字段及其稳定值与读取值（标题转义为 ASCII）；行文本变化则只写出第一个不同的行号。稳定还要等待 App 已应用两个前台进程样本：每个都给出进程名，且采样时间严格晚于观察到最终进程的时刻（Windows 上为看到哨兵行，macOS 上为 harness 自己的查询完成并给出 `sleep`），最新一个给出该进程名，读取到的标题等于该进程对应的标题。缺失或被清除的样本会使计数重新开始；屏障未满足时，尝试在 10 秒稳定上限处过期，原因写明未满足的条件；标签页带自定义标题时，尝试立即判为无效。harness 日志在稳定时和失败时各记一行 `atlas-retry evidence`，内容取自判定所依据的那次读取：比较的两个标题、与该次读取一同采集的 App 已应用前台进程样本、角色的 leader pid、标题与前台进程相关的累计计数器，以及 harness 自己的前台进程查询（单独标注，带有自己的时间），另外还有最终进程查询的次数与总耗时，以及观察到最终进程的时刻。 |
| `S1/status-line`、`S12/status-line` | 该场景的默认计划，临时配置中加入 `[status_line] enabled = true`；`S1/status-line` 先运行 `print`：列出 `history` 与 `size`，请求保留 10,000 行历史，打印 5,000 行，每行 250 列、一个 OSC 8 链接，共 1,443,893 字节。每行的编号前缀后用两种前景色各输出一遍可打印 ASCII 字符。即使冷历史行经过压缩，链接单元格也会在网格达到单元格数量上限前超过 24 MiB 字节预算。哨兵标记 `print` 的完成时刻。如果支持并启用了历史计数器，探针从该时刻起最多等待 1 秒，让状态栏正常同步，不强制重绘，也不缩短 `idle`。状态栏状态中必须恰好出现一次 `History: trimmed`（`status_line_history_shows`）。状态栏重绘次数不得超过采样次数与出现次数之和加一。`idle` 之后加入 `select`（拖动选中文本）与 `selected`（保持该选区；`--short` 下各 2 秒，否则各 10 秒）。启用计数器时，`select` 必须至少计数一次选区，且每次计数最多读取 200,000 个单元格（`status_line_sel_counts`、`status_line_sel_cells`），`selected` 不得再次计数。最后，`input` 以每秒 10 个字符向 shell 输入 10 个字符并静置 1 秒；启用计数器时，`Input: held` 不得出现（`status_line_held_shows`），状态栏只能因采样而重绘，因此键入安排的未完成写入检查不会呈现任何帧。随后 `glyphs` 清空当前行，在 POSIX 角色中用 `printf` 打印 U+0378（未分配，任何字体都不覆盖）；Windows 角色直接输入该字符。启用计数器时，`Glyphs:` 至多出现一次（POSIX 角色中恰好一次，`status_line_glyph_shows`），状态栏只能因采样或这次出现而重绘。随后 `held` 清空当前行，在 POSIX 角色中运行 `stty raw -echo; sleep 1; head -c 262144 >/dev/null; stty sane`，并在 0.3 秒后粘贴 256 KiB（临时配置设置 `held_after_ms = 250`），使写入端阻塞在停止读取的程序之后；启用计数器时，`Input: held` 必须恰好出现一次，并在 `head` 读完粘贴后隐藏。Windows 角色的 shell 无法停止读取，只按下 Enter；任何一侧都要求 `held` 至多出现一次。没有状态栏的 base 忽略该表，运行普通计划。`S12/status-line` 在 `uncovered` 之后以 `program` 结束：POSIX 角色先输出 `OSC 9;4` 设置为 40，再在 250 ms 任务栏间隔内以 100 ms 间隔连续输出 50 与 70，然后在一次写入中输出一条 OSC 9 与一条 OSC 777 通知，最后清除，各步之间至少间隔 300 ms，然后等待 0.7 s；Windows 角色的 `cmd` 无法输出 ESC，只按回车。开启计数器时，状态栏只能因采样重绘，每批通知最多一次提示重绘（`program_notify_events`、`program_toast_redraws`），每次进度变化最多一次显示位置投递（`program_progress_events`、`taskbar_progress_deliveries`）；在每种角色上，窗口呈现的帧数不超过状态栏重绘次数、状态栏采样次数与提示重绘次数之和，再加上每个提交步骤六帧（其回显、输出与提示符），状态栏运行的配置关闭光标闪烁；POSIX 角色上设置、连续变化与清除都必须到达 App，每批通知恰好重绘一次，且窗口呈现的帧数不少于提示重绘次数。开启 `perf_taskbar_progress_api` 时，计数显示位置的记录必须依次为 40、连续变化的最后值 70（PTY 把两者合并为一次读取时可以没有 50）、最后为清除，任意两次投递的间隔不小于该间隔，且值的个数等于 `taskbar_progress_deliveries`；关闭时该阶段照常运行，只是没有这些投递检查。App 没有程序计数器的一侧只检查状态栏。启用计数器时，每个保持阶段都依据 App 的 `status_line_samples`、`status_line_wakes` 与 `status_line_redraws` 检查状态栏的空闲约定：`idle` 与 `uncovered` 中每个 2 秒间隔最多一次采样再加一次，没有无采样的唤醒，状态栏重绘不超过采样次数加一；`uncovered` 至少采样一次；`covered` 在 App 收到 `Occluded(true)` 时最多一次采样和一次唤醒。违反约定时运行无效。App 没有状态栏计数器的一侧不做检查。 |
| `S13/default`、`S13/sustained-4` | 多窗格竞争：角色 0 运行 `SustainedFlood`（`exec yes`，或 Windows 程序中不暂停的 `y` 写入器），它从不休眠，因此其解析器在整个运行期间都忙碌。每个窗格都占满窗口宽度并上下堆叠：`default` 是该窗格位于一个空闲窗格之上、窗口高两个窗格；`sustained-4` 是四个等高的行、窗口高四个窗格（向下拆分，再拆分上下两半），因此窗格只在数量上不同。两者都以每秒 10 个字符向空闲的角色 1 输入 300 个字符（完整长度 600 个），然后保持 `tail` 5 秒（完整长度 10 秒），再空闲到 GO + 60 秒。包括宽布局在内的每个 S13 布局，都把第 n 个字符的截止时间在以首次注入为锚点的每秒 10 个字符网格上推迟 (23 × n mod 53) 毫秒：每连续 53 个字符恰好各经过一次 0 到 52 毫秒的偏移，相邻截止时间相隔 70 或 123 毫秒，输入最多晚结束 52 毫秒，因此注入分散到各个呈现相位，而不会在能整除 100 毫秒的帧周期中重复同一相位。其他场景保持原网格。S13 按输入顺序注入：截至 App 的 `new_events` 转发结束时已到期的字符在该轮的 `new_events` 中输入，早于该轮的重绘，与原生输入的顺序一致。本轮扫描才找到的提示符、轮次开始时仍未结束的样本，或稍后才到期的字符，仍由 `about_to_wait` 输入；S13 每个循环轮次最多输入一个字符，因此延迟的循环每轮只追赶一个字符。其他场景只在 `about_to_wait` 中输入。每个 S13 延迟样本还记录 `inject_phase_ms`：注入距 typing 阶段开始的毫秒数，与 `first_present_ms` 和 `last_present_ms` 同一原点，已计入与未计入的样本都记录；其他场景的样本不含该字段。`result.json` 的 `contention` 记录输入结束时每个角色窗格的实际网格，并针对 `typing` 与 `tail` 记录持续输出窗格自身的进展：harness 每 100 毫秒读取一次它的已滚动行数，最多等待解析器 2 毫秒，并记录从每个阶段开始到结束、没有任何前进读数的最长区间（未观测的开头或结尾、只有忙碌的读取以及停滞都计入）。对比的 S13 部分读取每个变体在 head 上的计数器运行；只有当每个变体都有至少 200 个样本、失败归因、`typing` 与 `tail` 中各至少 1 MiB 的 `vt.parse_bytes`、两个阶段都被观测且没有超过 1 秒无进展的区间，并且持续输出窗格与输入窗格的网格在每个方向上相差不超过一个单元（拆分的取整：17 行窗口中上下堆叠的窗格分别为 8 行与 7 行）时才给出结论。每次运行的 `typing` 阶段都必须有整窗收集记录。公开的原生适配器采用持锁收集：每次收集计一个 `window.parser_lock_wait_us` 样本，包括失败的收集。失败次数为 `contention_parser`、`contention_images` 与 `contention_budget_expired` 之和。快照收集改用 `snapshot_collections` 作分母。失败次数为 `snapshot_pending`（缺少兼容的已提交视图，包括媒体边界不匹配）与 `snapshot_image_misses`（可见图像存储忙碌）之和。两者互斥，不额外增加尝试次数。旧基线缺少快照计数器时显示为不可用，而不是零。快照运行要求窗口等待直方图的桶齐全且为空，持锁收集失败次数为零。缺少必要计数、没有收集记录，或单次运行内、不同运行之间或不同变体之间混用两种方法，均给出 `no verdict`。按变体汇总计数。证据有效时，4 窗格 p95 不超过 2 窗格 p95 的 110%，且 4 窗格满足 `100 × 失败次数 < 收集次数` 时为 `unchanged`，否则为 `not unchanged`。恰好 1% 不通过，不受显示值舍入的影响。 |
| `S13/wide-8`、`S13/wide-16`、`S13/wide-32` | 仅用于 release 对比（macOS smoke 也会打开 `wide-8`，作为功能检查）。每个 S13 布局的行还报告 `typing` 阶段 VT 的 `parser_lock_wait_us` 与 `parse_us` 的 p95（以桶上界表示），基线早于这些字段时为 `n/a`；二者都不参与判定。这里不采样溢出文件的磁盘占用：harness 也要在上一个 release 上构建，而那里没有溢出预算池；内存使用报告和 `pty queues` 日志行会给出它。在 macOS 上，角色 1 启用原始模式、关闭终端回显，打印 `perf$ ` 后运行 `/bin/cat -u`，让每个按键只在预期的单元格回显一次。shell 行编辑器可能折叠输入行，移动回显位置。对比双方都使用这个角色。这些延迟只能与同样使用原始模式回显的结果比较，不能与 shell 的结果比较。Windows 和堆叠布局使用 shell。洪泛、输入节奏与阶段和 `S13/default` 相同，但窗格排成四列宽、2、4 或 8 行高的等分网格，每个窗格 30 列 × 5 行，窗口 120 列（至多 40 行，低于 macOS runner 的高度限制），只用拆分和方向焦点移动构建，并以焦点停在角色 1 结束。S13 表格增加 `Scaling` 行。报告中的所有布局必须使用同一种收集方法，否则给出 `no verdict`。证据有效时，除非某个布局按精确计数计算的收集失败率达到或超过 1%，或其 p95 每翻倍增长超过 10%，否则为 `scales`；记录的窗格数不是 8、16 或 32、任一窗格与任一布局的其他窗格相差超过一格（主机可能以不同大小显示窗口，只要每个布局得到相同的窗格；某台 macOS 主机得到 31x3）、样本少于 200 或洪泛停止时给出 `no verdict`，因此翻倍的只有窗格数。结果只作报告，从不作为发布门禁。 |
| `S3/history` | 仅用于 release 对比，仅在 macOS 上运行。S3 的输出洪流，`[terminal] scrollback = 100000`，超过每个窗格的单元格预算所能容纳的行数，因此只由预算限制历史，洪流期间每次预算裁剪都会运行。其结果记录 `scrollback_rows_retained`，即洪流结束时窗格保留的历史深度。 |
| `S3/resize` | 仅用于 release 对比，仅在 macOS 上运行。S3 的输出洪流，`[terminal] scrollback = 10000`，由每个窗格的单元格预算限制（`scrollback_rows_retained` 记录保留的深度），之后是 `resize` 阶段：以 10 Hz 进行 20 次原生窗口尺寸调整，交替变窄 80 px 再恢复，每次都是窗口以 `Resized` 回应的真实 `request_inner_size`，因此每次网格尺寸调整都会遍历洪流留下的历史。计数器组以 `resize_hold_us` 报告每次调整的解析器锁持有时间。 |
| `S11/kitty-placeholders` | 仅在 macOS 上运行，每侧两次短运行。`print`：一个窗格传输 128 张 8×8 kitty 图像，每张虚拟放置四次，并以每段四个单元格的 Unicode 占位符绘制这 512 个放置，每行 24 段、共 22 行，因此连同周围各行都能放进 125×30 的网格，即 macOS 主机可能将该窗口限制到的最小尺寸（所有命令都静默）。`typing`：在这些行下方输入 50 个字符，因此每个输入帧都解码这些行，并对 512 个放置解析每一段。`cap`：一条 shell 命令为每张图像添加第 5 到第 8 个放置，填满窗格的 1,024 放置上限，再发一个被上限拒绝的放置。在 `print` 与 `cap` 结束时，运行记录 `kitty_receipt`（图像数、放置数、已解析的段数，以及放置是否恰好是计划中的组合）；除非依次为 128、512、512 与 128、1,024、512 且都恰好匹配，否则该运行无效。在为 kitty 存储计时的 head 上，计数器组的 `kitty_store_hold` 还必须在 `print` 中计到 640 条命令、在 `cap` 中计到 513 条（含被拒绝的那条）。`kitty_store_hold` 只存在于带有这项插桩的 head；更早的 base 以 `cap` 的时长与 CPU 进行比较。 |
| `S11/burst`、`S11/burst-text` | 仅用于 release 对比，仅在 macOS 上运行。`burst` 在一个窗格中打印十张约 2.2 MiB 的 OSC 1337 内联 PNG，每张之后是 100 行编号文本；第一张宽 2,048 像素，超过 1,024 像素的渲染上限，因此其解码还会缩放。`burst-text` 只打印同样的文本行。计数器组报告 `media_decode_dus` 和解码计数；其 print 阶段与 `burst-text` 的比较主要反映载荷大小（约 29.8 MB 对 80 KB），因此解码代价从 `media_decode_dus` 读取。解码留在该窗格的 VT 工作线程上，从而保持图像与文本的流顺序。超过上限的图像在那里进行 Lanczos3 缩放，期间只有该窗格不解析文本；代价随源图像素数增长。十次尝试的最近秩 p95 就是最慢的那一次，因此总由那张超尺寸图像决定。 |

`S8/history` 请求 80×24 单元格的窗口，保留由固定种子生成的 2,048 行 PTY 历史。`edit-only` 在无输出时向预置查询追加文本；`revision-only` 触发固定的五行输出，不编辑查询。重新预置同一查询后，`revision-edit` 等到光标越过第二批输出的末尾标记行、重绘尚未刷新原查询时，再追加与 `edit-only` 相同的文本。仅看到标记文本还不够：末尾的换行符可能单独到达，让网格再滚动一行。这里测的是有限的输出批次，不是连续洪流。每个用例最多等待五秒：只有主窗口新呈现了一帧，画面中的搜索框与查询及「当前/总数」相符，并且匹配的行列范围、顺序及选中项均符合预期，才算完成。缺少正确结果则该次运行无效。

`S8/dense-stream` 使用相同的用例和请求尺寸，但 2,048 行初始文本每行开头都有一个匹配项，历史上限为 1,024 行。两批输出都必须淘汰历史行。探针会等待光标越过初始文本的结束标记行和每批输出的标记行。末尾的换行符可能单独到达，再淘汰一行，因此仅看到标记文本不能开始编辑或确认该批输出。活动窗格必须在主屏幕上跟随实时输出，并保持启动时的实际网格尺寸。原生网格可以与请求尺寸不同，但对比双方必须一致。只刷新时，焦点随行号移动，仍指向同一段文本。编辑后选中实时视口中的第一个匹配项。每次回执还记录本次淘汰行数、剩余初始匹配项数和重定位时遍历的匹配项数。表格将淘汰和重定位工作与匹配器扫描的行数分开列出。行戳检查见[日志](Logging-zh-CN)。

`edit to first correct present` 从 IME 提交开始计时；只刷新、不编辑的用例从 PTY 触发时开始计时，因此包含输出传输。阶段完成时间还包含准备工作；`revision-edit` 的阶段时间也包含编辑前等待输出的时间。表中列出毫秒数、样本数、各次运行的范围以及**两侧**的全量扫描次数和扫描行数。计数器分开记录获取解析器锁的等待时间、持锁时间、原查询准备、新查询应用，以及重绘准备（包括锁外匹配轮次）；p95 和最大值是直方图的桶界，并附事件数。base 不支持的计数器显示 `n/a`，不算作零。搜索回执只含计数、帧序号和相对耗时；对比报告另列呈现器、硬件和两侧 SHA。

pull request 性能流水线在 macOS 和 Windows 上按名称运行 `S2/flood`、`S6/flood`、
`S6/selection-drag`、`S6/rest`、`S1/atlas-retry`、`S1/status-line`、`S8/history`、`S8/dense-stream`、`S12/status-line` 和 `S13/sustained-4`：`full` 与 `release` 配置运行全部这些变体，`core` 运行 `S2/flood`、`S6/rest` 与 `S13/sustained-4`；各配置见 [CI 能测量什么](#ci-能测量什么)。

每个场景的最终内存检查点都至少在 GO（harness 让各负载开始运行的时刻）之后 60 秒（使用 `--short` 时为
5 秒，smoke 即如此）。多数场景以一段至少持续到那时的空闲期结束；S4 与 S5 则结束于 60 秒的输出流阶段，此时
`date` 循环仍在运行，S12 结束于取消遮挡后 10 秒的保持阶段。内存数据来自该最终检查点，以及 S11 与 S12 的
中间检查点。shell 负载来自 harness 在 scratch 目录中生成的脚本。生成的内容，例如回滚文本、密集搜索文本、
emoji 与 CJK 行、TUI 重绘流与 Sixel 图像，来自带哈希的 fixture，因此两侧收到相同的字节。

在 macOS 上，`S10` 和 `S10/sync` 的短运行每条流只启动一个写入进程。GO 后，角色脚本通过 scratch 目录内的符号链接
无参数运行自己的 harness，仅为该命令设置 `SONICTERM_PERF_S10_PLAYER`，值为 `default` 或 `sync`。
写入进程逐一核对 300 个帧文件与生成的字节，每帧写出并刷新后等待 16 毫秒，最后一帧也不例外。脚本只在成功时
输出哨兵。启动和背压仍计入耗时。省去逐帧启动进程会改变输入速率，因此两侧必须使用相同的 harness 进行对比。
macOS 的完整运行仍使用 1,200 帧的 shell 循环。

在 Windows 上没有 shell 脚本运行负载。harness 二进制就是每个 pane 的程序：ConPTY 不带参数启动它，并把
`SONICTERM_PERF_SCRATCH` 设为该次运行的 scratch 目录，它从那里的 `program.json` 读取角色的步骤。这些步骤
重现角色脚本的输出：来自同一 fixture 的 `yes` 与 `cat`、C locale 格式的 UTC `date` 行，以及相同的帧。
S2 的输入发给 `cmd.exe /d`，并设置 `PROMPT=perf$$$S`，它渲染出 harness 等待的 `perf$ ` 提示符。Windows
上的 S11 用一个 OSC 1337 序列以内联 PNG 输出图像，因为 ConPTY 不传递 Sixel。

S11 的图像阶段结束于一个已知显示该图像的帧。harness 的网格扫描第一次看到该图像已注册时，harness 清除
渲染器保留的帧标识（`crates/sonicterm-gpu/src/core.rs` 中的 `invalidate_retained_frame`），并通过 App
自己的输出路径请求重绘测量窗口，使下一帧完整组装并绘制，而不会因为未变化而被跳过。该阶段在扫描看到图像
之后呈现的第一帧处结束；若 1 秒内没有帧呈现，该次运行无效，原因会说明没有任何帧已知显示该图像。重绘请求
可能合并，因此这次请求不一定会多出一个呈现的帧。每次对比的两侧都会这样做。

### 场景 harness

场景位于按需构建的 example `perf_scenarios`（`crates/sonicterm-app/examples/perf_scenarios/`）中，
由 `perf-compare.py` 构建并运行；任何发布二进制都不包含它。

```text
perf_scenarios --list
perf_scenarios --run <ID> [--variant <name>] [--managed] [--short] [--laps] [--harness-hash <hex>] <scratch>
perf_scenarios --run <ID> [--variant <name>] [--short] --capture-delivery <scratch>
```

| 选项 | 作用 |
| --- | --- |
| `--managed` | 由 `perf-compare.py` 驱动该运行：它验证并确认每条会话记录，用 `footprint` 读数应答检查点请求，并在运行后清理各会话。不带该选项的运行自行确认自己的记录，并被标为 unmanaged，因此从不进入对比。 |
| `--short` | 每段保持只持续 5 秒，S3 输出 `head -n 200000` 与一个 5 MB 文件；smoke 使用它 |
| `--laps` | 该运行以 `debug` 记录日志，因此增加逐帧的 `render_timing` 行；lap 运行自成一组，从不与计时运行合并统计 |
| `--harness-hash <hex>` | `perf-compare.py` 对覆盖用 harness（即 example 目录及其两个 `[[example]]` 条目）计算的哈希；harness 把它记入 `result.json`，不一致即为 schema 失败 |
| `--capture-delivery <scratch>` | 仅 Windows，适用于 S3、S9、S10 与 S11：不进行测量运行，而是在 250x70 的 ConPTY 中启动该场景的角色程序，不打开窗口，并把 `delivery.json`（schema 2）写入 `<scratch>`，每项交付属性一项检查，其中 S10 的检查另有 `unseen`、`brackets` 与前 8 个 `unseen_markers`；保留了输出时，旁边还有 `delivery.txt`，即它所分类的交付文本；全部检查通过时退出码为 0，有检查未通过时为 5，被拒绝时为 2，未写出记录时为 1。它不接受 `--managed`、`--laps` 或 `--harness-hash` |

- 每次 `--run` 都是一个新进程。`perf-compare.py` 以构建其二进制的源码树为工作目录启动每次运行：对比中
  是本侧的 worktree，`--smoke` 中是仓库根目录。App 在那里找到已跟踪的字体，因此每一侧使用自己 ref 的
  字体。`asset_dir()`（`crates/sonicterm-cfg/src/assets.rs`）在打包位置之后，到工作目录及其各级上级
  目录中查找 `assets/`，因此单独的 `--run` 只有在 checkout 内启动时才能找到已跟踪的字体。每次构建之后，
  `perf-compare.py` 按 `asset_dir()` 的方式解析该树的资源；资源必须解析到该树自己的 `assets/`，且
  `assets/fonts` 中有字体。否则 smoke 以退出码 1 结束；在对比中，
  资源无法解析的 head 会使对比失败，这样的 base 则为 `blocked`。`<scratch>` 是操作系统临时目录下新建的
  目录，存放该次运行的配置与日志，`perf-compare.py` 把日志与证据保留在它的证据目录中。`HOME` 保持不变，
  因此 shell 与系统字体发现看到的是真实主机。
- 运行之后，若 `run_step` 日志或该次运行的日志中出现 `Unable to load the configured primary font` 这一行，
  该次运行无效：smoke 立即失败，对比则重试该次运行。
- harness 拒绝继承的 `NO_COLOR` 或 `RUST_LOG`，在打开任何窗口之前以退出码 2 退出：`NO_COLOR`
  会改变终端颜色，`RUST_LOG` 会替换配置的日志级别。
- 它只用合成输入驱动真实的 `App`。输入文字是 `Ime::Commit`，跳过 keymap 与按键编码，因此只有 `S2/keys` 测量它们；指针与滚轮事件是合成的；标签页、分屏与搜索通过 `App::run_action` 打开。在 macOS 与 Windows 上，窗口浮在
  其它窗口之上但不获取键盘焦点；对它的任何物理输入、未请求的遮挡或焦点抢占都会使运行无效。
  在 Windows 上，窗口打开时静止在其下方的指针不算输入；任何指针移动都算。

| 退出码 | 含义 |
| --- | --- |
| 0 | 有效运行 |
| 2 | 拒绝运行，例如继承了 `NO_COLOR` 或 `RUST_LOG` |
| 3 | 无效运行 |
| 4 | harness 超时 |
| 5 | blocked：该次运行无法测量它所指的内容，例如当前树不支持该场景，或在 Windows 上没有得到其变体要求的呈现器、交付检查未通过；对比表输出 `blocked` |

在 macOS 与 Windows 上，第二个 example `perf_scenarios_alloc` 在计数全局分配器下运行相同场景，
报告每帧分配次数。分配器在构建二进制时就已确定，因此计时运行从不使用它：
计时运行使用 `perf_scenarios`，它与每个发布二进制一样不声明全局分配器。

**仅限托管的 Linux。** 原生 POSIX harness 只接受带 harness 哈希的受管短计时运行，限 `S2/default`、
`S3/default` 和 `S7/default`。驱动要求完整的 base 与 head SHA，并传入
`--require-base --short --runs 2 --scenario S2 S3 S7`。不支持的运行模式（包括 `--smoke` 与
`--check-previous-release`）退出码为 2；主机或显示环境预检不通过时为 3。Rust 在启动前拒绝不支持的运行，
退出码为 2。不改用其它负载。

- 两侧必须在同一套隔离的 X11 显示环境中使用相同的 Mesa lavapipe 软件适配器（在 CPU 上运行 Vulkan，
  不是 GDI 或硬件 GPU）。使用 Xvfb 与 Openbox，缩放为 1。配置与日志分别隔离，`HOME` 不变。会话与显示环境都必须清理完毕。
- GO 前，主窗口必须获得原生焦点并通过 `has_focus()` 检查。任何焦点丢失都会使运行无效。按单调时钟计算，
  至少一个外部 X11 样本必须完整落在 GO 到结束之间。即使在 CI 上，每个与该区间重叠的样本也必须准确匹配
  焦点所在的主窗口 XID 与 harness PID。
- 只认可测量阶段新呈现的帧，不计启动、空闲或等待稳定时的帧。S2 核对 `typing` 的 200 个样本，至少一次回显必须能归因。
  S3 核对 `flood` 的交付：就绪行与哨兵行之间折行后的确切行数、5,642,880 字节及保留的输出末尾。
  S7 必须先呈现 `print`，再在 `scroll` 阶段依次呈现保留的历史和实时输出，两者各有呈现序号。

### CI 能测量什么

`Performance comparison` 工作流（`.github/workflows/perf.yml`）用一张 job 图运行三个配置。
`scripts/perf-shards.json` 定义 macOS 与 Windows 矩阵，Linux job 固定在工作流中：

```mermaid
flowchart LR
  plan["plan<br/>Plan the comparison"] -->|"base、head、时长、矩阵"| macos["compare-macos<br/>每个分区一个 job，各自构建"]
  plan -->|"base、head、时长、矩阵"| windows["compare-windows<br/>每个分区一个 job，各自构建"]
  plan -->|"有 base 的 full PR：base、head"| linux["compare-linux<br/>一个 full-software job"]
  plan --> result["perf-result<br/>Performance comparison result"]
  macos --> result
  windows --> result
```

- `plan`（`Plan the comparison`，`ubuntu-latest`）只在符合条件的事件下运行：手动运行，或给 pull request 添加
  `perf` 或 `perf-full` 标签。push 不启动任何对比，因为每次对比都要占用 runner 数小时：要测量新的 head，请移除该标签再重新添加。它只解析一次 base 与 head SHA：pull request 用其 merge base
  与 head，短运行；手动运行用上一个 release tag 与所选 tag，完整时长。在 `v*` tag 以外的 ref 上手动运行会在此失败，不会构建任何东西。手动运行选择 `release` 配置，带 `perf-full` 的 pull request
  选择 `full`，其他符合条件的 pull request 选择 `core`。`python3 scripts/perf_shards.py <profile>` 检查整个分区文件并输出
  这两个矩阵；违反任何规则的文件会让 plan 失败，因此没有 runner 会构建任何东西。
- 每个 `compare-macos`（`macos-15`）与 `compare-windows`（`windows-latest`）job 是一个分区，名为
  `<platform> before/after comparison (<partition>)`。它需要 plan，并从 plan 的输出读取 SHA、运行时长与分区，因此晚开始的
  job 从不重新解析一个已移动的 base。它通过 gate 已审核的构建步骤自行构建两个 ref，并在自己的 runner 上交错运行它们，
  每个 ref 从自己的 worktree 运行，并传入 `--require-base`。Windows 从 vcpkg 安装 Cairo，只恢复 CI 的缓存而不写入，
  并在 Git Bash 下运行同样的 bash 步骤。
- `compare-linux`（`Linux before/after comparison (full-software)`，`ubuntu-latest`）只依赖 `plan`。
  仅带 `perf-full` 标签且有 base 的 pull request 运行它，`core` 与 `release` 都不运行。它使用 plan 给出的确切 SHA，
  把 head 的 harness 覆盖到 base，两侧都构建两个 example，只按 ABBA 顺序（base、head、head、base）交错运行 `perf_scenarios`。
  不运行分配、计数器或 lap 组。须在同一 head 上单独检查此 job 是否为 SUCCESS。测量值仅供参考，
  `perf-result` 不等待它，也不能证明它通过。
- `perf-result` 只依赖 `plan`、`compare-macos` 与 `compare-windows`，在同样的触发条件下以 `always()` 运行，并自己读取该条件，因此被跳过的 plan
  从不能让它通过。它不 checkout，也不使用任何 action：只有一个内联步骤，仅当这三个依赖都成功时才通过。只有
  符合条件的运行把它命名为 `Performance comparison result`；不符合条件的运行（例如添加任何其他标签）会跳过每个 job。GitHub 从不求值被跳过 job 的 `name:`，因此它的结果检查显示原始的名称表达式（其中同时引用
  `Performance comparison result` 与 `Performance comparison result (not run)`），从不显示真正的名称。
- 首个 release 没有更早的 tag：plan 不解析出 base，但仍输出 release 矩阵。矩阵 job 跳过对比、summary 与证据，
  和 plan 与结果 job 一样成功。Linux job 被跳过。

同一 pull request（或同一 release tag）的符合条件的运行共用一个工作流级 concurrency group。较新的符合条件的 pull request 运行会
整个取消较旧的运行；较旧运行的结果 job 仍以 `always()` 运行并失败，因此被取代的运行从不显示为成功。给带 `perf` 的
pull request 加上 `perf-full` 就是这样的运行，因此完整对比会取代正在运行的 core 对比。每个不符合条件的运行都有以其
run id 为键的独立 group，不取消任何运行。正在运行的 release 对比从不被取消：同一 tag 的较新运行会等待，GitHub 每个
group 只保留一个等待中的运行。重新运行较旧的符合条件的运行会重新加入该 group 并取消较新的运行，因此只重新运行最新的
符合条件的运行。

合并证据是那次符合条件的运行中的 `Performance comparison result` job：结论为 SUCCESS，所在运行的 head SHA 正是该 pull
request 的确切 head，并按该运行的 id 读取（`gh run view <run-id> --json headSha,jobs`）。绝不能只按检查名称读取，
`gh pr checks` 就是这样做的：该视图对每个名称只保留最新开始的检查，因此被取代或无关的运行可能顶替真正算数的那次运行。
例如，在较新的符合条件的运行进行期间，`gh pr checks` 会把被取消的较旧运行的结果列为 `fail`，直到正在进行的运行的结果
job 完成。被取代、被取消或被跳过的运行从不算作成功。

每个 CI 对比都通过 `--require-base` 让 base 与 head 适用同样的标准：base 无法构建、无法列出场景或无法凑满某组的有效运行时，
该 job 失败，其 `comparison.md` 以 `**Incomplete comparison:**` 开头；停止的对比则以 `**Stopped comparison:**` 开头
（见[对比的执行过程](#对比的执行过程)）。允许两种缺口：base 未声明 `perf-counters` 时的计数器组，它仍显示 `n/a`；以及因
harness API cfg 关闭而被声明为两侧都不可用的诊断，它不运行任何内容。其他任何被阻止的一侧仍会失败，没有可运行内容的选择
也永远不会通过。

| 配置 | 时机 | 对比 | 对比 job | 运行 | Release profile | 时长 |
| --- | --- | --- | --- | --- | --- | --- |
| `core` | 给 pull request 添加 `perf` | merge base 与 head | 2 个 macOS、3 个 Windows | `--short --runs 5 --counters --counters-runs 1`，无 lap | 两个 ref 都关闭 LTO、使用 16 个 codegen unit | 从运行创建起 25 分钟内，包含排队时间 |
| `full` | 给 pull request 添加 `perf-full`，或给已带 `perf-full` 的 pull request 添加 `perf` | merge base 与 head | 3 个 macOS、3 个 Windows、1 个 Linux（有 base 时运行 `full-software`） | macOS/Windows：`--short --runs 5 --counters --counters-runs 2`，S9 的 lap 组用 `--laps-runs 2`；Linux：`--short --runs 2 --scenario S2 S3 S7` | 两个 ref 都关闭 LTO、使用 16 个 codegen unit | 无预算 |
| `release` | 在 release tag 上手动运行 | 上一个 release tag 与该 tag | 4 个 macOS、4 个 Windows | 完整时长，`--runs 3`，`--counters-scenario <所列变体> --counters-runs 2`，S9 的 lap 组用 `--laps-runs 2` | 发布用的 profile | 可能数小时；每个 job 保持在 GitHub 的 6 小时上限之内 |

推送 tag 从不启动 release 对比，因为它的 job 会占用发布所需的 macOS runner。请在发布完成后，且改动需要完整时长的数据时启动：

```bash
gh workflow run perf.yml --ref v<version>
```

所选 tag 中的 `perf.yml` 必须包含手动触发器。

在 macOS 与 Windows 矩阵中，`core` 运行经审阅的核心变体：S1、S2、S2/flood、S3、S6/rest、S9、S10/sync、S11、S12、S13 与 S13/sustained-4，在 Windows 上还运行 S2/keys。
`full` 运行每个 pull request 变体：目录中除仅限发布的变体，以及任何配置都不对比的 S1/gdi、S1/wgpu、S1/role-exit、S5/gdi
与 S5/wgpu 之外的全部变体；S2/glide 与 S11/kitty-placeholders 只在 macOS 上运行，S2/keys、S11/gdi 与 S11/wgpu 只在 Windows 上运行。
`release` 再加上仅限发布的变体：两个平台上 S13 的宽布局，以及 macOS 上的 `S2/spawn`、`S3/history`、`S3/resize`、
`S11/burst` 与 `S11/burst-text`。release 在两个平台上只为 S1、S1/atlas-retry、S2、S2/flood、S3、S6/rest、S10、S10/sync、S12 与每个 S13 变体运行计数器组，
在 macOS 上还为 `S2/spawn`、`S3/resize` 和 `S11/burst` 运行计数器组，分别测量窗格创建、调整大小时的持锁时间和图像解码。
`S11/burst-text` 仅作为计时对照。每个分区的 `counters` 列表成为 `--counters-scenario`。它在每个平台上的四个分区各按实测的各变体发布时长控制在约三小时。`scripts/perf-shards.json` 列出每个分区的变体，按实测的各变体时长均衡。同一报告一起读取的
变体共用一个分区：S13 与 S13/sustained-4（争用结论）、S13 的三个宽布局（其扩展规则），以及 S11/burst 与 S11/burst-text。
在 `full` 与 `release` 中，包含 S9 的分区还运行它的 lap 组，每个平台的对比表给出各自的 `fallback_receive` 结论。裸场景 ID
只选择其默认变体，因此每个变体都按名称列出。`scripts/perf_workflow_identity_tests.py` 直接在该文件上检查这些规则：每个
变体都在 harness 目录中，每个配置在每个平台上各运行一次；`release` 包含 `full`，`full` 包含 `core`；lap 组只在声明处运行；每个变体都有可运行的组（S1/atlas-retry 只运行计数器组，因此其分区必须给它该组）。

在 `--short` 下，`S7` 每侧上限 3 次，`S2/flood` 上限 2 次，`S11/release`、`S1/status-line`、`S12/status-line` 与 `S13/default`
上限 1 次，`S13/sustained-4`、`S2/keys`、`S11/gdi`、`S11/wgpu`、`S1/atlas-retry`、`S6/rest`、`S8/history` 与 `S8/dense-stream` 上限 2 次。
每个组取请求次数和上限中的较小值：`S13/sustained-4` 在 `core` 中每侧运行两次计时和一次计数器，在 `full` 中两组各运行两次。
重复的计时进程给出逐次运行的范围，不保证统计置信度。这些上限让 pull request 配置保持在预算内；release 对比完整运行每个变体。
带 `perf-frame-texture` 时，S11 的 `end` 检查点记录 `frame_texture_bytes`：head 在 GDI 下为 4 B，未声明该 feature 的 base
为 `n/a`。S9 与 S12 的 `end` 检查点记录渲染器的字形完整性：每次呈现 `Full` 帧，以及每次没有缺失字形的 Windows GDI 局部帧时，渲染器保存一份证书，包含该帧的场景
（去掉窗格 revision 与 dirty generation 的帧键）、字形图集的内容戳与尺寸，以及终端与界面各自缺失的不同字符。之后同一场景、同一图集的帧会并入
它的缺失字符，且从不移除，因此在部分更新之后，计数是保守的上界，而不是精确的清点。只有渲染器仍显示该场景、使用该图集时，读数才是带两项计数的
`certified`；否则为 `unavailable`，原因是 `scene changed`、`atlas changed` 或 `no certificate`，没有 `perf_completeness_api` 的构建读为
`api-disabled`。证书在每个构建中都会保存：每次成功呈现都会投影其帧键的场景，每个 `Full` 帧都会构建两个字符集合。perf-compare 为每次 S9/S12
运行的每一侧在 `completeness.json` 中写一行（运行 ID 与 `GITHUB_RUN_ATTEMPT`、该运行的尝试目录、所测 SHA、侧、平台、fixture、组与缩放），
并在 `comparison.md` 中列出。这些只是 perf 结束行；helper 行与真实渲染器行来自工作集测试。合并的关卡步骤 `perf-scenarios-harness-api-clippy` 与
`perf-scenarios-harness-api-tests` 在开启该 cfg（以及其他每一项）时对 harness 做 lint 与测试。在 macOS 与 Windows 上，每个配置都会运行计数器组，在 head 上，
以及在声明 `perf-counters` 的 base 上：`core` 每个场景、每一侧运行一次计数器运行（一次短 S13 运行输入 300 个字符，高于争用结论的
200 个样本下限），`full` 运行两次，release 为其读取计数器的变体运行两次（一次完整时长的 S13 运行输入 600 个字符，因此结论的下限仍成立）。Windows runner 没有 GPU，也没有
用户会话：其对比表测量软件渲染路径，前台变化在那里只被记录，不被判定。

每个对比 job 把它的 `comparison.md` 写入 job summary，并把它、它的 `timing.json` 与每次运行的日志和记录一起作为 artifact
上传，artifact 名称包含平台、分区与运行的 attempt，因此重新运行的证据从不替换第一次 attempt 的证据。对比表的细节记录运行时长、
任何 release profile 覆盖以及构建命令。该工作流不是必需的 CI job 之一；它输出的表就是该 pull request 的证据。Pull request
在放宽的 profile 上的短运行只是快速检查；release 对比在完整时长下测量发布用的 profile。共享 runner 的噪声比空闲的桌面主机大，
因此应以同类 runner、同一配置的 A/A 对比来解读一项改动。

`core` 的预算是 25 分钟，从运行创建算到其最后一个 job 结束，包含排队时间与重新运行；只算 job 时长不算数。
`perf-full` 没有预算。每次运行最多同时执行两个 macOS 分区。
`python3 scripts/perf-critical-path.py --run <id>` 负责核算（`--fixture <file>` 读取已记录的运行）。它把经过的时间分到每次
attempt 与重新运行之间的等待，把每次重新运行中继承的 job 行映射到实际执行它们的唯一 attempt，并把每次 attempt 中每条
needs 链拆成兄弟等待、创建等待、runner 排队与运行时间类别（setup、build、compare、evidence、check、teardown 与 gap；
旧布局的运行还会显示打包与上传、下载与解包），指出 slack 为零的关键路径。带有 `timing.json` 的运行会把 compare 步骤进一步
拆成 prepare、scenarios 与 report。GitHub 只保留最新一次 attempt 的 artifact，因此 attempt 的 artifact 已不存在，或因对比
中途停止而 artifact 中没有 `timing.json` 的 job，其 compare 步骤保持为一个类别并附注说明；与运行不符的 `timing.json` 仍会
终止报告。没有它的旧运行按历史模式读取：每个 job 的证据是在其时间窗口内创建的同名 artifact，其 compare 步骤保持为一个类别。
pull request 自身的对比 job 名称决定采用哪个配置的预算；其他运行都是没有预算的 `release`，`full` 同样没有预算。
`--profile core|full|release` 可覆盖它。job 没有指明配置或指明了多个时，报告要求传入 `--profile` 并以退出码 2 结束。本次 attempt 最后结束的 job 决定关键路径（同时结束时优先取 `perf-result`）。
汇总不等待 Linux，但 Linux 排队时间仍计入预算。跳过的 Linux job 不计时。

在当前布局中，若对比 job 在分配 runner 前取消，报告把从 job 创建与依赖就绪两者中较晚的时刻到取消的时间计入排队，
运行时间为零。只有状态为已完成、结论为已取消、runner ID 为整数零、runner 名称与步骤列表均为空、创建与开始时间戳
相同的 job 才按此处理。该 job 保留在依赖图中，但不增加并发视图中正在运行的 macOS job 数量。如果该次 attempt 有与之
匹配的 artifact，报告会停止。预算包含最后一个 job 结束到最后一次 attempt 的 `updated_at` 之间的尾段时间。
计时结果不代表工作流成功。
`--ci-run <id>` 额外输出 perf 与 CI 两次运行中 macOS job 的并发情况，作为争用的证据，而不是配额的证据。它在预算内退出码为 0，
超出为 1，job 行无法对上时为 2。由作者为 pull request 的证据运行它；工作流不会运行它。

`macos-perf-smoke` gate
步骤在 `macos-core`（Apple Silicon）中运行
`python3 scripts/perf-compare.py --smoke`。它以 debug 构建
当前树的 harness，以 `--short` 运行若干简短用例（S1、S3、会话一启动就像到达截止时间的运行那样被终止的 S1，以及 S13/wide-8，其回执必须表明八个窗格等大、洪泛在 `typing` 与 `tail` 中均有推进，且 300 次输入中最后 100 次至少有一次回显能归因到显示帧；见[本地 gate](Local-Gate-zh-CN)），只检查
该树的资源能否解析、结果 schema、焦点安全、`~/.sonicterm` 快照、App 是否加载了配置的主字体，以及清理后没有进程残留。它不断言任何耗时数值，
因此通过只说明工具可用，从不说明某项改动更快。在 Windows 上，`windows-tests-runtime` job 构建 harness 并运行
`python scripts/perf-compare.py --smoke`：同样的三个用例、S1 `wgpu`、S1 `role-exit`，以及一次 S10/sync
交付回放（见[Windows](Local-Gate-zh-CN#windows)）。托管 runner 使用软件适配器渲染，因此这只检查工具、
wgpu 呈现器与角色退出处理，从不检查计时。Linux 没有场景 smoke。每个平台都通过 `check-workflow-supply-chain.sh`
运行 `scripts/perf-compare_tests.py`、`scripts/perf-flags_tests.py` 与
`scripts/perf-critical-path_tests.py`。
smoke 的失败规则见[本地 gate](Local-Gate-zh-CN#性能场景-smoke)。

## Coverage 证据与重新建立基线

per-crate 下限只在 `linux-coverage` job 的 x86_64 Linux 容器中强制执行，macOS 专用下限只在 macOS 15
arm64 runner 上强制执行。CI 跟随 stable Rust channel，因此新的 stable 版本、runner 镜像或容器镜像可能在
源码不变时改变测量覆盖率。所以每次 coverage 运行都会保留
证据，下限只能根据已保留运行的已验证证据调整。

### 证据 artifact

`Linux logic coverage` job 为每个 coverage 步骤已开始的 run attempt，在成功和失败后，只要 runner
仍能执行清理步骤，就上传一个 artifact：`rust-logic-coverage-evidence-<run id>-<attempt>`。在该步骤
之前失败（checkout、工具链、缓存或 `cargo-llvm-cov` 安装）不会留下 artifact；它的 job 日志是唯一的
诊断信息。上传步骤保留 90 天（受仓库策略限制），并设置 `if-no-files-found: error`，
但不设置 CI 超时覆盖项。coverage 步骤及其 job 同样没有超时覆盖项。挂起的 coverage 步骤
可能耗尽 GitHub Actions 平台的 job 时限，导致证据上传无法执行。runner 丢失或取消也可能阻止上传。没有该 artifact
的运行属于不可用证据：它从来不是完整测量，也从来不允许据此重新建立基线。

artifact 的布局如下：

```text
rust-logic-coverage-evidence-<run id>-<attempt>/
  coverage-provenance.json
  measurement/coverage-summary.json
  measurement/workspace-metadata.json
```

job 上传 `target/rust-logic-coverage-evidence`。暂存目录与 checkout 固定记录位于
`target/rust-logic-coverage-work/`，该目录从不上传。

### 内容与完整性

`scripts/rust-logic-coverage.sh` 依次运行 `self-test`、`toolchain`、`instrumented-tests`、`report`、
`inventory` 与 `publish` 阶段，再运行 `subset-gate`（80% 子集 gate）与 `floor` 两项检查。`self-test`
阶段在写入任何记录之前，先在工作目录的 `checkout-pin.json` 中一次性固定 checkout：commit、它的
tree、该 tree 的路径映射，以及未提交的改动。每个阶段开始前，脚本都会把 `coverage-provenance.json`
重写为预写记录；阶段失败时再补上退出码，因此在阶段中途被终止的运行仍会指出停在哪里
（`interrupted before the phase finished`）。写入记录失败时会保留上一条记录。在 `subset-gate`
开始之前，该记录把运行标记为不完整；在 `subset-gate` 或 `floor` 期间，它可能描述一次完整的
测量，只是某项检查仍为 `not finished`。如果完全无法写入记录，例如 provenance 写入器本身失败，
退出 trap 会写入一条最小记录：
`measurement: incomplete`、`failed_phase`，以及说明无法写入 provenance 记录的 `failure`。

报告与 inventory 先写入暂存目录。在 `publish` 阶段，记录会先检查 `HEAD`、它的 tree 以及 coverage
相关的未提交路径列表是否仍与固定记录相同：

- **漂移：** 测量不完整（`failed_phase: publish`），记录在 `failure` 与 `checkout_drift` 中指出
  漂移，不发布任何文件，运行以退出码 3 失败。构建或测试在 `publish` 之前改动了原本干净的已跟踪
  coverage 相关文件，或留下未跟踪的此类文件，会向该列表加入路径，因此同样属于漂移。
- **无漂移：** 一次 rename 把暂存目录移动到位，成为 `measurement/`，之后才写入完整记录。该写入是
  原子的：先写入隐藏的临时文件（upload-artifact 默认跳过隐藏文件），再执行 rename。随后子集 gate
  与下限检查已发布的测量，因此 gate 或下限失败时文件仍会保留，job 也保持失败状态。

这项检查有边界：它把 `HEAD`、它的 tree 以及未提交的 coverage 相关路径名称列表与固定记录比较，
不比较文件字节或状态，因此对固定时已列出路径的进一步改动不会被发现；无论如何，`--update-baseline`
都会拒绝 `worktree_changes` 不为空的记录。在固定与发布之间做出又撤销的改动不会被发现，检查与
rename 之间的间隔也不受检查。

这些文件要么一起出现，要么都不出现，并且只有摘要一致的完整记录才能为它们作证。记录不完整的
artifact 属于不可用证据，无论其中包含哪些文件。在 rename 之后、或在写入完整记录的过程中被终止的
运行，会把两个文件留在上一条记录旁边，该记录显示运行在 `publish` 中被中断；这属于不可用证据。

- **完整：** 记录写明 `measurement: complete`，包含两个文件的 SHA-256 摘要，并把每项检查记为
  `exit status N`、`not finished` 或 `not run`。
- **不完整：** 记录写明 `measurement: incomplete`，并给出 `failed_phase` 与 `failure`，不包含摘要。
  不完整证据永远不会初始化或改变下限。

每条记录还包含 `target`、`runner`（`ImageOS/RUNNER_ARCH`）、`image_version`、`rustc_version` 与完整的
`rustc_verbose`（`rustc -vV`）、`cargo_llvm_cov`、`repository`、`workflow`、`run_id`、`run_attempt`、
`job`、`event`、`ref`、`run_url`、`artifact`、`pull_request_head`、`report_sha256`、`inventory_sha256`，
以及 `checkout_drift`：`publish` 检查发现的漂移列表，在其它所有阶段为 null。`commit` 与 `tree`（pull
request 上为 GitHub 的测试 merge）、`worktree_changes` 以及 `tree_entries`（固定 tree 中每个路径及其
mode 与 object id）都是固定值；之后不会重新读取。

### 获取与验证

按 run ID 从 GitHub 把 artifact 下载到 checkout 之外的目录（checkout 内的未跟踪文件会被视为未提交
改动）。通过 API 确认该 run attempt 与记录一致，再把记录的 `commit` 与该运行关联起来：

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

如果该运行发布了报告与 inventory，它们位于 `$dir/measurement/`。只有以下各项全部成立才能继续：

- `.repository.full_name` 等于 `repository`，`.path` 等于 `workflow`，即
  `.github/workflows/ci.yml`。
- `.run_attempt` 等于 `run_attempt`，artifact 名称等于 `artifact`。
- 该 attempt 的 `.status` 为 `completed`；`Linux logic coverage` job（记录中的 `job`，即
  `linux-coverage`）存在，且两项检查都为 `exit status 0` 时结论为 `success`，否则为 `failure`。
- 记录写明 `measurement: complete`。
- push 运行中，`commit` 等于该 attempt 的 `.head_sha`。pull request 运行中，`commit` 是 GitHub 的
  测试 merge commit，且 `.head_sha` 等于 `pull_request_head`。
- 两种情况下，该 commit 的 `.tree.sha` 都等于记录的 `tree`；pull request 上它的 parents 还必须包含
  记录的 `pull_request_head`。

任何不一致、缺少 artifact 或记录不完整，都表示该运行属于不可用证据。`--update-baseline` 的离线检查
只证明记录自洽：文件与其摘要一致，其路径映射哈希后等于其 `tree`。把记录与它的运行、commit 和 tree
关联起来的是这些 API 检查。

### 重新建立基线的流程

1. 按上文获取并验证 artifact。
2. 检出 coverage 相关内容与被测 tree 相同的 tree：push 运行对应被测 commit；pull request 运行对应
   已与 base 同步的 head，此时它的 tree 与测试 merge 相同。
3. 更新下限；按 crate 更新时遵守同一 host 规则：

   ```bash
   python3 scripts/coverage-floor.py --update-baseline \
     --report "$dir/measurement/coverage-summary.json" \
     --metadata "$dir/measurement/workspace-metadata.json" \
     --baseline scripts/coverage-baseline.json --target x86_64-unknown-linux-gnu \
     --provenance "$dir/coverage-provenance.json" \
     --crate NAME --reason "CAUSE"
   ```

   host 迁移时运行同一命令但不带 `--crate`。完整更新可以把 baseline 迁移到记录中的 host，它写入的
   原因以 `Host migration from <old target> on <old runner> to <new target> on <new runner>.` 开头。
4. 工具会在所述原因后追加运行、attempt、job、artifact、host、镜像、工具链与 commit。所述原因必须
   说明起因：工具链或镜像变化可能导致 DROP，但仅凭这一点不能成为降低下限的理由。
5. 像其它下限变更一样评审并提交 diff。

### macOS 专用下限

baseline 的 `macos` 段为 80% 子集中的 macOS 专用逻辑保存逐文件下限，由 `macos-core` 中的
`scripts/macos-logic-coverage.sh` 在 `aarch64-apple-darwin` 上测量。脚本在测量前固定 checkout，并在报告旁写入
provenance 记录：运行、host、镜像、工具链、`cargo-llvm-cov`、commit、tree 以及报告的 SHA-256。该 job 在成功和
失败后都把两者上传为 `macos-logic-coverage-evidence-<run id>-<attempt>`。

与 crate 下限一样，该段只能根据这份经过验证的记录修改。按上文获取 artifact，并通过 GitHub API 核对其运行与
job（使用此 artifact 名称与 `macOS core gates` job），然后只重写这一段；所有 crate 下限保持不变：

```bash
python3 scripts/coverage-floor.py macos-floor --update \
  --report "$dir/coverage-summary.json" --provenance "$dir/coverage-provenance.json" \
  --baseline scripts/coverage-baseline.json --target aarch64-apple-darwin \
  --source-root "$PWD" --reason "CAUSE"
```

`--file PATH` 向该段添加文件。更新会拒绝缺失、本地、不完整或发生漂移的记录，来自其它 job 或 artifact 的记录，
SHA-256 与记录不符的报告，不是 `scripts/pinned-tools.json` 固定版本的 `cargo-llvm-cov`，以及 coverage 相关内容
与 checkout 不同的被测 tree。它从记录中取得 host，并在所述原因后追加运行、job、artifact、host、镜像、工具链与 commit。

### 拒绝条件

检查器离线运行，只检查完整性；每次拒绝都会指出不同之处。`--update-baseline` 会拒绝：

- 不带 `--provenance` 修改指名 CI host 的 baseline；只有 CI 从不强制执行的 `--runner local`
  baseline 可以不带它写入；
- `cargo-llvm-cov` 不是 `scripts/pinned-tools.json` 所固定版本的记录；
- 不完整的记录（会指出失败阶段），或缺少字段的记录；
- 指出 checkout 漂移的记录；
- 不恰好包含 `subset-gate` 与 `floor` 两项的 `checks`，其中某项的状态不是 gate 脚本写出的状态
  （`exit status N`、`not finished` 或 `not run`），或两者不是一次运行能够产生的组合；
- 不是 checkout 对象格式（`git rev-parse --show-object-format`）下完整小写 object ID 的 `commit`、
  `tree` 或 `pull_request_head`；
- 哈希结果不等于 `tree` 的 `tree_entries`：工具按 Git 的名称顺序、以 `100644`、`100755`、`120000`
  与 `160000` 这些 mode 重建嵌套的 Git tree，并指出两个 ID；
- SHA-256 与记录不一致的报告或 inventory，或 tool 与 `cargo_llvm_cov` 不一致的报告；
- 与记录冲突的 `--target` 或 `--runner`；
- 在 CI 之外或由其它 job、workflow 测得的记录，或 artifact 名称、`rustc -vV` host、`rustc_version`
  与其它字段矛盾的记录；
- coverage 相关源码或策略与当前 checkout 的 `HEAD` 不同的被测 tree、被测 checkout 中的未提交改动、
  当前 checkout 中未提交的 coverage 相关改动，或不在 Git checkout 中的 baseline。

coverage 相关是指除 `scripts/coverage-baseline.json`、Markdown 文件以及 `wiki/` 与 `docs/` 目录之外
的每个受跟踪路径，因此只接受仅在 baseline 或文档上不同的 tree。这些离线检查只证明记录自洽，不能证明
记录的来源；获取与验证中的 API 检查才把它与它的运行、commit 和 tree 关联起来。

### DROP 发现与建议 baseline

DROP 仍会让 CI 失败，并且从不产生自己的建议 baseline；同一次运行中为其它发现打印的建议会保留已
下降的下限。在 CI 中，DROP 消息会指出该运行的证据 artifact、运行 URL 与本节。其它发现仍可能打印
建议 baseline，但只作为预览：下限数值只能通过上述流程改变，not measured 声明及其原因仍是经过评审的
手工编辑。
