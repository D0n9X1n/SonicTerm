# 渲染与字体

[English](Rendering-and-Fonts)

本页沿带样式的单元格介绍字体、图集、GPU/CPU 绘制与保留帧损伤。
适配器选择和帧节奏见[渲染模式](Rendering-Modes-zh-CN)，分配上限与记账见[内存](Memory-zh-CN)。

### 流水线与所有权

```mermaid
flowchart LR
    grid["带样式的网格单元格"] --> runs["样式与字符簇片段"]
    runs --> shape["FontStack + HarfBuzz 塑形"]
    shape --> fallback["回退字体解析"]
    fallback --> raster["DirectWrite 或 FreeType 光栅化"]
    raster --> glyphAtlas["CPU 字形图集"]
    media["已解码内联媒体"] --> imageAtlas["CPU 图像图集"]
    glyphAtlas --> presenter{"使用 Windows 软件呈现器？"}
    imageAtlas --> presenter
    presenter -- 是 --> cpu["读取 CPU 图集与实例，合成完整 BGRA 帧"]
    cpu --> gdi["GDI 呈现"]
    presenter -- 否 --> upload["脏矩形上传"]
    upload --> gpu["将实例绘入保留的 GPU 帧"]
    gpu --> blit["复制到交换链并呈现"]
```

`sonicterm-render-model` 是与渲染器无关的边界。应用为每个可见窗格提供一个
`FramePane`，其中包含冻结的网格、窗格矩形、视口、光标、焦点、滚动条、广播状态和内联图像。
它用独立参数传递 UI 状态。
`sonicterm-gpu::core::GpuRenderer` 负责帧组装，并分派到其私有呈现器。网格、配置和界面类型
通过未改动的整 crate `render_model::boundary` 重导出进入渲染器。字体回退在 FontStack
内部运行；渲染器自身不附加任何 loader。

主窗口和子窗口在 `RedrawRequested` 中投影已安装的文本快照，既不探测也不锁定解析器。
每个可见窗格的图像存储通过 `try_snapshot` 一次返回图像列表及其修订号。任一存储正忙就推迟整帧。
`FramePlan` 在塑形前确定裁剪区域和视口行槽。`GpuRenderer::render_snapshot_releasing`
在组帧时借用窗格，在呈现前释放图像快照。CPU 图集和缓存仍会更新并保留状态。

### 完整行对齐

每个窗格只把不足一行的剩余空间移到文字网格上方，让完整行贴近配置的底部 padding。
偏移按整数物理像素应用，因此底部仍可能剩下不足一个像素。字号、行高、PTY 尺寸及配置的
padding 不变。受资源限制而行数较少的网格不吸收整行的未使用区域；若网格已经高于截断后
的像素矩形，则不再向下偏移。

文字背景、字形、光标、选区、链接、内联媒体与终端输入法共用规划后的网格原点。窗格装饰、
焦点闪烁、滚动条、分隔条和底部标签栏保持原几何。边距不对应终端单元格。窗口尺寸、DPI、
字体或 padding 变化会使旧布局失效。

### 字体发现与匹配

`sonicterm-engine::FontStack` 把 `sonicterm-font` 适配给渲染器。默认主字体族是
平台自带的等宽字体：macOS 为 Menlo，Windows 为 Cascadia Mono，Linux 为 fontconfig 的
`monospace`。SonicTerm 不内置正文字体。匹配会考虑字体族、样式、字重、字宽、字体面索引、变体和码点
覆盖范围。可变字体元数据损坏、缺失或越界时，会回退到基础 OS/2 字重与字宽，不会中止应用。

平台字体发现隐藏在 `FontLocator` 之后：

- macOS 使用 CoreText 回退与字体 URL。CoreText 选出的字体无法打开或不包含某个字符时，改用一份通用列表：
  Menlo、按用户语言排列的系统级联字体、Apple Symbols，以及用于简体中文的 Hiragino Sans GB、
  Songti SC 和 Arial Unicode MS。macOS 15 上 CoreText 为中文选择的苹方是 `hvgl` 字体集，FreeType 只在
  macOS 15.4 及更高版本上通过 HVF 打开它；低于该版本时无法打开，由这些字体族显示中文；
- Windows 使用 DirectWrite/GDI 描述信息并提取原始字体；
- 其它 Unix 系统使用 Fontconfig，并把候选限制为等宽、双宽或字符单元字体。

配置主字体之后，先按顺序尝试 `[font] fallback` 中列出的字体族，然后代码内置回退列表（`sonicterm-font-config` 中的
`config::DEFAULT_MONOSPACE_FAMILIES`）先尝试主字体以外的每个平台默认等宽字体（Menlo；
Cascadia Mono，然后 Consolas；或 `monospace`），再尝试内置的 Symbols Nerd Font Mono 和
Noto Color Emoji。`[font] fallback` 中列出的字体族若同时是内置字体，则保持列出的位置。
终端正文以及标签页标题、命令面板页脚和状态行视图共用这条回退链和 `[font] features` 中的 OpenType 特性，因为它们都是同一个正文字体栈的视图。

```mermaid
flowchart LR
    primary["配置的字体族"] --> listed["[font] fallback 中的字体族"]
    listed --> defaults["平台默认等宽字体"]
    defaults --> symbols["内置 Symbols Nerd Font Mono"]
    symbols --> emoji["Noto Color Emoji"]
    emoji --> system["后台系统回退"]
```

配置的字体族未安装时，由第一个能加载的平台默认字体提供正文和单元格度量，绝不会由符号字体或
emoji 字体提供；此时它也先于列出的回退字体被尝试。未安装的列出字体会被跳过，每个进程只记录一次；Fontconfig 以该名称
提供另一字体时，不使用那个字体。日志以 error 级别记录缺失的字体族和实际使用的字体，每个进程只记录一次；缺失的是平台默认字体时
（例如没有 Cascadia Mono 的 Windows 版本），改为以 info 级别记录一次。配置的字体目录先于原生发现被搜索，
因此内置的符号字体文件优先于系统中安装的同名字体。已加载字体都不覆盖某码点时，后台解析器查找平台字体并追加到该 `FontStack`。自动解析会把带 OpenType `MATH` 表的字体排在
文本字体之后，但不会排除它；没有文本字体覆盖时，数学字体仍可提供该码点。在 `[font]`
中显式指定的字体族始终优先，不受 `MATH` 表影响。

首次打开字体选择器时，`sonicterm-font-catalog` 工作线程通过平台定位器枚举已安装的字体文件，
保留其首个字体面以同一前进宽度绘制全部 ASCII 字母和数字的字体族。前进宽度经过实际测量，因为
Monaco 等等宽字体没有设置 `isFixedPitch` 标志；图标字体缺少这些字母，不会被列入。启动时从不枚举，
之后再次打开会复用该目录。该线程以 info 级别记录 `font catalog ready`，附带等宽字体族数量。启动时，
若配置未指定字体族且当前字体族仍是平台默认字体，正文字体栈为常规文字实际解析到的字体族成为本次会话的字体族和基准，
仅保存在内存中，并以 `font family resolved` 记录；用户保存之前不会写入任何内容。

字体重载后，已打包字体目录仍会附着在可见和预热渲染器上。每个安装包都在其中携带内置的
Symbols Nerd Font Mono，且不会把它安装到系统。

### 标签页进程图标

手动重命名决定标签页的标题正文。否则，非空白的 OSC 1 名称优先用于标签页，但不影响窗口标题。
生成自动标题时，若前台进程是 `rmux`、`tmux`、`screen` 或 `herdr`，非空白的 OSC 0/2 标题优先于
工作目录。其他进程优先显示工作目录路径中最后两个非空部分。

重绘时先将生成的标题与已存文本比较，再按需创建新字符串。即使文本不变，也会检查来源窗格、
权限警告和当前图标策略。

操作系统提供前台可执行文件后，`normalize_proc_name` 会按 `/` 和 `\\` 取文件名，去掉
一个登录 shell 的 `-` 前缀和一个不区分大小写的 `.exe` 后缀，再按 ASCII 转为小写。界面随后只做
精确别名匹配，不解析参数、终端输出或窗口标题。未知进程在已有工作目录时使用文件夹字形
U+F07B，否则使用终端字形 U+F120。

macOS 探测从进程元数据读取 tty 的前台进程组。shell 拥有该组时，直接显示 shell；否则优先选择
stdout 连接该 tty 的最深前台组后代，再考虑 stdin，最后只按组成员关系选择。因权限无法读取的
描述符仍可参与对应层级的选择。这避免管道辅助进程替代交互程序的图标。tty 元数据缺失时，
回退到最深后代。Windows 使用最深叶进程探测。Linux 没有前台探测；直接启动程序时仍可使用
该程序的图标，否则使用文件夹或终端回退。

