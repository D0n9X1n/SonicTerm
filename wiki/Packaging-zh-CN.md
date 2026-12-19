# 打包

[English](Packaging)

按主机平台选择下方命令，在 `dist/` 生成本地包，不会自动发布。发布授权与流程见
[发布流程](Release-Process-zh-CN)，包内原生行为见[平台集成](Platform-Integration-zh-CN)。

## 版本与输出边界

根 `Cargo.toml [workspace.package].version` 是所有第一方 crate 的版本来源。本地命令需要
版本时，应通过 Cargo metadata 读取所有 workspace member，并确认只有一个共同版本：

```bash
version="$(cargo metadata --no-deps --format-version 1 | python3 -c '
import json, sys
metadata = json.load(sys.stdin)
members = set(metadata["workspace_members"])
versions = {p["version"] for p in metadata["packages"] if p["id"] in members}
assert len(versions) == 1, sorted(versions)
print(versions.pop())
')"
```

Release tag 会增加 `v` 前缀。`scripts/prepare-release-assets.py check-version` 会拒绝
不能匹配每个 workspace package 的 tag。第一方打包可执行脚本都直接位于 `scripts/`。

每种安装包都将固定源码并静态链接的 winit 依赖的 `crates/sonicterm-winit/LICENSE`
以 `LICENSE-winit-Apache-2.0` 文件名附带，并将编译进解析器的 X11 颜色名表的 X.Org 声明
`crates/sonicterm-vt/LICENSE-X11-rgb` 以 `LICENSE-X11-rgb` 文件名附带。

## 应用图标

`assets/icons/source/sonic.svg` 是唯一的图标母版。`bash scripts/bake-icons.sh` 用 `rsvg-convert`
（`brew install librsvg imagemagick`）从它渲染所有导出文件，每个尺寸都直接从矢量渲染，而不是从一张位图缩小，
因此小图标边缘依然清晰。`assets/icons/exports/` 下的导出文件已提交，打包时原样复制：发布 job 不会重新烘焙，
所以审阅者看到的图标就是发布的图标。

| 导出文件 | 内容 | 使用者 |
| --- | --- | --- |
| `sonic.icns` | 十个 iconset 槽位，16 pt 到 512 pt 的 1x 与 2x | macOS bundle 的 `CFBundleIconFile`；缺少它时 `make-macos-dmg.sh` 拒绝打包 |
| `sonic.ico` | 16、20、24、30、32、36、40、48、60、64、72、80、96 和 256 px | Windows exe 资源、MSI 及其快捷方式；Windows 在 100% 到 400% 的每个缩放比例下取精确尺寸 |
| `png/sonic-<N>.png` | 16、22、24、32、48、64、128、256、512 和 1024 px，以及 `@2x` 成对文件 | Linux `hicolor/<N>x<N>/apps`；256 px 文件同时是运行时窗口与任务栏图标 |
| `sonic.svg` | 母版的副本 | Linux `hicolor/scalable/apps` |

圆角方形占画布的 92%。Windows 会在任务栏图标周围再加自己的内边距，边距更宽会让 SonicTerm 比相邻图标小一个尺寸档。
`scripts/workflow_packages_tests.py` 中的 `IconExportTests` 检查每个尺寸、`.ico` 与 `.icns` 的条目，
以及 scalable 副本与母版一致。

## macOS 安装包

### 要求与命令

请在目标 macOS 架构上构建和打包，并使用链接该程序时提供 Homebrew 库的同一主机。
`.cargo/config.toml` 为 macOS 构建中的 rustc 和每个由 `cc` 构建的 C 库设置
`MACOSX_DEPLOYMENT_TARGET = "15.0"`。Bundle 的最低 macOS 版本取 15.0、可执行文件及全部内嵌
dylib 的部署目标中的最大值。SonicTerm 支持运行 macOS 15+ 的 Apple Silicon 设备。Intel DMG 仅作为发布产物提供，不提供支持。
发布时，两种架构都强制检查 15.0 的部署上限，依赖要求更新系统时打包失败。打包后的可执行文件以弱 dylib 方式加载系统
`/usr/lib/libhvf.dylib`（FreeType 用它渲染苹方），因此缺少其渲染器的 macOS 15.0 至 15.3 仍能启动；
该加载为强加载或缺失时，`scripts/check-macos-weak-hvf.py` 会让 CI 和发布打包失败。请检查 `LSMinimumSystemVersion` 和
`Resources/native-libraries.json` 获取产物的实际要求。正式发布包由对应架构的 CI runner 组装。

