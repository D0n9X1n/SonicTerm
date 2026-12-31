# 日志

[English](Logging)

先找下方路径中最新的日志。帧耗时用 `debug`，内存快照用 `info`；提交问题前查看末尾
清单。崩溃与卡死证据另有专节；没有崩溃转储不代表正常退出。

## 路径

- 日志文件：`~/.sonicterm/logs/sonicterm.log.*`
- 致命信号备用路径：`~/.sonicterm/logs/sonicterm.log`
- Panic 工件：`~/.sonicterm/logs/crashes/`
- 会话标记：`~/.sonicterm/logs/sessions/`
- 有界诊断记录：`~/.sonicterm/logs/breadcrumbs/`
- 覆盖：非空的 `SONICTERM_LOG_DIR` 会代替上面所有路径中的 `~/.sonicterm/logs`，
  让诊断运行的日志、崩溃转储和会话标记与用户自己的分开，且不改变 `HOME`。配置
  目录有单独的覆盖变量 `SONICTERM_CONFIG_DIR`（见[配置](Configuration-zh-CN)）。

`tracing-appender` 按天生成 `sonicterm.log.YYYY-MM-DD` 之类的文件；修改时间最新的
文件正在使用，由一个写入线程写入。最多 16,384 行日志可以等待该线程；队列已满时丢弃新行，因此记录日志从不阻塞
调用它的线程。按大小轮转时还可能增加 Unix 时间后缀。在 Windows 上，`~` 表示当前
用户的配置文件目录。macOS、Windows 与 Linux 原生运行时 smoke 使用
`SONICTERM_RUNTIME_SMOKE_DIR` 下显式的 `logs/` 子目录，不写入用户日志树；分开的
`config/` 子目录承载配置与重载状态，并保留原有 `HOME`。外层 runner 会移除继承的
`NO_COLOR`，并保存失败输出和日志证据。