下方内置表无需配置条目即可生效。`[tab_icons]` 只保存用户覆盖；精确可执行文件名的覆盖优先于
其分类 key 的覆盖。校验和重载行为见[配置](Configuration-zh-CN#tab_icons)。可执行文件为 `node`
或 `python` 的 CLI 保留对应运行时的图标，探测不会推断脚本的产品名。不同程序可能使用相同的短
可执行文件名，可通过覆盖修改其映射。

当 SonicTerm 进程本身拥有提升的操作系统权限时，每个标签页还会显示一个独立且不动画的
锁形警告标记。Windows 从当前进程 token 读取这个全局状态；macOS 和 Linux 以有效用户 ID
为零作为判断依据。普通权限的 Windows SonicTerm 中，如果某个标签页当前的前台后代进程
拥有提升 token，也只在该标签页显示标记。每个窗格把前台进程缓存 500 毫秒。帧和 Windows
定时器只设置需求；`sonicterm-fg-probe` worker 在事件循环线程之外采样，在 Windows 上每批使用
一次进程表快照，并在 UIPI 阻止直接读取高完整性子进程 token 时识别所选后代路径中的真实
`gsudo.exe` broker。结果晚一个事件显示，且只在窗格进程身份未变、子进程未退出时显示。成功接受
输入后保证在 500 毫秒后探测；只要按标签页警告可见，独立的警告唤醒每 500 毫秒探测一次，直到
控制权回到普通 shell；子进程退出会立即清除进程名和警告。结果未变化的探测不会重绘，空闲标签页
也不会轮询。

agent 创建和用户创建的窗格使用同一个前台程序图标。标签页标题没有单独的归属圆环或提醒圆点，
也不为它们预留额外宽度。程序状态字形（包括绿色的完成勾选）、命令徽章和特权锁保持不变。
提醒状态、导航、状态栏提醒和屏幕阅读器播报独立于这些装饰。

特权徽标由四边形组成的矢量界面元素绘制，不是字体字形或标题字符。背景使用主题 ANSI danger
红色，锁形则按线性光对比度选择黑色或白色，因此活动、非活动、悬停、自定义颜色、浅色、
深色和高对比度标签页都保持同样的警告样式。拖动源标签页时，整个标记采用通常的源透明度。

该标记不会替换或重新着色前台进程图标，也不会写入 `Tab.title`、`auto_title` 或
`custom_title`，所以 OSC 标题和手动重命名都不能移除或保存它。特权布局会先预留标记宽度
和间距，再只缩短标题后缀；空间允许时，开头的 `#N` 身份和进程图标始终保留。主窗口与拆出
窗口通过 GPU 和 Windows 软件渲染路径绘制同一个进程级状态。此标签页界面元素不会修改
可执行文件资源、原生窗口图标、任务栏、Dock、应用切换器或软件包图标。

以下是内置 Symbols Nerd Font Mono 提供的私用区码点：

| 分类 key | 精确可执行文件别名 | 内置字形 | 码点 |
| --- | --- | --- | --- |
| `default` | 仅回退 | `fa-terminal` | U+F120 |
| `folder` | 仅回退 | `fa-folder` | U+F07B |
| `claude` | `claude`, `claude-code` | `cod-claude` | U+EC82 |
| `codex` | `codex` | `cod-openai` | U+EC81 |
| `copilot` | `copilot`, `github-copilot`, `github-copilot-cli` | `cod-copilot` | U+EC1E |
| `gemini` | `gemini` | `md-star_four_points` | U+F0AE2 |
| `cursor` | `cursor-agent`, `cursor` | `cod-cursor` | U+EC5C |
| `devin` | `devin` | `cod-robot` | U+EC20 |
| `agy` | `agy` | `md-orbit` | U+F0018 |
| `cline` | `cline` | `md-console_line` | U+F07B7 |
| `omp` | `omp` | `cod-layers` | U+EBD2 |
| `mastracode` | `mastracode` | `md-matrix` | U+F0628 |
| `opencode` | `opencode` | `fa-codepen` | U+F1CB |
| `pi` | `pi` | `md-pi` | U+F03FF |
| `kimi` | `kimi` | `md-alpha_k_box` | U+F0B12 |
| `kiro` | `kiro`, `kiro-cli` | `cod-wand` | U+EBCF |
| `droid` | `droid` | `md-android` | U+F0032 |
| `amp` | `amp` | `md-flash` | U+F0241 |
| `grok` | `grok` | `cod-lightbulb` | U+EA61 |
| `hermes` | `hermes` | `md-feather` | U+F06D3 |
| `kilo` | `kilo`, `kilocode` | `md-gauge` | U+F029A |
| `qodercli` | `qodercli` | `md-qrcode` | U+F0432 |
| `qwen` | `qwen` | `fa-cubes` | U+F1B3 |
| `letta` | `letta` | `md-cube_outline` | U+F01A7 |
| `maki` | `maki` | `cod-compass` | U+EBD5 |
| `muse` | `muse` | `cod-music` | U+EC1B |
| `zsh` | `zsh` | `dev-ohmyzsh` | U+E84F |
| `bash` | `bash` | `dev-bash` | U+E760 |
| `fish` | `fish` | `fa-fish` | U+EE41 |
| `sh` | `sh`, `dash` | `cod-terminal` | U+EA85 |
| `pwsh` | `pwsh`, `powershell` | `cod-terminal_powershell` | U+EBC7 |
| `cmd` | `cmd` | `cod-terminal_cmd` | U+EBC4 |
| `vim` | `vim`, `vi`, `nvi` | `custom-vim` | U+E62B |
| `neovim` | `nvim` | `custom-neovim` | U+E6AE |
| `vscode` | `code`, `code-insiders`, `codium`, `vscodium` | `dev-vscode` | U+E8DA |
| `emacs` | `emacs`, `emacsclient` | `dev-emacs` | U+E7CF |
| `nano` | `nano` | `dev-nano` | U+E838 |
| `ssh` | `ssh`, `mosh` | `md-ssh` | U+F08C0 |
| `tmux` | `tmux` | `cod-terminal_tmux` | U+EBC8 |
| `rmux` | `rmux`, `herdr` | `md-view_quilt` | U+F0574 |
| `screen` | `screen` | `cod-screen_full` | U+EB4C |
| `git` | `git`, `lazygit`, `tig` | `fa-git` | U+F1D3 |
| `github` | `gh`, `hub` | `oct-logo_github` | U+F470 |
| `gitlab` | `glab` | `dev-gitlab` | U+E7EB |
| `rust` | `cargo`, `rustc`, `rust-analyzer` | `md-language_rust` | U+F1617 |
| `python` | `python`, `python3`, `ipython`, `pip`, `pip3` | `md-language_python` | U+F0320 |
| `go` | `go`, `gofmt`, `gopls` | `dev-go` | U+E724 |
| `java` | `java`, `javac` | `dev-java` | U+E738 |
| `maven` | `mvn`, `mvnw` | `dev-maven` | U+E82C |
| `gradle` | `gradle`, `gradlew` | `dev-gradle` | U+E7F2 |
| `ruby` | `ruby`, `irb`, `bundle`, `bundler`, `gem`, `rails` | `dev-ruby` | U+E739 |
| `php` | `php`, `php-fpm` | `dev-php` | U+E73D |
| `composer` | `composer` | `dev-composer` | U+E783 |
| `lua` | `lua`, `luajit` | `dev-lua` | U+E826 |
| `swift` | `swift`, `swiftc` | `dev-swift` | U+E755 |
| `zig` | `zig` | `dev-zig` | U+E8EF |
| `dotnet` | `dotnet` | `dev-dotnet` | U+E77F |
| `node` | `node`, `nodejs` | `dev-nodejs` | U+E719 |
| `npm` | `npm`, `npx` | `dev-npm` | U+E71E |
| `pnpm` | `pnpm` | `dev-pnpm` | U+E865 |
| `yarn` | `yarn`, `yarnpkg` | `dev-yarn` | U+E8EC |
| `deno` | `deno` | `dev-denojs` | U+E7C0 |
| `bun` | `bun` | `dev-bun` | U+E76F |
| `make` | `make`, `gmake` | `md-hammer_wrench` | U+F1323 |
| `cmake` | `cmake` | `dev-cmake` | U+E794 |
| `ninja` | `ninja` | `md-ninja` | U+F0774 |
| `docker` | `docker`, `docker-compose` | `dev-docker` | U+E7B0 |
| `podman` | `podman` | `dev-podman` | U+E866 |
| `kubernetes` | `kubectl`, `k9s`, `minikube` | `dev-kubernetes` | U+E81D |
| `helm` | `helm` | `dev-helm` | U+E7FB |
| `terraform` | `terraform`, `tofu`, `opentofu` | `dev-terraform` | U+E8BD |
| `ansible` | `ansible`, `ansible-playbook` | `dev-ansible` | U+E723 |
| `pulumi` | `pulumi` | `dev-pulumi` | U+E873 |
| `aws` | `aws` | `dev-amazonwebservices` | U+E7AD |
| `azure` | `az`, `azure` | `dev-azure` | U+E754 |
| `gcloud` | `gcloud` | `dev-googlecloud` | U+E7F1 |
| `cloudflare` | `cloudflared`, `wrangler` | `dev-cloudflare` | U+E792 |
| `vercel` | `vercel` | `dev-vercel` | U+E8D3 |
| `netlify` | `netlify` | `dev-netlify` | U+E83C |
| `postgres` | `psql`, `postgres`, `postmaster` | `dev-postgresql` | U+E76E |
| `mysql` | `mysql`, `mysqld` | `dev-mysql` | U+E704 |
| `mariadb` | `mariadb`, `mariadbd` | `dev-mariadb` | U+E828 |
| `redis` | `redis-cli`, `redis-server`, `redis-sentinel` | `dev-redis` | U+E76D |
| `sqlite` | `sqlite`, `sqlite3` | `dev-sqlite` | U+E7C4 |
| `mongodb` | `mongo`, `mongod`, `mongosh` | `dev-mongodb` | U+E7A4 |
| `monitor` | `top`, `htop`, `btop` | `md-chart_areaspline` | U+F0127 |
| `pager` | `less`, `more`, `man` | `md-book_open` | U+F00BD |
| `homebrew` | `brew` | `dev-homebrew` | U+E7FD |
| `nix` | `nix`, `nix-shell` | `md-nix` | U+F1105 |

### 塑形与回退

HarfBuzz 把样式片段塑形成字形 id、字符簇、推进量和偏移量，再把字符簇映射回终端列。
同一字符簇内的字形位置由 HarfBuzz 的累计笔位置与每个字形的水平、垂直偏移共同决定；
进入下一个字符簇时，笔位置会重置到其首个终端单元格。缺失字符簇会依次尝试回退字体；
最后使用 `.notdef` 或替代字形，不会停止应用。

从左至右的可打印 ASCII 片段，如果塑形结果中每个字节恰好对应一个字形、顺序一致且没有缺失，就直接
转换：每个字形占一个单元格。塑形器仍会先运行，并由它给出的字形决定，因此合并字节的连字、缺失字形或
重新排序的字符簇仍走通用的字符簇处理。

帧内塑形从不等待回退字体查找。已加载字体都不覆盖的字符只会被调度一次，交给该配置的回退
工作线程，在之后某一帧合并其字体之前绘制为 notdef。每次帧内塑形只尝试获取工作线程待发布
句柄的锁：锁空闲时合并已发布的字体并重新塑形；工作线程持有锁时，这一帧用目前已合并的字体
塑形。一次调用最多塑形 `MAX_FRAME_SHAPE_ATTEMPTS`（8）次，超出后该片段只在这一帧报错，下一帧
重新开始。帧路径之外的显式调用者仍可以等待工作线程。

工作线程释放待发布句柄的锁之后，会递增回退通知的代次；每个通知至多有一个未送达的
`FontFallbackReady` 事件。处理程序为可见窗口请求一帧，对隐藏窗口只做标记。每一帧在计算标签宽度
和帧键之前调用一次 `begin_frame_fonts`：当通知或代次与上次应用的不同时，它清除行缓存、线条四边形
缓存和帧键，递增样式修订号，丢弃图集中的缺失字形条目和预编辑缓存，递增标签标题宽度纪元，清空界面
文本段缓存，并计入 `font_fallback_applies`。在一帧中途合并的字体可以绘制真实字形，而同一帧早先测量的
标题仍保留 notdef 的宽度；下一个被应用的代次会纠正它。

工作线程也会保留它无法覆盖的字符。当平台查找器、字体目录（若启用搜索）和内置字体都无错运行时，
没有字体覆盖的码位加入通知的未解析集合；任一阶段失败时，这些码位改为加入单独的查找失败集合，
并按阶段记录该失败。某次请求覆盖到的码位会离开两个集合。每个集合最多保留 4,096 个码位，超出后
只标记溢出。结果带有其调度时的字体纪元；`config_changed` 把集合重置为新纪元，因此重新加载之后
才完成的请求不会发布任何内容。集合变化会递增其修订号，并发出与字体发布相同的唤醒，但不改变代次，
因此从不触发字体应用。`warn_about_missing_glyphs` 的日志只计入未解析码位。

渲染器按窗格和行位置保存其上已呈现行的不同缺字方框字符（最多 64 个），并标记该行的内容键和
已应用的字体，只在该帧呈现时提交。局部帧保留未重绘的行；位置改为显示另一行、窗格被释放或应用
新字体时，相应记录被丢弃。`presented_missing_glyphs` 把这些记录与未解析集合求交集，只在修订号
变化时重新读取该集合，因此回退尚未完成、字形光栅化为空或图块大到无法放置所产生的方框从不计入。
状态栏的 `glyphs` 段显示这个数量；哪些字符未解析取决于已安装的字体和平台查找器。

渲染器通过两个帧入口塑形：`FontStack::shape_text_for_frame` 与 `measure_text_width_for_frame`。每个
`FontStack` 按粗体/斜体样式记住其字体，因此预热后的字体栈塑形时不再复制文本样式，也不再对已加载字体
的键做哈希。只要共享 `FontConfiguration` 的 `face_epoch` 不变，记忆就有效。`config_changed` 在丢弃已
加载字体之后、重新加载字体目录之前递增该纪元，`change_scaling` 在其自身清除旁递增；字体栈的每个克隆
与 `with_font_size` 视图都与这个共享纪元比较，因此通过其中一个做出的替换对全部可见。回退合并在原处
扩展同一字体，不移动纪元，因此记住的字体会用合并后的句柄塑形。标签标题与搜索浮层的图标和标签按键
塑形一次，之后从保留的文本段绘制（见[行缓存与塑形缓存](#行缓存与塑形缓存)）。

`FontStack::resolved_family` 复用同一份常规字体面缓存。它只复制首个解析到的字体面的族名，
不复制回退字体句柄。如果没有解析到任何字体面，则返回 `None`。

图集区分缺失字形与空字形。任何字体都无法解析的字符会作为缺失条目缓存，并绘制一个一像素宽的
轮廓框：在终端网格中占一个单元格，在界面文字中宽为一个推进量、高为一个上升高度，并像字形一样
被裁剪。空的字形图块（例如空格）只推进笔位置。

只有在片段没有组合附加内容、双宽单元格标志或常见连字参与字符时，可打印 ASCII
快速路径才绕过 HarfBuzz。受保护字符为：

```text
= ! < > - _ : | & *
```

此路径逐个查找字符，因此 `[font] features` 中替换单个字符的特性有效，把这些字符连接起来的特性（例如 `dlig` 或 `frac`）无效。

组合标记和变体选择符留在所属字符簇中。宽字符和多单元格连字保持自然推进量与偏移量。
替代回退字形会保留原字符簇坐标。

Windows 系统回退会完整编码 UTF-16；映射位置、剩余长度及 locale 范围都按代码单元计数。
补充平面字符始终保留为代理项对。映射返回零长度、越界或拆分代理项对时，整个原生回退请求
失败，不返回部分候选；调用方报告失败并继续其余已配置的字体查找源。成功请求返回的候选
按首次出现的顺序去重。

每次渲染尝试最多保留两个尚未提供字形的已发现回退字体，即使关闭计时也一样。复用要求塑形器、字体槽、
变体、FreeType 加载标志、实际字号和 DPI 均相同。每个文字段仍按回退顺序塑形，不缓存打开失败的结果。
已配置的字体和实际提供过字符簇的字体保持常驻。DPI 改变时，常驻字体会更新 FreeType 加载标志。
除非另有设置，达到或超过 100 DPI 时，塑形使用未经微调的字形步进宽度。
字体提供字符簇后会腾出其保留名额。
在渲染尝试之外，或两个名额都已占用时，其他未使用的已发现字体立即卸载。

访问条件不匹配时（包括查询该槽的字体度量），先释放仍未使用的字体对。替换塑形器、进入嵌套尝试或退出尝试
（包括出错返回和栈展开）也会释放它。原生对象归塑形器所有，渲染尝试只持有弱引用和槽身份信息。
实际卸载次数在输出诊断摘要前计入所属尝试。

启用 `render_timing=debug` 时，`body shape attempt` 在渲染器每次尝试结束时记录一次，即使未呈现。
`body_runs` 只统计行缓存未命中后实际进入塑形的正文样式段，不含缓存回放、ASCII 快速路径或界面文字。
`unique_keys` 和 `repeat_runs` 在这次尝试内按文本、粗体和斜体识别重复，不区分颜色和位置。
最多保留 256 个带密钥的 64 位指纹，可能发生碰撞。达到上限后，已知的重复段仍计数，每次遇到未知段则增加
`untracked_runs`。这些数字不是缓存命中率。该诊断不会记录文本、指纹或字体路径。

有查找时，`body_row_hits` 除以 `body_row_hits + body_row_misses` 即行缓存命中率。
`body_native_calls` / `body_native_ns` 只统计已构造的正文段内的 HarfBuzz 调用，包括递归回退。
记录的是实际经过时间，不是 CPU 时间。比较时应保持字体代次和样式一致。
文本重复不代表可以复用缓存的塑形结果。

`native_calls` / `native_ns` 只测量 HarfBuzz 塑形调用本身；`cold_opens` / `cold_open_ns`
测量为塑形器的空字体槽加载字体的尝试（含失败），不计已加载字体的查找。两类计时互不重叠，范围却是该次渲染尝试内的
**所有**同步塑形器调用，而不只限于上述正文段。两者都不含后台字体发现，也不能解释全部塑形耗时。
`applied` 标记首次承接回退代次变更的渲染尝试。单独的 `fallback generation clear` 事件在清空缓存之前记录
`glyph_entries` 和 `quad_entries`，并带有相同的 `notice_id` 和 `generation` 字段；清除的条目数不等于随后重建的行数。
关闭诊断时不额外计算哈希、分配内存或读取时钟。开启时每个符合条件的正文段和冷加载候选需计算哈希，每次被测原生操作需读取两次时钟；
laps 日志用于区分成本来源，不能作为正常运行的延迟数据。

对于空槽，每次尝试另用一个集合，最多保留 256 个带密钥的 64 位候选指纹。键包含来源（磁盘路径或底层内存分配）、
字体索引、变体、塑形器实例和 DPI。它区分加载上下文，不统计跨塑形器的唯一文件数。地址复用和哈希碰撞可能把不同候选归为一类。
日志不输出地址或指纹。`cold_first` 统计首次纳入集合的候选，`cold_repeats` 统计已知候选的重复打开，达到上限后仍计数；
`cold_untracked` 统计超出上限的未知尝试次数，而非不同字体的数量。三者之和等于 `cold_opens`，其中包括失败次数
`cold_failures`。命中已加载槽不算打开。`discovered_unloads` 统计实际丢弃的发现字体，不是加载失败次数。
仅凭重复次数无法判断能否安全复用。诊断既不保留字体，也不改变回退顺序。

原始塑形文本和集合使用显式 `sonicterm_font::payload` TRACE 目标。显式启用的输出 sink
可以记录它们，崩溃历史不会。安全回退错误只保留阶段和大小/数量诊断，不保留受影响文本。
白色前景和不染色的彩色字形是正常渲染，不产生常规逐字形 warning。真正的图集和呈现诊断
仍然保留。

粗体和斜体决定所用字体。前景色不会切分塑形文字段。
对于每个需要塑形的正文文字段，渲染器先统计含组合标记在内的 UTF-8 字节数，
据此为文本和每字节对应的原始列号预留空间。ASCII 快速路径跳过这两个缓冲区。
塑形后，渲染器解析主题默认色、256 色
索引和 24 位 RGB。反色会交换前景与背景。dim 会在保存的 sRGB 编码空间内，把前景向有效
背景混合 45%，随后再按 sRGB 表面或 CPU 混合的需要转换绘制值。

背景是四边形，不是字形。相邻且相同的非默认背景会合并。默认背景来自损伤清理。下划线段会
形成单线、双线、波浪、点线或虚线四边形。有 SGR 58 显式颜色时使用它，否则使用前景色。
GPU 线段端点存放在与 HSV 颜色变换分离的几何参数中，因此波浪下划线的形状不会改变其最终颜色。

删除线（SGR 9）在每段删除线文字的中部画一条横线，粗细与单下划线相同，颜色与被删除的字形实际绘制的颜色
一致：即经过反显、暗淡和窗格程序颜色之后的单元格前景色，因此反显单元格的横线仍然可见。SGR 58 只决定下划线
的颜色。延伸到行右边缘的一段删除线覆盖宽字符的两列。解析器还保存 blink 和 hidden 标志；当前终端渲染器
没有针对这两个标志的专用绘制分支。

### 光栅化

Windows 默认使用 DirectWrite 的 natural-symmetric ClearType 光栅化并禁用网格拟合，
保留轮廓对齐，而不是逐字形按 hint 独立吸附。支持彩色的字体使用既有 FreeType 彩色路径，
避免在 ClearType 掩码中丢失图像内容；其它 DirectWrite 失败也回退 FreeType。
macOS 和其它 Unix 使用 FreeType。FreeType 支持单色、灰度、LCD 次像素、BGRA 彩色
位图字形，以及 COLR/SVG 交接。HarfBuzz/COLR 绘制路径通过 Cairo 支持分层彩色字形和
线性、径向、扫描渐变。Cairo 没有扫描渐变，因此扫描渐变按每个像素绕中心的角度逐像素着色，
并作为图像在裁剪区域内绘制。这使其不依赖 Cairo 的 mesh 光栅化器，某些 Cairo 构建（Ubuntu 26.04
的 1.18.4）会把整个象限画错。颜色线没有可用色标时不绘制任何内容；畸形或极端的扫描渐变每个像素
只需一次颜色查找，而不会产生无界工作量。COLR 字体需要有效的 CPAL
颜色条目；调色板标签、条目标签和标志都是可选的。版本 0 的 CPAL 表（例如 Noto Color Emoji）
不含这些数组，仍能正常渲染：缺少标签时名称为空，缺少标志时取 0。存在的标签是一个名称 ID：
它解析为字体中具有该 ID 的名称记录，并按与字体名称相同的语言规则选择；没有对应记录的 ID 读作空名称。
COLRv1 字形若带有 ClipBox，会以设备像素作为外层裁剪作用于整个绘制图（包括合成分组），因此 Cairo
自身无法界定范围的绘制图（例如以 `In` 合成的渐变）仍会在其 ClipBox 内光栅化。ClipList 是可选的：没有 ClipBox 的字形不加裁剪地光栅化，
由其自身绘制界定范围；没有 ClipBox 且无法界定范围的绘制图没有有限的渲染结果，因此会失败，错误会指出缺少 ClipBox。
FreeType 对缺少 ClipBox 和读取 ClipBox 出错报告相同的状态，因此 SonicTerm 将两者都视为没有 ClipBox，
并尝试不加裁剪的渲染，仍受同样的范围检查约束。位图向外取整到整像素。

FreeType COLRv1 路径把每个 PaintComposite 绘制在自己的组中，先画背景，再把结果绘制到下方图层之上。
因此 `SRC_IN` 之类的操作符只影响自己的背景。字体的绘制图可能引用自身，也可能经由许多路径到达同一个
paint，因此每个字形的遍历都有上限：最多嵌套 64 层 paint，paint、轮廓线段和渐变色标合计最多 262,144 个。
超出任一上限的图会失败，错误中写明该上限，且不会绘制其中任何部分。多个分支共享同一个 paint 是合法的。

FreeType COLRv1 路径让所有绘制操作数都保持字体单位。PaintGlyph 轮廓以不缩放、
不变换的方式加载，渐变锚点和半径保持字体给出的值，由 FreeType
包含的根变换（依据字体的尺寸和变换构建）作为唯一的设备像素映射。因此在任何字号下，
渐变都留在其轮廓内的正确位置，合成斜体对轮廓和渐变只剪切一次，与对 ClipBox 的剪切一致。
这些轮廓从不做 hinting，合成粗体也不会加粗它们。不缩放加载有两个 FreeType 限制：
可变字体的轮廓坐标会被取整为整数字体单位；“tricky”字体的轮廓依赖 hinting 指令，
不缩放加载可能得到无意义的轮廓。

`sonicterm-font::{ftwrap,hbwrap,fcwrap}` 为生成的 FreeType、HarfBuzz、Fontconfig
绑定中的原始句柄管理安全生命周期。每次原生分配都配对正确的销毁函数。内嵌位图字形
先只加载度量，并在解码像素前检查字形分配预算。

对于字体字形，`RasterTile::offset_x` 相对水平笔位置测量，向右为正；
`RasterTile::offset_y` 相对基线测量，向下为正。`FontStack` 将 `bearing_x`
和取负的 `bearing_y` 转换为这两个像素偏移，`GlyphAtlas` 再将它们复制到
`GlyphInfo::px_offset`。终端网格将笔位置锚定在字符簇首单元格的左边缘，
并把单元格内的基线位置加到纵向偏移上；塑形产生的步进和偏移另行应用。
界面文字使用其累进笔位置和基线，并按请求的文字大小缩放光栅偏移。
块字形和内嵌图片的生成方将两个偏移都设为零；它们的绘制路径忽略这些偏移，
改用单元格或图片矩形定位。

BGRA 彩色位图按非透明区域的半开边界裁剪，保留最后一行和一列墨迹。裁剪原点使 bearing
分别平移 `+crop_x` 与 `-crop_y`，而非按尺寸比缩放。自有通道转换、预乘、color/scaled
标志和分配上限保持不变。全透明但非空的位图保留原尺寸与 bearing，在 FontStack 转换和
图集插入后仍是有效空白字形，不会变成缺失字形哨兵。

独立状态圆圈 `⏺`（U+23FA）、`◯`（U+25EF）、`●`（U+25CF）只在塑形后的字符簇
占一个非宽单元格，且没有组合字符或变体选择符时进行定向适配。图块按统一比例缩放到
单元格内保持纵横比的最大矩形，并沿两个轴居中。普通文字、复合字符簇、宽字形、自定义
块字形和多单元格连字保持自然光栅几何。GPU 与 Windows 软件呈现共用上游生成的同一矩形。

### 字体文件字节

发现字体时，FreeType 直接从已打开的静态字面读取元数据。可变字体保留各个命名实例。
若枚举失败，解析器会重新打开基础字面，以免未完成的实例切换影响其元数据。

普通字体从磁盘流式读取。只有请求的整个范围都在该流的预读缓冲区内时，FreeType 回调才从
缓冲区取出数据；否则会定位到请求的偏移量并从那里读取。
表目录中列出 `SVG `、`COLR` 或 `hvgl` 表的字体 face
则不同：FreeType 会整份提取这些表（以及 `CPAL`），并在 face 存续期间一直保留；在回调流上每个
face 都会持有自己的副本，而这些表可达数十 MB。这样的文件按文件版本（规范
路径、长度、修改时间，在 Unix 上还有设备号与 inode；Windows 使用路径、长度与修改时间）
整份打开为一块共享的只读缓冲区，只打开一次。该文件上的每个 FreeType face 都以内存流打开，
彩色表直接指向这块缓冲区而不被复制。HarfBuzz blob 需要整份字体，因此无论字体有哪些表，每个 blob（包括延迟构建的
SVG/COLRv1 绘制器）都包装共享缓冲区。绘制器使用的正是其 FreeType face 打开的字节，即使之后磁盘上
的文件被替换或删除。

在 macOS 和 Windows 上，不小于 1 MiB 的文件会被映射而不是读入，因此它的页只有在使用时才占用内存。face 读取期间，映射的
内容绝不能变化。在 macOS 上，系统卷以只读方式挂载，因此直接映射其中的字体。其他字体可能被其所有者改写或截断，
SonicTerm 映射的是它的一份私有写时复制克隆，克隆创建在临时文件夹中并立即取消链接。如果文件系统无法克隆该字体，
或映射失败，就把字体读入内存。Windows 映射已安装的字体，即位于系统磁盘上
`%SystemRoot%\Fonts` 或 `%LOCALAPPDATA%\Microsoft\Windows\Fonts` 中的字体。它保持文件打开，直到最后一个 face 关闭之前，
任何程序都不能写入它，但仍可重命名或删除。其他字体以及正被写入的字体读入内存：占用它可能阻止其所属程序的更新，
而磁盘被移除或网络中断会使进程终止。更小的文件，以及 Linux 上的所有字体，都读入内存。

是否共享按 face 决定，依据是对 sfnt 表目录的有界读取（字体集先读 `ttcf` 头和所请求 face
的偏移，然后最多读取 256 条表记录）。格式错误或无法读取的表目录视为不含这些表，继续使用
回调流。缓存只保存弱引用：最后一个使用它的 face 与 blob 关闭时缓冲区即被释放；磁盘上被
修改的文件属于新版本，会得到新的缓冲区。face 本身不共享。FreeType 不在共享缓冲区上打开普通字体，是因为把每个
字体文件（包括大型 CJK 字体集）整份保留所占的内存，多于它能节省的整份保留表。

### 原生源码版本与配置

源码固定版本为 FreeType 2.15.0、HarfBuzz 15.1.0、libpng 1.6.59 和 zlib 1.4。
四者均为未经修改的上游发布，不携带额外修复。准确的发布提交、归档 SHA-256、导入路径
以及最终源码树摘要记录在 `scripts/native-dependencies.json`。Cairo 仍由平台提供；此清单不固定 Cairo，也不
表示 macOS 应用包已自包含其运行依赖。

FreeType 配置在第三方源码树之外生成，启用错误字符串、外部 zlib、PNG 字形、长 PCF
族名、次像素光栅化和受支持的布尔次像素 hinting 选项。其他选项保持上游默认值。FreeType 的
HVF 驱动通过 Apple 的 `libhvf` 渲染苹方等 `hvgl` 字体，因此只用于 macOS。目标为 macOS 且其 SDK
（`SDKROOT`，否则 `xcrun --sdk macosx --show-sdk-path`）提供 `usr/include/hvf/Scaler.h` 和
`usr/lib/libhvf.tbd` 时，构建启用 `FT_CONFIG_OPTION_HVF`、定义 `HVF_RUNTIME_AVAILABLE` 并链接系统
`libhvf`。驱动只在 `__builtin_available(macOS 15.4, *)` 之后调用它，而部署目标为 15.0，因此该库是
弱 dylib：在 macOS 15.0 至 15.3 上应用照常启动，`hvgl` face 无法打开。HVF 可用但
`MACOSX_DEPLOYMENT_TARGET` 未设置或不低于 15.4 时构建停止，因为该检查会被折叠，加载会变为强加载。
SDK 没有该头文件时保持上游的禁用桩（拒绝所有字体）并给出 Cargo 警告；macOS CI 与发布 job 设置的
`SONICTERM_REQUIRE_HVF=1` 会让这种情况构建失败，并让苹方渲染测试失败而不是跳过。Linux 和 Windows
始终编译禁用桩。定义缺失、重复或出现意外值会
使构建失败；C 编译探针还会检查预处理后这些选项仍然启用。不会恢复已淘汰的数值型
hinting 转换。Cargo 监视原生源码和配置输入；构建既不下载源码，也不初始化子模块。

仓库中的 Rust 绑定由 bindgen-cli 0.71.1 重新生成。两个生成脚本共用原生构建的配置生成器，
并优先包含生成头文件，确保 bindgen 和编译出的库看到相同的 FreeType 选项；保留定宽整数覆盖、定点数包装、
显式 unsafe 块和同级测试声明。原生版本测试检查实际链接的 FreeType/HarfBuzz 版本，
并核对 FreeType span ABI（`x` 为有符号，`len` 和 `coverage` 为无符号）。更新和验证命令见
[仓库与工具链](Repository-and-Toolchain-zh-CN#原生依赖维护)。

### 行缓存与塑形缓存

`RowGlyphCache` 按 `(pane id, 内容键)` 保存每行的字形记录、下划线段、缺字方框和缺失字符。
内容键是 SipHash（每个缓存实例各自随机生成密钥），依次覆盖该行的每个单元格、列数、样式修订号、
单元格尺寸、基线、光栅尺寸、是否由软件呈现器绘制，以及该行的活动悬停片段。它不包含绝对行、
视口行位置、窗格原点、表面尺寸或选区，因此滚动、随窗格移动或被选中的行保持同一个键并直接重放。
记录按行内单元格网格定位：图集区域、颜色、分开保存的光栅偏移与塑形偏移、光栅尺寸以及字形
跨越的列。命中和未命中都在该行当前的行位置与原点处投影这些记录（单元格原点、光栅偏移、
塑形偏移、状态标记适配、设备像素对齐、NDC），因此重放的行与重新塑形得到的字节完全相同。
每个条目还记录其图集内容身份，身份不同的查找不会命中。随机密钥可阻止离线构造碰撞；64 位
碰撞仍然可能发生，这是这个概率性缓存在被淘汰前重放错误行的唯一情形。

行缓存未命中时，塑形用的临时列表在栈上保存最多 128 个单元格引用及其原始列号。宽字符的
续格和 kitty 占位符不计入其中。列表超出此上限时，按过滤后的数量在堆上分配一次内存。

只接纳完整的行。若某行有字形被图集拒绝、有块字形什么也没画出、有样式段塑形失败，或缺少塑形器
或光栅化器，该行从局部缓冲绘制但不缓存；每个样式段仍会塑形并绘制。缓存为缺失的字形、空白
以及非块字形的零面积图块是稳定结果，仍可接纳。在软件呈现器上，块字形按依赖行位置的整数目标
尺寸光栅化，因此查找含块字形的行时会在当前位置重新计算每个块的目标尺寸，尺寸不同即未命中，
新的塑形结果替换该条目。

每次组装都先用所有被绘制窗格的尺寸调用一次 `begin_frame`；未被绘制或尺寸改变的窗格此时被释放。
在每个窗格内，固定阶段先计算计划要发出的每一行的键，并在第一次接纳之前把这些键与已呈现帧
显示的键（已提交的行位置）一起固定；淘汰从不移除已固定的键。每个发出的行位置的键先暂存，
只有该帧呈现时才提交；其他任何结果（包括组装或呈现器返回 `Err`）都丢弃暂存。每个窗格最多保存
`4 × rows` 个条目和 `4 × rows × cols` 个单元格的负载；超出任一上限的接纳会按最久未用顺序淘汰
该窗格未固定的行，直到降到各上限的四分之三。大于 `cols` 个单元格负载的行永不接纳。所有窗格
合计的负载通过拒绝接纳保持在 448 MiB 以内，表、行位置向量与固定列表通过让窗格不被跟踪（照常
绘制但不缓存）保持在 64 MiB 以内，因此每次变更后缓存报告的存储都不超过每渲染器 512 MiB 的包络。
脏行不会删除任何字形行：内容变化本身就会未命中。`LineQuadCache` 为每个 `(pane id, absolute row)`
保存一个背景/装饰投影，用包含视口行位置和选区重叠的行哈希验证。它复用本轮字形处理为该窗格和行位置
暂存的非零内容键，其中包含背景色和反显状态。若该位置没有暂存键，或窗格未被跟踪，则直接对单元格
计算哈希。脏行按绝对行使条目失效，缓存满时清空。

行缓存之下没有塑形结果缓存：按内容建键的行缓存已经会重放重复的行，未命中的行会重新塑形。两个界面
缓存在网格之外保留塑形结果：

- **标签标题。** 一张 64 槽的固定表按标签位置保存每个标题适配后的文本段。键为显示文本、标签字体的键
  （字体族、大小、字重、缩放与字体栈是否存在）、标签标题回退纪元、光栅尺寸以及文本可用宽度；颜色是
  绘制参数，不属于键。预热且未变的标题绘制时不塑形。只有整标题测量、省略号测量与最终塑形都成功，且
  不超过 256 字节文本与 512 个字形时才保留；测量失败时照旧绘制，不保留任何内容。位置 64 及之后的标签
  不经缓存绘制，每帧丢弃位置不小于标签数的槽位。应用回退代次会递增纪元，因此以 notdef 保留的标题会
  未命中一次，并用合并后的字体重新塑形：与行缓存相同的一帧延迟。
- **界面文本段。** 一张 32 槽的固定表保留搜索浮层的图标与标签文本段，按样式、大小、原生 em、字体栈
  与文本线性查找；表满时未命中会替换最久未用的条目。徽标宽度读取文本段的原始塑形推进量，与
  `measure_text_width_for_frame` 的结果逐位相同；绘制与字段几何读取同一文本段经空白调整后的笔推进量。
  准入同样限制为 256 字节与 512 个字形。正文字体栈没有自己的纪元，因此应用回退代次会清空这张表。

字体变更、缩放变更与 `clear_shape_cache` 会在行缓存失效旁清空两张表，因为被替换的字体可能保持每个
标题键不变。主题变更两者都不清除。由主题派生的界面调色板也会保留：构造时预先生成，只有主题颜色不同
时才重新派生。只有主题颜色字符串合计不超过 4 KiB 时才保留；超过的主题每次请求都重新派生，从不保留。

字体、主题、缩放、窗格身份、图集重置或内容身份变化都会使相关条目失效。字体或 DPI
变化会一起重建正文、页脚、标签页标题和状态栏字体栈，并使共享字形图集失效：

- 终端文字、命令面板查询/结果和普通界面文字使用配置的正文大小；
- 命令面板页脚与分类/不可用原因副标题使用 `max(正文 - 1, 1)`；
- 标签页标题使用 `正文 + 1`；
- 状态栏文字使用 `max(font_scale × 正文, 1)`，即实时终端字号乘以 `[status_line] font_scale`（默认 0.8，默认 13 pt 时为 10.4 pt），因此缩放时它随终端文字一起变化；1 pt 是 FreeType 光栅化的最小字号，因此状态栏不会请求更小的字号。`font_scale` 改变时会重建状态栏字体栈并重置共享图集。

四个字体栈使用相同的字体族、DPI 和字重比例。原生光栅角色标签会分开图集条目，因此
页脚、标签页标题或状态栏不会缩放已缓存的正文位图。

quad 缓存容量约为可见总行数的四倍，容量已满或几何变化时清空；字形缓存由上面的每窗格
配额和预算约束。`remove_pane` 先淘汰该窗格字形行，再淘汰 quad 行，保留其它窗格并请求表压缩。
当前分配统计表与嵌套向量容量，不只统计有效长度。

字体变化重建字体栈、重置字形元数据，并使两种行缓存与 `FrameKey` 失效；DPI 变化还重建
匹配的图集上传资源。主题变化推进样式修订号并标脏全部窗格行。接受表面 resize 后，先替换
保留纹理、使两种缓存和帧键失效，再调整 grid/PTY。拓扑字段改变下一帧键，但拓扑本身
不清空行缓存。光标、选区、搜索、快速选择、IME、面板和通知等逐帧浮层独立组装。

### 字形图集

CPU `GlyphAtlas` 是正方形 BGRA8 纹理，按需增长到最大 2048×2048（按每像素四字节计算为
16 MiB），索引条目最多 16,384 个。缩放系数不超过 1.5 时普通渲染器从 `START_ATLAS_DIM_1X`
（1024，4 MiB）起步，高于 1.5 时从 `START_ATLAS_DIM_2X`（512，1 MiB）起步。预热的备用窗口
可能从不绘制，因此从 256 的下限起步，在被接管后再增长。图块放不下时图集先翻倍：常驻图块保持像素
位置，复制其像素并重新计算 UV，并为每个图块排队一个带类型的重新上传矩形；不会重新光栅化。
增长会推进图集身份，因此引发增长的帧被丢弃并重试一次，不重置图集。只有达到 2048 或条目上限时
才会淘汰。图像图集只使用固定尺寸构造函数，永不增长：它以 1×1 占位符启动，出现可渲染媒体而被
提升时替换为固定的 2048×2048 存储，空闲时再降级回占位符。分层打包器会先复用已释放矩形，再扩展
分层。键包含字体槽位、字形 id、字符、样式和原生光栅角色。

遮挡裁剪会保留未排空的写入和待处理的重试。首次收缩可以退回当前缩放的起始尺寸。
在同一起始尺寸下再次收缩，须成功呈现 600 次，且常驻图块重放后能放入更小的尺寸并保留 25% 余量。
发生过淘汰时，重放不能证明工作集大小。缓存命中可能无需查找图集即可绘制，因此不以查找时间判断可见性。

普通起始尺寸按记录的 CI 测量选取。`sonicterm_text::start_size_inputs::validate_table_start`
在其单元测试和 `glyph-atlas-working-set` 步骤中检查两个起始常量。它始终接受不节省任何内存的
2048，因此空的或不完整的 `START_SIZE_INPUTS` 表在该尺寸下有效。任何更小的起始尺寸都会被拒绝，
除非以下三条同时成立：`SIZING_ORACLE_COMPLETE` 为 true；表中记录了该缩放下的每个必需输入
（缩放 1 下 macOS 与 Windows 上性能场景 S9 和 S12 结束时的图集，以及每个缩放下两个平台上
工作集辅助程序和 Windows 真实渲染器对 S9 与 S12 的测量）；并且起始规则对这些行恰好选出该
尺寸。

规则取决于增长会发生在哪里。性能场景在缩放 1（`PERF_SCALE`）下运行，因此在该缩放下每一行都
决定起始尺寸，包括工作集辅助程序对 S9 与 S12 的超集。缩放 2 下不运行任何
性能场景，因此只有测量真实渲染器的行决定起始尺寸（`decides_start`）。辅助程序行仍然约束增长：
每一行都必须在最大尺寸内放下且没有豆腐块，否则起始尺寸为最大值。绘制内容超出起始尺寸的 2x 窗口
会向 2048 翻倍；使图集增长（一次或多次）的帧会重试一次。工作集步骤及其本地回退以同样方式检查辅助程序
（`helper_bound`）：缩放 1 下起始尺寸必须容纳其需求，缩放 2 下它必须放进最大尺寸。

任何把必需字形画成豆腐块（未解析、已解析但未光栅化，或大到无法放置）的测量都会选择 2048，因此永远
不能证明更小的起始尺寸合理。每条 `glyph_atlas_working_set` 行以 `incomplete_glyphs` 报告这一
数量；每条记录的辅助程序行都报告 0。光栅化失败只能由
`RASTER_EXCEPTIONS` 中的条目豁免，且在每个失败仍能指出其字体的位置应用：条目指明平台、光栅角色、
字体内容与索引、字形 id、样式与字号，从不指明整个字族或文件名，并附有在添加它的 PR 中审阅过的原因。
字体内容为 `<namespace>:sha256:<hex>`，即加载该字体所用字节的 SHA-256，`file`、`builtin` 与
`memory` 各有独立的命名空间，因此与已审阅文件同名的无关文件永远不会被批准；文件名只保留在报告中供阅读。
无法解析到字体或字体字节无法读取的失败、未解析的字符以及超尺寸的必需图块从不豁免。该步骤打印原始失败、带原因的已批准
失败以及其余未批准的失败；只有未批准的数量计入 `incomplete_glyphs`。该列表为空，因此每个光栅化失败
仍然选择 2048。

`SIZING_ORACLE_COMPLETE` 为 true，但仅凭记录行仍无法降低起始尺寸：`ruled_start` 需要该缩放下的
每个必需输入。Windows 真实渲染器覆盖测试等待
一帧已呈现且其终端行与 chrome 都未报告缺失字形的画面。两项报告都包含未画出任何内容的成形字形
（被图集拒绝、光栅化结果为空，或大到无法放置）以及从未完成整形的标签标题。随后测试检查每个
常驻图块都以相同光栅尺寸出现在辅助程序的集合中，并且对 S9 检查取自夹具最后一行的代表性 emoji
与 CJK 码位在两个缩放下都是常驻的真实图块；它按码位查找这些图块，不论由哪个字体绘制，因为系统回退字体取决于一起请求的码位，所以测试把每个码位实际绘制的字体和单独整形的字体打印为 `glyph_atlas_representative` 行，而不要求两者一致。它只证明该帧请求过的字形，而不是辅助程序测量的每个
字形。这些检查在 Windows CI 上通过、测量行也已记录后，该开关才被设置。

`START_SIZE_INPUTS` 中的每一行都带有来源：运行 id、尝试次数、测量的提交、来源侧、拉取请求、观测集，
以及复制它的 CI 作业与日志行。`check_provenance`（由 `every_recorded_row_keeps_its_provenance` 运行）
要求同一来源的所有行来自同一次运行、同一次尝试和同一个提交，并拒绝混合两次运行的行。perf 结束行来自
性能比较的 base 侧。辅助程序行和 Windows 真实渲染器行来自 `main` 上的 `push` CI 运行，或来自改变工作集
的 `pull_request` CI 运行。记录实际检出的提交，包括 PR 合并引用，并验证其树对应已审阅的改动；
`pull_request` 行写明其拉取请求，其他行都不写。工作集步骤把每个
实时辅助程序测量与其记录行精确比较，因此改变辅助程序适配结果、最大图块或豆腐块数量的改动会一直失败，
直到重新记录这些行。这些行绑定到录制时的运行器镜像（`sonicterm-text` 的 `recording_image.rs` 中的 `RECORDING_IMAGES`：每个平台的镜像、`ImageVersion` 和 `RUNNER_ARCH`）。主机的 `ImageVersion` 相同，且 `RUNNER_ARCH` 在不区分大小写时相同，即视为在该镜像上；不比较 `ImageOS`。在该镜像上以及任何 CI 运行器（`GITHUB_ACTIONS=true`）上，比较都是精确的。在 CI 上，差异会使该步骤失败，提示“re-record the helper rows on <host image>”并给出录制镜像；在其他镜像上行完全相同时，该步骤通过，并把镜像不一致作为说明打印。不在 CI 上时，其他镜像上的差异作为提示打印。完整性（`incomplete_glyphs` 为 0）、没有未批准的光栅化失败，以及实时 fit 不超过 `helper_bound` 的上限（缩放 1 下为起始尺寸，缩放 2 下为最大尺寸），
在任何主机上都是必需的。重新录制时也要更新录制镜像。重新记录时，让 CI 在改变工作集的头提交上运行，然后把每条
`glyph_atlas_working_set ... source=helper` 行（真实渲染器有变化时，还有每条 `source=real_renderer` 行）
连同作业 id 和日志行复制进表中，并一起设置该来源的运行、尝试、提交、来源侧和拉取请求。该步骤先打印
每一行，最后只失败一次并列出所有漂移，因此一次运行就能得到完整的辅助程序行。真实渲染器行由其作业中
后面的步骤打印；同一作业中前面的步骤失败后，后面的步骤不会运行。

插入规则如下：

1. 命中时更新条目的最近使用帧；
2. 光栅化失败时保存零面积哨兵，避免每帧重试；
3. 空格使用零面积条目，无需上传；
4. 普通、次像素和彩色图块复制到 BGRA 存储；
5. 每次写入记录紧密脏矩形；
6. 图块放不下时，可增长且小于 2048 的图集先翻倍；达到 2048 或条目上限时，确定性淘汰最冷的
   四分之一，再重试分配。

淘汰不仅用于限制内存，也是正确性要求；若只是拒绝新条目，内存虽然不再增长，后续字形
却会消失。图集重置会原地清除元数据与打包状态，不会把 16 MiB CPU 像素分配清零。
图集局部内容身份会在每次重置或淘汰时变化。组帧和输入法预编辑缓存还会结合设备代次与
渲染器持有的分配代次，因此替换图集中的相同计数不能验证旧 UV。身份戳变化时，会在呈现器
接收前放弃已组装字形，返回 `AtlasRetry`，不确认网格。淘汰计数只用于诊断，重置时仍归零；
重置或替换日志不会把仅身份变化描述为淘汰。行缓存 API 继续使用现有的 `u64` 内容身份，
并在分配变化时清空。私有 `atlas_lifecycle.rs` 模块负责图集重置、图像图集升降级、上传镜像
重建和重试结算，设备门禁及连续 240 次组装的图像空闲策略保持不变；另一个按时间的触发在可渲染媒体最后一次可见 30 秒后
释放已提升的图像图集，无需组装帧（见内联图像）。两个呈现器借用同一
`FrameBatches`，其中包含基础 quad、图像、字形、覆盖层 quad 和覆盖层字形切片；保留原顺序，
不复制可绘制数据。

CPU 图集契约会区分像素含义：单色与 DirectWrite 次像素图块是线性覆盖率掩码，自带颜色的
字形像素则是预乘、sRGB 编码的 BGRA8。每次写入都会把紧密脏矩形记录为 `Coverage` 或
`Color`；淘汰槽位中的替换写入会取代与它相交的旧记录，避免用旧图块类型解释最新字节。
每次上传先统计从图集取出的矩形数，再就地合并相同像素类型的矩形，先横向、后纵向。
覆盖率矩形只有一行或占满整行时，直接上传 CPU 图集中的字节。
其他覆盖率矩形逐行打包。两条路径都保留原始字节。打包彩色矩形时，不透明像素的 BGRA 字节
原样复制，完全透明的像素清零，只有半透明像素需要转换，使 sRGB view 解码后得到预乘线性颜色。
CPU 字节始终不会被重写。在 Apple 芯片的 Mac 上，一次渲染通道把合并后的矩形绘制到纹理中；其他设备通过队列
写入。两种方式写入纹理的字节相同（见[渲染模式](Rendering-Modes-zh-CN#顶点与图集上传)）。

一个 `Bgra8Unorm` 字形纹理同时提供两个 view，不复制像素负载。其 bind group 把 unorm
覆盖率 view 和 sRGB 彩色 view 分别配对最近点 sampler。普通字形（包括带次像素标记的实例）
选择覆盖率 view，彩色字形实例选择彩色 view。实例标志保持不变：`flags.x` 选择自带颜色的
字形，`flags.y` 保留 DirectWrite 次像素标记。Windows 软件呈现会保留完整的原始 CPU 图集，
但对应 GPU 纹理缩为 1×1 占位符；回到 GPU 呈现时会重建匹配纹理、重置携带 UV 的缓存，
并强制完整重绘。

DirectWrite 生成逻辑红、绿、蓝 ClearType 覆盖率。SonicTerm 会原样保留这些原生覆盖率字节，
不再应用隐藏的对比度曲线；显式 `weight_scale` 是单色文字唯一的覆盖率调节。
先选择字体，再对常规、粗体、斜体、粗斜体及单色回退字形使用同一调节。固定字号和 DPI 时，
粗细变化不改变单元格间距、基线、位图尺寸、bearing 和推进量。各字体保留自然墨迹形状；
彩色图像内容不参与粗细调节。三个通道的最大值
写入 alpha。引擎只把字节布局从 RGBA 改为 CPU 图集使用的 BGRA，不执行色彩空间转换。使用
`[font].subpixel_aa = "off"` 时，两种 presenter 都把保存的 alpha 最大值当作单一灰度覆盖率；
`rgb` 把逻辑通道映射到对应显示通道，`bgr` 则交换红、蓝。GPU 路径从 unorm 覆盖率 view
取样，并用 dual-source blending 分别衰减目标通道。Windows 软件路径读取原始 BGRA 字节，
在线性光空间执行同一操作。彩色字形与内联图像优先于次像素标记，永远不会进入该分支或覆盖率
view。两种 presenter 会先把预乘的编码彩色纹素转换为预乘线性 RGBA，再做最近点或双线性
取样；随后在线性光空间合成，并只在输出时编码一次 RGB。模式只属于呈现状态，因此修改模式
会使帧失效，但保留字体栈、光栅图块与图集。

软件字形的一比一和重采样轴使用同一稳定目标像素原点。最近点采样不越出字形图块；
顶部/左侧裁剪会跳过隐藏的源行/列。锐角、圆角和线段 quad 都使用有限预乘线性 RGBA
（`0 ≤ RGB ≤ alpha ≤ 1`）；不透明度或 mask 覆盖率同时缩放 RGB 与 alpha。

CPU 合成器把像素循环、采样、LCD 混合、source-over 查表和颜色编码器放在同一
`software_frame.rs` 中。清屏使用定长像素写入；编码器在本地搜索固定阈值表，
不再为每个通道调用共享的切片泛型。关闭 LTO 时，热路径仍位于同一代码生成模块。
`color` 重导出共享混合与编码器，查找表始终只有一个所有者。
保留帧缓冲区与组装暂存仍由原有所有者持有并复用。

### Windows LCD 次像素策略

`[font].subpixel_aa` 可选 `off`、`rgb`、`bgr`，默认值是 `off`。只有以下条件全部满足时，
SonicTerm 才会把非 off 请求解析为 LCD 呈现：

- 主机是 Windows；
- 配置的 backdrop 选择不透明硬件 alpha 模式；
- 终端背景的实际 opacity 为 `1`；
- 最终 presenter 是 Windows CPU/GDI，或 wgpu 设备支持 `DUAL_SOURCE_BLENDING`。

因此 Mica、Acrylic、Tabbed、opacity 小于 `1`、不支持的 GPU 设备和非 Windows 主机都会
确定性使用灰度。软件呈现覆盖即使强制 GDI 交换链本身不透明，也不会让配置为透明 backdrop
的窗口取得 LCD 资格。

Windows 创建设备时只会在 adapter 已公布支持后请求 `DUAL_SOURCE_BLENDING`；其它主机不请求
任何 LCD 可选 feature。该 feature 在创建共享设备时协商，因此 `off` 可以实时改为 `rgb` 或
`bgr`，无需重建设备。实际模式进入保留帧键；修改请求只会使帧失效并重绘，不会重建字体或
任一图集。

对一个次像素样本，`coverage` 是逻辑 RGB 覆盖率（`bgr` 会交换 R/B），`foreground` 是经过
变换的预乘线性前景色：

```text
weights.rgb = coverage.rgb * foreground.a
source.rgb = foreground.rgb * coverage.rgb
source.a = max(weights.r, weights.g, weights.b)
destination.rgb *= 1 - weights.rgb
destination.a *= 1 - source.a
```

GPU pipeline 把源颜色与目标衰减量分别作为两个 blend source 输出。非 LCD 分支把单一 alpha
作为第二个 source，因此单色文字、彩色字形、图像和 quad 仍保持普通 source-over。Windows
CPU presenter 解码 sRGB BGRA 目标，在线性光空间执行同一逐通道公式，再只编码一次 RGB。
`off` 把次像素图块中保存的 alpha 最大值作为灰度覆盖率。

### 内联图像

窗格工作线程在解析器锁和图像存储锁之外解码 iTerm2、kitty 和 Sixel 图像。在像素解码前，
它在 macOS 和 Linux 上读取 kitty 文件，并对直接传输的 zlib 数据解压。PNG 尺寸来自实际图像，
不是路径或压缩流。见[终端 IO 与 VT](Terminal-IO-and-VT-zh-CN#kitty-图形)。
声明宽或高超过 8,192 像素，
或像素乘积超过 2,048² 的编码图像，会在解码前拒绝。被接受的 iTerm2/kitty 图像会
缩放到渲染宽高都不超过 1,024 像素。Sixel 直接解码进同样单边上限为 1,024 像素的
缓冲。结果使用预乘、sRGB 编码的 BGRA8：RGB 已编码，并已乘以线性 alpha 通道。

在 Windows 上，图像序列先经过 ConPTY；ConPTY 可能在应用收到之前丢弃
Sixel 与 kitty graphics，见[终端 IO 与 VT](Terminal-IO-and-VT-zh-CN#vt-解析器与协议)。

锚定的 kitty 放置按传输尺寸而非缩小后保留的位图尺寸对源矩形归一化。每个放置只采样共享图块中
对应的部分，窗格裁剪会进一步缩小该范围。空裁剪不绘制；虚拟放置仍按占位符分片。

已解码图像仍由所属窗格拥有；数量和字节上限见[内存](Memory-zh-CN)。渲染器把可见图像复制到
**独立**图像图集，因此媒体压力不能淘汰文字字形，也不能复用文字 UV。图像可见范围是目标矩形、
所属窗格扣除内边距后的实际内容矩形与表面的交集。图像裁剪不使用单元格布局最小值：内边距耗尽
窗格空间时，图像裁剪范围为空，即使网格仍保留一个单元格。同一可见性检查控制图集驻留和绘制；
完全裁剪或尚未解码的图像
既不提升图集，也不分配图块。裁剪保留原始位置和缩放，并将可见目标/UV 与原始已打包图块的
采样边界分开保存。两种 presenter 都在像素中心插值，包括原始尺寸下的分数位置，并把采样点
限制在原始图块内，而不是窗格裁剪边缘。不分配裁剪后的解码像素副本，绘制顺序与图集上限不变。

为 GPU 上传打包脏矩形时，alpha 为 255 的像素原样复制 BGRA 字节，alpha 为 0 的像素写为
`[0, 0, 0, 0]`。当 alpha 为 1–254 时，先在编码空间对 RGB 反预乘并限制范围，再经 sRGB
传递函数解码、在线性光空间乘以 alpha，最后重新编码后存储。alpha 和 CPU 源字节均保持不变。
Windows 软件呈现会对每个选中的纹素执行相同的零 alpha 规范化及
反预乘/限制/解码/重新预乘操作，再对得到的预乘线性采样点做过滤。GPU 只分配一个
`Bgra8Unorm` 纹理，通过其 sRGB 彩色 view 做线性过滤；硬件同样会先解码再双线性过滤。
两种 presenter 使用相同的纹素中心约定，并把采样点限制在当前图像图块内，避免相邻已打包
图块渗入边缘；随后在线性光空间合成，并只在输出时编码一次 RGB。图像图集以 1×1 CPU/GPU
占位符启动，仅在出现可渲染媒体时提升为 2048×2048；
连续 240 帧没有可渲染媒体后再降回占位符；窗口可见且空闲时，可渲染媒体最后一次可见 30 秒后也会在不组装帧的情况下
降回占位符。释放的调试日志以 `reason`（`idle_frames` 或 `idle_interval`）说明原因，下一个带媒体的帧会在绘制任何图像
之前重新提升图集。图像图集填满时跳过较早图像，不会淘汰文字。
图集绝不在一帧之内为一张图像淘汰另一张，因为已绘制的图像可能因此失去图块。若某张可见图像没有空间，
该帧会清空图像图集，并按从新到旧的顺序把可见图像重新打包一次，因此已滚动离开的图像不会让可见图像
一直空白。若仅可见图像本身就放不下，较早的图像仍被跳过，警告会给出数量；在可见集合或媒体变化之前，
图集不会再次重新打包。

### 渲染器构造

`GpuRenderer::new` 仍为同步构造；`new_with_shared_context` 在共享设备上创建窗口专属表面，
不再请求设备。另一条分阶段路径在窗口事件循环线程上通过 `ContextRequest::startup`
准备自持有的表面，在工作线程上通过 `ContextRequest::run` 协商 adapter 和设备，再把上下文
交回事件循环线程，由 `GpuRenderer::finish_startup` 完成构造。完成阶段复用该表面和设备；
配置、管线、字体栈及渲染器所有权仍在窗口线程上。失败的请求保留表面、实例和窗口，
由调用方负责释放。

Windows 原生字重测试使用此分阶段路径，同时只保留一个进行中的请求。其阻塞请求对照要求
先处理用户事件，再处理一次原生重绘回调，之后才允许协商继续。完成通知唤醒事件循环，
无需轮询重绘。生产 App 仍使用同步构造函数；分阶段协商不会把字体初始化或帧渲染移出窗口线程。

### 保留像素与损伤区域

两种呈现器都限制每边 16,384 像素、BGRA 总量 160 MiB；wgpu 还遵守
`max_texture_dimension_2d`。初始几何无效时构建失败；`try_resize` 拒绝时返回 `false`
并保留可用表面。`SoftwareFrame::new`/`prepare` 在分配前拒绝无效 CPU 帧。
`GlyphInstance` 保存 NDC 矩形、UV、线性前景调制色和彩色/次像素/图像图集标志。

损伤区域是正确性边界，不只是性能优化。每次 VT/网格修改都必须在同一轮更新中标记受
影响的行。

指针切换窗格焦点、选区的按下/拖动/释放、滚轮滚动、滚动条拖动和分隔条拖动都不会给整个窗口
加网格脏行。选区和焦点属于窗口身份，视口属于窗格身份，因此由帧计划重绘；quad 缓存以选区重叠和
行位置为键，字形缓存只以内容为键。指针焦点和分隔条拖动以 `TopologyDirt::ResizeOnly` 完成拓扑变化：尺寸变化的网格
每一行都是脏的，移动的窗格强制整帧，未变化的窗格保留其行。标签页激活、重排和转移仍保留
整窗口脏行。窗口焦点变化同样不加网格脏行。

```mermaid
flowchart TD
    change["可见状态变化"] --> screen{"屏幕缓冲区"}
    screen -- 主屏幕 --> rows["合并视口脏行"]
    screen -- 备用屏幕 --> dirty{"有任一脏行？"}
    dirty -- 是 --> pane["完整表面裁剪窗格"]
    dirty -- 否 --> none["无终端损伤"]
    rows --> union["与界面及浮层损伤合并"]
    pane --> union
    none --> union
    union --> retained["在损伤裁剪内重绘保留帧"]
    retained --> present["复制并呈现"]
```

主屏幕窗格可以只重绘视口脏行的并集。分数 DPI 下的行边界使用 floor/ceil，避免相邻行
之间出现缝隙；随后在垂直方向各扩展一个原生字体单元高度，使字形 bearing、定位标记和
压缩行距不会把墨迹留在保留帧裁剪范围之外。扩展后的区域仍限制在 pane 和表面边界内。
备用屏幕窗格只要有一行标脏，就损伤完整的表面裁剪窗格。这覆盖 TUI 滚动、插入/删除行、
反向索引、擦除等固定位置更新，避免窄行集合留下旧像素。

离屏帧在首次使用或替换完整表面时，只执行一次 attachment clear，不再绘制第二个背景重置矩形。
局部损伤会加载保留帧，再在损伤裁剪范围内通过无混合的重置绘制，用预乘背景直接替换旧像素。
重置与内容共享一个顶点缓冲区，使用不同绘制区间；普通内容仍使用 source-over，LCD 文字仍使用
dual-source blending。透明重置不会累积 alpha，也不会改变损伤范围外的像素，不依赖后续重绘来
完成擦除。重置后，GPU 内容按以下顺序绘制：

```text
基础矩形 -> 内联图像 -> 基础字形 -> 浮层矩形 -> 浮层字形
```

裁剪矩形把重绘限制在损伤区域内。渲染器的 `wgpu::util::TextureBlitter` 在提交和
呈现前把保留帧复制到交换链。表面格式固定为 `TextureFormat::Bgra8UnormSrgb`；颜色在
进入着色器前转为线性值，让 sRGB 目标只执行一次伽马编码。

帧键变化时，计划器会为每个变化的字段分类，而不是重绘整个表面。`WindowIdentity::classify`
与 `PaneIdentity::classify` 解构每一个字段，因此新增字段在被分类之前无法通过编译。

| 类别 | 字段 | 损伤 |
| --- | --- | --- |
| 光标 | `cursor_visible`、`cursor_shape`、`cursor_blink_off`、`cursor_cell`、`cursor_glide` | 新旧两个绘制光标所在行（含墨迹边距），加上最近一次呈现的光标重着色范围；滑动绘制期间，上一帧与本帧采样的光标位置各自损伤其单元格框跨过的行（含墨迹边距，位于两行之间的采样损伤这两行），宽度为整个窗格；光标类别不移动内容，因此在备用屏幕上同样只损伤这些行，但光标移动标脏的网格行仍会损伤整个窗格 |
| 焦点 | `window_focused` | 光标损伤加标签栏带 |
| 标签栏带 | `tab_hash`、`hover_tab`、`close_override`、`process_privileged` | 标签栏带，向上扩展一个原生字体单元高度，再加上最近一次呈现的与当前的标签标题字形墨迹；标签栏隐藏时为空 |
| 选区 | `selection` | 活动窗格中选区矩形发生变化的行 |
| 滚动条 | 仅窗格的 `scrollbar_bucket` | 实际绘制的滚动条轨道，取自绘制使用的同一几何 |
| 滚动 | 窗格的 `scrollback_len`、`scrollback_evicted` 与 `view_top_abs`，且历史只是增长、被修剪或被清除，视图在前后两帧都跟随实时输出 | 该窗格的矩形，再加上它的行在最近一次呈现的帧中和本帧中绘制的全部内容（可能溢出该矩形） |
| 整体 | 其他所有字段，下方的脏行与悬停字段除外 | 整个表面 |

只有当没有任何内容画在这些行之上或锚定在这些行上时，滚动才保持为滚动类别。活动覆盖层、选区、
复制模式、悬停链接、活动窗格的视图向上回滚、滚动窗格中有内联图像、降级 wgpu 路径、该窗格缺少墨迹记录，
或同一帧中有任何整体类别的变化，都会使它变为整体类别。所有绘制的窗格都滚动时也是如此，因为没有
静止窗格的像素可以保留；因此只有一个窗格的窗口在滚动时整体重绘。显示光标的静止窗格还会组装
光标所在行。

窗格的 `revision` 与 `dirty_generation` 是脏行字段，不属于类别：它们通过绘制脏实时行的
行位置条带（含墨迹边距）造成损伤。`hovered_url_cells` 保留自己的窄路径，即新旧悬停行。

命令徽标的哈希包含状态种类和绘制出的徽标，因此运行中的标签页不会每秒重绘标签栏带，但种类
变化（例如尚未绘制徽标时从空闲变为运行中）会重绘一次。块状
光标只重着色文字字形在其单元格列内的部分，跨越单元格左右边缘的字形会在该处切开，并保留字形的
完整高度；彩色字形则整个重着色。两者的高度都可能超过光标行加边距，所以组装之后损伤还会覆盖被重着色的
字形：重着色结果变化时加入前后两侧的范围，只有光标或焦点类别时加入当前范围。非有限的重着色
范围加入活动窗格，非有限的标签标题墨迹加入整个表面。光标形状、光标闪烁、闪烁相位和焦点的
设置方法会保留帧键，因此这些变化以类别的形式到达计划器，而不是变成首帧。应用每帧采样一次
闪烁相位并交给渲染器；熄灭相位只隐藏终端光标的像素，`cursor_cell`、输入法锚点和复制模式的
光标都不变。

以下变化仍损伤整个表面或整个窗格：

- 旧键或新键中有活动覆盖层时，帧键的任何变化都损伤整个表面，因为覆盖层画在所有内容之上，
  而预编辑跟随实时光标，帧键只记录绘制出的光标单元格；光标隐藏、窗口失焦、窗格只读或视图
  向上回滚时，该单元格不存在；
- 备用屏幕窗格上的类别变化损伤该窗格整体，但光标或焦点变化不移动内容，与主屏幕一样只损伤
  光标所在的行。光标移动还会标脏其新旧网格行，而备用屏幕上任何脏行都会损伤整个窗格，因此移动
  所在的那一帧会损伤整个窗格；其后的滑动帧不会；
- 光标和滚动条按窗格内边距以内、至少一个单元格大小的框来布局。只要屏幕上任一窗格的这个框超出其
  矩形，例如分屏被压缩到不足一个单元格或使用负内边距，任何变化都会重绘整个表面；
- 降级计划仍把整个表面记为损伤区域；例外是对
  [编辑过的行、滚动的窗格和光标](Rendering-Modes-zh-CN#windows-cpu-呈现)，Windows GDI 只组装并
  重写变化的区域。首帧始终重绘整个表面。

同一帧中变化的多个类别合并成唯一的损伤矩形，因此标签栏带与光标同时变化时，两者之间的区域
也会重绘。`damage_waste_permille_sum` 计数（[日志](Logging-zh-CN#渲染器字段)）衡量该矩形超出
其各部分的面积。帧键变化但没有脏实时行且损伤为空（例如 `set_autowrap` 引起的修订号变化）时，
计划为 `Noop`，不确认任何脏行。帧键未变化，以及唯一的脏行都已滚出视图的变化，也计划为
`Noop`；其他帧都是 `Partial` 或 `Full`。

窄损伤之所以正确，是因为每个与损伤相交的图元都会被组装，并在裁剪下按顺序绘制。`Full` 帧组装
每一行。`Partial` 帧组装每个脏行位置、墨迹扩边条带与损伤区域相交的每一行，以及有效墨迹记录与
损伤区域、绘制出的光标单元格或最近一次呈现的光标重着色范围相交的每一行，以及滚动窗格的每一行
（其每个行位置都显示另一行）；未组装的行保留其已保留的像素和记录。终端行以外的内容（窗格装饰、光标、选区、高亮、
内联图像、滚动条、标签栏和覆盖层）完整组装，由裁剪限制写入。

一行的墨迹记录是它呈现内容的外扩取整并集：字形、tofu、背景与下划线 quad，不按窗格裁剪，因此
相邻窗格溢出的字形或相隔数行的高字形都能被找到。记录在组装期间暂存，只在帧呈现时提交；只有
当该行位置仍显示同一绝对行且内容戳相同时才可信；干净的可见行没有有效记录时，该帧为 `Full`，
但滚动窗格除外，因为它的所有行都会组装。变化行的字形可能溢出其窗格，因此损伤还覆盖
每个变化行最近一次呈现的内容。组装之后，变化行的新墨迹、重着色与标签标题的扩展仍可能扩大损伤；若最终损伤触及本帧未组装行的记录，则在同一次
渲染调用中重新以 `Full` 组装该帧，并在 `partial_fallbacks` 中计一次。在硬件路径上，该帧重绘整个表面；
变化行没有已提交的记录时也是如此，因为无法得知它此前绘制了什么。Windows CPU 呈现仍只重写能够证明的区域。

已呈现的 `Partial` 帧按窗格只确认其组装了行位置的脏实时行；`Full` 帧以及任一种帧中的滚动窗格
确认所有行。位于向上回滚
视图下方的脏实时行没有行位置，因此保留脏位，直到某一帧绘制它。

### 呈现结果

`GpuRenderer::render_with_outcome` 把每一帧报告为一个 `PresentOutcome`。`present.rs` 把帧的
图层交给唯一的呈现器：在 Windows 上启用软件渲染降级时交给 GDI 呈现器，否则交给 wgpu 交换链呈现器。
渲染主体中没有呈现器相关的 `cfg` 分支。

```mermaid
flowchart TD
    start["render_with_outcome"] --> panes{"有窗格吗？"}
    panes -->|否| noPanes["Skipped(NoPanes)"]
    panes -->|是| gate{"设备接受工作吗？"}
    gate -->|否| unavailable["RenderingUnavailable"]
    gate -->|是| plan{"帧计划"}
    plan -->|帧键相同| unchangedPlan{"有保留的 GDI 帧吗？"}
    unchangedPlan -->|是| reblitGate{"设备接受缓存帧呈现吗？"}
    reblitGate -->|是| reblit["CachedReblit"]
    reblitGate -->|否| unavailable
    unchangedPlan -->|否| skipUnchanged["Skipped(Unchanged)"]
    plan -->|没有需要组装的像素| skipNoop["Skipped(Noop)"]
    plan -->|绘制| evicted{"组装期间图集身份变化吗？"}
    evicted -->|是| atlasRetry["AtlasRetry"]
    evicted -->|否| presenter{"呈现器"}
    presenter -->|Windows 软件渲染| gdi["组装 CPU 帧并用 GDI 位块传输"]
    presenter -->|其他情况| acquire{"获得交换链纹理吗？"}
    acquire -->|没有纹理| recovered{"恢复后设备接受工作吗？"}
    recovered -->|是| surfaceRetry["SurfaceRetry(reason)"]
    recovered -->|否| unavailable
    acquire -->|有纹理| wgpuPresent["绘制、提交并呈现"]
    gdi --> kept{"设备接受了这一帧吗？"}
    wgpuPresent --> kept
    kept -->|是| presented["Presented"]
    kept -->|否| unavailable
```

| 结果 | 条件 | `render` 返回值 |
| --- | --- | --- |
| `Skipped(NoPanes)` | 调用方没有提供窗格。 | `Ok(())` |
| `Skipped(Unchanged)` | 帧计划与保留的帧键相同。 | `Ok(())` |
| `Skipped(Noop)` | 软件渲染没有发现需要重新组装的像素。 | `Ok(())` |
| `CachedReblit` | 计划未变，GDI 呈现器再次位块传输保留的 CPU 帧，且传输前后设备都接受工作。 | `Ok(())` |
| `AtlasRetry` | 组装期间字形图集的完整身份发生变化；旧 UV 已丢弃，并请求一次重试。 | `Ok(())` |
| `SurfaceRetry(reason)` | 设备仍接受工作时，表面超时、被遮挡、过期、次优或丢失。 | `Ok(())` |
| `RenderingUnavailable` | 设备停止接受工作；结果携带设备代次编号、闸门读数，以及它是否报告停止。 | 只有报告停止时为 `Err` |
| `Presented` | 该帧通过呈现边界，其计划已确认。 | `Ok(())` |
| `Failed(error)` | 某个可失败步骤出错，例如软件帧分配、GDI 位块传输或表面重建。 | `Err(error)` |

只有 `Presented` 会推进 `successful_frame_count` 并确认计划；其他结果都保留脏行。缓存重绘仍推进
`present_call_count`，但不确认新计划；GDI 传输前后都检查设备，停止时会在请求焦点闪烁重绘之前返回。
对于 wgpu，`Presented` 表示提交与呈现调用通过设备检查，并不证明之后的物理扫描输出成功。表面丢失不是
设备丢失：设备停止后，表面结果报告为 `RenderingUnavailable`。已停止设备上重新配置或重建的表面
立即报告停止，不请求重绘；超时或被遮挡的表面仍请求下一次重绘，把一次性的停止报告留给那一帧的
设备检查。设备可用时，带类型的 Timeout 重试由应用控制节奏，Occluded 抑制帧并使用
[渲染模式](Rendering-Modes-zh-CN)中仅 macOS 的低频探测。其它表面原因保留渲染器的原生请求；
Result 适配器只为 Timeout/Occluded 恢复原生重试，不对其它原因重复请求。

`GpuRenderer::render` 保留 `Result<()>` 签名：它运行 `render_with_outcome`，再通过
`PresentOutcome::into_render_result` 映射结果。主窗口和子窗口的重绘路径调用
`render_with_outcome` 并应用同样的映射，因此日志和运行时冒烟检查看到的就是 `render` 返回的结果。

### 自定义终端字形

方框线、块元素、Powerline、Braille、六分块、八分块、进度符号等字符可以绕过字体回退。
`BlockKey::from_char` 选择几何，`block_sprite_with_cell_metrics` 使用 tiny-skia 光栅化。
保留的字体槽位可避免与原生字体字形冲突。从 WezTerm 适配的实现署名保存在
`crates/sonicterm-block-glyph/LICENSE-WEZTERM`。

### 代码位置

| 主题 | 主要路径 |
| --- | --- |
| 渲染边界 | `crates/sonicterm-render-model/src/{pane_render,inputs,geometry}.rs` |
| 渲染器字体适配 | `crates/sonicterm-engine/src/fontstack.rs` |
| 发现与匹配 | `crates/sonicterm-font/src/db.rs`、`crates/sonicterm-font/src/locator/` |
| HarfBuzz 塑形 | `crates/sonicterm-font/src/shaper/harfbuzz.rs` |
| 共享彩色与 `hvgl` 字体缓冲区 | `crates/sonicterm-font/src/font_bytes.rs` |
| 光栅化与原生包装 | `crates/sonicterm-font/src/rasterizer/`、`crates/sonicterm-font/src/{ftwrap,hbwrap,fcwrap}.rs` |
| CPU 图集与行缓存 | `crates/sonicterm-text/src/{glyph_atlas,row_glyph_cache,shape}.rs` |
| 图集上传与图像图集 | `crates/sonicterm-gpu/src/{core,atlas_upload,mapped_upload}.rs` |
| 呈现交接点与结果 | `crates/sonicterm-gpu/src/{present,core}.rs` |
| 自定义字形 | `crates/sonicterm-block-glyph/src/` |
| 内联图像解码与保留 | `crates/sonicterm-app/src/app/media.rs` |