Intel 仅在发布时构建。发布任务只在执行 `brew install cairo pkg-config` 时设置
`HOMEBREW_NO_INSTALL_UPGRADE=1`。Homebrew 会安装缺少的软件包，不升级 runner 上已有的包。
这样可以避免升级 Cairo 时引入与 runner 自带的 Python 冲突的 Python 版本。

Apple Silicon 的 CI 和发布 job 运行 `scripts/setup-macos-native.py` 而不是 `brew install cairo`，
因此无论 Homebrew 当前 bottle 声明什么版本，链接的 Cairo 都不超过 15.0 下限。该脚本下载
`scripts/macos-native-bottles.json` 中固定的 Cairo 1.18.4 及其运行时库的 macOS 14（`arm64_sonoma`）
bottle，检查每个下载的大小和 SHA-256，并把它们解压到 runner 临时目录下的私有前缀中，布局与 Homebrew 的
`Cellar/<formula>/<version>` 和 `opt/<formula>` 相同。它从不运行 Homebrew，因此任何已安装的 formula 及其
依赖都不会改变。它把 bottle 中的 Homebrew 路径改写为该前缀，重新签名每个改写过的 dylib，拒绝最低 macOS
高于 15.0 或加载前缀与系统以外库的 dylib，并让 `PKG_CONFIG_PATH` 指向该前缀供构建使用。Rust 构建需要
Cairo/pkg-config，打包需要
`create-dmg`：

```bash
brew install cairo pkg-config create-dmg
cargo build --release -p sonicterm-mac
cargo build --release -p sonicterm-mcp

version="$(cargo metadata --no-deps --format-version 1 | python3 -c '
import json, sys
metadata = json.load(sys.stdin)
members = set(metadata["workspace_members"])
versions = {p["version"] for p in metadata["packages"] if p["id"] in members}
assert len(versions) == 1, sorted(versions)
print(versions.pop())
')"
case "$(uname -m)" in
  arm64)  suffix=mac-aarch64 ;;
  x86_64) suffix=mac-x86_64 ;;
  *) printf 'unsupported architecture: %s\n' "$(uname -m)" >&2; exit 1 ;;
esac

bash scripts/make-macos-dmg.sh \
  target/release/sonicterm-mac \
  "$version" \
  "$suffix"
```

输出为 `dist/SonicTerm-<version>-<suffix>.dmg`。脚本的 `macos-bundle.py dmg` 镜像阶段在
`create-dmg` 可用时优先使用它；只有命令正常以非零状态退出且进程组没有残留成员时，才回退到
`hdiutil`。未安装 `create-dmg` 时直接使用 `hdiutil`；启动失败、超时、信号终止、中断、无法
取得退出状态，以及残留进程数量为正数或未知，都会使打包失败，而不是触发回退。

镜像命令和重试等待共享 300 秒的单调时钟预算，其中为进程组检查、回收和输出排空预留 60 秒。
每条命令最多运行 120 秒，且只有预留时间之前还剩至少 30 秒时才会启动。只有已正常失败且进程组
清空的命令输出精确诊断 `hdiutil: create failed - Resource busy`，才允许重试：最多尝试三次，
间隔 10 秒，并且等待与下一次尝试的最短预算必须都能容纳。延迟唤醒后会重新检查预算。这是受监督
的命令预算，不是操作系统调度、文件系统或整个 bundle 组装阶段的硬截止时间。