性能场景运行（`scripts/perf-compare.py` 驱动的 `perf_scenarios` example）同样不写入用户日志树：
每次运行把日志写入操作系统临时目录下新建的 scratch 目录，`HOME` 保持不变。harness 拒绝继承的
`RUST_LOG`（它会替换配置的级别），因此对比两侧使用同一过滤器记录日志；harness 还会在启动时记录
自己的 scratch 路径。对比解析 `memory snapshot` 行（[`info` 级别的聚合快照](#info-级别的聚合快照)），
在 `--laps` 运行中还解析 `[render_timing]` 行（[渲染与性能诊断](#渲染与性能诊断)）。
每次运行如何证明 `~/.sonicterm` 未被改动，见[开发与发布](Development-and-Release-zh-CN#隔离检查)。

## 配置与保留策略

```toml
[logging]
level = "warn"                    # error | warn | info | debug
max_file_size_mb = 10
max_rotated_files = 3
max_age_days = 2
max_crash_dumps = 10
max_crash_age_days = 2
max_crash_bytes = 10485760        # 10 MiB
max_breadcrumb_files = 10
max_breadcrumb_age_days = 2
max_breadcrumb_bytes = 1048576    # 1 MiB
```

默认级别为 `warn`。SonicTerm 会先读取 `[logging]`，再安装 tracing subscriber，
因此正常启动会直接采用配置级别。`RUST_LOG` 可在单次运行中覆盖配置过滤器。stderr
使用同一过滤器，并额外加入全局 `warn` fallback；更具体的 target 指令仍可让它输出
`debug`，所以 `warn` 不是 stderr 的硬上限。

打开 appender 前，SonicTerm 会轮转超过 `max_file_size_mb` 的当前日志；设为 `0`
可关闭这条限制。随后按年龄和数量清理旧日志，当前文件永不删除。崩溃工件和诊断记录
分别受数量、年龄与总字节数限制，并从最旧文件开始删除，直到所有启用的限制都满足。
年龄或总字节数设为 `0` 只会关闭对应限制。清理失败不会阻止程序启动，工件清理在后台
线程执行。

## 级别与诊断 target

| 级别 | 会记录的内容 |
| --- | --- |
| `error` | 仅错误 |
| `warn` | warning、error、`sonic_exit`、`sonic::gpu` 设备记录，以及用户可见的回收或耗尽提示 |
| `info` | SonicTerm 常规信息和聚合 `memory snapshot` |
| `debug` | 详细诊断、窗格/渲染器内存、`render_timing`、`tear_out_timing` 和 `frame_counters` |

`mcp` target 属于 agent 控制服务器。它的 warning 在包括默认 `warn` 在内的所有会话中都会记录：
监听器无法启动、拒绝其他用户的连接、连接数超限，以及控制服务器 owner 无法注册。`info` 级别另外记录
`control server started`、`control server stopped`、`control level changed`、带客户端自报名称的
`agent connected`、`agent disconnected`，以及每次调用一行的 `tool call`（含 `tool`、`pane`、`client`、`ok`、`in_bytes`、`out_bytes`
和 `elapsed_ms`）。`in_bytes` 与 `out_bytes` 是线上长度：发送的请求行与回复行的字节数，不含换行符，取自服务器
已持有的字节；内存统计中调用参数的数字是其序列化长度，两者不同。参数、窗格文本和正则表达式从不写入日志。

配置过滤器始终把 `wgpu`、`naga`、`sonicterm-vt` 和 `sonicterm-grid` 保持在 warning
级别。字体塑形热路径的海量输出位于 `trace`，任何配置级别都不会启用；只有专门排查该
路径时才使用精确的 `RUST_LOG` 指令。

在 `debug` 级别，`sonicterm_app::sync_output` target 记录窗格工作线程在 150 ms 时限释放的
每次同步更新（DEC 2026），带 `pane_id` 和 `epoch`：`synchronized output held past 150 ms; released`。

## 字体诊断

配置的字体无法匹配时，会在 `config` target 输出 `error`，注明字体族、字重、字宽和样式。
SonicTerm 会使用回退字体，因此窗口仍能运行并不能证明请求的字体已经加载。请检查
`sonicterm.toml` 中的 `[font].family` 以及该字体是否可被 SonicTerm 使用；诊断中的链接指向
带语言切换入口的英文配置页面，中文说明见[配置](Configuration-zh-CN)。`[font].fallback` 中列出但未安装的字体，
以及 `[font].features` 中不是 OpenType 特性的条目，也在同一 target 上输出错误。合成的粗体/斜体请求和
内置回退字体不会额外输出缺失字体错误。

使用配置提供的 `warn`、`info` 或 `debug` 过滤器时，`config` 错误会进入 stderr，但不进入
日志文件或崩溃历史。`RUST_LOG` 会替换配置的过滤器，而不是扩展它。以下采集设置保留默认告警
过滤规则，并让三种输出都包含字体配置错误：

```text
RUST_LOG=config=error,sonic_exit=warn,sonic=warn,sonicterm=warn,sonicterm_vt=warn,sonicterm_grid=warn,memory::reclaimed=warn,mcp=warn,wgpu=warn,naga=warn
```

若要保留已有的自定义过滤器，应在其完整值后追加 `config=error`。配置的 `error` 过滤器也会
放行这些错误。同一错误在每个进程中只报告一次，与解析该字体的窗口和字号数量无关。

缺失字形警告则报告未解析码点的数量及占位字形状态，不包含请求的文本。它建议安装覆盖相应字符的
字体或修改 `[font].family`，并链接到相同的 SonicTerm 配置页面。既有的按配置代次/小时限制警告
频率的机制独立于缺失字体错误。这两类消息均不能说明 GPU 软件回退的原因；适配器诊断见下文。

## 本地路径点击诊断

复现显式本地路径点击失败前，设置 `[logging] level = "debug"`，或对单次运行使用
`RUST_LOG=sonicterm_app::app::path_target=debug`。当已检测的显式路径没有当前有效的
文件系统授权目标时，`local path activation unverified` 事件会记录该次点击。
它使用不可变的点击快照，不重新读取文件系统或 parser。
已确认不存在的自动检测路径也会记录该事件，随后该点击仍是普通终端点击。

| 字段 | 含义 |
| --- | --- |
| `window_id`、`pane_id`、`pointed`、`view_top` | 被点击的窗口/窗格、绝对单元格与视口起点 |
| `screen_epoch`、`scrollback_evicted` | 屏幕与保留历史的身份 |
| `cwd`、`cwd_revision` | 该窗格的 OSC 7 authority/path 与版本，不是进程 CWD |
| `clicked_path` | 与点击关联的显式路径文本 |
| `candidates` | 有界候选集合，含类型来源、解析后的路径与单元格范围，按探测顺序排列 |
| `reason` | 当前探测失败键；没有匹配失败结果时为 `path-error-pending` |

pending 不是文件不存在的证据。事件包含可能敏感的路径，但不含整行终端内容或环境转储；
分享前应检查。路径以转义后的 debug 格式输出；即使候选枚举有上限，单条事件仍可能较大。
默认 `warn` 级别不输出它，悬停和未经验证的裸文件名点击也不输出。

没有该事件不能证明成功或失败：可能没有开启日志、没有检测到目标，或被拒绝的目标/原生打开
失败走了其它分支。原生打开失败保留独立的 `path open failed` 告警。调查相对路径失败时，
在同一窗格比较同一个文件的相对路径、绝对路径与本地文件 URI；保留对应点击身份，
不要用另一个 shell 的 CWD 推断该窗格目录。

## PTY 输入拒绝诊断

默认 `warn` 级别会报告被拒绝的输入，包括终端解析器回复。生产者直接指定 `source`：
`Keyboard`、`Paste`、`FileDrop`、`Ime`、`PointerButton`、`PointerMotion`、`Wheel`、
`FocusReport`、`TerminalReply`、`ScriptDraft`、`Agent` 或 `AgentRun`；`Ime` 也用于 `send_text`
按键绑定。不会从负载字节猜测来源。

| 字段 | 含义 |
| --- | --- |
| `pane_id` | 生产者提供的稳定窗格标识 |
| `window_id` | 事件循环处理拒绝时窗格所属的当前窗口；窗格关闭或事件循环不可用时为空 |
| `source`、`rejected_bytes`、`reason` | 输入类别、被拒绝的字节数及不含负载的原因 |
| `observation="concurrent"` | 队列与 writer 字段为独立并发观察值，不是拒绝瞬间的同一事务快照 |
| `queued_messages`、`queued_bytes`、`queue_capacity` | 等待的消息数、负载字节数和 64 槽上限；合计达到 64 MiB 时队列同样已满；不包含正在进行的原生写入 |
| `writer_phase` | `Idle`、`Writing`、`Flushing` 或 `Stopped`；表示执行边界，不是子进程健康结论 |
| `in_flight_bytes`、`in_flight_millis` | 当前消息大小及已观察写入或 flush 的持续时间；空闲或停止时无时间值 |
| `completed_messages` | `write_all` 与 `flush` 均成功的原生写入数 |

writer 停止后，仍在排队的消息不会再发送，因此 `queued_bytes` 归零，之后的拒绝也不会增加它。

当程序使用括号粘贴时，包含粘贴标记的粘贴在编码时就被拒绝，不会进入队列。它会显示
`EmbeddedPasteGuard` 通知，但不写日志，因此不会产生这个事件。

事件不携带被拒绝的负载。其 debug 表示、warning 和通知均不包含输入文本、命令、路径或剪贴板内容。
标签页转移后，通知跟随窗格的当前窗口；已关闭的窗格只记录 warning，不在无关窗口显示通知。
代理缺失或事件投递失败时，生产者直接记录同样的元数据，但不附带无法确认的当前窗口标识。

生产终端回复在解析器与副作用锁外进入独立 FIFO，使用 64 KiB 内存和私有临时文件溢出存储。
UI 队列饱和不会丢弃回复、产生拒绝 warning 或停止输出处理。存储或原生失败会锁存，并以
`terminal reply delivery failed` 报告一次，包含窗格标识与字节数；输出、重绘和退出观察继续。
因窗格 16 MiB 溢出预算已满而被拒绝的回复不算失败：它被丢弃并计数，每段积压的第一次丢弃在
`warn` 级别记录 `terminal replies dropped: the program is not reading its input`，包含
`pane_id`、`rejected_bytes`、`dropped` 与 `peak_live_bytes`；程序恢复读取后，后续回复照常交付。
原生 writer 与暂存读取错误独立记录。正常销毁会释放暂存文件，不产生拒绝通知。
存储与交付限制见 [终端 IO 与 VT](Terminal-IO-and-VT-zh-CN)。

通道有 64 个槽，因此健康 writer 尚未被调度时，一批突发的小消息也放得下；只有等待消息超过 64 条
或合计超过 64 MiB 时才会拒绝。受控测试使用生产环境的入队与 writer 循环，
证明突发排空仍保持顺序。另设阻塞写入和阻塞 flush 的夹具，证明排队字节为零时仍可能有一条
在途消息；队列再被填满后，下一条消息会被显式拒绝。这些夹具区分机制，不会倒推出
以前缺少归属信息的 warning 究竟由哪个生产者或原生条件引起。

每个窗格先把原生指针移动合并到一个固定 64 字节槽，再尝试入队。
队列满时保留最新位置，10 ms 后重试但不请求重绘；新位置替换旧位置。离散输入在总长度允许时
把之前待发移动合并为同一队列消息，保持字节顺序且不多占槽。达到单消息上限或被拒绝的离散
输入会取代待发移动，不会在其后重放。writer 断开时只报告一次并清空移动槽；鼠标跟踪/编码/屏幕
模式变化会丢弃待发移动。解析器忙时延迟仅移动的重试，直到可验证其模式；若有后续离散输入，
则取代尚未验证的移动，不延迟按键或重放过期字节；窗格销毁释放槽。
其他 UI 输入仍采用拒绝而非阻塞；worker 持有的终端回复使用溢出 FIFO。应比较同一窗格的连续
观察值和进度计数，而不是凭一条 `QueueFull` warning 下结论。

## PTY 尺寸调整失败诊断

默认 `warn` 级别会把原生层拒绝的 PTY 尺寸调整记为一条 `pty resize failed` 事件。

| 字段 | 含义 |
| --- | --- |
| `pane_id` | PTY 拒绝该次尺寸调整的窗格标识 |
| `cols`、`rows` | 请求的几何尺寸，而不是 pty 当前持有的尺寸 |
| `error` | 由 `Display` 渲染的失败信息。原生拒绝显示平台文本；某一维为零时显示 `refusing pty resize to <cols>x<rows>` |

事件不携带终端内容：只有窗格 id、请求的列数与行数以及错误。

每个窗格仅记录首次 resize 失败，直到成功重置告警闩锁，避免切换标签页或拖动窗口时按输入
频率写日志。尝试仍会执行：IO 边界只跳过无效尺寸和成功的重复请求。网格保留请求尺寸，
没有回滚、重试定时器或失败心跳。

## 历史内存诊断

窗格的历史所需内存第一次超过上限而丢弃回滚行时，target `sonicterm_vt` 以 `warn` 记录
`scrollback is cut to fit its memory budget; a higher [terminal] scrollback keeps no more rows`。
`kept_rows` 是当时的历史深度，`dropped_rows` 是丢弃的行数。同一窗格之后的丢弃不再记录，由状态栏的
`history` 段（[配置](Configuration-zh-CN)）显示。

## 启动诊断

启动事件记录在 target `sonicterm_app::launch` 上。任何级别都不会记录参数值、路径或标题。

| 事件 | 级别 | 字段 |
| --- | --- | --- |
| `pane launched` | `info` | `pane`、`kind`（`command`、`executable`、`url`、`script` 或 `shell`）、`cwd_source`（`--dir`、`process`、`home`、`parent` 或 `default`）、`hold`；命令还会记录 `scheme`（`ssh`、`x-man-page` 或 `none`）、`program`（仅文件名）和 `arg_count` |
| `pane command argument byte lengths` | `debug` | `pane`、`arg_bytes`（每个参数的字节长度） |
| `pane command did not start` | `warn` | `pane`、`program`（文件名）、`reason`（失败的规则，绝不是底层错误文本）；打开的可执行文件在 spawn 前被替换时，记录 `pane`、`kind` 和 `reason=identity_changed` |
| `launch arguments rejected` | `warn` | `position`（从 1 开始的参数序号）、`rule`（例如 `unknown-option` 或 `dir-not-a-directory`） |

默认 `warn` 级别下看不到 `info` 和 `debug` 行。用法错误会在进程以状态 `2` 退出之前写入日志。

macOS 的文件与链接打开在各自的 target 上记录拒绝事件，绝不记录路径、链接、用户、主机、
端口或页面：

| 事件 | Target | 级别 | 字段 |
| --- | --- | --- | --- |
| `document open not run` | `sonicterm_mac::open_document` | `warn` | `reason`（`unresolvable`、`bundle`、`directory`、`not_regular`、`unreadable`、`quarantined` 或 `not_executable`） |
| `terminal link rejected` | `sonicterm_mac::open_url` | `warn` | `scheme`（`ssh`、`x-man-page` 或 `unsupported`）、`field`（例如 `user`、`host` 或 `page`）、`reason`；或仅 `reason=no_link` |
| `terminal link client is missing` | `sonicterm_mac::open_url` | `warn` | `scheme`、`client`（`ssh` 或 `man`）、`reason=client_missing` |

## 默认处理程序诊断

默认处理程序命令在 target `sonicterm_app::default_handlers` 上记录日志，每个系统后端另有一个
target。项目名是类型标识符、scheme、MIME 类型或设置页面，绝不是路径或用户数据；被拒绝的 macOS
bundle 只记录事实，不记录路径。

| 事件 | Target | 级别 | 字段 |
| --- | --- | --- | --- |
| `default handlers command invoked` | `sonicterm_app::default_handlers` | `info` | `platform`（`macos`、`linux`、`windows` 或 `none`） |
| `default handlers refused before confirmation` | `sonicterm_app::default_handlers` | `info` | `platform` |
| `default handlers cancelled at confirmation` | `sonicterm_app::default_handlers` | `info` | `platform` |
| `default handlers apply started` | `sonicterm_app::default_handlers` | `info` | `platform`、`items` |
| `default handler item finished` | `sonicterm_app::default_handlers` | `debug` | `platform`、`item`、`outcome` |
| `default handler item failed` | `sonicterm_app::default_handlers` | `warn` | `platform`、`item`、`error`（错误 domain 和 code，或失败的步骤） |
| `late default handler result ignored` | `sonicterm_app::default_handlers` | `debug` | `request`、`index`、`outcome` |
| `default handlers finished` | `sonicterm_app::default_handlers` | `info` | `platform`、`changed`、`opened`、`denied`、`cancelled`、`failed`、`pending` |
| `default handlers deadline timer did not start` | `sonicterm_app::default_handlers` | `warn` | `error` |
| `default handlers refused for this bundle` | `sonicterm_mac::default_handlers` | `info` | `app_bundle`、`identifier_matches`、`read_only_volume`、`translocated`、`registered` |
| `xdg-mime default finished` | `sonicterm_linux::default_handlers` | `info` | `status`（`exit <code>`、`killed by a signal`、`timed out` 或 `could not start (<kind>)`） |
| `default apps settings requested` | `sonicterm_windows::default_handlers` | `info` | `outcome` |

## 渲染与性能诊断

叶子重复、缺失或活动窗格与缩放窗格不一致导致无法收集完整帧时，`frame_collection` 在每段
无效布局期间只警告一次，记录 `id`（窗口）和 `reason`。只有已安装的视图、可见图像快照和
活动窗格的叠加层形成完整投影后，才会在渲染前重置标记。仅布局有效不会重置标记。
关闭标签页时的 `NoLayout`、等待发布和图像存储正忙都不会发出此警告。

把 `level` 设为 `debug`，重启后复现问题。`render_timing` target 会记录网格遍历、
覆盖层组装、字形上传、surface 获取、提交和呈现等帧阶段，并标明主窗口或子窗口、
`mode=full` 或 `mode=partial` 和 `damaged_rows`。无操作帧会在完成帧计时输出前返回。
局部计划会缩小行组装范围，GPU 路径和 Windows GDI 都是如此。
没有单独的渲染计时开关。

`body shape attempt` 事件覆盖一次渲染尝试中塑形器的同步调用，包括度量请求和未呈现的尝试。
启用 `render_timing=debug` 时，`body_row_hits` 和 `body_row_misses` 统计实际行缓存查找。
`body_native_calls` 和 `body_native_ns` 只统计已构造的正文段请求内的 HarfBuzz 工作。
`cold_first`、`cold_repeats` 和 `cold_untracked` 按候选字体而非文本
对 `cold_opens` 分类。`cold_failures` 是其中失败的次数；`discovered_unloads` 只统计实际卸载的未使用发现字体。
每次尝试最多保留 256 个候选指纹，与正文段的上限分开计算。日志只输出统计值。身份和溢出规则见
[渲染与字体](Rendering-and-Fonts-zh-CN)。

每次运行完成的重绘都为其窗口写入一行：
`[render_timing] window=<label> total=<ms>ms <lap>=<ms>ms ... tail=<ms>ms`。
`<label>` 为 `main` 或 `child`，每个 `<lap>` 是一个帧阶段，最后一个是 `tail`，所有数值都是保留两位
小数的毫秒。在日志文件中，这一行是事件 `line` 字段的值，跟在 `line=` 之后。
`scripts/perf-compare.py` 只在 `--laps` 运行中解析这一行；这类运行以 `debug` 记录日志，因此会写出它。
格式化这一行在每一帧都有开销，因此 lap 运行自成一组，从不与计时运行合并统计；计时运行以 `info`
记录日志，不写 `render_timing` 行。

同一 DEBUG target 还会记录 `renderer initialization` 操作边界。
同步构造的 `renderer_init` span 携带 `window_id`、`role` 和 `shared`；
完成已准备的启动时，改为携带 `window_id`、`role` 和 `prepared=true`。
`startup_prepare` span 用 `window_id` 标识所属线程上的实例和表面创建；
`recovery_init` span 用请求窗口的 `window_id` 标识 `ContextRequest::run`，
包括启动请求。`renderer_finish` 操作覆盖协商完成后所属线程上的 renderer 组装。
操作记录保留开始时的 span 作为父级。
`phase="enter"` 位于调用之前；`phase="return"` 记录 `elapsed_ms` 和 `outcome`。
`ok` 和 `error` 描述返回的 `Result`；`returned` 只表示调用返回，不代表初始化或呈现成功。
表面配置另有 `phase="gate"` 记录，`accepted` 来自既有设备门禁的读取结果。

操作范围包括实例创建或复用、表面创建及能力查询、adapter/device 请求、表面配置、管线、
帧存储、图集存储及上传对象、字体栈和单元格度量。未配对的开始记录可能表示调用未完成、
异常展开或日志丢失，单独不能诊断原因。耗时包含调度和诊断开销，不只是原生执行时间。
关闭 DEBUG 时，计时辅助函数不读取时钟，也不保留 span。这些记录不添加终端内容、字体名称、
路径或环境变量值。

字体操作也使用 DEBUG 级别的 `render_timing`。开始和显式返回记录分别标识
`shape_impl` 与 `fallback_receive`、`rasterizer_new` 与 `rasterize_glyph`，以及未命中缓存的
字体解析与度量。`font_shape` span 携带 `loaded_font_id` 和重试 `iteration`；
`font_raster` span 只携带 `loaded_font_id` 和 `fallback_idx`，不包含字形索引或字符。
渲染器的 `font_style` span 标识 `bold`、`italic` 和 `row`。Windows 原生字体测试另加
`font_phase` 父级，携带 `window_id`、`scale` 和测试阶段；该父级仅属于这个测试夹具。

每个排队的回退请求捕获自己的 dispatcher 和父级，而不是在复用的工作线程上沿用首个请求的
上下文。其 `font_request` span 携带 `request_id`。只有返回记录的 `queue_wait` 从请求上下文
捕获计时到工作线程开始处理，包含适用时的请求准备和工作线程启动。查找记录区分
`fallback_locator`、`fallback_font_dirs`、`fallback_built_in` 和 `fallback_selection`。
`completion_called=true` 标记即将调用既有完成回调的位置；`false` 表示未选出字体句柄，
不会调用回调。`fallback_receive` 的 `error` 可能表示未找到回退字体后发送端断开，
单凭它不能认定渲染失败。

字体计时关闭时不读取诊断时钟、不分配请求 ID，也不保留 span 或 dispatcher。关闭计时的
请求只屏蔽这些计时记录，不影响工作线程的普通日志，并在返回或异常展开时恢复先前计时状态。
启用计时会增加时钟读取和输出，其中包括在既有 pending-fallback 锁内、回调前写入的记录，
所以可能改变调度。这些耗时不能区分原生执行、等待或调度延迟；一次未出现卡顿的运行不能解释
先前的卡顿。

启动日志会记录选中的 wgpu adapter、设备类型和软件 adapter 分类。在 RDP、虚拟机或
VDI 环境中，请查找 `software-render degrade engaged`，并对照[配置](Configuration-zh-CN)中的
`[appearance].software_render_mode`。`scripts/perf-compare.py` 读取每次场景运行的第一行
`wgpu adapter selected`，没有时读取第一行 `wgpu adapter reused`，取其中的 `backend`、`name`、
`driver`、`device_type` 与 `software_rendering`；对比会在 presenter 行中写出该 adapter，某次运行所用的
adapter 与该组第一次有效运行不同时，这一对运行无效。Windows GDI 不读取任何 adapter，因此只要求 `software_rendering` 一致。在 `level = "debug"` 下，每个 renderer 还会在启动以及
模式、opacity、主题或 presenter 状态变化时写入 `renderer LCD subpixel policy`。其中的
`requested`、`effective`、`windows_host`、`opaque_target`、`software_presenter` 和
`dual_source_supported` 字段能解释每次 LCD 到灰度的回退，不必依赖截图推断。

在 `info` 级别，`DPI transition synchronized` 会记录 `window_id`、`old_scale`、
`new_scale`、`native_scale`、`size_scale`，以及 `old_inner`、`suggested`、`minimum`、
`available`、`target`。`renderer_before`/`renderer_after` 是物理表面像素尺寸，
`cell_before`/`cell_after` 是光栅像素单位的单元格尺寸。macOS 的 `size_scale` 使用原生
backing scale，因为 `old_inner` 已按该比例报告；其他平台使用保存的旧比例。这些成对的
输入/输出可区分重复缩放与表面或单元格尺寸不一致，不会记录终端内容。

前台探测 worker 无法启动或停止时，应用在 `sonicterm_app::app` 上记录一条 `warn`，即
"foreground-process probes unavailable"，并带 `reason` 字段。此后标签页进程名和按标签页的权限
警告都解析为没有进程，不再采样，也不会重试。

## 帧与锁计数器

`frame_counters` target 是只在 debug 下记录的计数器，覆盖 `render_timing` 看不到的内容：被推迟或
遇到锁忙碌的重绘、呈现之外的帧结果、呈现间隔、解析器锁的等待与持有、flush 到重绘的延迟、分发停顿、
唤醒原因、前台 worker 探测、缓冲区上传、行缓存命中与塑形请求。它们不改变任何行为。

### 启用计数器

把 `[logging].level` 设为 `"debug"`，Debug 过滤器会放行 `frame_counters`；放行 `frame_counters=debug`
的 `RUST_LOG` 也可以。每个 App 只在启动时读取一次过滤器，并在整个生命周期内保持这一决定，因此更改
级别要重启后才生效。嵌入 App 的进程（例如测试 harness）可以不管过滤器如何强制开启某个 App 的计数器，
但只能在该 App 创建第一个窗口或窗格之前；之后 App 会拒绝。强制开启的计数器照常计数，其日志行只在过滤器
放行 `frame_counters` 时才会出现。

桌面调试日志保留总量和直方图，不保留解析器分段或帧守卫跨度的原始记录。直接构造 `App` 并开启计数器时，
还会保留原始记录。即使已经在统计总量，在创建首个窗口或窗格前强制开启计数器也会启用原始记录。
未启用原始记录时，`App::take_guard_correlation_v1` 返回 `GateOff`。缓冲区的生命周期见[内存](Memory-zh-CN)。

计数器关闭时，每条插桩路径只做一次检查就停止：不读时钟，不写原子量或线程局部变量，也不分配内存。
开启时，App 一次性分配其 VT 统计、dispatch 汇总、每个窗口与 app 行各一个行状态，以及一个已关闭窗口
记录；每个窗口分配其计数器，每个窗格分配一个 8 字节的待处理 flush 槽。除了每秒最多构建一行之外，
不会按帧或按批次分配内存。

### 行格式

```text
[frame_counters] window=<main|child-N|app> [final=1] span_ms=<ms> <field>=<value> ...
```

每个窗口写 `window=main` 或 `window=child-N`，其中 N 是该窗口在 App 中的注册顺序；App 写一行
`window=app`。每个来源每秒最多写一行。值是自该来源上一行以来的增量，`span_ms` 是距上一行的时间，
为零的计数与空直方图不输出。

窗口行跟随一次帧尝试、该窗口取走的一次 flush，或该窗口的任何其他窗口事件；既没有尝试帧、也没有
取走 flush 的 `RedrawRequested` 不输出窗口行。应用行跟随任何窗口事件或用户事件。维护性唤醒
（`new_events`、`about_to_wait`、到期唤醒和 30 秒的保留采样唤醒）会被计数，但从不输出行，也不会为
输出行设置定时器，因此只因维护而唤醒的 App 不写任何日志。

窗口关闭和退出时，有待输出计数的来源会写最后一行，标记为 `final=1`，此后该来源不再输出。关闭窗口的
总计，包括其渲染器的计数以及关闭它的那次事件的处理时间，会并入 App 范围的已关闭窗口汇总，因此 App
的总计不会减少。所有计数与总和都是累计值，从不重置；读者保留自己的上一次快照并计算增量。

### 窗口字段

| 字段 | 单位 | 含义 |
| --- | --- | --- |
| `attempts` | 次数 | 通过推迟规则、继续收集帧的重绘 |
| `presented` | 次数 | 呈现了帧的尝试 |
| `cached` | 次数 | 重新呈现缓存帧的尝试 |
| `settled` | 次数 | 未呈现即结束的尝试 |
| `retry` | 次数 | 渲染器要求重试的尝试 |
| `surface_retry` | 次数 | 遇到表面重试的尝试 |
| `stopped` | 次数 | 发现 GPU 设备已停止的尝试 |
| `failed` | 次数 | 失败的尝试 |
| `snapshot_collections` | 次数 | 布局有效时尝试收集整个窗口快照的次数，包括仍需等待的尝试；每次按窗口计一次，不按窗格计数 |
| `snapshot_pending` | 次数 | `snapshot_collections` 中失败的部分：至少一个可见窗格缺少兼容的已提交视图，包括图像修订需要更新文本的情况。既不增加解析器等待样本，也不计为锁争用 |
| `snapshot_image_misses` | 次数 | 快照收集已有兼容文本但可见图像存储忙碌的次数。每次窗口绘制只计一次，与 `snapshot_pending` 互斥；两者都不增加持锁收集的等待样本或失败计数。 |
| `contention_parser` | 次数 | 持锁收集帧时，探测了某个可见窗格的解析器锁但发现锁忙碌的次数 |
| `contention_images` | 次数 | 持锁收集帧时，已取得所有可见解析器锁但发现某个图像存储忙碌的次数 |
| `contention_budget_expired` | 次数 | 持锁收集帧时，尚未探测后续窗格就已到达共享解析器截止时间的次数。三个争用计数互不重叠，之和等于持锁收集失败的次数 |
| `miss_pane_0`、`miss_pane_1`、`miss_pane_2`、`miss_pane_3_plus` | 次数 | 按失败窗格的可见窗格顺序索引（布局顺序）统计的持锁收集失败次数；索引 3 及之后的窗格共用最后一个计数 |
| `defer_timeout` | 次数 | 因帧周期内有待处理的表面超时而推迟的重绘 |
| `defer_contention` | 次数 | 因锁争用重试下限而推迟的重绘 |
| `defer_sync` | 次数 | 因某个可见窗格的同步更新（DEC 2026）仍在进行而保持的重绘，包括准入时和复查冻结纪元时 |
| `defer_streaming` | 次数 | 因流式输出节奏而推迟的重绘 |
| `stream_clock_exempt` | 次数 | 硬件路径上针对新输入、未呈现而结算并保留流式时钟的尝试；它们等待的回显不从这些尝试开始计节奏 |
| `display_link_ticks` | 次数 | 窗口接受的显示链接 tick：tick 的代际是运行中链接的代际，且有待准入的 `Link`；过期 tick 不计入 |
| `display_link_admissions` | 次数 | 由 tick 准入的按显示链接计节奏的流式帧 |
| `display_link_fallbacks` | 次数 | 没有 tick 到来、由两个周期的回退上限准入的按显示链接计节奏的流式帧 |
| `contention_retry_armed` | 次数 | 设置的锁争用重试 |
| `dirt_ack_dropped` | 次数 | 持锁路径丢弃的回执；原生快照绘制不使用此待处理集合 |
| `native_request_redraw` | 次数 | 该窗口的原生重绘请求，覆盖每条请求路径；一次 dispatch 的请求在其结束时计入汇总，因此窗口行晚一次 dispatch 显示它们（`final=1` 行是完整的） |
| `user_request_redraw` | 次数 | 该窗口已服务的输出事件：VT 工作线程 flush 发出的 `PaneOutput`（每个窗格最多一个未处理）和测试框架或测试发出的 `RequestRedraw`，在可见输出过滤之前计数 |
| `redraw_requested` | 次数 | 该窗口的 `RedrawRequested` 事件 |
| `present_interval` | 毫秒直方图 | 相邻两次呈现之间的时间 |
| `handler` | 毫秒直方图 | 该窗口每次 `window_event` 分发 |
| `flush_to_redraw` | 毫秒直方图 | 最早的待处理 flush 到显示该窗格的窗口第一次重绘 |
| `parser_lock_wait` | 微秒直方图 | 获取可见窗格解析器锁所用的时间，到取得最后一把锁或失败为止。每次持锁收集无论成败都计一个样本；样本数仅用作持锁收集失败率的分母 |

两种原生窗口都采用快照收集。`snapshot_collections` 包括等待视图和图像存储忙碌，两种失败计数互斥。
较早的 base 缺少字段时显示为 `n/a`，不视为实测零值。原生绘制不增加持锁收集、等待、失败、保管、分派区间或 UI 跨度。
对应字段只描述持锁对比，不表示渲染器总调用次数。

四个 `defer_*` 计数记录胜出的规则。规则按上述顺序检查，前一条成立后不再求值后面的规则，因此每次
推迟的重绘只计一次（重试下限见[渲染模式](Rendering-Modes-zh-CN#锁争用重试)）。

三个 `display_link_*` 计数始终存在，在不运行链接的地方（Windows、Linux、macOS 14 之前、软件路径）
为 0。每次按显示链接计节奏的流式准入只计一次，计为 tick 准入或回退，因此 `attempts` 不小于二者之和。
两者都为 0 的阶段为**未覆盖**；只有准入非零为**链接节奏**；只有回退非零为**仅回退**（该次运行中显示
链接节奏不可用）；两者都非零为**混合**。`display_link_ticks` 减去 `display_link_admissions` 是未使用
的 tick：被超时或争用规则拒绝、使用前被替换，或被非流式准入消耗的 tick。这些计数显示每一帧由哪条
路径授权；它们不证明帧相对于垂直同步落在何处（[渲染模式](Rendering-Modes-zh-CN#按窗口归属的帧调度)）。

每次 `RedrawRequested` 时，`flush_to_redraw` 会取走该窗口所显示的每个窗格的待处理 flush：活动标签页的
窗格，或被放大的窗格。隐藏窗格的 flush 会一直等到其标签页显示出来。一组合并的 flush 只产生一次观测。

### 应用字段

| 字段 | 单位 | 含义 |
| --- | --- | --- |
| `wake_init`、`wake_poll`、`wake_wait_cancelled`、`wake_resume_time` | 次数 | 按原因统计的 `new_events` 唤醒：`Init`、`Poll`、`WaitCancelled`、`ResumeTimeReached` |
| `wake_user` | 次数 | `user_event` 分发 |
| `native_request_redraw_unregistered` | 次数 | 针对未登记计数器的窗口 id（例如已关闭的窗口）的原生重绘请求；全应用一个总数 |
| `about_to_wait` | 毫秒直方图 | 每次 `about_to_wait` 分发 |
| `user_event` | 毫秒直方图 | 每次 `user_event` 分发 |
| `new_events` | 毫秒直方图 | 每次 `new_events` 分发 |
| `pane_create` | 毫秒直方图（perf 结果中为 `pane_create_ms`） | 启动后在事件循环上创建的每个新标签页或分屏窗格，从其 PTY 与进程到其 VT 工作线程 |
| `ui_parser_locks` | 次数 | 事件循环线程对窗格解析器加锁的次数 |
| `ui_guard_custody_ns` | 次数（ns） | 一帧持有任一解析器守卫的累计时间，从获取第一个守卫到释放最后一个，覆盖所有取得过守卫的收集，包括提前失败的 |
| `ui_guard_custodies` | 次数 | 至少取得一个解析器守卫的收集次数 |
| `frame_dispatch_ns` | 次数（ns） | 从一帧的第一个解析器守卫到渲染器调用返回的累计时间，覆盖到达渲染器的帧 |
| `frame_dispatches` | 次数 | 到达渲染器的持锁帧 |
| `frame_dispatch_failed_ns` | 次数（ns） | 从第一个解析器守卫到释放的累计时间，覆盖取得守卫但未到达渲染器的收集（争用、同步输出保持、协调失败、无渲染器），自成一个总体 |
| `frame_dispatches_failed` | 次数 | 这些失败的收集次数 |
| `ui_parser_wait` | 微秒直方图 | 每次这类加锁的等待 |
| `search_edit_parser_wait`、`search_edit_parser_hold` | 微秒直方图 | 分别是搜索处理器从尝试锁定活动窗格的解析器到取得锁，以及从取得锁到释放锁的时间 |
| `search_edit_dispatch` | 微秒直方图 | 取得该锁的按键或文本提交处理从入口到请求重绘的耗时；包含等待和持锁，不包含呈现 |
| `search_edit_prepare`、`search_edit_apply`、`search_redraw_prepare` | 微秒直方图 | 依次为输入前准备旧查询、应用输入并重新定位焦点、准备显示的查询。最后一个直方图包含生产者的工作；原生重绘直接采用结果，不重新扫描 |
| `search_edit_prepare_refreshes`、`search_redraw_prepare_refreshes` | 次数 | 因修订或标识变化而刷新的准备次数；命中缓存不算刷新，而刷新也可能不扫描任何行 |
| `search_edit_prepare_full_scans`、`search_edit_prepare_rows_scanned`；`search_edit_apply_full_scans`、`search_edit_apply_rows_scanned`；`search_redraw_prepare_full_scans`、`search_redraw_prepare_rows_scanned` | 次数 | 各阶段实际遍历行的全历史扫描次数和扫描总行数；行数包含增量刷新 |
| `search_edit_prepare_stamp_checks`、`search_redraw_prepare_stamp_checks` | 次数 | 编辑或重绘前增量准备时检查的行戳数，包括匹配器未扫描的行 |
| `search_edit_prepare_rebased_matches`、`search_redraw_prepare_rebased_matches` | 次数 | 历史行淘汰后为调整行号而遍历的匹配项数，包括随历史行一起删除的匹配项 |
| `search_query_edits` | 次数 | 应用输入时更换匹配器（查询文本、大小写或正则模式）的次数；变为空查询或无效正则也计入，只移动光标不计入 |
| `search_edits_after_refresh` | 次数 | 同一次分发内先刷新旧查询再改变匹配器的编辑次数；从 `search_query_edits` 中减去此数得到仅编辑的次数，从 `search_edit_prepare_refreshes` 中减去此数得到仅刷新的次数 |
| `search_edit_to_present` | 毫秒直方图 | 从编辑处理入口到首次呈现该窗格当前搜索结果与输入框后渲染器返回的时间；不代表请求重绘、重放缓存帧或显示器扫描输出的时刻 |
| `fg_probe_calls`、`fg_probe_panes` | 次数 | 已退役的事件循环探测；始终为 0，保留下来，使与旧 base 的对比显示这部分工作降到 0 |
| `fg_probe` | 微秒直方图 | 已退役的事件循环探测耗时；始终为空，为同一对比保留 |
| `fg_worker_probes` | 次数 | 前台探测 worker 的批次 |
| `fg_worker_panes` | 次数 | 这些批次覆盖的窗格 |
| `fg_results_stale` | 次数 | 事件循环丢弃的 worker 结果：窗格已关闭、进程身份已变化或子进程已退出 |
| `hover_lookups` | 次数 | 到达某个窗格单元格的 URL 与路径悬停查找，来自一帧或指针、修饰键事件；点击自己的查找不计入 |
| `hover_detections` | 次数 | 其中运行了文本检测的查找 |
| `hover_cache_hits` | 次数 | 其中由窗口检测缓存直接给出、未运行检测的查找 |
| `hover_rows_read` | 次数 | 检测读取的行数，同一行重复读取每次都计入 |
| `path_probes_submitted` | 次数 | 悬停提交给探测 worker 的可打开性探测 |
| `quick_select_rows_scanned` | 次数 | quick select 为查找 URL、路径和哈希扫描的行数 |
| `fg_worker_probe` | 微秒直方图 | 每个批次的耗时 |

这些数据来自 `sonicterm-fg-probe` worker 线程；事件循环线程从不探测。每个批次为其所有窗格做一次
进程表快照。在 macOS 上，它在快照前后各读取一次每个窗格的启动令牌，令牌变化的窗格会被丢弃。计数器关闭时，worker 每个
被探测的窗格只读一次时钟，不记录任何内容。Linux 与其它平台不捕获进程身份，不启动 worker，报告为零。

搜索阶段也记录没有扫描工作的检查。后台匹配轮次计入 `search_redraw_prepare`，不计入编辑持锁时间。
只有视口匹配项的结果不能完成 `search_edit_to_present`。网格未变时，扩展字面量查询可以只重扫上次匹配的行。
大小写设置必须相同，规范化后的新查询必须完整保留原查询作为前缀。每个候选行只计一次，即使有多处匹配。
没有候选行时扫描行数为零；所有行都是候选行时计为一次全量扫描。编辑正则表达式不使用此优化。
输出修订可能只需在发布时或完成小文档编辑前重新扫描变化的行。增量刷新会检查所有可见行的行戳。
如果历史行戳的上限不超过上次扫描时的内容序号，就不检查也不计入任何历史行戳。
否则会检查并计入所有保留的历史行戳，即使淘汰历史行后上限仍然偏高。

标签页中最新一次尚未呈现的编辑会取代先前的编辑；
关闭或重新打开搜索不会产生呈现样本。绕过解析器的纯选择命令不在这些加锁点直方图的范围内。
这些是应用侧计数和分桶边界（不是精确的 p95 或最大值），与 VT 工作线程的锁直方图区分。
仅启用帧计数器时才采集，不记录查询文本、终端内容或路径。

### VT 字段

VT 字段输出在 `window=app` 行上。它们是 App 范围的单一汇总，每个窗格的 VT 工作线程都向其中记录，
不按窗格拆分。已关闭的窗格，或在窗格关闭后才结束的工作线程，仍会计入其中。

| 字段 | 单位 | 含义 |
| --- | --- | --- |
| `parser_lock_wait` | 微秒直方图 | VT 工作线程等待窗格解析器锁的时间 |
| `parser_lock_wait_ns` | 次数（ns） | 同样的等待以纳秒累计，覆盖每个分段 |
| `parser_sections` | 次数 | 记录的解析分段数，即 `parser_lock_wait_ns` 所累计的次数 |
| `parser_lock_hold` | 微秒直方图 | 从工作线程取得锁后的读数到处理剪贴板前的标量采样，不包括直到解锁的整个时段 |
| `parse` | 微秒直方图 | 在锁内解析的时间 |
| `parse_bytes` | 字节 | 解析的字节数 |
| `batches` | 次数 | 非空输出批次；多次加锁的批次只计一次，每次加锁都记入直方图 |
| `ready_turns` | 次数 | 选中输出的轮次，包括只取一块的轮次；用 `batches` 除以该值可得每轮平均读取块数 |
| `output_queue_peak` | 块 | 各窗格接收后采样的队列剩余深度最大值；日志行显示增量，性能阶段报告本次运行截至阶段结束的峰值 |
| `output_notifications` | 次数 | 事件循环接收的窗格输出事件数；除以经过的秒数可得通知速率 |
| `flushes` | 次数 | 工作线程在输出后的 flush，无论有无目标、发出还是被抑制 |
| `flushes_untargeted` | 次数 | 窗格没有重绘目标时的 flush；不保存时间戳 |
| `flushes_coalesced` | 次数 | 发现更早的 flush 仍待处理的 flush；更早的那次保留其时间 |
| `flushes_suppressed` | 次数 | 有目标、但因窗格的输出事件仍未处理而未发送事件的 flush；事件循环拒收的发送不计入 |
| `sync_timeouts` | 次数 | 工作线程在 150 ms 时限而非重置时释放的同步更新（DEC 2026） |
| `media_decode` | µs 直方图（`dus`；性能结果中为 `media_decode_dus`） | 工作线程上的内联图像解码尝试，桶为 1、2、4、7.999、16、32、64 和 128 ms，因此低于 8 ms 的解码不会与达到或超过 8 ms 的解码落入同一个桶 |
| `media_decode_attempts` | 次数 | 解码尝试：Sixel、iTerm2 与 kitty 的传输和查询、格式错误的负载，以及存储拒绝的解码；kitty 放置和删除不解码 |
| `media_decode_under_8ms` | 次数 | 耗时低于 8 ms 的尝试。当它小于 `ceil(0.95 × media_decode_attempts)` 时，解码 p95 恰好至少为 8 ms |
| `media_decoded`、`media_decode_failed`、`media_refused_after_decode` | 次数 | 每次尝试的结果：被保留（或查询回答 `OK`）、无法解码，或解码后被存储拒绝 |
| `resize_hold` | 微秒直方图（perf 结果中为 `resize_hold_us`） | 事件循环为调整窗格网格尺寸而持有其解析器锁的时间，每次调整每个窗格一个样本 |
| `kitty_store_hold` | 微秒直方图（perf 结果中为 `kitty_store_hold_us`） | 工作线程为应用一条 kitty 命令并裁剪而持有窗格图片存储的时间，每次 kitty transmit、place 或按 ID、编号的 delete 一个样本 |

`flushes`、`flushes_untargeted`、`flushes_coalesced` 与 `flush_to_redraw` 的计数之间没有恒等关系。
关闭的窗格会丢弃其待处理时间戳，而且各计数器并非作为一次快照读取，因此要分别解读。
只有在每个工作线程都结束后读取的静止总数才满足 `flushes_suppressed ≤ flushes − flushes_untargeted`；
实时快照或阶段差值可能违反它，也没有任何检查强制它。

### 渲染器字段

渲染器字段输出在所属窗口的行上。每个计数属于收集它的渲染器。

Apple 芯片的 Mac 把一帧的顶点整体写入映射缓冲区（见[渲染模式](Rendering-Modes-zh-CN#顶点与图集上传)）。此时
`vertex_bytes` 是该帧的全部顶点，只写入一次，并计为一次 `upload_slot_uses`。图集字段统计绘制的图块。

| 字段 | 单位 | 含义 |
| --- | --- | --- |
| `vertex_bytes` | 字节 | 写入顶点缓冲区的字节数 |
| `glyph_vertex_bytes` | 字节 | `vertex_bytes` 中两个文字层的字形顶点字节数，并非额外写入 |
| `uniform_bytes`、`buffer_write_calls` | 字节、次数 | 投影字节数及顶点、索引、uniform 的队列写入总次数，不是提交次数 |
| `glyph_upload_bytes`、`glyph_upload_calls` | 字节、次数 | 合并后字形图集的紧密载荷和纹理写入次数，即使随后获取表面失败也计入 |
| `image_upload_bytes`、`image_upload_calls` | 字节、次数 | 图像图集对应的载荷和纹理写入次数 |
| `upload_slot_uses`、`upload_slot_fallbacks` | 次数 | 使用预留切片或普通队列有序路径的非空顶点写入次数 |
| `index_bytes` | 字节 | 写入索引缓冲区的字节数：首帧以及缓冲区增长后的首帧写入整个索引模式，其余帧为 0 |
| `damage_permille_sum` | 千分比 | 每帧损伤区域占表面比例之和；除以 `damaged_frames` 得到平均值 |
| `damaged_frames` | 次数 | 记录了损伤区域的帧 |
| `damage_waste_permille_sum` | 千分比 | 每帧合并矩形占表面的比例减去其各部分实际覆盖的比例之和；除以 `damaged_frames` 得到平均浪费 |
| `software_frames` | 次数 | 软件呈现器绘制的帧，即启用软件渲染降级的 Windows |
| `software_clipped_frames`、`software_full_frames` | 次数 | CPU 只合成缓冲区的一部分或合成整个缓冲区的次数，包含传输失败前的工作，均不含缓存重显 |
| `software_clear_pixels`、`software_compose_pixels` | 像素 | 分别为清除和重新合成的目标面积，每个阶段只计一次，不重复计算重叠图元；组装工作仍看 `row_cells_hashed` 和 `assembly` |
| `software_blit_bytes`、`software_reblits` | 字节、次数 | 发送到窗口的整行 BGRA 字节数（新帧只发送写入过的行，缓存帧发送全部），以及仅缓存重显的传输次数；不代表系统合成器的实际复制量 |
| `gpu_frames` | 次数 | 通过 wgpu 绘制的帧，包括 macOS 与 Linux 上降级时的帧 |
| `row_cache_hits` | 次数 | 命中的行字形缓存查询 |
| `row_cache_misses` | 次数 | 未命中的行字形缓存查询 |
| `shape_requests` | 次数 | 渲染器发出的 `FontStack` 塑形与测量请求 |
| `full_frames` | 次数 | 渲染计划为 `Full` 的帧；计划为 `Noop` 的帧不计入 |
| `partial_frames` | 次数 | 渲染计划为 `Partial`（只组装与损伤区域相交的行）且已呈现的帧；呈现后才计数，应除以已呈现帧数，而非 `full_frames` |
| `partial_fallbacks` | 次数 | 因最终损伤区域触及未组装的行，在同一帧内重新按 `Full` 组装的 `Partial` 计划 |
| `row_cells_hashed` | 次数 | 写入行字形缓存键的单元格数，每个已组装的终端行一行 |
| `row_cache_invalidate_visits` | 次数 | 为计数器契约兼容而保留，恒为 0：按内容建键的行字形缓存不因脏行删除任何行 |
| `row_cache_invalidate_us` | 微秒 | 为计数器契约兼容而保留，恒为 0 |
| `recolor_glyphs_visited` | 次数 | 在帧的主字形列表上为光标、复制模式光标或搜索匹配下的字形重新着色时检查的字形：墨迹与目标相交的行，加上终端行之外的全部字形（如标签标题）；叠加层文字不计入 |
| `font_fallback_applies` | 次数 | 字体准备应用了更新的回退通知或代次的帧，每次清除一次已塑形的行、图集中缺失字形的条目与标签标题宽度纪元；它只是已解析的回退字体到达屏幕的佐证，像素由测试证明 |
| `glyph_atlas_growths` | 次数 | 字形图集翻倍次数，在每次帧末检查以及渲染器结算统计时计入；让图集增长的帧开始一个增长片段 |
| `atlas_growth_abandoned` | 次数 | 没有帧呈现的增长片段：在设备停止时、重新绑定替换设备之前，以及 App 为退役或退出的窗口结算统计时结算；就地重置不放弃任何片段 |
| `shape_ns` | 纳秒 | 所有塑形与测量请求内的时间，包括字体合并；在计时的光栅化调用内发出的请求计为光栅化 |
| `raster_ns` | 纳秒 | 所有字形图集光栅化调用内的时间，包括字形零的解析、光栅化器创建与图块转换；其中的塑形不重复计入 |
| `raster_calls` | 次数 | 字形图集光栅化调用，终端文字与界面文字都计入；图集命中不调用 |
| `raster_tiles` | 次数 | 返回有像素图块的光栅化调用；无图块与空图块算调用，不算图块 |
| `font_generation_applies` | 次数 | 应用了已应用回退通知的更新代次的字体准备；与 `font_fallback_applies` 不同，它不含首次准备与替换字体栈 |
| `font_prepare_ns`、`font_generation_prepare_ns` | 纳秒 | 帧字体准备内的时间（含失效），分别为全部准备与应用了更新代次的准备；不在任何渲染尝试之内 |
| `tab_title_reuses` | 次数 | 从标题缓存绘制、未塑形的标签标题，每次组装中每个标题计一次，无论是否呈现 |
| `tab_title_prepares` | 次数 | 标题缓存未命中而重新适配并塑形的标签标题，每次组装中每个标题计一次；其塑形请求同时计入 `shape_requests` |
| `chrome_run_reuses` | 次数 | 由界面文本段缓存提供、未塑形的查找（搜索浮层图标与标签的测量和绘制），组装中每次查找计一次 |
| `chrome_run_prepares` | 次数 | 进行了塑形的界面文本段查找，组装中每次查找计一次；其塑形请求同时计入 `shape_requests` |
| `render_attempts`、`render_attempts_presented` | 次数 | 释放式渲染调用，及其中完成呈现的调用 |
| `render_attempt_ns`、`render_attempt_shape_ns`、`render_attempt_raster_ns` | 纳秒 | 这些调用内的时间，及其中的塑形与光栅化时间 |
| `render_attempt_shape_requests`、`render_attempt_raster_calls`、`render_attempt_raster_tiles` | 次数 | 这些调用内的塑形请求、光栅化调用与图块 |
| `apply_attempts`、`apply_attempts_presented`、`apply_attempt_*` | 同 `render_*` | 携带回退代次应用的渲染尝试的相同字段 |
| `assembly` | 微秒直方图 | 渲染器中的 CPU 帧组装：从帧键检查到叠加层组装结束，在图集重试检查、上传、获取表面、提交与呈现之前；每个组装完成的帧记录一个样本，包括之后重试或呈现失败的帧；`Noop` 帧与被跳过的帧不记录。它不是应用的 `render` 计时段 |
| `atlas_growth_to_present` | 毫秒直方图 | 从第一个让字形图集增长的帧开始，到下一次成功呈现；每个已呈现的增长片段一个样本 |

在 Windows 上，GDI 呈现器绘制的帧计入 `software_frames`；托管的 Windows CI runner 没有 GPU，因此其运行
报告 `software_frames` 而没有 `gpu_frames`。通过 wgpu 呈现的帧（包括其软件适配器）计入 `gpu_frames`。

`shape_requests` 统计渲染器经 `frame_stats::shape_request` 对 `FontStack::shape_text_for_frame` 或
`measure_text_width_for_frame` 的每次调用，失败的调用也计入；因文本为空而跳过的调用不算请求。它统计的是
请求，而不是 HarfBuzz 尝试或回退重试。从缓存提供的标题或界面文本段不发出请求。

每次回退代次应用恰好由一个渲染尝试携带：应用了更新代次的准备记下它，下一次释放式渲染调用取走它，
无论其间有多少次准备或字体令牌副本。重试是之后的调用，不携带它。同一渲染器在尝试期间打开的辅助作用域（如通知
文字布局）并入该尝试；其他渲染器的工作不并入。每个 `_ns` 字段都是累加的纳秒；perf-compare 精确地相减与汇总，
并以微秒显示。它为每个阶段增加全部尝试与应用尝试的汇总拆分：先对具备全部字段的运行求匹配总和，再分为塑形、
光栅化与其余部分的占比，并给出每次尝试的平均值。

### 直方图

每个时长都是带精确总和的累计分桶直方图。

| 单位 | 各桶上界 |
| --- | --- |
| 毫秒 | 4、7、9、12、17、25、34、50、100，以及大于 100 |
| 微秒 | 10、50、100、500、1000、5000，以及大于 5000 |

等于某个上界的值落在该上界的桶内。在一行中，直方图按顺序输出各桶计数、总和、p95 与最大值：

```text
<name>_ms=[<count>,...] <name>_sum_us=<µs> <name>_p95_le_ms=<bound> <name>_max_le_ms=<bound>
```

微秒直方图用 `_us` 代替 `_ms`。总和是精确的：它是记录下来的微秒值之和，精度取决于时钟分辨率，并包含
插桩本身的开销，因此总和除以各桶总数即为平均值。p95 与最大值从不是精确值：`_le_<unit>=N` 表示不超过
上界 N，`_gt_<unit>=N` 表示落在高于最大上界 N 的溢出桶中。

### 测量边界

VT 工作线程为每个解析分段的标量计数器读取四次时钟：`lock()` 之前、`lock()` 返回时、解析之后以及发布输入和同步状态之后。
等待是第一段间隔，解析是第二段，持有时间从第二次读数到第四次读数。第四次读数早于剪贴板处理和公平解锁。
其中三次在锁内读取，释放后才更新计数器。

选择启用诊断的 S13 计数器运行还会在 `unlock_fair` 紧前和紧后各读一次时钟。前三次提取中，缓冲区分离后，
`sonic::perf_release` 以 WARN 级别写出 `release_bounds` JSON。工作线程行统计已检查的 V1 记录，并在时长上界达到
2 毫秒时列出分段编号和两个时间边界。原生 UI 行没有失败记录。持锁对比中的 UI 行列出失败的收集编号、窗格编号、探测开始时间、截止时间、观测结束时间和
类型（0 跳过，1 探测后过期，2 等待超时，3 取得锁过晚）。等待超时需额外读取一次时钟。两类行都包含丢弃数。
每个工作线程保留最早的 128 个候选分段，不覆盖已有记录。时钟不可读时只计入丢弃数，不计入检查数；
超出容量的候选分段同时计入两者。读取方据此区分末尾丢失与位置不明的缺口。
绑定行标识写出的附属文件。上界可能包含工作线程未被调度的时间。只有解锁前的读数才能证明工作线程在截止时间仍持有解析器锁。跳过探测时没有等待区间。详见[开发与发布](Development-and-Release-zh-CN)。

事件循环线程对窗格解析器的每次加锁都经过同一个 `lock_parser` 辅助函数。在计数器开启的 App 的分发
过程中，它在 `lock()` 前后各读一次时钟，然后在持锁状态下向线程局部计数器加一次桶计数和一次总和，
App 在分发结束时取走它们。其他情况下它就是 `lock()`。

```mermaid
flowchart TD
    batch["VT 工作线程完成一个输出批次"] --> target{"窗格有重绘目标？"}
    target -- 否 --> untargeted["计入 flushes_untargeted，不保存时间"]
    target -- 是 --> pending{"仍有待处理的 flush？"}
    pending -- 是 --> coalesced["保留更早的时间，计入 flushes_coalesced"]
    pending -- 否 --> store["把 flush 时间存入窗格的槽位"]
    coalesced --> watch["已布防的回显监视记录发布"]
    store --> watch
    watch --> token{"有未处理的输出事件？"}
    token -- 是 --> suppressed["不发送，计入 flushes_suppressed"]
    token -- 否 --> send["发出 PaneOutput"]
    send -- 被拒绝 --> refused["清除令牌"]
    suppressed --> decision["已布防的回显监视记录决定"]
    send -- 已发送 --> decision
    refused --> decision
    send -- 已发送 --> redraw["显示该窗格的窗口的第一次 RedrawRequested"]
    redraw --> take["取走该时间，把其时长记入 flush_to_redraw"]
```

工作线程先保存 flush 时间再发出输出事件，因此事件循环不会在时间发布之前被唤醒。在某次重绘取走槽位时
发布的 flush，要么被这次重绘取走，要么留给下一次，既不会丢失，也不会被计两次。

读数是观察性的。各字段是依次读取的，而不是作为一次原子快照；一个计数归属于在其发布之后读取它的那一行
或快照，两次字段读取之间可能有多个批次发布。

#### S2 回显监视

计数器开启时，每个窗格还有一个回显监视。性能测试工具为 S2/default 与 S2/flood 的样本布防，而且只在以
`perf-echo-trace` 构建时布防。每次布防发出一个非零令牌，同一个 App
从不复用；测试工具在某帧被记功时取走记录一次，样本的其他每种关闭方式都会取走并丢弃它。写入方只在令牌
仍是已布防的令牌、记录尚未被取走、且时刻不早于布防时刻时才修改记录，因此在取走或重新布防期间暂停的写入
方不会改变任何内容。锁顺序是先解析器、后监视槽位；布防与取走只获取槽位锁。

工作线程在解析器锁内于解析之前（`locked_at` 读数之后）和解析之后（`parsed_at` 读数之后、键盘快照写入之前）
各读一次目标单元格。目标单元格从无到有、且两次读取时行身份（`scrollback_evicted`、`screen_epoch`、
`size_generation`）都未改变的那个段就是出现段：它记录其批次发布的代号、解析时刻，以及同步更新是否处于设置
状态。任何身份变化、出现之前回显已存在、出现之后回显再次消失，都会作为粘性事实被记录。

拆分的边界是发布：在 `publish_flush` 返回之后、令牌决定之前，已布防、已有出现段且尚无发布的监视会在其槽位锁
内读时钟。随后的决定（`sent`、`suppressed` 或 `refused`）在其后记录。监视从不改变决定或发送。

| 部分 | 起点 | 终点 |
| --- | --- | --- |
| `input_to_parse_ms` | 注入 | 出现段的解析时刻 |
| `parse_to_publication_ms` | 该解析时刻 | 发布 |
| `publication_to_present_ms` | 发布 | 被记功的分发结束 |
| `delivery_lag_us` | 发布 | 工作线程记录其决定，`sent` 时包含发送调用 |

三个部分之和恰好等于样本的延迟。`delivery_lag_us` 不是事件循环的投递延迟。`suppressed` 的发布同样会被
拆分：它的 `publication_to_present_ms` 包含先前事件剩余的排队等待，这是真实的延迟。`refused` 的发布记为
`send-refused`。

| 工作 | 锁等待 | `parse_us` | 持有 |
| --- | --- | --- | --- |
| 未布防时的 `Acquire` 读取与前读 | 否 | 是 | 是 |
| 后读与任何记录事实的槽位锁 | 否 | 否 | 是 |

未布防时，每个段和每次 flush 各只需一次读取。布防时，取目标时锁一次槽位，每个新事实最多一次，每次符合条件
的发布一次，其决定再一次。flush 路径在未布防或没有符合条件的发布时读时钟 0 次，符合条件的无目标 flush 读
1 次，符合条件的有目标 flush 读 2 次。

同步输出：工作线程持住更新，在重置时或在已发布的截止时刻发布，因此它的持有计入 `parse_to_publication_ms`，
而不计入从发布开始的 `flush_to_redraw`。对同一个 epoch，窗口不能持有超过该截止时刻，因此
`publication_to_present_ms` 只会包含来自另一个可见窗格或之后 epoch 的持有，每段最长 150 ms。`sync_open`
是出现段之后解析器的设置位，不能证明发生过持有。

#### S2 回显时间线

已布防的回显监视还可以拥有其窗口的回显时间线，即从布防到被记功帧的、逐样本的事件循环记录。窗口中第一个
布防的窗格在其所有者存续期间拥有它；同一窗口中其他窗格的布防不记录时间线，同一窗格重新布防则替换它。所有者
成功取走、窗格离开窗口或被退役、以及窗口关闭，都会结束所有者。

所有者的记录最多保留 64 个事件，每个以自布防起的纳秒计时；第 65 个设置 `overflow` 并被丢弃。它记录：

- 出现段各数据块中最新的 PTY 读取时间戳；
- 每次显式评估被监视窗格的输出检查，但不含与上一次重复的检查；只有在出现已知且某个保留的检查已到达它之后，记录才停止；
- 每个被接受的 display-link tick，以窗口的已接受 tick 计数（布防时不重置）及其 link 代号标识；
- 被监视窗口的每个重绘准入决定，以及每次因自身消耗以外的原因清除所持许可；
- 每次被监视的 `RedrawRequested` 分发的进入与返回，以及其渲染器调用的进入与退出。

一个 256 项的环形缓冲保存所有者窗口中每个已完成的输出服务，包括被监视窗格的；第 257 项淘汰最旧的一项并记录其 `loop_seq`。对比的洪流计数不含被监视窗格。

`take_echo_timeline_v1` 恰好移交一次记录。所有者对回显监视的取走会连同窗口环形缓冲的副本一起冻结记录，移交
再把它移出 App。各答复按其判定顺序为：计数器关闭时 `GateOff`；未知窗格 `NoPane`；其他令牌 `Mismatch`；再次移交
`AlreadyTaken`；未拥有时间线的布防 `NotRecorded`，先于对取走的任何检查；尚未取走的监视 `NotTaken`；以及因时间线在
取走前已结束而未冻结记录的取走 `NotRecorded`。在
应用创建的 PTY 在原生读取返回时、数据块入队前记录时间戳，以判断与前台写入的先后顺序。
只有开启的监视器才会将该时间戳记入时间线。关闭计数器不会关闭读取线程的时钟。

测试工具把每个被记功的样本绑定到唯一一个其进入与返回都位于被记功转发之内的被监视分发，校验原始记录，并把
样本的 `echo_timeline` 与运行的 `echo_timeline_coverage` 写入 `result.json`；不写日志（字段说明见
[性能对比](Development-and-Release-zh-CN#性能对比)）。

#### S10 归属监视

门控开启时，性能 harness 可以为每个窗格布置一个 S10 归属监视，传入该次运行的哨兵行、提示符以及阶段的更新数；布置返回
非零的布置编号，重新布置会替换该窗格的监视。门控关闭，或者窗格未知、标记为空或过长（超过 128 字节）、阶段没有更新时，
不会布置任何监视。

每次通过同步输出复查的主窗口尝试，都会读取每个被监视窗格的已安装发布：其 `resets`、`epoch`
与 `set`，从光标所在行到其上方 8 行内是否显示哨兵与提示符，以及该帧被准入的原因。只有成功呈现的尝试才写出它们，
每个被监视窗格一行 WARN，目标为 `sonic::perf_present`，默认的 `sonic=warn` 过滤器会放行：

```text
perf_present kind="present" arming=<id> seq=<n> window="main" pane=<id> resets=<n> epoch=<n> set=<bool> sentinel=<bool> prompt=<bool> admission="<admission>"
```

`seq` 是该帧之后主渲染器的已呈现计数。`admission` 为 `closed`、`forced-first`、`forced-visibility`、`forced-device`、
`forced-resize`、`forced-surface`、`timeout` 或 `credit`。失败或重试的尝试不写任何内容。一个监视最多写 4 × updates + 64
行 present，随后写一行带 `emitted=<n>` 的 `kind="overflow"`，之后不再写。解除布置不排空任何内容。

### 计数器不测量的内容

计数器本身不会在 flush 处拆分按键延迟；上面的 S2 回显监视会拆分，针对 S2/default 与 S2/flood。
`flush_to_redraw` 测量的是到第一次重绘的投递与调度延迟，不计入呈现的帧。最大值与 p95 是桶上界，总和包含插桩本身的开销，塑形计数是请求而不是 HarfBuzz 的工作量。

## GPU 设备错误诊断

每个 wgpu 设备只保留一份错误状态，由同一 GPU 上下文创建的所有窗口共享。`sonic::gpu` target
在每次状态变化时写一条记录，另为第一次隔离故障写一条；默认过滤器中的 `sonic=warn` 会放行这些
记录。重复错误只更新计数，不写新记录。

| 消息 | 级别 | 写入时机 |
| --- | --- | --- |
| `GPU device stopped accepting work` | `error` | Validation、OutOfMemory 或 Internal 错误使设备从 `Usable` 变为 `Unusable` |
| `GPU device lost` | `error` | 设备丢失回调记录 `Lost`，包括有意销毁之后 |
| `contained isolated GPU error` | `warn` | 测试故障钩子产生的第一次隔离故障；之后只计数 |

| 字段 | 含义 |
| --- | --- |
| `generation` | 设备在进程内唯一的编号 |
| `state` | 写入记录时的设备状态 |
| `kind` | 引发记录的错误类别：验证、内存不足、内部错误或设备丢失 |
| `operation` | 引发错误的渲染器操作标签，例如 `render.submit`、`try_resize` 或 `glyph_upload.rebuild` |
| `description` | wgpu 给出的错误信息 |
| `lost_reason` | wgpu 给出的丢失原因；只有丢失记录中不为空 |
| `destroy_requested` | 设备是否由 SonicTerm 有意销毁；出现在状态变化记录中 |
| `validation`、`out_of_memory`、`internal`、`isolated`、`lost` | 按错误类别合并的计数 |

出现 `error` 记录后，所有窗口都停止在该设备上绘制；shell、输入、会话和窗口生命周期照常工作。
记录设备丢失后会启动共享设备恢复；没有丢失记录的不可用设备保持停止。每个受影响的渲染器首次
观察到停止时记录一条 warning：主窗口为 `render error`，其他窗口为 `child render error`。
隔离规则见[架构内部机制](Architecture-Internals-zh-CN)。

### 共享设备恢复记录

`sonic::gpu::recovery` 日志目标会被默认 `sonic=warn` 过滤器接纳。warning 记录包括调度、请求
接纳或拒绝、协商与渲染器准备/提交失败、超时、工作线程忙时拒绝、实际请求完成（`outcome` 与
`decision`），以及成功的 `shared GPU recovery committed`。error 记录包括工作线程断连、设备不可用但尚未丢失，以及
`shared GPU recovery exhausted; terminal sessions remain running`。

`generation` 标识已提交或新提交的设备，`ticket` 标识已接纳的请求，`attempt` 是从一开始的预算
位置，`delay_ms` 是毫秒单位的调度退避，`rebound` 是同时提交的渲染器数量。能够取得原生错误时，
失败记录也会包含该错误。这些记录不包含终端输出或输入。

成功提交记录只证明对象替换和设备闸门接纳，不证明原生扫描输出或后续帧已呈现。稳定计时只从已确认
的 `Presented` 帧开始。请求超时不证明原生工作线程已退出，退出时的释放也只是尽力完成；应比较
请求身份和之后的完成记录，而不是把没有日志当作清理成功。重试策略与限制见
[渲染模式](Rendering-Modes-zh-CN)。

## 内存诊断

如需在不改日志级别、不重启的情况下快速查看可读结果，请使用[内存](Memory-zh-CN)中说明的
**内存占用** 命令。它读取与下文 `memory snapshot` 行相同的采样周期，并增加每个窗格的行、
操作系统 footprint 与峰值、线程以及每个窗格 shell 的进程。日志行本身不变。

### `info` 级别的聚合快照

在 `level = "info"` 下，`target="memory"` 最多每 30 秒写一条 `memory snapshot`。
它汇总操作系统进程数据、所有已采样窗格接缝、可见与预热渲染器，以及一次共享设备
分配器读取：

以下日志仅为格式示意，不是采集的实测记录。尖括号值代表运行时字段；`<metric>` 可以是
字节数或 `unsupported`，`<delta>` 可以是带符号的变化量或 `unavailable`。为便于阅读，示例已换行。

```text
memory snapshot process_private_committed_bytes=<metric> process_resident_bytes=<metric>
                process_virtual_bytes=<metric> process_private_committed_delta=<delta>
                process_resident_delta=<delta> process_virtual_delta=<delta>
                session_total_bytes=<bytes> session_delta=<delta>
                grid_visible_bytes=<bytes> grid_history_bytes=<bytes> grid_alternate_bytes=<bytes>
                parser_bytes=<bytes> hyperlink_bytes=<bytes> inline_media_bytes=<bytes>
                pty_output_bytes=<bytes> pty_input_bytes=<bytes> panes_total=<count> panes_sampled=<count> panes_contended=<count>
                renderer_total_bytes=<bytes> renderer_total_items=<count>
                renderer_row_glyph_cache_bytes=<bytes> renderer_row_glyph_cache_items=<count>
                renderer_row_quad_cache_bytes=<bytes> renderer_row_quad_cache_items=<count> renderer_delta=<delta>
                live_renderers=<count> live_fg_probe_workers=<count> renderers="visible[<window-id>] glyph=<bytes>/<items> image=<bytes>/<items> row_glyph=<bytes>/<items> row_quad=<bytes>/<items> software=<bytes>/<items> vertex=<bytes>/<items> total=<bytes>/<items>; warm[<slot>] glyph=<bytes>/<items> image=<bytes>/<items> row_glyph=<bytes>/<items> row_quad=<bytes>/<items> software=<bytes>/<items> vertex=<bytes>/<items> total=<bytes>/<items>"
                allocator_state=measured allocator_source=main allocator_label=<window-id>
                allocator_allocated_bytes=<bytes> allocator_reserved_bytes=<bytes>
                allocator_allocations=<count> allocator_blocks=<count> allocator_largest_block_bytes=<bytes>
                [checkpoint_index=<index> checkpoint_label="<label>" checkpoint_attempt=<attempt> checkpoint_complete=<bool>
                 trimmed=<bool> trim_source="<source>" trim_seq=<count>]
                graphics_os_source=<source> graphics_os_footprint_bytes=<metric> graphics_os_nofootprint_bytes=<metric>
                graphics_os_dedicated_bytes=<metric> graphics_os_shared_bytes=<metric>
                graphics_requested_live_bytes=<bytes> graphics_requested_live_resources=<count>
                graphics_renderers="visible[<window-id>] surface=<bytes>/<count> frame_texture=<bytes>/<count> glyph_atlas=<bytes>/<count> image_atlas=<bytes>/<count> present_buffers=<bytes>/<count> requested_total=<bytes>/<count> surface_count=exact|estimated; warm[<slot>] ..."
                graphics_requested_created="surface=<bytes>/<count> frame_texture=<bytes>/<count> ..."
                graphics_requested_released="surface=<bytes>/<count> frame_texture=<bytes>/<count> ..."
                graphics_os_unavailable_reason="<reason>|none"
                program_metadata_bytes=<bytes>
```

进程数据来自操作系统，因此包含 SonicTerm 自身接缝未统计的分配器碎片、尚未归还的页、
映射文件、GPU 驱动映射和线程栈。

| 字段 | 含义 |
| --- | --- |
| `process_private_committed_bytes` | 仅归本进程的内存；Windows 使用 `PrivateUsage`，macOS 与 Linux 报 `unsupported` |
| `process_resident_bytes` | 当前位于物理内存中的页；macOS 报常驻大小，Windows 报 `WorkingSetSize`，Linux 报 `unsupported` |
| `process_virtual_bytes` | 保留的地址空间；macOS 与 Windows 可测量，Linux 报 `unsupported`；实测值达到数百 GB 也可能正常，并不代表实际占用 |
| `*_delta` | 相比上次快照的变化；`+0` 是实测，`unavailable` 表示没有可比较样本 |
| `panes_total` | 本轮访问的全部窗格 |
| `panes_sampled` | 计入 `session_total_bytes` 的窗格 |
| `panes_contended` | 因解析器或内联图像锁被占用而跳过的窗格；非零表示会话总量不完整 |
| `renderer_total_bytes` / `renderer_total_items` | 所有可见与预热渲染器的 CPU 存储 |
| `renderer_row_glyph_cache_bytes` / `renderer_row_glyph_cache_items` | 行字形缓存负载加跟踪存储及缓存行数，为所有渲染器之和（每个渲染器不超过 512 MiB） |
| `renderer_row_quad_cache_bytes` / `renderer_row_quad_cache_items` | 所有渲染器的逐行背景/装饰 quad 缓存存储及缓存行数 |
| `live_renderers` | 进程级渲染器数量；若高于 `renderers` 条目数，可能存在仍存活但无法访问的渲染器 |
| `live_fg_probe_workers` | 该 App 的前台探测 worker 线程数：首次需求之前或 worker 停止后为 0，否则为 1 |
| `renderers` | 各渲染器角色及字形/图像/行缓存/软件帧存储明细；每个条目以 `renderer_trimmed` 与 `renderer_gpu_released_requested_bytes` 结尾，即遮挡窗口裁剪交还的 GPU 请求大小，不计入 `total`；渲染器局部名称使它们与该行自身的 `trimmed` 标注区分开 |
| `allocator_state` | `measured`、后端不支持报告或 GPU 设备已停止时的 `unsupported`，或还没有渲染器时的 `none` |
| `allocator_source` / `allocator_label` | 这次共享设备读取所用的渲染器类别和标识 |
| `allocator_allocated_bytes` | 分配给存活 wgpu allocation 的字节数 |
| `allocator_reserved_bytes` | wgpu 分配器 block 中保留的字节数 |
| `allocator_allocations` | 存活 allocation 数量 |
| `allocator_blocks` | 分配器 block 数量 |
| `allocator_largest_block_bytes` | 最大分配器 block 的字节数 |
| `checkpoint_index` / `checkpoint_label` / `checkpoint_attempt` | 仅出现在为性能检查点采集的样本中：哪个检查点，以及对它的第几次尝试（从 1 起） |
| `checkpoint_complete` | 仅出现在检查点样本中：没有窗格被锁占用且每个窗格都已采样时为 `true` |
| `trimmed` / `trim_source` / `trim_seq` | 仅出现在带裁剪钩子构建的检查点样本中：是否有可见渲染器在当前遮挡期间被裁剪、最近一次裁剪由谁请求（`scheduler`、`hook`，尚未裁剪时为 `none`），以及启动以来的裁剪次数 |
| `graphics_os_source` | 产生图形数值的操作系统查询：`task_vm_info`（macOS）、`dxgi`（Windows 上的 DX12 渲染器），或 `none`（Linux、Windows GDI 呈现器，或尚无渲染器） |
| `graphics_os_footprint_bytes` / `graphics_os_nofootprint_bytes` | macOS 内核图形账本：计入物理 footprint 的图形内存，以及标记给本进程但不计入的图形内存；其他平台，或内核回复未覆盖该字段时为 `unsupported` |
| `graphics_os_dedicated_bytes` / `graphics_os_shared_bytes` | Windows 上渲染器适配器的 DXGI `LOCAL`（专用）与 `NON_LOCAL`（共享）当前用量；其他平台为 `unsupported` |
| `graphics_requested_live_bytes` / `graphics_requested_live_resources` | 所有渲染器已请求且尚未释放的 GPU 字节数与资源数：是请求量，不是驱动的驻留量 |
| `graphics_renderers` | 每个渲染器按类别（`surface`、`frame_texture`、`glyph_atlas`、`image_atlas`、`present_buffers`）请求的字节数与资源数，排序方式与 `renderers` 相同，每项以 `surface_count=exact`（Metal、DX12）或 `estimated`（Vulkan、GL）结尾；尚无渲染器时为 `none` |
| `graphics_requested_created` / `graphics_requested_released` | 各存活渲染器自创建以来按类别已创建与已释放的请求字节数和资源数，在所有存活渲染器间求和；已丢弃渲染器的总量记录在它的 `renderer graphics teardown` 记录中 |
| `graphics_os_unavailable_reason` | 操作系统查询拒绝给出数值时的原因（例如两个 DXGI 适配器共享渲染器的厂商 id 与设备 id）；否则为 `none` |
| `program_metadata_bytes` | 已采样窗格中的 OSC 7501 状态记录、OSC 1337 用户变量和冻结的显示元数据，计入 `session_total_bytes` |

图形字段位于所有更早的字段之后，`program_metadata_bytes` 又位于图形字段之后，因此各自之前的字段保持原有名称与顺序。渲染器被丢弃时，会在
`memory` 目标上以 `info` 级别写一条 `renderer graphics teardown` 记录，包含 `renderer_role`、
`window_id`、`graphics_live`、`graphics_created`、`graphics_released`（每项均为按类别的
`class=bytes/resources`）与 `surface_count`。各数值能看到什么、
看不到什么，见[图形内存](Memory-zh-CN#图形内存)。

共享设备/context 的分配器只报告一次，不会按每个渲染器重复。采样沿用保留量节奏；
空闲会话会为到期采样唤醒，但该次唤醒会抑制重绘，不绘制任何帧。

在 `debug` 级别，遮挡窗口裁剪会在 `memory` 上写一条 `covered window trimmed`，带有窗口、呈现器、
释放的帧纹理尺寸、裁剪前的呈现缓冲字节数、`gpu_released_requested_bytes` 与 `reason="occlusion_trim"`；
被释放的图像图集会以同一原因写出自己的释放行。

`scripts/perf-compare.py` 从每次场景运行中读取这一行（[性能对比](Development-and-Release-zh-CN#性能对比)）。
每个场景的最终内存检查点都至少在 GO（harness 让各负载开始运行的时刻）之后 60 秒（使用 `--short` 时为
5 秒，smoke 即如此）。多数场景以一段至少持续到那时的空闲期结束；S4 与 S5 结束于 60 秒的输出流阶段，此时
`date` 循环仍在运行，S12 结束于取消遮挡后 10 秒的保持阶段。S11 与 S12 还会取中间检查点。以 `perf-hook-checkpoint-memory`
构建的 harness 在每个检查点自行采集带标注的样本，检查点的数据只取自这些样本；没有该钩子时检查点没有内存
数据（`n/a: unsupported`）。`process_*` 字节字段为字节数或
`unsupported`，而 `session_total_bytes` 与 `renderer_total_bytes` 始终是整数。`renderer_total_bytes`
只统计渲染器的 CPU 侧存储，而 macOS 进程样本没有 footprint 数值，因此在受管运行中，`perf-compare.py`
会用一次 macOS `footprint` 读数应答每个检查点请求。它把 `footprint` 限制在 40 秒内，并且只在
`footprint` 退出并被回收后，或它从未启动时，才写入该检查点的 `.done` 文件；否则不写 `.done`，由
harness 自身的等待结束该次运行。若 60 秒内没有出现 `.done`，harness 会立即把该次运行判为无效并结束
（退出码 3），原因会指出该检查点，下一阶段不会开始。这不是遮挡：smoke 不重试而是直接失败，对比则重试
该次运行。

### `debug` 级别的窗格与会话明细

在 `level = "debug"` 下，同一周期会为每个已采样窗格写一条 `pane retention`，
随后写一条 `session retention`。解析器或内联图像锁被占用的窗格会被跳过，不会等待。

```text
pane retention pane="<window-id>/<pane-id>" total_bytes=<bytes>
               grid_visible_bytes=<bytes> grid_history_bytes=<bytes>
               grid_alternate_bytes=<bytes> parser_bytes=<bytes> hyperlink_bytes=<bytes>
               inline_media_bytes=<bytes> pty_output_bytes=<bytes> pty_input_bytes=<bytes>
               program_metadata_bytes=<bytes>
               largest_seam="<seam-name>" largest_seam_bytes=<bytes>
session retention panes=<count> total_bytes=<bytes> grid_visible_bytes=<bytes>
                  grid_history_bytes=<bytes> grid_alternate_bytes=<bytes> parser_bytes=<bytes>
                  hyperlink_bytes=<bytes> inline_media_bytes=<bytes>
                  pty_output_bytes=<bytes> pty_input_bytes=<bytes>
                  program_metadata_bytes=<bytes>
pty queues panes=<count> resident_bytes=<bytes> input_queued_bytes=<bytes>
           writer_in_flight_bytes=<bytes> reply_resident_bytes=<bytes>
           reply_spill_disk_bytes=<bytes> reply_spill_file_bytes=<bytes>
           reply_spill_budget_bytes=<bytes> reply_compactions=<count>
           reply_compact_longest_us=<us> reply_lock_wait_longest_us=<us>
           teardown_fallbacks=<count>
           teardown_fallbacks_slow=<count> teardown_fallback_longest_us=<us>
           teardown_fallback_total_us=<us>
```

`pty queues` 以同一节奏汇总所有窗格的 PTY 队列：通道中等待的输入、writer 正在写入的消息（用户输入或一轮回复，
离开队列时只计一次）、常驻回复层的已分配内存（即其容量，排空后仍保留，因此可能大于其中的回复），以及溢出到磁盘的回复
（`reply_spill_disk_bytes`，从不计入 `resident_bytes`）。回复相关数值是各窗格的回复缓冲在其最近一次发送或取出时的计数，
读取时不获取缓冲的锁，因此存储停滞的窗格不会拖住事件循环的采样。`reply_spill_file_bytes` 是进程溢出预算在所有窗格上已计入的文件长度（含已消费前缀），与 `reply_spill_budget_bytes` 对照。`reply_compactions` 统计所有窗格的溢出压缩次数，`reply_compact_longest_us` 为其中最长的一次；`reply_lock_wait_longest_us` 是一次回复发送等待其暂存区锁的最长时间（暂存区锁竞争：writer 的读取、其他发送者或压缩；只在锁已被占用时测量）。超过 50 ms 的压缩还会在 `sonicterm::pty` 上以 `warn` 级别、每个窗格只记录一次 `PTY reply spill compaction was slow`，包含 `compact_ms`。teardown 字段报告回收器的同步回退：运行次数、阻塞超过 50 ms 的次数、最长耗时与总耗时。
超过 50 ms 的回退还会在 `warn` 级别记录 `synchronous PTY teardown fallback blocked the event loop`，包含
`owner` 与 `blocked_ms`。

九个接缝互不重叠，相加等于 `total_bytes`：

| 字段 | 归属内容 | 首先处理 |
| --- | --- | --- |
| `grid_visible_bytes` | 当前屏幕行、提示符、稀有属性和网格容器。共享的视图计数器、视口行槽、仅由视图保留的行及以下切片只增加字节数，不增加行数。UI 的已呈现行标记切片覆盖实时屏幕的可见前缀，空位也占槽。队列中合并后的清除上限切片和生产者已取走的切片，各自按分配时实时屏幕的完整高度每行占一槽。每份分配只计一次，交接时不重复计数。 | 视图释放所持行后复查；屏幕本身仍计入 |
| `grid_history_bytes` | 保留的回滚缓冲 | 必要时调低 `scrollback` |
| `grid_alternate_bytes` | 备用屏幕激活时保存的主屏幕行和历史 | 退出全屏程序 |
| `parser_bytes` | 处理中的转义序列或媒体捕获缓冲 | 下一次采样复查；通常只是瞬时占用 |
| `hyperlink_bytes` | 当前 OSC 8 注册表的查找表及驻留的 URI 和客户端 id 分配 | 注册表有上限。新增链接受限时可回收不再引用的链接；重置时清空注册表。 |
| `inline_media_bytes` | 窗格保留的已解码内联图像 | 减少图像或关闭图像较多的窗格 |
| `pty_output_bytes` | 已排队或传输中的本地 PTY 输出 | 等待输出排空 |
| `pty_input_bytes` | 等待送往 shell 或正在写入的输入（通常是大段粘贴），以及常驻的解析器回复；溢出到磁盘的回复不计入 | 等待 shell 读取 |
| `program_metadata_bytes` | 有上限的 OSC 7501 记录与 OSC 1337 用户变量，加上冻结的颜色、标题、目录缓冲区、链接表头与桶内存估算值、弱引用索引容量和每个解析器按需分配的一个计数器。冻结表仍持有但注册表不再持有的每份 OSC 8 字符串分配，在所有读取方之间只计一次，只计字节数。 | 取消捕获不会减少该字段。最后一个读取方释放数据后复查。采样时清除失效的表引用；解析器存活期间会保留已分配的计数器。 |

先读 `largest_seam`，再比较至少五次连续采样。数值很大但保持平稳，与每次采样都增长
不是同一问题。窗格标签包含窗口 id 和窗格 id；标签页移动后窗格 id 不变，窗口 id 会变。

### `debug` 级别的渲染器明细

每个可见或预热渲染器还会写一条 `renderer retention`：

```text
renderer retention window="<window-id>" role="visible" total_bytes=<bytes>
                   glyph_atlas_bytes=<bytes> glyph_atlas_items=<count>
                   image_atlas_bytes=<bytes> image_atlas_items=<count>
                   row_glyph_cache_bytes=<bytes> row_glyph_cache_items=<count>
                   row_quad_cache_bytes=<bytes> row_quad_cache_items=<count> software_frame_bytes=<bytes>
                   vertex_scratch_bytes=<bytes> vertex_scratch_items=<count>
                   row_ink_bytes=<bytes> row_ink_items=<count>
                   frame_scratch_bytes=<bytes> frame_scratch_items=<count>
                   chrome_cache_bytes=<bytes> chrome_cache_items=<count>
renderer retention window="warm[<slot>]" role="warm" total_bytes=<bytes>
                   glyph_atlas_bytes=<bytes> glyph_atlas_items=<count>
                   image_atlas_bytes=<bytes> image_atlas_items=<count>
                   row_glyph_cache_bytes=<bytes> row_glyph_cache_items=<count>
                   row_quad_cache_bytes=<bytes> row_quad_cache_items=<count> software_frame_bytes=<bytes>
                   vertex_scratch_bytes=<bytes> vertex_scratch_items=<count>
                   row_ink_bytes=<bytes> row_ink_items=<count>
                   frame_scratch_bytes=<bytes> frame_scratch_items=<count>
                   chrome_cache_bytes=<bytes> chrome_cache_items=<count>
```

| 字段 | 归属内容 | 首先处理 |
| --- | --- | --- |
| `glyph_atlas_bytes` | 该渲染器的 CPU 字形图集容量 | 有上限；预热条目由 `warm_window_pool` 控制 |
| `glyph_atlas_items` | 图集中的字形条目数 | 与字节数一起判断实际占用与容量 |
| `image_atlas_bytes` | CPU 内联图像图集像素缓冲容量，包含非空的 1×1 占位分配 | 减少图像或渲染器数量 |
| `image_atlas_items` | 内联图像图集条目数 | 与字节数一起识别图像占用 |
| `row_glyph_cache_bytes` | 缓存的字形记录、下划线、缺字方框与缺失字符向量容量，加上表、行位置向量与固定列表 | 每个渲染器至多 512 MiB；某次组装的 `begin_frame` 不包含某窗格时，该窗格被释放 |
| `row_glyph_cache_items` | 已缓存的字形行数 | 行数下降而字节不变，可能表示可复用表容量仍保留 |
| `row_quad_cache_bytes` | 哈希表后备存储，以及缓存背景/装饰 quad 向量的容量 | 与缓存行数及窗格/窗口变化对照 |
| `row_quad_cache_items` | 已缓存的 quad 行数 | 即使表容量有粘性，行数下降也能确认条目已淘汰 |
| `software_frame_bytes` | Windows 软件呈现的整窗缓冲 | 缩小窗口；其它路径为零 |
| `vertex_scratch_bytes` | `UploadStaging` 部分：呈现管线复用的 CPU 顶点组装缓冲，加上每个图集上传的一份脏矩形列表和一个暂存缓冲 | 顶点缓冲超过该帧用量四倍且超过 1 MiB 时收缩到用量的两倍；同步会清空列表，若容量超过 1,024 个矩形就收缩到 64；暂存缓冲在一次同步期间至多保存一张图集，每次 wgpu 同步后按该次同步的最大一次暂存写入遵循顶点规则；遮挡窗口裁剪会全部释放 |
| `vertex_scratch_items` | 顶点缓冲持有分配时为 1，否则为 0 | — |
| `row_ink_bytes` | `RowInk` 部分：逐行墨迹表（每个已呈现行按窗格与槽位记录的绘制范围）已分配的桶，加上一帧的暂存缓冲 | 受可见行数限制；窗格缩小或关闭后，下一帧呈现时释放其记录 |
| `row_ink_items` | 已提交的逐行墨迹记录数，每个可见行一条 | — |
| `frame_scratch_bytes` | `FrameScratch`：保留的绘制缓冲区、媒体修订列表、清空的规划缓冲区及空图层槽位和回执存储 | 合计上限 19,010,560 字节。绘制缓冲区归还时分别限制容量。仅在组装完成后，才把超过 1 MiB 且超过用量四倍的缓冲区收缩到用量的两倍，并丢弃超出峰值的列边界槽位。规划存储超过 1 MiB、回执存储超过 64 KiB 时分别丢弃；一个图层槽位预留 4 KiB。不计入帧正在借用的存储 |
| `frame_scratch_items` | 持有分配的绘制缓冲区组数，加上媒体修订列表、规划存储、图层槽位和回执向量，每项持有分配时各计一项 | — |
| `chrome_cache_bytes` | `ChromeCache` 部分：64 槽标签标题表与 32 槽界面文本段表、每个保留段的文本与字形，以及保留的界面调色板颜色字符串 | 受固定表与准入上限（256 字节文本、512 个字形）以及 4 KiB 调色板余量约束（更大的调色板每次请求都重新派生，从不保留）；字体变更、缩放变更或 `clear_shape_cache` 会清空两张文本段表 |
| `chrome_cache_items` | 保留的标签标题数加保留的界面文本段数 | — |

`role="warm"` 表示渲染器位于待命池，不属于可见窗口；关闭窗口不会释放它。
这些数值是主机内存，不是 GPU 显存。

### 回收 warning

默认 `warn` 过滤器会接收 `memory::reclaimed` warning，因为它们解释了可见内容为何消失：

```sh
grep 'memory::reclaimed' ~/.sonicterm/logs/sonicterm.log*
```

- `cancelled a media capture that stopped receiving` 表示连续两个 30 秒采样都没有新字节；
  不完整图像不会显示，暂存已回收。
- `discarded inline images from idle panes to stay within the process ceiling`
  表示空闲窗格中的旧解码图像已被删除；仍需要时请重新发送。

默认过滤器也会接收 `sonic::glyph_atlas` 上的
`inline image atlas full; skipped older images without evicting text glyphs`；这表示渲染器
图集压力阻止了旧图像上传。`inline media evicted to hold the process-wide ceiling` 位于
`memory` target，因此只在 `level` 为 `info` 或 `debug` 时出现；它表示窗格删除了旧图像，
但至少保留最新一张。

## 崩溃、卡死与退出证据

Panic hook 对所有线程生效，会写入带会话标识的 `crashes/crash-<timestamp>.log`，
包含版本、panic 内容、源码位置、强制 backtrace 和最多 50 条获准的 tracing 事件。正常关闭会
写入 `sonic_exit` warning。Unix 上 SIGSEGV、SIGBUS、SIGILL、SIGABRT 和 SIGFPE 中最先
到达的一个会通过信号安全路径向日志追加固定 `FATAL: SIG…` 行。随后处理器以原始信号信息
调用在它之前安装的动作（每个进程至多一次），因此 Rust 运行时仍能指出栈溢出的线程。
该动作返回后，或原本没有动作时，处理器以默认动作再次触发该信号。这会结束进程，操作系统
仍可生成诊断，但诊断描述的是再次触发的信号，而非最初的故障；原本被忽略的致命信号同样会
结束进程。因此栈溢出记为 `FATAL: SIGSEGV`（或 `SIGBUS`），而进程随后因 Rust 报告之后的
SIGABRT 结束。Windows 在系统已配置时使用 WER 或 LocalDumps。

崩溃历史不会扩展所选 `RUST_LOG`/配置 filter，而是再与 DEBUG 上限及显式持久化规则取
交集。即使输出 sink 显式启用了 TRACE，历史也不保留 TRACE。字体塑形文本与集合使用
`sonicterm_font::payload`，在任何级别都被排除；普通 warning/error 目标保留安全的阶段和
数量诊断。正常白色文字与不染色彩色字形的发射不会产生 warning。

每条记录的自有可变负载最多 4 KiB，其中 target 最多 256 字节。环形历史还实施合计
64 KiB 可变容量和 50 条记录上限，淘汰最早记录。格式化使用有界存储并在 UTF-8 边界截断，
`[truncated]` 也计入上限。固定元数据另受记录数量限制。Panic 负载文本与格式化摘要各自
最多 4 KiB，从借用的 panic 数据读取。

Backtrace 捕获/输出和串联的 panic hook 属于独立范围。这些上限约束 recorder 可控制的
格式化/保留，不限制任意生产端 `Debug` 实现内部的分配，也不保证任意日志都不含敏感信息。
负载 TRACE 仍可作为显式启用的普通 sink 证据；结构化 breadcrumbs 保持独立的仅元数据契约。

卡死不一定产生 panic 工件。macOS 上应在强制退出前采样：

```sh
sample <pid> 10 -file /tmp/sonicterm-hang.sample.txt
grep -nE 'dispatch_sync_f_slow|redraw_target|__psynch_cvwait' \
  /tmp/sonicterm-hang.sample.txt
```

`SIGKILL`、强制退出、`TerminateProcess`、断电和硬 OOM 不会运行清理代码。SonicTerm
无法在这些情况发生后写最后一行或转储，只能预先留下两类记录：

1. `sessions/session-<id>.marker` 只记录会话 id、pid、版本、平台、启动时间和状态。
   残留标记表示会话没有被标为干净；原生 PTY 清理未完成时也会保留它。
   它不能说明原因。仍在运行的兄弟进程会被跳过，
   损坏的标记仍算证据，每个旧标记只在下次启动时报告一次。
2. `breadcrumbs/breadcrumbs-<id>.log` 是有界的原子快照，不含终端文本、命令、环境值、
   token 或凭据。它固定保留最新版本、平台、渲染器、数量、完整进程资源、保留量、
   分配器状态和有界生命周期事件。其中 `event=retention` 记录包含 `renderer_bytes`、
   `row_glyph_cache_bytes` / `row_glyph_cache_items` 和
   `row_quad_cache_bytes` / `row_quad_cache_items`，因此最后一份完整故障前快照会同时保留
   两个行缓存的大小与占用。另有固定成本的
   `event=resource_history private_committed=... resident=...` 采样：启动时立即一次，
   之后每 5 秒一次。只有当某项数值与上一条保留的样本相差至少 1 MiB，或该样本已满 60 秒时，
   才会保留新样本并重写文件，因此空闲终端很少写盘。最多保留 48 条。虚拟地址空间只出现在完整 `event=resource` 记录中。

诊断记录通过原子替换重写。硬终止后留下的是最近一份完整的故障前快照，不是转储，也不
证明原因。默认文件预算为 64 KiB；自定义限制必须能容纳全部必保记录、生命周期容量和
一条最大宽度历史记录。绝对下限为 4096 字节。

下次启动时，SonicTerm 还会按保守的文件名约定检查操作系统记录：

| 平台 | 检查位置 |
| --- | --- |
| macOS | `~/Library/Logs/DiagnosticReports`、`/Library/Logs/DiagnosticReports`（`.ips`） |
| Windows | `%LOCALAPPDATA%\CrashDumps`、`%LOCALAPPDATA%\Microsoft\Windows\WER\ReportQueue`、`...\ReportArchive` |

匹配结果只表示“可能与 SonicTerm 有关”。Windows 检查不会读取 WER registry 配置，
因此没有文件只说明标准位置没有匹配记录。

## 缺陷报告材料

请附上：

1. SonicTerm 版本和操作系统版本。
2. 修改时间最新的 `sonicterm.log*` 文件最后 200 行。
3. 相关 panic 工件、操作系统记录或进程 sample（如果存在）。
4. 精确复现步骤；视觉、输入、VT、字体或布局问题还要附截图或短录屏。
5. 渲染问题的硬件/软件 adapter 信息。
6. 内存增长问题至少附五次连续 `memory snapshot`；若开启 `debug`，还要附定位窗格的
   `pane retention`，以及同一时段全部 `session retention` 和相关
   `renderer retention`。说明该窗格的 `largest_seam` 和当时会话正在做什么。

不要公开密钥、token、完整环境变量、终端输出或敏感命令内容。
