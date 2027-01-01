# CI 与 Coverage

[English](CI-and-Coverage)

本页说明 pull-request 与 `main` CI、coverage gate 及通过的 gate 不能证明的内容，以及工作流供应链。
Coverage 证据与重新建立基线见[开发与发布](Development-and-Release-zh-CN#coverage-证据与重新建立基线)。

## Pull-request 与 main CI

`.github/workflows/ci.yml` 在 pull request 时运行；在 `main` 上，由 `.github/workflows/main-ci.yml` 调用时运行。Pull-request run 使用
按 ref 区分的 concurrency group；ref 前进时会取消已过时的 run。每次 `main` push 则使用按
SHA 区分的 group，且不会在运行中被取消，因此后续合并不能抹去前一个 merge SHA 的精确验证记录。

### 推送到 main 时运行什么

每次推送到 `main` 都由 `main-ci.yml`（`Main CI`）处理。它的第一个 job 运行 `scripts/main-ci-scope.py`，
判断还有什么未经 CI 测试，并在日志中写明原因。

| 范围 | 条件 | 运行内容 |
| --- | --- | --- |
| `tested` | 已合并 pull request 的最新 CI run 在完全相同的 Git tree 上通过 | 不再运行 |
| `docs` | 推送只修改 `README.md`、`wiki/Performance-History.md`、`wiki/Performance-History-zh-CN.md` 与 `assets/screenshots/` 图片中已有的文件，且前一个提交有成功的 `Main CI` run | 历史引用检查与 wiki 检查，并检查 `README.md` 不含构建路径，因为 Linux package 测试会拒绝它 |
| `full` | 其他所有情况，包括任何错误或缺失的事实 | 整个 `ci.yml` |

- 已测试的 tree 来自 pull request run 的 coverage 来源记录。GitHub 自己的 commit 对象必须证实它，并以该 pull request
  的 head 作为被合并的父提交。
- `docs` 依据的是推送之前的那个提交，因此已合并 pull request 自己的 run 是否结束并不重要。
- 其他 wiki 页面只做 `docs` 检查是不够的，因为 Rust 测试会读取其中几页。
- 只有 `main` 上的完整 run 会保存依赖缓存。因此两种跳过都还要求最近 7 天内有一次完整 run，且其 `ci.yml` 中的缓存相关行
  相同；`tested` 还要求 Rust 版本相同。依赖包变化不会强制完整 run，因为 job 仍会恢复较旧的缓存。
- 跳过的 run 也是成功的 run，因此 release 会接受它。要跳过，同一提交的 `Main CI` run 必须已找到证据；第一个 job 失败时，
  该 run 失败，release 被拒绝。
- 对相同文件再运行一次，可能遇到第一次没有遇到的偶发失败。跳过就放弃了这次机会。

失败的 job 先在同一提交上重跑一次（`gh run rerun <run-id> --failed`），之后才可为它修改代码或测试。
重跑通过的失败属于偶发，pull request 记录两次结果。只有能复现、且原因追溯到代码缺陷的失败才修复并提
issue；仅因 runner 负载或时序失败的测试不算代码缺陷。

`.github/workflows/perf.yml`（`Performance comparison`）单独运行，且不是必需的 job。只有给 pull request 添加 `perf` 标签才会启动它；
push 或版本 tag 从不启动它。它在从运行创建起的 25 分钟内（包含排队时间），在 GitHub 托管的 macOS 与 Windows runner 上给出 merge base 与
head 的前后对比表，两个平台都运行帧计数器组。`plan` 只解析一次 base 与 head，并从 `scripts/perf-shards.json` 输出两个矩阵。
每个对比 job 在自己的 runner 上构建两个 ref，并传入 `--require-base`，因此无法构建或测量的 base 会让该 job 失败。

`perf-result` 不 checkout 任何内容，只有 `plan`、`compare-macos` 与 `compare-windows` 都成功时才通过。只有符合条件的运行把它
命名为 `Performance comparison result`；不符合条件的运行被跳过的结果显示未求值的名称表达式，从不显示真正的名称。合并证据是该
job 在确切 head 上那次符合条件的运行中的 SUCCESS，按 run id 读取，绝不只按检查名称读取；被取代的运行从不算作成功。各变体、job
布局与 concurrency 详见[开发与发布](Development-and-Release-zh-CN#ci-能测量什么)。

`.github/workflows/terminal-comparison.yml`（`Terminal comparison`）将 SonicTerm 与其他终端对比。Release workflow 对每个
版本 tag 都用该 tag 构建的安装包运行它，只有 SonicTerm 在 macOS 与 Windows 上都领先才发布（见
[发布流程](Release-Process-zh-CN#与其他终端对比)）。人也可以为已发布的版本启动它（见
[与其他终端对比](Development-and-Release-zh-CN#与其他终端对比)）。pull request 或分支 push 从不启动它，它也从不作为
pull request 证据。

`.github/workflows/upstream-benchmarks.yml`（`Upstream benchmarks`）在 macOS、Windows 或 Linux 上，于 SonicTerm 和其他终端中运行
kitty 与 Alacritty 自己的基准测试。只有人能启动它，也没有任何流程等待它（见
[运行其他项目的基准测试](Development-and-Release-zh-CN#运行其他项目的基准测试)）。

`.github/workflows/linux-comparison.yml`（`Linux comparison`）在托管的 Linux runner 上对比两个 commit，使用 X11 与软件 Vulkan。
只有人能启动它，也没有任何流程等待它（见 [Linux 对比](Development-and-Release-zh-CN#linux-对比)）。

只要任一必需的 pull-request job 仍在排队、运行、缺失、被取消、意外跳过或失败，就绝不能
合并，也不能启用 auto-merge。macOS、Windows 与 Ubuntu job 必须都在完全相同的已审核 head
commit 上成功结束后才能合并。Windows 成功是强制条件，因为只有该 job 能可靠编译并运行
Windows-only 测试；本地、macOS、Ubuntu 或 review 结果都不能替代它。每次合并后，必须先验证
Wiki 发布，再开始下一个串行 pull request。成功的 exact-head PR CI 是 PR 工作的 CI 门槛；
`main` CI 仅作为 release 来源验证门槛，不阻塞下一个 PR。

所有等待都必须从主 agent 移出。每个需要等待或监控的生命周期——长时间本地 gate、pull-request
CI、合并后的 Wiki 发布、release 来源验证所需的 `main` CI，或 release workflow——启动一个专用 watcher subagent，
而不是每个 job 启动一个 subagent。交接内容必须不可变并包含 repository/worktree 路径、预期 commit
SHA、PR 编号或 run ID、准确的必需 job 或命令、timeout 与成功标准。Watcher 负责该生命周期，直到
`SUCCESS`、`FAILURE`、`BLOCKED` 或 `STALE`，并报告预期与实际 SHA、run ID、每个必需结果和可执行的
失败证据。若 head 改变，或必需 job 失败、取消、意外跳过，它必须立即返回；绝不能静默跟随替代 run，
也不能只按 branch 名接受 green 结果。

Watcher 运行期间，主 agent 只在基于当前默认分支的独立 worktree 中推进不重叠的工作项，绝不修改
正在测试的 worktree。Watcher 不得 push、merge、tag、publish 或清理共享状态。同一主机一次最多运行
一个完整 Cargo gate 或 build，并且并发 worktree 绝不能共享 `CARGO_TARGET_DIR`；重型 gate 运行期间，
主 agent 应进行 research、编辑或轻量检查。Watcher 报告 failure、blocker 或 stale SHA 时，主 agent
必须立即返回当前生命周期处理。

并发不会放宽发布顺序：当前 pull request 的 exact-head 检查通过前不得合并；当前 pull request
合并且其 exact merge-SHA Wiki 发布验证完成前，不得打开下一个 pull request。推进 PR 工作不等待
`main` CI；验证 release commit 时才要求它成功。之后先把
下一个 worktree 更新到新的默认分支 tip，并重新运行受影响的验证，再发布。这些 gate 通过后，fetch
并 prune 默认 remote，再按它的 symbolic default branch 清理本地状态。只移除 HEAD 已合并到该分支
的干净、未锁定 worktree，并且只删除已合并且未被保留 worktree 使用的本地分支。绝不能强制移除或
丢弃 dirty、未合并、已锁定的 worktree，也不能丢弃任何 stash。

### macOS 与 Windows runner

各 job 使用 `-latest` runner 镜像。Intel macOS 没有标准的 `-latest` 标签，因此发布流程在 `macos-26-intel` 上构建并检查 Intel DMG；
其它工作流都不使用 Intel Mac。

稳定的必需检查是 fail-closed 汇总 job：`macos-latest / unit tests` 同时依赖 `macos-core` 与 `tooling`，而 `windows-latest / unit tests` 同时依赖
`windows-native`、`windows-glyph-oracle`、`windows-checks`、五个 Windows 测试 shard（`windows-tests-workspace`、
`windows-tests-harness`、`windows-tests-harness-features`、`windows-tests-harness-api` 与
`windows-tests-runtime`）以及 `windows-smoke`，其结果循环逐一检查它们。每个汇总 job
都使用 `if: always()`，且只接受显式 `success`，因此任一 shard 失败、取消或跳过都不会变成
成功的必需检查。

macOS core shard 只在 Ubuntu 的 `linux-static` job 通过后才启动，因此在每个主机上都会使格式、Clippy 或 Rustdoc 失败的代码
不会占用 macOS runner。它在 Cargo 缓存恢复后先测量真实 PTY 关闭基线，再运行 Rust 检查、严格 Rustdoc、
一次性 workspace 测试 gate、workspace doctest、host probe、macOS 专属进程组监管测试与真实
resource baseline 采集。它还在 workspace doctest 之后，单独运行被忽略的原生文件复制粘贴测试，
不与 workspace 测试同时访问通用粘贴板。`macos-core` 在性能场景 smoke 之后运行场景测试、各 feature 与 harness API
变体以及字形图集工作集检查。计数器测试是唯一的例外：那里的回显追踪与 harness API 测试已经启用计数器和两个 hook。原生粘贴测试必须实际运行，不能跳过；本地运行的明确
许可方式见[本地 Gate](Local-Gate-zh-CN)。必需的 `tooling` job 在 Ubuntu 上运行 Rust 版本、raw-exit、window-owner、
工作流供应链、注释与脚本标识符检查，以及发布说明、Wiki 发布、资源清单、soak 和资源基线脚本测试。
这些命令仍是各支持主机的本地 gate；既有 macOS 汇总要求 tooling 成功，因此没有检查变为可选。
tooling job 还会安装 runner 镜像自带的 Cairo 与 Fontconfig，并针对它们运行 COLR 绘制测试（`colr-tests`）：
该 Cairo 比其它 Linux job 所用 `ubuntu:22.04` 容器中的更新，因此改变 COLR 字形绘制方式的 Cairo 更新会让 CI 失败。
逻辑覆盖率在独立的 `linux-coverage` job 中、`linux-core` 所用的 `ubuntu:22.04` 容器内运行，不占用性能对比等待的 macOS runner 池。
容器让其测试使用与 workspace gate 相同的 Cairo、FreeType 与 Fontconfig，也就是其 baseline 测量时所用的库。runner 不会把镜像标识导出到容器中，因此该 job 以这个容器作为其镜像标识。它安装固定版本
`cargo-llvm-cov` 发布的静态链接 x86_64 Linux 预编译二进制：由 `scripts/install-pinned-tool.sh` 安装，解包前先校验该 host 的 SHA-256（预计可省去源码构建所需的约一分钟），再运行确定性 logic coverage gate，并在 coverage 步骤开始后，于成功和失败后上传证据
artifact。

由于下限在 Linux 上测量，`scripts/coverage-baseline.json` 中的逐 crate 下限不再测量 macOS 专用代码：
CoreText 字体发现、macOS PTY 与 IO 路径、macOS 日志以及 `sonicterm-mac` 二进制在 Linux 上不参与编译，
转而测量 Linux 专用代码（Fontconfig 字体发现、`sonicterm-linux`）。80% gate 及其 crate 列表不变。
原先位于 `cfg(target_os = "macos")` 之后、与平台无关的逻辑（UTF-16 到 UTF-8 边界转换，以及 `open` 与
`xdg-open` URL 命令构建器）现在在每个 Unix host 上编译并测试，因此 Linux 运行会测量它们。80% 子集中剩余的
macOS 专用逻辑（`sonicterm-ui` 的 `text_edit.rs` 中的 AppKit 单词边界，以及 `command_label.rs` 的 macOS 分支）
保留独立下限：`macos-core` 安装同一工具的 macOS 固定版本，运行只对 `sonicterm-ui` 插桩的
`scripts/macos-logic-coverage.sh`，按 baseline 的 `macos` 段以同样 1 pp 容差检查每个文件，并在成功和失败后
上传报告与 provenance 记录；只有经过验证的该记录才能修改该段。文件下限能发现超过容差的损失：失去 AppKit 边界的覆盖（`text_edit.rs` 160 行中的 7 行）会使该文件下降约 4 pp，而
`command_label.rs` 的单个 macOS 分支不到该文件的 1 pp，无法被发现。
常规 macOS CI 仅在 Apple Silicon（`macos-latest`）上运行。`macos-core` 只在 `main` 上的完整 run 中保存依赖缓存。
在 release 构建之前，该任务先构建并运行原生分屏选择 fixture（[原生分屏选择](Local-Gate-zh-CN#原生分屏选择)），
再运行性能场景 smoke，它检查对比工具本身而不计时（[性能场景 smoke](Local-Gate-zh-CN#性能场景-smoke)）；
任一 smoke 失败时，job 会上传其证据。release 构建之后，该任务要求原始二进制的有界 smoke 成功，
然后生成并挂载 Apple Silicon DMG。
另有带原生进程期限的独立步骤，要求原始二进制的 `frame-validation` 与 `device-recovery` 场景 smoke 成功。
仅在 Apple Silicon 上，`macos-core` 还会构建 release 版 `sonicterm-mcp` 桥接程序并把它打入 bundle，在 DMG
校验之后对 bundle `SonicTerm.app` 中的应用与桥接程序运行 MCP 端到端 smoke（[步骤说明](Local-Gate-zh-CN#步骤说明)）。
安装后的 bundle 验证相对动态库依赖、签名、部署下限、拒绝 Homebrew 读取时的应用/Cairo
绘制，以及实际 bundle 字体注册；同一可执行文件的镜像对比记录压缩后字体节省量。
SonicTerm 不支持 Intel Mac。只有标签发布工作流会构建和验证 Intel DMG。发布打包要求两种架构的原生任务
都成功后，才汇集各自已验证的 DMG。

Windows 先通过 vcpkg 准备静态 Cairo。它先恢复 binary cache，冷 miss 时完成构建，并在七个依赖
job 启动前立即保存结果。托管镜像或 vcpkg 版本变化后，恢复的回退归档可能不含任何 ABI
兼容的包，因此消费方仍执行 Cairo 安装，必要时进行冷构建。CI 不设置 job 或步骤的超时覆盖项。
runtime 与 workspace shard 各有独立的可写 target 目录，因此基线的构建产物不会预热 workspace shard。
checks shard 运行 format、Clippy、源码策略、注释、脚本标识符与 Rustdoc gate；
Windows 测试分为五个并行 shard，每个都重复 checkout、Rust、Cairo 与 Cargo 缓存准备，因此 CI 的总时长取决于最长的 shard，而不是它们之和：

- `windows-tests-workspace` 运行一次性 workspace 测试、doctest、
  MSI validator 与工具测试，并采集、上传真实 resource baseline 证据。
- `windows-tests-harness` 运行场景 harness 的单元测试，再运行启用帧计数器的同一组测试。
- `windows-tests-harness-features` 运行启用帧纹理读取和 echo trace 的 harness 测试。
- `windows-tests-harness-api` 运行启用全部 harness API cfg 的 harness 测试；这些编译器标志只传给 example 目标。
- `windows-tests-runtime` 在 Cargo 缓存恢复后先测量真实 PTY 关闭基线，使其测试二进制仍是冷构建，然后运行 host probe、fail-closed GDI 呈现验证、WARP allocator、software-selection presentation、真实 ConPTY 协议夹具（`windows-conpty-forms`），
  以及性能场景 harness 的构建及其 smoke（在软件适配器上检查对比工具，不检查计时，见 [Windows](Local-Gate-zh-CN#windows)）；
  GDI probe 或性能 smoke 失败时，该 shard 上传其证据。它的 probe 重跑只为打印报告，对应的集成测试已由
  `windows-tests-workspace` 运行。GDI wrapper 只接受
唯一的 `capability=EXERCISED` verdict；`HOST_INCAPABLE` 仍是信息性结果，不能满足必需 gate。
`windows-smoke` shard 会构建发布用 release 二进制，并要求其有界原生 smoke 成功；
另有带原生进程期限的独立步骤，要求其 `frame-validation` 与 `device-recovery` 场景 smoke 成功。
运行 smoke 之前，它把固定版本的 ConPTY 运行时放到二进制旁边；每个 smoke 都设置
`SONICTERM_REQUIRE_CONPTY=1`，随后 `scripts/verify-windows-conpty.py` 要求已放置文件的字节正确，
且第一个 smoke 的日志中恰有一条 `kind="packaged"` 选择记录，因此退回系统 ConPTY 的构建会失败
（[终端 IO 与 VT](Terminal-IO-and-VT-zh-CN)）。该 shard 还会构建 release 版 `sonicterm-mcp` 桥接程序，并在场景
smoke 之后像 Release 工作流一样构建 MSI：安装固定版本的 cargo-wix 与 WiX Toolset（`CARGO_WIX_VERSION` 与
`WIX_TOOLSET_VERSION`，由 `test-release-tool-pins.py` 保持两个工作流一致），把主机 release 构建与已放置的
ConPTY 复制到 `main.wxs` 读取的目标三元组目录，再运行 `cargo wix`。`validate-windows-msi.ps1 -ExtractTo` 校验
MSI 并保留其管理映像（通过校验器有界、受 job 约束的 runner 解出），MCP 端到端 smoke 随后对映像中的
`sonicterm-windows.exe` 与 `sonicterm-mcp.exe` 运行，ConPTY 位于安装程序放置的位置，并设置
`SONICTERM_REQUIRE_CONPTY=1`。Release 工作流的 Windows job 以同样方式 smoke 它自己的 MSI
（[步骤说明](Local-Gate-zh-CN#步骤说明)）。

`workflow-syntax` 使用固定版本 actionlint 检查 CI 与 perf 工作流，包括 GitHub 表达式上下文
可用性及语法。tooling job 安装摘要固定的 Linux 二进制；本地主机在 PATH 中安装相同版本。
供应链脚本在工具可用时也运行它；缺失工具不能绕过独立的必需语法 gate。

Windows cfg-on 测试在进程树监管下直接运行 Cargo 报告的精确 libtest 文件。启动器把 Cargo
构建脚本的原生目录及 profile/deps 路径恢复到 PATH；`setup-windows-cairo.ps1` 将所选 triplet
的 bin 目录写入 `SONICTERM_CAIRO_BIN_DIR` 和 PATH。Cairo 默认仍为静态链接，动态 triplet
也保留 DLL 查找路径。

`windows-glyph-oracle` 只运行一次原有的 ignored 工作集 gate。只有 `perf_scenarios` example
读取 oracle，而它不是默认测试目标（`test = false`），因此 `windows-tests-workspace` 既不构建它，
也不等待 oracle；由三个 harness shard 使用 oracle。只有全部完整性、精确漂移和
起始尺寸检查通过后，才发布 S9/S12 在 72/144 DPI 下的四组 helper tile。清单绑定全部受跟踪
源码字节（含打包字体）、系统及用户字体字节和 GDI 注册表映射、runner 镜像、Rust/Cargo 版本、检出 SHA、run ID
与生产者 attempt。消费者在测试前验证输出摘要及全部绑定。GitHub 可能给同一次 run 的 Windows job
分配不同的 runner 镜像，因此仅在 runner 镜像、字体、字体注册或 Rust/Cargo 版本上不同的消费者会自行测量
helper（`SONICTERM_GLYPH_ORACLE_MODE=local`）；其他任何差异、payload 变化或摘要错误仍会失败。失败 job 重跑使用成功生产者的
attempt，而非自己的 attempt；缺失或过期 artifact 会失败。本地未指定 artifact 时仍直接测量 helper。
Workspace、普通/计数器、frame-texture/echo 和 API-cfg 套件各自绘制真实 renderer，保留全部
完整性及代表字形检查，并将每个驻留身份与实际尺寸同 helper 比较。字体内容摘要替代机器路径；
内置字体身份由源码摘要绑定，GDI 内存字体名称由完整字体清单绑定。

Windows 缓存分为 `check-windows-latest`（`windows-checks` 写入）、`test-windows-latest`
（`windows-tests-workspace` 写入，oracle 与全部测试 shard 恢复）及 `release-windows-latest`
（`windows-smoke` 写入）。Linux coverage job 使用独立的 `instrumented-ubuntu-22.04`。coverage 脚本在测量前仍丢弃插桩输出，
因此该缓存不保证插桩构建已预热。
不缓存 workspace artifact；写入仅发生于 `main` 上成功的完整 run，PR 从不写入。其它 macOS 与 Linux
缓存策略不变。编译器及环境哈希仍启用；静态检查归档不能再占据测试 codegen key。
重叠的 main run 仍可能竞争保存同一不可变 key。

Performance comparison 的分区列在 `scripts/perf-shards.json` 中，macOS 两个、Windows 三个，按各变体的实测时间均衡，使任何分区
都不决定关键路径。每个对比 job 自行构建两个 ref，因此分区从不等待其他 job 的二进制。本仓库同时最多运行五个 macOS job，常规 CI 的
`macos-core` 只占用一个 macOS 槽位，对比的两个 macOS 分区与它并行。25 分钟预算包含排队时间。余量由 exact-head CI 计时验证，而不是
本地估算。

兼容且成功的 `main` job 必须先填充 key，后续 run 才可能命中；编译器或依赖变化仍可能
导致 miss。缓存复用可减少依赖编译，不能缩短托管 runner 的排队时间。冷缓存构建以及
所有既有测试、原生和打包 gate 仍是必需的。

CI、Release 和 Wiki 发布均不设置 job 或步骤的 `timeout-minutes` 覆盖项；
GitHub Actions 平台限制仍然适用。本地与原生进程期限、输出上限及清理策略保持独立。真实 resource baseline 采集器仍把每个聚焦
PTY 命令限制为 30 秒，把 live soak 限制为 90 秒。超时会终止该命令的整个进程树，在证据包中
记录退出码 124 和部分 stdout/stderr，并继续写入校验和。

Python `*_tests.py` 入口默认使用 verbose `unittest` 输出：测试执行前立即刷新测试名称，
随后报告结果。原生依赖检查向 stderr 输出并立即刷新
`[native-dependencies] start NAME` 和 `finish NAME exit=N`。native-smoke CLI 在启动前输出
`[native-smoke] start timeout=Ns`，在 capability 验证后输出 `finish exit=N`；最终状态之前
先刷新捕获的子进程输出。安装包检查输出 `[package-check] start LABEL timeout=Ns` 和
`finish LABEL exit=N`；字体/Cairo 探针则在报告验证后以 `result=PASS` 或 `result=FAIL` 结束。
这些进度行立即刷新到 stderr，不改变 stdout 载荷、退出码或捕获的日志文件。
resource-baseline 采集器同样输出并刷新每条命令的开始/结束进度。开始行只表明正在执行，
不代表检查已通过。

### Ubuntu 22.04

稳定的 `ubuntu 22.04 / workspace, packages, X11, Wayland` 汇总 job 同时依赖
`linux-static`、`linux-core`、`linux-coverage` 与 `linux-packages`，并使用与 macOS、Windows 相同的 fail-closed 结果检查。
static shard 运行 format、workspace Clippy 与 Rustdoc（包括带 `test-util` feature 的 `sonicterm-resource`）；`macos-core` 等待它完成。
core shard 安装 Linux 编译依赖，并为 GPU 测试和 adapter probe 安装 Vulkan/lavapipe，
在 Cargo 缓存恢复后测量真实 PTY 关闭基线，随后运行 App 库与场景 harness 的 lint、一次性
workspace 测试、doctest、第一方注释、脚本标识符、exit、Rust 版本、window-owner、工作流供应链、Linux package、
release-asset、release-note 与 Wiki publisher gate。

CI 和 Release 的 Ubuntu 依赖安装步骤均不设置工作流超时覆盖项；
其命令、shard 的 fail-closed 结果和 release provenance 边界保持不变。独立的
package/runtime shard 安装 Mesa Vulkan/lavapipe、
Xvfb、Weston 和 Debian 打包工具，随后：

1. 以 release 模式构建 `sonicterm-linux` 和 `sonicterm-mcp` 桥接程序；
2. 从 Cargo metadata 推导唯一 workspace 版本；
3. 生成并验证 x86_64 `.tar.gz` 与 `.deb`；
4. 验证 desktop/AppStream metadata，并以 advisory 方式运行 `lintian`；
5. 用 Vulkan/lavapipe 在 X11/Xvfb 和 Wayland/Weston 上运行两种 package layout，以独立步骤
   分别执行默认、frame-validation 和 device-recovery 场景；
6. 在其自行启动、使用 lavapipe 的 Xvfb 上，对从所构建 `.tar.gz` 解压出的应用与桥接程序运行 MCP 端到端
   smoke（[步骤说明](Local-Gate-zh-CN#步骤说明)）；
7. 上传 package，失败时上传名称包含场景的 smoke log。

任何平台的默认 smoke 若没有原生窗口、渲染器/设备、实时 grid 中观察到的平台 shell PTY marker、
之后的原生 frame 呈现、默认预热渲染器的创建/报告/采用/子窗口呈现/释放并恢复进程渲染器计数，
以及 GPU 故障阶段，就不能通过：隔离故障之后仍须有一帧呈现；保留资源故障须停止所有呈现，而
重新执行的 PTY marker 仍须到达；设备销毁须记录为丢失，同时另一个 marker 须到达。每次调用都
使用分开的临时 config/log 根目录和可回收完整进程树的 wrapper；预热生命周期失败使用退出码
`16`，故障隔离失败使用 `17`，设备丢失失败使用 `18`。每个新建的 frame-validation 进程则要求
初次原生呈现、使后续呈现停止的持续故障，以及停止后新执行的 PTY marker。独立的 device-recovery
进程证明两个可见窗口和一个预热渲染器只经历一次共享设备重建、原 PTY 后续呈现新 marker、旧代次
事件被忽略，以及渲染器完成释放；失败返回 `19`。隔离场景保持禁用恢复。Linux 的三个场景矩阵
使用独立步骤及不同的状态/日志路径，每个原生进程仍有自己的期限。其它阶段成功但原生清理未完成时退出码
为 `20`；更早的失败保留原退出码。core shard 是唯一可在 `main` 写入 Linux 依赖 cache 的 job；
package shard 只恢复，且 workspace crate artifact 始终排除在 cache 外。

macOS 与 Windows smoke 还会读取原生编号标题，并在启动窗口及预热采用窗口上执行
Unicode 重命名与重置。读回不匹配会在 display 边界失败（退出码 `11`）。Linux 仍需
外部 X11 属性或 Wayland 合成器可见证据：winit 的 X11 getter 未实现，Wayland getter
只返回缓存。这些检查不验证操作系统切换器标签。

默认 Windows smoke 还安装生产 OLE 后端，要求主窗口、预热采用窗口及新建子窗口各自注册并撤销
自定义 drop target；运行后的报告必须证明三对成功操作、零存活注册和零失败，然后才取消
OLE 初始化。仅 Windows 的 COM 测试使用隐藏 HWND 和真实数据对象，验证重复所有者拒绝、
Unicode 文件交付、精确目标身份及清理；它们不合成或验证物理拖放手势。见
[平台集成](Platform-Integration-zh-CN)。

## Gate 盲区

- `soak-harness` 使用短时测试检查采样工具，不运行八小时的终端负载，也不能证明内存已回收。
  测量外部进程需要同时提供[两个目标身份字段](Memory-zh-CN#对运行中的进程采样)；
  仅传入 `--live` 时测量的是工具自身。

- 一次性 workspace gate 包含全部 24 个 package 的 integration test，但仍只能运行当前 host
  能够编译与执行的 target。
- `rust-logic-coverage.sh` 只对选中的确定性代码子集要求 80% line coverage。其 ignore
  regex 完全排除 9 个 crate，包括 `sonicterm-app` 与 `sonicterm-gpu`，还排除其它 crate
  中点名的原生/控制器文件。CI 在 Linux 上、`linux-coverage` job 的 `ubuntu:22.04` 容器中运行它；
  本地 runner 在 macOS 与 Linux 上都会选择它。Coverage 通过不能证明原生窗口、真实 PTY、GPU surface、
  生成 FFI、installer，或 macOS-only 与 Windows-only logic。
- 同一次运行还不带 ignore regex 重新报告同一批 profile，打印每个 workspace member 的
  line coverage，并由 `scripts/coverage-floor.py` 把每个已测量 crate 与
  `scripts/coverage-baseline.json` 中的条目比较。crate 比条目低 1.0 个百分点以上或
  没有条目时，以及报告与 workspace member 和已声明 not measured 的 crate 不一致时，CI 失败：
  有条目的 crate 不再被测量、member 既未测量也未声明，或已声明的 crate 开始报告代码行。
  测试、vendored、生成与 build script 代码会被排除并打印计数；没有可计入行的 crate 显示为
  `not measured` 及其原因。该下限只拦截回归，不拦截低覆盖率：一直偏低的 crate 仍会通过。
  每一行测量的都是在 Linux 上编译的代码：macOS 专用的字体发现、PTY 与 IO 路径、日志以及
  `sonicterm-mac` 二进制不参与编译，因此不被测量；`sonicterm-mac` 与 `sonicterm-windows` 两行只测量能在
  Linux 上编译的部分，不是这些平台上的执行覆盖率。baseline 绑定 `linux-coverage` job 的 x86_64 Linux
  容器；其它 host 上的 CI 以不可比较失败，本地运行只打印参考性 delta，不给结论。下限数值只能根据已保留运行的
  已验证证据，通过经过评审的 diff 调整，见 [Coverage 证据与重新建立基线](Development-and-Release-zh-CN#coverage-证据与重新建立基线)。
- `macos-core` 中的 `scripts/macos-logic-coverage.sh` 按 baseline 的 `macos` 段，为 80% 子集中的 macOS
  专用逻辑（`sonicterm-ui` 的 `text_edit.rs` 中的 AppKit 单词边界，以及 `command_label.rs` 的 macOS 分支）
  设置逐文件下限。CI 只在该部分写明的 arm64 runner 镜像上强制执行这些下限，在其它镜像上会失败，直到在那里重新记录；这些下限只能根据经过验证的 `macos-core`
  记录修改。该运行只对 `sonicterm-ui` 插桩，因此其它 crate 中的 macOS 专用代码没有下限；文件下限也无法发现
  小于 1.0 个百分点容差的损失，例如 `command_label.rs` 的单个 macOS 分支。
- `cargo deny --locked check` 在 `linux-core` job 与本地 gate 中，对所有 target 执行 `deny.toml`
  中的 advisory、license、ban 与 source policy。审计通过不代表被忽略的 advisory 已消失：每个
  `ignore` 条目都写明其依赖路径、上游 issue，以及可将其移除的版本。
- AppKit、Win32、X11/Wayland、字体发现、PTY、GPU 和 installer 的真实行为仍依赖平台测试、
  package smoke、release build 与手工使用；只检查 symbol 不能证明这些边界。

## 工作流供应链

`scripts/check-workflow-supply-chain.sh` 在本地及 macOS、Windows、Ubuntu core/checks
shard 强制检查 action 固定版本与 token 权限。Release 要求精确成功的 `Main CI` run，
之后才启动平台 job；它所接受的 tree 已运行过这些检查。

**远程 action 固定到完整小写 40 位提交 SHA**，并附发布版本 `# vX.Y.Z`。不同于 tag 或
分支，这个身份不能在本仓库没有可审阅变更时被重新指向。Checker 拒绝 tag、分支、缩写或
大写 SHA、tag 固定的 `docker://`，以及同一 action 的两个不同固定值。本地 `./` action
无需固定，因为代码在同一 PR 中审阅。

`dtolnay/rust-toolchain` 与其它远程 action 一样，固定到完整 commit SHA，并附 `# v1`
版本注释。每个调用点都显式传入 `toolchain: stable`。Action 实现不可变，但请求的 Rust
channel 仍跟随 stable。版本注释不等于可变的 tag 引用。

**`contents: write` 只存在于执行发布的那个 job。** 每个工作流都默认 `contents: read`，
只有 `release.yml` 与 `publish-wiki.yml` 的 `publish` job 在 job 作用域重新授予写权限。
第三方 action 继承的是所在 job 的 token，因此工作流级别的写授权等于把仓库写权限交给每个
job 中的每个 action——包括那些只做编译和打包的 job。在 release 上的后果很具体：上传步骤
在校验和合并之后运行，因此构建 job 中一个具备写权限的 token 可以发布与已验证集合不同的
字节。被允许的 job 及其准确可写 scope 列在
`scripts/check-workflow-supply-chain.py` 的 `WRITE_BOUNDARY` 中；新增一个是对该列表的
可审阅修改，而不是工作流里一行无人注意的改动。

**工作流自身不下载任何可执行文件。** `run` 块中的任何 `curl` 或 `wget` 都会使 checker
失败，只有 `API_READS` 中列出的那条只读 GitHub API 调用例外。`gh release download`、对任何
工具的 `cargo binstall`、以内联源码（`-c` 或 heredoc）启动且引用 `urllib`、`urlretrieve`、
`requests` 或 `http.client` 的 Python，以及带 `repository` 或 `run-id` 输入、从其他仓库或其他
运行拉取的 `actions/download-artifact` 步骤同样会失败；同一次运行中先前构建的 artifact 允许
下载。文本无法证明 shell 实际会执行什么，因此该规则不尝试判断内联安装步骤。该规则是防止常见
失误的护栏，而不是安全边界：执意为之的工作流作者仍能以其他方式获取文件，真正的控制手段是审阅
工作流改动。预编译工具（`cargo-deny`、`cargo-llvm-cov`、`actionlint`）只能通过
`bash scripts/install-pinned-tool.sh <tool>` 安装。它唯一的输入是工具名：从
`scripts/pinned-tools.json` 读取版本、release URL 与 SHA-256，下载到新建目录，校验该文件的
SHA-256，之后才解包并安装。安装脚本信任 runner `PATH` 上的工具（`curl`、`sha256sum` 或
`shasum`、`tar`、`install`、`python3`）；它校验下载的文件，而不校验执行校验的工具。Checker
要求 manifest 的每个字段：精确的 `X.Y.Z` 版本、64 位十六进制摘要、https GitHub release URL、
取值为 `linux` 或 `macos` 的 `os`、取值为 `aarch64` 或 `x86_64` 的 `arch`、相对路径的归档
`member`、非空的 `version_args` 以及 `version_output`，并要求每个工具都只以工具名调用该脚本安装。升级工具版本是对
manifest 的可审阅修改。

Checker 只接受为 `jobs`、`steps`、`uses` 和 `permissions` 直接写出的 block mapping。
它会拒绝 flow mapping、显式 mapping key、anchor、alias 和 merge key，而不是尝试局部解释
可能隐藏可变 action 或写权限的 YAML 形式。出于同样原因，显式 YAML type tag 也会被拒绝。
带引号的标量 key 和权限值仍受支持，并会在策略检查前规范化。

Dependabot 的 `github-actions` 生态被刻意设为不过滤，这与 `cargo` 生态只允许 patch 的策略
不同。固定的 SHA 没有浮动 tag 去吸收上游修复，因此一个 Dependabot 无法推进的固定引用就是
一个会腐坏的固定引用，它压住的安全补丁永远不会到达。Dependabot 会同时改写 SHA 和它的尾注
版本号。

必需的 `tooling` job 还运行 `source-size`，先验证契约测试，再强制跟踪的第一方源文件
不得超过 1,000 行。精确范围和排除项见[本地门禁](Local-Gate-zh-CN)。