每次尝试前都会移除上一次尝试留下的私有不完整镜像。只有成功且进程组已清空的命令生成的非空普通
`.dmg` 文件（不能是符号链接），才会原子替换目标；失败时保留原有目标。原始命令日志及
`result.json` 保留在新建的同级 `<output>.creation-*` 目录中。CI 与 Release 的失败上传仅包含
这些日志和 JSON，不上传暂存镜像。监督器检查并终止命令所在的进程组；脱离该组的后代不在此保证
范围内。不会终止共享磁盘镜像服务，进程组为空也不证明没有镜像仍处于挂载状态。

### Bundle 布局与信任

DMG 内包含 `SonicTerm.app`：

```text
SonicTerm.app/Contents/
├── MacOS/sonicterm-mac
├── MacOS/sonicterm-mcp
├── Info.plist
├── Frameworks/*.dylib
└── Resources/
    ├── assets/{fonts,themes,keymaps,icons,i18n}/
    ├── licenses/
    ├── native-libraries.json
    └── sonic.icns
```

`Info.plist` 写入传入的版本、bundle id `com.d0n9x1n.sonicterm`、
`ATSApplicationFontsPath=assets/fonts`，声明两个 Shell 角色、`LSHandlerRank=Alternate`
的文档类型（脚本：`public.shell-script` 和 `com.apple.terminal.shell-script`；Unix
可执行文件：`public.unix-executable`），以及一个 `CFBundleURLTypes` 条目
`com.d0n9x1n.sonicterm.terminal-links`，声明 `ssh` 和 `x-man-page` scheme。不声明
`telnet`。这些声明只让 SonicTerm 成为可选项；安装不会更改任何默认 handler。内置的 Symbols Nerd Font
Mono 及其 MIT 许可证仅保存一次，运行时和 AppKit/CoreText 共用同一路径。正文字体使用系统自带的 Menlo，
因此不打包正文字体。

`scripts/macos-bundle.py` 从已安装的 Homebrew keg 递归收集可执行文件依赖的非系统 dylib，
核对架构，将加载路径改为 bundle 内相对路径，并移除构建主机的 rpath。安装包附带必需的
许可证、安装收据、源文件/打包文件摘要和实际库版本；来源信息缺失或依赖无法解析会使
打包失败。系统库仍由 macOS 提供。各 dylib 先独立签名，再封装整个 app 的签名；验证器
检查最终依赖集合和清单。这不改变源码固定的 FreeType/HarfBuzz 栈，也不要求用户安装
Homebrew。

`scripts/make-macos-dmg.sh` 从 app 二进制旁边或 `SONICTERM_MCP_BIN` 复制 agent 桥接程序
`sonicterm-mcp`，缺失时失败。`scripts/macos-bundle.py` 要求它存在：缺少 `Contents/MacOS/sonicterm-mcp` 时
`bundle` 与 `verify` 都会失败，并把它作为伴随可执行文件校验：只加载系统库、没有 rpath、架构与 app 一致，
且所需的最低 macOS 不高于 app。由于 `test-macos-package.py` 对挂载的 DMG 运行该 `verify`，缺少桥接程序的
DMG 会校验失败。桥接程序在原生 bundle 步骤之后、bundle 封签之前单独做 ad-hoc 签名：Intel 链接器产出的
桥接程序未签名，而封签会拒绝未签名的嵌套可执行文件。

原生依赖收集完成后，脚本将 `LICENSE-winit-Apache-2.0` 和 `LICENSE-X11-rgb` 加入
`Contents/Resources/licenses`。所有资源组装完成后，再施加并校验 ad-hoc 签名。
它不使用 Apple Developer ID，也不做 notarize。下载的安装包可能显示标准的
“无法验证开发者”提示；首次启动可使用 Finder
右键菜单中的**打开**。

Apple Silicon CI 和两种架构的原生发布任务都会在 DMG 打包前，对刚构建的
`sonicterm-mac --runtime-smoke` 运行必需原生 smoke。有界 wrapper 使用分开的临时
config/log 根目录，保留 `HOME`，移除继承的 `NO_COLOR`，并要求原生窗口、渲染器/设备、
实时 grid 中的 PTY marker、之后的呈现和完整默认预热渲染器生命周期。

这些任务还会在各自的原生主机上生成 DMG，然后运行
`python3 scripts/test-macos-package.py --dmg <image> --state-dir <new-directory>`。
验证器将只读挂载镜像中的 app 复制到临时安装路径，检查签名和依赖清单，再针对子进程
拒绝 Homebrew 文件读取，运行应用和 Cairo 绘制。原生 LaunchServices 探针核对内置符号字体的
URL 指向 bundle，避免误用系统中已安装的同名字体。它验证基本 Cairo 渐变像素，不是
完整的 COLR 字形测试。只有 `open -W` 在建立等待前进程已退出时产生的精确
`kevent`/“No such process” 错误，且本次新报告已以唯一、完整的通过判定结束，才会被接受；
其他启动失败和超时仍使验证失败。同一可执行文件分别使用单份/重复字体生成 UDZO 镜像，报告实际
压缩后节省量，并与逻辑文件大小和新增 Cairo 库大小区分。不会移动或重命名主机库。
日志及 `package-evidence.json` 保留检查和尺寸证据。
验证器的命令共享自启动起 420 秒的准入截止时间，并为挂载清理预留 75 秒。只有测量镜像
`hdiutil create` 的临时性 `Resource busy` 失败会重试，最多两次；挂载自身只执行一次，
包括发生 `Resource temporarily unavailable` 时。

挂载使用 local-gate 进程组监督器。挂载前，完整的 `hdiutil info -plist` 清单必须证明解析后的
镜像及私有挂载点均未挂载。命令成功本身不够：后续清单必须标识一个新镜像及其精确私有
挂载点/设备，验证器才会读取它。整盘和分区条目（包括未挂载的设备）都被保留；清单格式
错误、截断或污染、挂载冲突以及进程是否结束未知，都会明确失败。只有精确匹配监督器的
日志封装后才提取命令输出：POSIX 的头尾记录，或具有完整进程托管证据的单个成功 strict
Windows 执行阶段。阶段元数据保留在原始日志中，子进程字节不变；意外阶段或封装变化
即使命令退出码为零也会失败。跨平台测试覆盖两种封装，但不会在 Windows 上挂载 DMG。

原始监督日志和 `attachment-result.json` 在验证器状态目录中记录命令及镜像清单。失败后仅在
预算允许时于第 0、2、5 秒进行最多三次只读观察；跳过必需观察会失败，不能解释为没有挂载。
只有当前清单证明挂载为本次调用新建且命令预算足够时才尝试卸载，不处理归属不明或外部镜像。
后续清单必须确认其消失；即使卸载命令成功，跳过或失败的确认仍算失败。后续成功完成归属明确的
卸载和消失确认后，较早的观察错误仍单独保留。无法读取的镜像别名会阻止证明，包括清理阶段，
不会被假定为外部镜像。清理也失败时仍优先报告原始验证错误，不会终止共享磁盘镜像服务。

清单查询最多 3 秒，挂载最多 60 秒，卸载最多 20 秒。验证命令会在 75 秒挂载清理预留之外，
另留运行器的 10 秒超时清理余量。挂载相关命令准入计入 15 秒普通监督余量。首次清理查询
保护 35 秒供卸载使用；后续观察保护 55 秒供卸载和确认使用。即使确认预算不再足够，只要
卸载自身的 35 秒余量足够仍可执行。缓慢的进程组扫描可能超出这些余量，因此准入期限不是
严格的墙钟上限，workflow 超时仍是最外层限制。不保证挂载一定释放或逃离的辅助进程一定
清理完毕。进程组结束和有限次清单观察不能证明逃离进程组的辅助进程以后不会完成挂载。

`SONICTERM_PACKAGE_DIR` 可选择独立输出目录。第四个可选参数 `--bundle-only` 只组装和
验证 app，不生成 DMG。`SONICTERM_MAX_MACOS_MINIMUM` 默认为 `15.0`，
即两种架构的正式策略。开发者可为使用较新 Homebrew bottle 的本地实验显式指定更高上限，但该产物
不是受支持的正式发布包。验证器通过 `--max-minimum-macos` 接收相同上限，不会修改 Mach-O
部署目标来伪装兼容性。

## Windows 安装包

### 要求与命令

请使用 Windows x64 主机，并安装 MSVC target、vcpkg、`cargo-wix` 0.3.9 和 WiX
Toolset 3.14.1.20250415。CI 逻辑覆盖率使用 `cargo-llvm-cov` 0.9.1。
`scripts/setup-windows-cairo.ps1` 会通过 `VCPKG_ROOT`、
`VCPKG_INSTALLATION_ROOT` 或 `C:\vcpkg` 查找 `vcpkg.exe`，再安装静态 Cairo 和 pkgconf。
Cairo 静态链接所用的库名与 vcpkg 的文件名并不总是一致（zlib 1.4 安装的是 `libzs.lib` 并列出 `-llibzs`，
但链接器被要求查找 `zs.lib`），因此 `setup-windows-cairo-aliases.ps1` 会把 vcpkg 缺少的每个所列库，以带与
不带 `lib` 前缀的 `<name>.lib` 复制到一个每次运行都会清空并重建的别名目录，因此复制件不会在 vcpkg 升级后
残留。`LIB` 中 vcpkg 的 lib 目录排在前面，因此真实的库总是优先于复制件；找不到某个库时 setup 会报错并给出其名称。

```powershell
rustup target add x86_64-pc-windows-msvc
cargo install cargo-wix --version 0.3.9 --locked
choco install wixtoolset --version 3.14.1.20250415 --no-progress -y

. .\scripts\setup-windows-cairo.ps1
cargo build --release --target x86_64-pc-windows-msvc -p sonicterm-windows
cargo build --release --target x86_64-pc-windows-msvc -p sonicterm-mcp
python scripts/setup-windows-conpty.py --destination target/x86_64-pc-windows-msvc/release
$version = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).packages |
    Where-Object name -eq sonicterm-windows | Select-Object -ExpandProperty version
$numericVersion = ($version -split '[-+]')[0]
New-Item -ItemType Directory -Force -Path dist | Out-Null
Push-Location .\crates\sonicterm-windows
cargo wix --package sonicterm-windows --target x86_64-pc-windows-msvc `
    --install-version $numericVersion --no-build --nocapture --output ..\..\dist\
Pop-Location
$msi = Get-ChildItem .\dist\*.msi -ErrorAction Stop
.\scripts\validate-windows-msi.ps1 -MsiPath $msi.FullName -ExpectedVersion "v$version"
```

必须在执行 build 的同一个 PowerShell 进程中 dot-source Cairo 脚本。它会为当前进程设置
`PKG_CONFIG`、`PKG_CONFIG_PATH` 和 `SYSTEM_DEPS_CAIRO_LINK=static`；换一个 shell
就会丢失。如果刚安装 WiX，请重启 shell 或把其 `bin` 目录加入 `PATH`。

非管理员 shell 可能输出 `LGHT1105: Validation could not run due to system policy`。
这表示没有执行 ICE validation，本身不改变 MSI 内容。独立 COM 验证器仍会检查 MSI 的
Property、Component、Feature、FeatureComponents 和 SummaryInformation 数据。它要求
ProductVersion 等于数字 SemVer 核心、UpgradeCode 稳定、ProductCode 非空、template 为
`x64;1033`，且 `Binaries` 精确引用十一个 64 位 component，其中包括 key path 为
`conpty\conpty.dll` 的 `conpty_runtime`。预发布/构建后缀仍属于 tag
来源证明，但不能进入 MSI ProductVersion。

CI 与 Release 会在 MSI artifact 继续流转前运行刚构建的
`sonicterm-windows.exe --runtime-smoke`。普通 CI 另行要求 GDI capability 探针给出唯一
`EXERCISED` verdict；`HOST_INCAPABLE` 只提供信息，不能通过 gate。运行 smoke 使用真实
ConPTY/`cmd.exe`、分开的临时 config/log 根目录，以及与 macOS/Linux 相同的窗口、渲染器、
marker、呈现和预热渲染器生命周期契约。

工具更新通过独立的 `tooling` pull request 完成。中央 workflow 版本、Packaging 的两个语言文件和
一致性测试必须一起修改；合并前运行 mutation 测试并验证新构建的 MSI。不要先浮动工具，
再事后记录碰巧选中的版本。

### 安装布局与注册

`cargo wix` 使用 `crates/sonicterm-windows/wix/main.wxs`。Per-machine MSI 的核心布局位于
`Program Files\SonicTerm`：

```text
SonicTerm/
├── sonicterm-windows.exe
├── sonicterm-mcp.exe
├── LICENSE-winit-Apache-2.0
├── LICENSE-X11-rgb
├── conpty/
│   ├── conpty.dll
│   ├── OpenConsole.exe
│   ├── LICENSE
│   └── NOTICE.md
└── assets/
    ├── themes/*.toml
    ├── keymaps/*.toml
    ├── fonts/*.ttf
    └── icons/exports/{sonic.ico,sonic.icns}
```

`scripts/setup-windows-conpty.py` 从 `scripts/windows-conpty.json` 以 URL、大小和
SHA-256 固定的微软 `Microsoft.Windows.Console.ConPTY` 包中放置 `conpty.dll` 和
`OpenConsole.exe`，并从仓库中的 `scripts/LICENSE-conpty` 放置 `LICENSE`，同一清单固定
其大小和 SHA-256。写入前校验压缩包、每个成员和许可证文件，遇到不完整或不同的
`conpty` 文件夹时拒绝而不覆盖。MSI 从 `scripts/NOTICE-conpty.md` 取得 `NOTICE.md`，
其验证器固定该文件的大小和 SHA-256。
运行时的选择规则见 [终端 IO 与 VT](Terminal-IO-and-VT-zh-CN)。

agent 桥接程序 `sonicterm-mcp.exe` 与 `sonicterm-windows.exe` 安装在同一目录、同一个
`binary0` component 中，因此默认路径为 `C:\Program Files\SonicTerm\sonicterm-mcp.exe`。
若 MSI 的 File 表中 `binary0` 里没有非空的 `sonicterm-mcp.exe`，`validate-windows-msi.ps1` 会使其校验失败。
使用 `-ExtractTo <新目录>` 时，它还会保留通过其有界、受 job 约束的 `msiexec /a` runner 解出的管理映像，且只在
MSI 校验通过后保留。PR CI（`windows-smoke`）与 Release 工作流都用固定版本的 cargo-wix 与 WiX 构建 MSI，以这种
方式校验，并对映像中的应用与桥接程序运行 `scripts/mcp-smoke.py`，因此发布的桥接程序在合并前和发布时都会被
端到端验证。

它创建开始菜单快捷方式，并把 `INSTALLDESKTOPSHORTCUT` property 的默认值设为 `1`。
它为 `.ps1`、`.cmd`、`.bat` 和 `.sh` 注册 SonicTerm ProgID、Default Apps capabilities
与 `OpenWithProgids`，并在安装
或卸载后广播 `SHCNE_ASSOCCHANGED`。它不会写扩展名默认值或 `UserChoice`；卸载只删除
SonicTerm 自己的值。MSI 未签名。

## Linux 安装包

### 要求与命令

Linux 安装包面向 x86_64，GLIBC symbol version 上限为 2.35。Release builder 使用
Ubuntu 22.04。本地完整打包需要 Rust/Cairo、Fontconfig、X11、Wayland 开发依赖，以及
`tar`、`gzip`、`dpkg-deb`、`dpkg-shlibdeps`、`readelf`、`file`、Perl 和 Python 3。

```bash
cargo build --release -p sonicterm-linux
cargo build --release -p sonicterm-mcp
version="$(cargo metadata --no-deps --format-version 1 | python3 -c '
import json, sys
metadata = json.load(sys.stdin)
members = set(metadata["workspace_members"])
versions = {p["version"] for p in metadata["packages"] if p["id"] in members}
assert len(versions) == 1, sorted(versions)
print(versions.pop())
')"
tag="v${version}"
SOURCE_DATE_EPOCH="$(git show -s --format=%ct HEAD)" \
  bash scripts/make-linux-packages.sh target/release/sonicterm "$tag" dist
bash scripts/test-linux-packages.sh \
  "dist/SonicTerm-${tag}-linux-x86_64.tar.gz" \
  "dist/SonicTerm-${tag}-linux-x86_64.deb"
```

脚本从所给二进制旁边或 `SONICTERM_MCP_BIN` 取得 `sonicterm-mcp`，缺失时失败。

非 Linux 主机可用 `scripts/make-linux-packages.sh --stage-only` 组装共同 payload，
但不能生成或校验 ELF 安装包。

### 便携与 Debian 布局

两个 artifact 来自同一个规范化 staged payload。时间戳取自 `SOURCE_DATE_EPOCH`；tar
中的 owner/group 是数值形式的 root/root。

可重定位归档为 `SonicTerm-<tag>-linux-x86_64.tar.gz`：

```text
SonicTerm-<tag>-linux-x86_64/
├── sonicterm
├── sonicterm-mcp
├── assets/{fonts,themes,keymaps,icons,i18n}/
├── share/applications/com.d0n9x1n.SonicTerm.desktop
├── share/applications/com.d0n9x1n.SonicTerm.open-script.desktop
├── share/man/man1/sonicterm.1
├── share/metainfo/com.d0n9x1n.SonicTerm.metainfo.xml
├── share/icons/hicolor/{16,22,24,32,48,64,128,256,512}x…/apps/com.d0n9x1n.SonicTerm.png
├── share/icons/hicolor/scalable/apps/com.d0n9x1n.SonicTerm.svg
├── LICENSE
├── LICENSE-SymbolsNerdFont-MIT
├── LICENSE-winit-Apache-2.0
├── LICENSE-X11-rgb
└── README.md
```

Debian package 为 `SonicTerm-<tag>-linux-x86_64.deb`，安装到：

```text
/usr/bin/sonicterm
/usr/bin/sonicterm-mcp
/usr/share/sonicterm/assets/{fonts,themes,keymaps,icons,i18n}/
/usr/share/applications/com.d0n9x1n.SonicTerm.desktop
/usr/share/applications/com.d0n9x1n.SonicTerm.open-script.desktop
/usr/share/man/man1/sonicterm.1.gz
/usr/share/metainfo/com.d0n9x1n.SonicTerm.metainfo.xml
/usr/share/icons/hicolor/{16,22,24,32,48,64,128,256,512}x…/apps/com.d0n9x1n.SonicTerm.png
/usr/share/icons/hicolor/scalable/apps/com.d0n9x1n.SonicTerm.svg
/usr/share/doc/sonicterm/{copyright,LICENSE-SymbolsNerdFont-MIT,LICENSE-winit-Apache-2.0,LICENSE-X11-rgb,README.md}
```

Builder 会检查 x86_64 ELF，并拒绝高于 2.35 的 GLIBC requirement。`dpkg-shlibdeps`
从 `sonicterm` 和 `sonicterm-mcp` 推导已链接的 `Depends`；脚本还会加入 `libxkbcommon-x11-0`，因为 winit 在 X11 下动态
加载它。便携归档的主机在使用 X11 时必须提供 `libxkbcommon-x11.so.0`。打包脚本会验证
内置符号字体，以及主题、键位、图标、英文和简体中文 catalog。正文字体使用 fontconfig 的
`monospace`，因此安装包不携带正文字体。

Debian man page 用 `gzip -n -9` 压缩，因此不含文件名和时间戳，并以 `0644` 权限安装。
终端条目声明启动器参数；隐藏的 open-script 条目以草稿方式打开 shell 脚本。见
[平台集成](Platform-Integration-zh-CN)。

### 选择 SonicTerm 作为终端

安装不会改变任何默认设置。安装包不带 maintainer script，因此不会注册
`x-terminal-emulator` alternative：`update-alternatives --install` 可能切换处于自动模式的
组，相当于安装时接管默认终端。它也不声明 `Provides: x-terminal-emulator`，因为只提供
虚拟包而没有 `/usr/bin/x-terminal-emulator` 链接，可能让依赖它的软件包得到一个并不存在的
程序。SonicTerm 满足 Debian Policy 11.8.3 的要求（具有 execvp 语义的 `-e`、`-T`、VT100
仿真），并因此省略了其中两条建议。

要让 SonicTerm 成为 Debian 的 `x-terminal-emulator`：

```sh
sudo update-alternatives --install /usr/bin/x-terminal-emulator x-terminal-emulator /usr/bin/sonicterm 20 \
  --slave /usr/share/man/man1/x-terminal-emulator.1.gz x-terminal-emulator.1.gz /usr/share/man/man1/sonicterm.1.gz
sudo update-alternatives --set x-terminal-emulator /usr/bin/sonicterm
```

撤销：

```sh
sudo update-alternatives --remove x-terminal-emulator /usr/bin/sonicterm
```

请在删除安装包之前运行撤销命令；安装包不会删除它没有注册的 alternative。

对于 xdg-terminal-exec（GLib 2.75 及以后版本使用），在 `~/.config/xdg-terminals.list`
中加入这一行：

```text
com.d0n9x1n.SonicTerm.desktop
```

该条目必须位于 XDG applications 目录中才能被解析。Debian 安装包把它安装到
`/usr/share/applications`；使用便携归档时，把 `share/applications/*.desktop` 复制到
`~/.local/share/applications/`，并确保 `sonicterm` 在 `PATH` 中。KDE 用户在系统设置 →
默认应用程序 → 终端模拟器中选择 SonicTerm。

### 安装包校验与运行证明

`scripts/test-linux-packages.sh` 会检查源码契约；传入路径时还会验证两种已构建布局。
CI 另行验证 desktop entry、AppStream metadata 和 Debian dependency field；`lintian`
结果在 CI 中只作提示。

`scripts/smoke-linux-packages.sh` 要求在临时 Linux container 中以 root 运行。它解压 tarball、
安装 Debian package、强制 Vulkan 使用 Mesa lavapipe，然后先在 X11/Xvfb、再在 headless
Wayland/Weston 上运行两种布局。可选的第三个参数为 `default`、`frame-validation` 或
`device-recovery`；省略时选择 `default`，空值或未知名称会在安装包或启动显示服务前失败。
每种布局都在 `--` 之前把
场景传给 `native-smoke-runner.py`，并使用独立的场景/显示后端/包布局状态目录和日志。包装器
移除继承的 `NO_COLOR`、保留 `HOME`，并把每个子进程限制为 45 秒。在 POSIX 上它终止该
进程组；离开此组的后代不在这个期限的约束内。

CI 与 Release 用三个独立步骤运行默认、frame-validation 和 device-recovery 矩阵，不设置工作流
超时覆盖项；每个原生进程仍有自己的期限。默认冒烟要求原生窗口与渲染器/设备、实时 grid 中的
`/bin/sh` marker、后续呈现、预热渲染器生命周期，以及隔离故障、保留资源故障和设备丢失检查。
帧验证从新进程开始，在初次呈现后注入持续故障，并要求呈现停止且新执行的 PTY marker 到达。
设备恢复使用另一个进程，先建立两个可见窗口和一个预热渲染器，再销毁它们的共享设备，要求只重建
一次、两个窗口在替换代次上呈现包含新 marker 的帧，并在释放后恢复原有渲染器计数。原 PTY 身份
必须保留，旧代次回调不能触发第二次重建。故障隔离失败返回 `17`，设备丢失失败返回 `18`，恢复失败
返回 `19`，其它阶段成功但 PTY 清理未完成返回 `20`；更早的失败优先。首个失败用例停止对应矩阵并
保留其退出码。
失败日志名为 `sonicterm-<场景>-<显示后端>-<包布局>-smoke.log`，匹配上传 glob。
脚本会拒绝替换已有的 SonicTerm Debian 安装。

## 发布交接

本地包不会自动发布。Tag 驱动的 release 先验证全部 workspace 版本与类型化包片段，
再上传五个包、`release-assets.json` 和 `SHA256SUMS.txt`。准确 tag 规则与发布步骤见
[发布流程](Release-Process-zh-CN)。
