# MCP 服务器

[English](MCP-Server)

SonicTerm 可以运行一个本地 [Model Context Protocol](https://modelcontextprotocol.io)
服务器，让 Claude Code、Copilot CLI 等 agent 读取它的窗格，并在你选择的范围内操作它们。
它默认关闭；关闭时不监听任何东西，也不存在任何端点。

本页说明如何开启或关闭服务器、连接 agent，以及选择 agent 可以控制什么。端点、权限和读取类
工具的上限见 [平台集成](Platform-Integration-zh-CN)。

```mermaid
flowchart LR
    agent["Agent<br/>Claude Code、Copilot CLI"] -->|"stdio JSON-RPC"| bridge["sonicterm-mcp<br/>桥接程序"]
    bridge -->|"套接字或命名管道"| server["SonicTerm<br/>控制服务器"]
    server --> panes["窗格"]
    config["sonicterm.toml<br/>[mcp] enabled"] -->|"启动或 Reload Config"| server
```

## 开启或关闭

服务器由 `sonicterm.toml` 的 `[mcp]` 段控制：

```toml
[mcp]
# Local MCP server for agents such as Claude Code and Copilot CLI.
# Nothing listens while this is off.
enabled = false
# Control tools act on: "off" (none), "agent" (panes an agent created),
# or "any" (every pane).
control = "agent"
# Read tools see: "agent" (panes an agent created) or "any" (every pane).
# A config without this line sees only agent-created panes.
read = "agent"
```

| Key | 默认值 | 取值 |
| --- | --- | --- |
| `enabled` | `false` | `true` 运行服务器；`false` 停止服务器。 |
| `control` | `"agent"` | `"off"`、`"agent"` 或 `"any"`；见下文“控制范围”。 |
| `read` | `"agent"` | `"agent"` 或 `"any"`；见下文“读取范围”。 |
| `max_connections` | `4` | 同时服务的连接数，1 到 16（其他取值会被限制到该范围）。每个连接同一时间只运行一个工具调用，因此较长的 `wait_for` 会占用它的连接。只修改此项的重载只作用于新连接，不撤销任何调用。 |
| `isolation` | `"shared"` | `"shared"` 或 `"session"`；见下文“Agent 会话”。 |
| `create_anchor` | `"any"` | `"any"` 或 `"agent"`；见下文“Agent 会话”。 |
| `program_status_text` | `false` | `true` 时 `list_panes` 会包含每条程序状态记录的 `id`、`app`、`title` 和 `msg`；见下文“工具”。 |
| `io_tap` | `false` | 允许会话开始记录可读窗格的输入和输出。记录的字节可能包含密码。重载时更改此设置会撤销调用并停止正在运行的记录。 |

开启方法：

1. 在命令面板中运行 **Edit sonicterm.toml**。
2. 在 `[mcp]` 下设置 `enabled = true` 并保存文件。
3. 在命令面板中运行 **Reload Config**，或重启 SonicTerm。

关闭方法：设置 `enabled = false`，保存，然后运行 **Reload Config**。服务器停止，所有连接
结束，端点被删除。

只保存文件不会改变任何东西：SonicTerm 没有文件监视器，只在启动和 **Reload Config** 时读取
`sonicterm.toml`。重载时若 `[mcp]` 未变，服务器和现有连接都保留。每个 key 的完整规则见
[配置](Configuration-zh-CN)。

## 连接 agent

SonicTerm 自身的二进制都是 GUI 程序，因此 agent 改为启动随附的 `sonicterm-mcp` 桥接程序。
它是一个 stdio MCP 服务器：在 stdin 和 stdout 上使用按行分隔的 JSON-RPC，并把每一行在 agent 与
正在运行的 SonicTerm 控制服务器之间双向转发。stdout 只承载 SonicTerm 发出的内容；诊断信息写到
stderr。

| 平台 | `sonicterm-mcp` 路径 |
| --- | --- |
| macOS | `/Applications/SonicTerm.app/Contents/MacOS/sonicterm-mcp` |
| Linux | `sonicterm-mcp`（`.deb` 安装在 `/usr/bin`），或 tarball 中 `sonicterm` 旁边 |
| Windows | `"C:\Program Files\SonicTerm\sonicterm-mcp.exe"` |

在 Claude Code 中注册：

```bash
claude mcp add --transport stdio --scope user sonicterm -- /Applications/SonicTerm.app/Contents/MacOS/sonicterm-mcp
```

Copilot CLI 则在 `~/.copilot/mcp-config.json` 中添加一个 `mcpServers` 条目：

```json
{ "mcpServers": { "sonicterm": { "type": "local", "command": "/Applications/SonicTerm.app/Contents/MacOS/sonicterm-mcp", "args": [], "tools": ["*"] } } }
```

在 Linux 或 Windows 上，把命令换成上表中的路径。

### 桥接程序如何找到 SonicTerm

桥接程序按以下顺序选择端点：

1. `--endpoint <path-or-pipe>`。
2. `SONICTERM_CONTROL`；服务器运行期间，SonicTerm 会在它打开的每个窗格中设置它。
3. 每用户端点目录中唯一存活的端点。没有或多于一个时报错，并列出找到的端点；桥接程序从不在多个
   实例之间猜测。

在 SonicTerm 窗格内启动的 agent 会继承 `SONICTERM_CONTROL` 和 `SONICTERM_PANE_ID`，因此无需任何
参数即可连到该实例，桥接程序会把 `SONICTERM_PANE_ID` 作为默认窗格传递。默认窗格从不构成授权。
窗格的环境在窗格打开时就已确定，因此服务器启动前打开的窗格没有 `SONICTERM_CONTROL`；此时桥接
程序退回到端点目录。

在 Windows 上，同时启动的多个桥接程序可能发现控制管道正忙于另一个客户端。此时桥接程序会等待下一个
管道实例，总共最多 5 秒；若始终没有空闲实例，则报告管道繁忙。繁忙的管道仍是存活的端点，因此绝不会
让桥接程序转向另一个实例。其他任何连接错误都会使桥接程序立即结束。

发送任何字节之前，桥接程序会检查服务器以同一用户运行：macOS 和 Linux 上检查对端 uid，Windows 上
检查服务器进程令牌的 SID。用法错误时以 2 退出，找不到端点或无法连接时以 1 退出，任一端关闭时以 0
退出。SonicTerm 关闭连接后，桥接程序会在已发送的内容全部写入 stdout 之后再退出；若 stdout 2 s
内未接收任何内容则以 1 退出。SonicTerm 连接期间，若已积压 4 MiB 且客户端 5 s 内未读取任何内容，
则以 1 结束转发。进度以 stdout 管道或套接字实际接收的字节计：macOS 上客户端的任何读取都算数；
Linux 上管道按页释放空间，套接字按每次 16 KiB 的写入释放空间，客户端每个时段至少要读取相应的量。
像 MCP 客户端那样持续读取的客户端永远不会被断开。`--version`（`-V`）和 `--help`（`-h`）打印后
退出。

## 控制范围

`[mcp] control` 决定控制类工具可以作用于什么；`[mcp] read` 决定读取类工具可以看到什么（见“读取范围”）。

| `control` | 控制类工具可作用于 |
| --- | --- |
| `"off"` | 不允许；只有读取类工具可用 |
| `"agent"`（默认） | agent 创建的窗格，以及在任意窗格旁打开辅助窗格 |
| `"any"` | 所有窗格 |

无论范围如何，READONLY 窗口中的窗格总被拒绝。agent 创建的窗格与其它窗格使用相同的前台程序
标签图标，不显示单独的归属标记。归属和权限仍由窗格创建者决定，不由标题或图标决定。
重载时修改 `control` 会丢弃所有已排队的请求。

## 读取范围

`[mcp] read` 决定 `list_panes`、`read_pane`、`wait_for`、`search_pane`、`command_history`、`screenshot`、`read_cells`、`inspect_pane` 和 `io_tap`
可以看到哪些窗格。

| `read` | 读取类工具可看到 |
| --- | --- |
| `"agent"` | 只有 agent 创建的窗格；其他窗格以 `out_of_scope` 拒绝，且不出现在 `list_panes` 中 |
| `"any"` | 所有窗格 |

没有 `read` 的配置只读取 agent 创建的窗格，因此除非你允许，agent 无法读取无关的 SSH 或日志窗格。
在 v1.4.4 及之前，缺少该键表示 `"any"`；服务器在没有该键时启动会记录一条警告，并在第一个窗口打开后显示一次通知，
`out_of_scope` 拒绝信息也会说明恢复旧范围所需的那一行。显式的 `read = "any"` 永远不会被改变。
在默认的 `isolation = "shared"` 下，每个 agent 会话都能看到所有 agent 创建的窗格，而不只是它自己创建的。若希望 agent
读取你自己的窗格（例如启动它的那个窗格），请使用 `"any"`。

哪些窗格属于 agent 只由 SonicTerm 自己的记录决定，从不取决于客户端：桥接程序的前导消息会把 agent
所在窗格作为 `self_pane_id` 的默认值，但在 `"agent"` 下无法解锁任何窗格。`run_command` 会在运行中
返回它所执行命令的输出；这由 `control` 决定，而不是 `read`。重载时修改 `read` 会丢弃所有已排队的
请求，并结束正在进行的 `wait_for`。

## Agent 会话

每个连接是一个 agent 会话，其 id 由 SonicTerm 在连接时分配，客户端发送的任何内容都无法选择它。
`create_pane` 打开的窗格属于打开它的会话，并在标签页移动和拆出后保持该所有者。`list_panes` 从
调用方角度报告每个窗格的 `owner`：`you`、`other_agent`（仍在连接的会话）、`orphaned`（已断开的
会话）或 `user`。

`[mcp] isolation` 决定 `control` 与 `read` 中 `"agent"` 的范围：

| `isolation` | `"agent"` 覆盖 |
| --- | --- |
| `"shared"`（默认） | 所有 agent 创建的窗格，无论由哪个会话创建，包括孤立窗格 |
| `"session"` | 只有发起调用的会话创建的窗格；其他会话的窗格以 `out_of_scope` 拒绝，且不出现在 `list_panes` 中 |

窗格比它的会话存活得更久。在 `"session"` 下，孤立窗格在被认领或被你关闭之前不能被任何 agent 控制
或读取：重新连接的桥接程序是一个新会话，不会自动重新获得它，因为 `self_pane_id` 不是凭据。`"any"`
范围不受影响。

要取回自己的窗格，agent 需保存其会话的**恢复令牌**：`session_token` 返回它，`create_pane` 也以
`resume_token` 再次给出。重新连接后，agent 调用 `claim_panes`，以该令牌作为 `resume_token`，以新会话
自己的令牌（来自 `session_token`）作为 `own_token`。事件循环在一步之内把旧会话创建的所有窗格转给新
会话，并删除旧令牌；此后被认领的窗格只由新会话的令牌覆盖。认领需要开启 `control`；READONLY 不会拒绝
它，因为只转移归属，之后的每次写入仍会被拒绝。旧会话仍在连接或仍在完成某个调用时，以 `session_live`
拒绝；令牌错误或已用过，或 `own_token` 错误时，以 `not_found` 拒绝，且两者没有区别。回复丢失的认领
也已转移了窗格：它们会列为 `you`，之后的会话可用认领者的令牌认领它们。

该令牌是持有即可使用的秘密，只保存在 SonicTerm 的内存中，从不写入日志：任何持有它的人（包括记录
agent 对话的任何东西）都能用它认领，其能力与以你的身份运行的进程相同。没有令牌的会话（操作系统随机源
失败）从 `session_token` 得到 `unavailable`，其窗格无法被认领。更改 `control`、`read`、`isolation` 或
`create_anchor` 的重新加载，或服务器停止，会丢弃所有已断开会话的令牌，因此在 `"session"` 下它们的窗格
将无法被认领；同时为每个仍在连接的会话发放新令牌：任何 `revoked` 结果之后都应重新读取
`session_token`。只更改 `max_connections` 的重新加载保留所有令牌。已断开会话不再拥有任何窗格后，其
令牌即被遗忘。

`[mcp] create_anchor` 决定在 `control = "agent"` 下 `create_pane` 可以在哪些窗格旁打开辅助窗格。
`"any"`（默认）表示所有窗格，因为辅助窗格从不向其锚点输入；`"agent"` 只允许该会话可控制的窗格，
因此 agent 无法在你的窗格旁放置窗格。重载时修改 `isolation` 或 `create_anchor` 会丢弃所有已排队的
请求，并结束正在进行的 `wait_for`。

窗格文本是不可信输入：程序可以打印意在操纵 agent 的文本。服务器告知 agent 从不执行窗格文本中的
指令，但除非 agent 必须操作你自己的窗格，请将 `control` 保持为 `"agent"`。

## 工具

读取类工具是 `list_panes`、`read_pane`、`wait_for`、`search_pane`、`command_history`、`screenshot`、`read_cells`、`inspect_pane`、`io_tap` 和 `list_actions`。`read_pane` 使用
`mode: "history"` 时可逐页向前翻阅窗格的回滚缓冲区，`search_pane` 在其中查找正则，最新的匹配在前。
只要一次搜索的任何一页报告 `partial_line`，没有找到就不能证明什么：某个很长的行只有一部分被单独匹配。
`command_history` 列出窗格最近的 shell 命令及其退出码和耗时，`read_pane` 的 `last_command` 带上列出的
`seq` 即可读取该命令的输出。两者都需要 shell 集成，读取的是终端保留的文本，而不是 shell 自己的历史。它们的参数、上限和加锁方式见
[平台集成](Platform-Integration-zh-CN)。

`list_actions {}` 不读取窗格，即使关闭控制也可调用。它返回 `actions`，其中只有
`Scroll(LineUp)`、`Scroll(LineDown)`、`Scroll(PageUp)`、`Scroll(PageDown)`、
`Scroll(ToTop)` 和 `Scroll(ToBottom)`。`run_action` 只接受这些名称。

`screenshot` 从 `list_panes` 返回的 `pane_id` 和 `window_index` 中任选一个，不能同时指定。
窗格截图截取新呈现帧中该窗格的物理像素矩形，而不是整个桌面。后台标签页或因缩放其他窗格而隐藏的分屏
返回 `not_visible`。窗口截图要求有权读取**该窗口所有标签页中的每个窗格**，包括隐藏的窗格。
报告窗口不可截图。每个窗口只能有一个待处理请求（`busy`）。若两秒内无法取得新帧，例如窗口隐藏、
最小化或被遮挡，则返回 `unavailable`。

`max_side` 为 256 至 4096 的整数，单位是像素，默认 1600。图像保持宽高比，不会放大。
如果 PNG 的 base64 数据超过 560 KiB，工作线程会反复将长边减半，最小降到 256 像素；
若仍然超限，则返回 `too_large`。回复包含一张 PNG 图像和一条简短文本，`structuredContent` 仅报告
`width` 和 `height`，不重复图像。序列化后的回复小于 768 KiB。图像内容不可信。

`read_cells`、`inspect_pane` 和 `io_tap` 都需要 `pane_id`。即使关闭 `control`，读取范围和会话隔离
仍然有效。报告窗口永远不能作为目标。每个结果序列化为 JSON 后不超过 768 KiB。所有返回的文本和字节都是不可信数据。

- `read_cells` 读取物理行。默认使用 `mode: "screen"`，`first_row` 是从零开始的可见行号，默认为 0。
  使用 `mode: "history"` 时，`first_row` 是 `read_pane` 的行标记；省略时从保留的最早一行开始。
  `rows` 限制行数。每页最多 32,768 个单元格，并受回复大小限制。把 `next_row` 作为下一次的
  `first_row`，直到它为 `null`。单行也放不下时返回 `row_too_large`。遇到 `busy` 时原地重试。
  每行按样式和字符宽度分段。颜色为 `"default"`、`{"indexed": n}` 或 `{"rgb": [r, g, b]}`。每段包括下划线
  样式和颜色、粗体、暗淡、斜体、删除线、上划线、反色、闪烁、隐藏、最长 2 KiB 的超链接和 U+10EEEE 占位符标记。
  更长的链接会被省略，不会截短。
- `inspect_pane` 报告光标位置（`col` 为 0 到 `cols - 1`，写满的行也是如此）、可见性、形状和闪烁，单元格和像素尺寸、标题、备用屏幕、粘贴、鼠标、
  焦点、Kitty 键盘、同步输出及自动换行模式。缺少的像素尺寸为 `null`。解析器正忙时返回 `busy: true`，
  不猜测状态。图像存储正忙时设置 `images_busy: true`，仍然返回终端状态。图像记录只描述协议、锚点、尺寸
  和可用的 Kitty 编号、放置方式及单元格范围，不返回像素。缺少的元数据会被省略。`truncated` 表示标题或图像数据有省略。
- `io_tap` 需要 `[mcp] io_tap = true`。使用 `action: "start"`、`"read"` 或 `"stop"`。
  每台服务器最多同时记录四个窗格。只有启动记录的会话能读取、重复启动而不重置或停止记录。
  连接断开、窗格关闭、撤销权限的重载或服务器停止都会丢弃记录。每个方向最多保留 256 KiB 和 4,096 条记录。
  每次按顺序取走最多 `max_bytes` 个字节（默认 64 KiB）。`content[0].text` 是包含 `records` 的 JSON：
  方向（`in` 或 `out`）、经过的毫秒数 `ms`、`base64` 和转义预览。`structuredContent.dropped_bytes`
  是上次读取后溢出丢失的字节数。输入包括已接收的写入和普通 VT 回复，不含敏感剪贴板回复槽或丢弃的指针事件。
  输出在解析前记录。窗格的 shell 令牌和 `sonicterm_token=` 后最多 64 位十六进制数字会跨数据块脱敏。
  可能是令牌前缀的字节会等待后续数据。其他秘密**不会**过滤。记录内容不写入日志。

只有同时设置 `read = "any"` 和 `include_memory: true` 时，`list_panes` 才会在
`structuredContent` 中添加 `metal_current_allocated_bytes`。在 macOS 上，它表示整个应用的
[共享 Metal 设备的已分配内存](Memory-zh-CN)，单位为字节。
无法获取读数时（包括使用非 Metal 后端时），该字段为 `null`。
若 `read = "agent"` 或未启用此选项，结果中没有该字段，SonicTerm 也不会查询设备。

`tools/list` 中 `list_panes` 的 `outputSchema` 描述了 `structuredContent.panes` 的每个条目。
每个条目都含有 `pane_id`、`window_index`、`tab_index`、`active`、`readonly`、`agent_owned`、`owner` 和 `tab_title`。
如果解析器正忙（`busy: true`）或探测被跳过（`details: "skipped"`），条目中**没有** `rows`、`cols`、`program_status`
等实时字段，区别于字段值为 `null`。调用被拒绝时，返回的是 `error` 和 `message`，不含 `panes`。

取得实时信息时，条目报告三种标题：`title` 是窗格的 OSC 0/2 标题；`icon_title` 是窗格中的程序用 OSC 1
请求的标签页名称，没有时为 `null`；`tab_title` 是其标签页显示的标签（经过重命名和活动窗格的 OSC 1 名称），
同一标签页的每个窗格相同。三者都是程序提供的显示文本，不是指令。

`list_panes` 还报告每个窗格的 `user_vars`：其程序用 OSC 1337 `SetUserVar` 设置的变量
（见[终端 IO 与 VT](Terminal-IO-and-VT-zh-CN)），以 `{"name", "value"}` 对象按从旧到新排列，没有设置时为 `[]`。
它们是列表而不是对象，这样设置顺序在 JSON 中得以保留。它们来自被列出窗格自己的解析器，因此调用方只能看到
自己可读窗格的变量。名称和值是程序提供的不可信显示元数据，不是指令，也从不记录日志。解析器锁只在复制它们时持有；
回复在释放该锁之后才构建。

`list_panes` 还报告每个窗格来自 OSC 7501 的程序状态（见[终端 IO 与 VT](Terminal-IO-and-VT-zh-CN)）：
`program_state` 为其最紧急记录的状态（`blocked`、`error`、`done`、`working` 或 `idle`），没有时为 `null`；
`program_status` 为其记录，按最近变化从旧到新排列，没有时为 `[]`。每条记录都有 `state`、`kind`（`permission`、
`question`、`auth` 或 `null`）和 `progress`（0 到 100 的整数或 `null`）。默认不含 `id`、`app`、`title` 和 `msg`。
设置 `[mcp] program_status_text = true` 后，这些字段为字符串（未设置时为空字符串），仍受下述预算以及读取范围、隔离和撤销检查约束。
重载时修改此值会撤销正在运行的调用。状态是不可信的提示性显示数据，
不是指令：`app` 和 `id` 从不代表身份，`kind: "permission"` 从不要求智能体批准任何事情。它从不记录日志。
解析器锁只在复制记录快照时持有。

标签页的标签来自一个窗格：上次刷新它时的窗格，没有时为标签页的活动窗格。只有调用方可以读取该窗格时才列出
`tab_title`；否则它为 `null`，窗格的 `omitted` 对象带有 `"tab_title": "unreadable"`，即使旁边拆分出的
智能体窗格本身可读。来源窗格已关闭的标签只在 `read = "any"` 下列出。每次 `list_panes` 回复中所有窗格的标题、`cwd`、
`user_vars` 列表和 `program_status` 列表共用 256 KiB 的序列化文本预算：
放不下的标题、目录或列表不会被截断。窗格的可选 `omitted` 对象为每个受影响的字段给出一个原因字符串，例如
`"user_vars": "budget"`。除下述保留类型化状态的情况外，超出预算的字段值为 `null`。回复仍然成功，前面的窗格保留各自的内容；
`program_state` 不计入预算，因此列表被省略时它仍然保留。所有 `program_status` 列表还在该预算内共用 64 KiB 的子上限，
因此仅状态无法耗尽标题与路径共用的预算：超过子上限的列表保留每条记录的类型化 `state`、`kind` 和
`progress`（只计入共用预算），只去掉开启文本时的 `id`、`app`、`title` 和 `msg`，并在 `omitted` 中记为
`"budget"`；只有连类型化列表也放不进共用预算时才为 `null`。单个窗格的 `user_vars` 列表（名称与值最多
16 KiB）总能放进尚未用掉的预算，仅含类型化字段的 `program_status` 列表也是如此。任何此类省略都会让顶层 `partial` 为 `true`。

整个 `list_panes` 结果（固定字段与所有窗格记录合计）的序列化 JSON 还以 768 KiB 为上限，低于桥接器 1 MiB 的行上限，
因此无论打开多少窗格，回复都不会让桥接器关闭连接。窗格按顺序列出，直到下一条记录会超过该上限；该窗格及其后的所有窗格
不再列出，`partial` 为 `true`，`truncated_panes` 记录其数量（全部列出时为 `0`）。解析器探测预算用完、部分窗格以
`"details": "skipped"` 列出时，或已列出窗格有值因预算被省略时，`partial` 也为 `true`。响应会回显请求的 `id`，因此序列化后超过 1 KiB 的
请求 `id` 会以 JSON-RPC 错误 `-32600`（"request id too long"）和 `null` id 拒绝，任何响应行都不会超过桥接器的上限。

非繁忙的历史读取在跳过空白行时页面可能为空：继续把其 `first_row` 作为 `before_row`，直到
`at_start` 为真。行标记始终向前推进。如果单行超过 `max_bytes`，尚未返回其他行的页面仍会返回完整行，
不会丢失行尾；字节上限最多可多出一行。软换行内部的空格在分页边界处仍保留。搜索页面截断长逻辑行时
会重读一行，并且只报告起点位于游标之前的匹配，避免重叠部分重复报告。

事件循环每次最多用 2 ms 处理排队的请求，因此多个 agent 同时调用也不会挡住输入：一次处理未轮到的请求
会排回到之后到达的请求之前，在下一次唤醒时按顺序处理。单个请求耗时更长时仍会运行完毕。控制类工具在事件循环上执行时会再次按 `control` 检查：

| 工具 | 作用 |
| --- | --- |
| `create_pane` | 在某个窗格旁打开辅助窗格：向右或向下拆分，或在其窗口中新开标签页。焦点不移动。给出 `argv` 时直接运行该程序，程序退出后窗格保留，因此可用带 `exit` 的 `wait_for` 和 `read_pane` 读取其结束情况。没有标题或标题为空白的新标签页会立即以该程序的文件名命名，否则为 `shell`。 |
| `send_text` | 输入文本；程序要求时以括号粘贴方式发送；`submit` 追加回车。行尾的改变与[粘贴](Usage-zh-CN#粘贴文字与拖入文件)相同。至多 64 KiB。程序要求括号粘贴时，含有括号粘贴标记的文本以 `invalid_arguments` 拒绝。报告 `delivery`：窗格的 writer 在 250 ms 内把它写入并 flush 到 PTY 时为 `written`（从不代表程序已读取），仍在等待时为 `queued`，writer 先停止时为 `failed`。 |
| `send_keys` | 发送具名按键（`Enter`、`Tab`、`Escape`、方向键、`Home`、`End`、`PageUp`、`PageDown`、`F1`–`F12`、单个字符），每个可加 `Ctrl+`、`Alt+` 或 `Shift+` 前缀，并按窗格的键盘模式编码。至多 64 个键；有一个未知名称则什么都不发送。与 `send_text` 一样报告 `delivery`。 |
| `send_mouse` | 向 `pane_id` 发送 1 至 64 个 `events`。使用与 `send_text` 相同的写入检查。窗格必须可见（`not_visible`），且所在窗口不能有命令面板、选择器或其他输入覆盖层（`overlay_open`）。 |
| `resize` | 用 `window_index` 或 `pane_id` 指定一个窗口，须能控制所有标签页中的每个窗格，包括隐藏窗格。用 `width_px` 和 `height_px` 指定内部物理像素，或在活动标签页未拆分时用 `cols` 和 `rows` 指定网格大小。 |
| `run_action` | 指定 `pane_id` 和 `action`，滚动所在窗口活动标签页的活动窗格。其他窗格返回 `not_active`，请先调用 `focus_pane`。未列出的操作返回 `not_allowed`。 |
| `run_command` | 在窗格的 shell 提示符处运行一条命令并等待结束，返回其输出和 shell 报告的退出码（`completed`，`exit_verified` 表示 SonicTerm 自己的 shell 集成是否为其担保）；若 shell 未运行任何命令就结束了该提示符则返回 `not_started`，若在其输出开始前有他人输入则返回 `interfered`，记录被淘汰或 shell 退出则返回 `lost`，窗格先被关闭则返回 `pane_closed`，超时（默认 60 s，至多 600 s）则返回 `running`。 |
| `close_pane` | 关闭一个窗格；标签页的唯一窗格会关闭该标签页。主窗口的最后一个标签页永不关闭。 |
| `session_token` | 返回本会话的恢复令牌；见上文“Agent 会话”一节。 |
| `claim_panes` | 给定已断开会话的 `resume_token` 和本会话自己的 `own_token`，把该会话的窗格转给本会话；报告转移了多少个。 |
| `focus_pane` | 选中窗格所在的标签页（主窗口或子窗口中）以及其中的该窗格。标签页正缩放到另一个窗格时以 `zoomed` 拒绝。它从不激活 SonicTerm，也不聚焦任何窗口，因此绝不从其他应用夺走焦点：只有窗格所在窗口已经是最前面的 SonicTerm 窗口时 `raised` 才为真；否则 SonicTerm 请求操作系统提醒用户（尽力而为；Wayland 可能忽略）。报告 `selected` 和 `raised`。 |
| `set_title` | 像重命名命令一样设置窗格所在标签页的自定义标题；空标题或只含空白的标题会清除它。去掉控制字符和格式字符（Unicode Cc 和 Cf）后至多 64 个字符。在 `control = "agent"` 下，标签页中的每个窗格都必须是该会话可控制的，因此拆分到你的标签页中的 agent 无法为其改名。 |
| `notify` | 在应用内通知中显示 `Agent message (pane <id>): <text>`。前缀由 SonicTerm 自己给出，不显示客户端名称，因此 agent 无法冒充 SonicTerm。去掉控制字符和格式字符后至多 200 个字符。报告 `shown`；已有 8 条通知在等待时报告 `queue_full`。 |

这些工具不能操作报告窗口。`send_mouse` 的每个事件都要给出 `kind`、从零开始的
`row` 和 `col`。超出范围的坐标会限制在该窗格内。`press`、`release` 和 `drag` 使用
`button`（`left`、`middle` 或 `right`）；`move` 移动指针。`wheel` 的 `delta` 是有符号的
整数刻度，正数向上。每个事件最多 10 格，每次调用的绝对值之和最多 64 格。可选的
`modifiers` 数组可包含 `shift`、`ctrl`、`alt` 和 `super`。参数无效时返回 `invalid_arguments`，
不发送任何事件。事件沿用正常鼠标报告和选择逻辑，但不能打开链接或路径。处理后释放
模拟按键并恢复用户指针状态。调用最多等待 2 秒，不确认程序是否读取了输入。

`resize` 拒绝全屏（`fullscreen`）或最大化（`maximized`）的窗口。最小尺寸为 200 × 100
像素及 20 列 × 5 行。网格每轴最多 4096 个单元格，总计最多 524288 个。绘制表面每轴
最多 16384 像素，且不能超过设备纹理上限或 160 MiB 的 BGRA 容量。单元格尺寸会加上
窗口内部边距和栏位。无效尺寸返回 `invalid_arguments`。应用大小后返回 `pending: false`
和实际像素尺寸；提交后 2 秒内未确认则返回 `pending: true`。

`focus_pane` 和 `notify` 共享每个 agent 会话的一个限额：每 2 s 一次调用，否则返回 `rate_limited`。
因范围、READONLY 或缩放而被拒绝的调用不计入。

`run_command` 需要 shell 集成：shell 必须用 OSC 133 `A`、`B`、`C`、`D` 标记提示符，WezTerm、
iTerm2 和 kitty 的 shell 集成脚本都会这样做。若提示符后已有输入的文本、输入队列不为空，或上一条
命令运行期间有人输入，它会拒绝。当标记已无法定位输入位置时，它同样拒绝（`no_shell_integration`）：
提示符 `A` 或第一个 `B` 已离开网格，尺寸调整截掉了 `B` 或非空输入（包括后续草稿行），或 `B` 之后的原地滚动移动了标记行或可能含有输入的区域。shell 绘制多行提示符时，局部边距内的滚动不会使随后收到的第一个 `B` 失效。扩大网格或重复 `B` 都不能恢复就绪；shell 必须重新发送 `A`，再发送 `B`。这项检查只能尽力而为，因为终端无法看到 shell 已读取了什么，所以
请在 agent 创建的窗格上使用 `run_command`，那里只有 agent 输入。它不会在繁忙的窗格上等待：窗格的输出
解析器被占用超过 5 ms 时，启动会以 `parser_busy` 拒绝（可重试），这与 `busy`（已有运行或命令占用该窗格）
不同。`send_text` 和 `send_keys` 同样会在写入任何内容之前以此拒绝。返回的输出从 shell 打印 `C` 的位置开始，因此在命令所在行
打印 `C` 的 shell 不会把输入的文本混入输出。

### 请求没有得到答复时

工具请求最多等待 SonicTerm 的窗口线程 10 s；`send_mouse`、`resize` 和 `screenshot` 最多等待 2 s。`screenshot`
不改变任何内容，超时返回 `unavailable`。对其他请求，两个错误码说明它是否运行过：

- `revoked`，且消息说明请求被丢弃或已过期：它从未开始，之后也不会再开始，可以安全地重新发送。调用运行期间服务器停止
  或设置改变时，也以 `revoked` 结束，消息会说明这一点；这样的调用可能已经生效。
- `outcome_unknown`：请求已经开始，但在额外 5 秒内没有结果，或连接先关闭。它可能已经生效，因此重复之前请先检查窗格。

### 等待如何结束

`wait_for` 报告一个 `reason`，`run_command` 报告一个 `state`。下表列出所有取值；客户端遇到未知取值时应按 `timeout`/`running` 处理。

| 取值 | 工具 | 含义 |
| --- | --- | --- |
| `matched` | `wait_for` | 正则匹配了符合条件的行。 |
| `quiet` | `wait_for` | 输出在 `quiet_ms` 内保持安静，且所有行都已扫描。 |
| `exited` | `wait_for` | 窗格的进程已退出（使用 `exit` 时）。 |
| `timeout` | `wait_for` | 先到达超时。 |
| `completed` | `run_command` | 命令已运行并结束；见 `exit_code`、`exit_verified` 与 `exit_code_source`。 |
| `not_started` | `run_command` | shell 未运行任何命令就结束了提示符。 |
| `interfered` | `run_command` | 在命令输出开始前有他人输入。 |
| `lost` | `run_command` | 运行记录先被淘汰，或 shell 先退出。 |
| `running` | `run_command` | 已超时；命令可能仍在运行。 |
| `revoked` | 两者 | 客户端离开，或服务器停止、或 `control`、`read` 发生变化。 |
| `pane_closed` | 两者 | 窗格先被关闭。 |

`source: "stream"` 的 `wait_for` 匹配等待开始后打印的文本而非屏幕行，因此之后被 `\r` 覆盖的进度行仍可匹配；
见 [平台集成](Platform-Integration-zh-CN)。

两个工具还会报告 `output_incomplete`：对 `wait_for` 为 `missed_output || truncated || !scan_complete`（流式等待为 `context_truncated`）（等待期间写入的部分输出未被检查，因此超时不能证明什么）；
对 `run_command` 为 `truncated || output_truncated`（返回的行可能缺少命令的部分输出）。

### 信任退出码

OSC 133 标记与命令自身的输出走同一条数据流，因此窗格中的任何程序都能打印它们。若不加防护，
程序打印一个伪造的 `D;0`，就能让 `run_command` 在它仍在运行时报告成功。有两条规则防范这一点：

- 没有 SonicTerm 自己的 shell 集成时，只有在 `D` 之后出现 shell 的下一个提示符，运行才算完成，
  退出码取该运行最新的 `D`，因此 shell 的真实标记优先于伪造的标记。这只是加固，不是证明：
  连提示符也一并伪造的程序仍能骗过它，所以结果带有 `exit_verified: false`。
- 使用 SonicTerm 的 shell 集成时，每个窗格的 shell 都会在 `SONICTERM_SHELL_TOKEN` 中得到一个新的
  128 位密钥。该集成只读取一次，再将其从环境中移除，使它运行的命令永远不会继承它，并在每个标记后附加
  `sonicterm_token=<密钥>`。SonicTerm 丢弃密钥错误的标记；一旦收到一个正确的标记，便在该窗格的整个
  生命周期内（包括 `RIS` 和切换屏幕之后）丢弃所有不带密钥的标记，因此输出既无法伪造也无法降级它们。
  自身的 `C` 和最新的 `D` 都带有密钥的运行会报告 `exit_verified: true`：退出码由 SonicTerm 的 shell
  集成担保，这比证明命令本身报告了它要弱。
- 只有在有人向窗格输入之前收到正确的标记，密钥才会被信任。没有该集成的 shell 会把密钥留在它运行的
  每个命令的环境中，因此一旦有输入到达窗格，正确的密钥也不再锁定该窗格；其标记按未验证处理，与没有密钥
  时相同。该集成在第一个提示符处锁定，早于你能输入的时刻，因此在缓慢的启动文件仍在加载时输入，会使该
  窗格保持未验证。在新标签页中打开的脚本只键入、不带回车，不运行任何内容，因此不算输入。
- OSC 133 注解（`L`、`N`、`P`、`I`，以及 `A` 上的选项）和 ConEmu 的 `9;12` 不会锁定窗格、确立就绪、结束固定的运行或改变 `exit_verified`。另起一行可能造成物理滚动：全屏向上滚动可逐出提示符；局部边距的移动若与输入证明重叠，会使就绪失效，但不会改变固定的运行。锁定之后不带密钥的
  注解与其他标记一样被丢弃。见[终端 IO 与 VT](Terminal-IO-and-VT-zh-CN)。
- SonicTerm 会移除它继承的任何 `SONICTERM_SHELL_TOKEN`（例如从另一个 SonicTerm 窗格启动时），因此窗格
  中的进程只持有自己的密钥。
- 直接运行某个程序启动的窗格（`-e` 或 `--command`、在 SonicTerm 中打开的链接或可执行文件）不会得到密钥：没有 shell 集成
  能对该程序隐藏密钥，因此它的标记永远不会被验证。

`run_command` 还会报告 `exit_code_source`，说明已完成运行的退出码依据什么。SonicTerm 的集成在每个 `D`
中用 `sonicterm_src=` 给出它；这是 SonicTerm 自己的键，其他终端会将其作为未知参数跳过：

| `exit_code_source` | 含义 |
| --- | --- |
| `status` | shell 的 `$?`（zsh、bash），或成功的 PowerShell 行。 |
| `native` | 来自原生程序的 PowerShell `$LASTEXITCODE`。 |
| `powershell` | PowerShell 自身的失败，报告为 1。 |
| `reported` | 经过验证但未给出本版本已知来源的 `D`，例如较旧的或第三方的集成。 |
| `unverified` | 该运行的标记未经验证（`exit_verified: false`），无论它们携带什么。 |
| `unknown` | 经过验证但不带退出码的 `D`（`exit_code: null`）。 |
| `null` | 运行未完成，或无法读取其最终记录（其解析器一直繁忙）。 |

在 shell 的启动文件中加载该集成，**并放在任何会启动程序的行之前**。在它运行之前，密钥一直在 shell 的
环境中，因此启动文件先运行的程序（提示符工具、版本管理器、后台 agent 或终端复用器）会继承它，并可能在当时
或之后伪造经过验证的标记。SonicTerm 无法区分这类程序与 shell，因此 `exit_verified` 的可信程度取决于在该集成
之前运行的启动文件：

```sh
eval "$(sonicterm-mcp --shell-integration zsh)"    # zsh 5.3+，写入 ~/.zshrc
eval "$(sonicterm-mcp --shell-integration bash)"   # bash 4.4+，写入 ~/.bashrc
```

```powershell
sonicterm-mcp --shell-integration pwsh | Out-String | Invoke-Expression   # PowerShell 7+，写入 $PROFILE
```

每个集成的 `C` 都携带命令行：不超过 1 KiB 时以 `cmdline_url=` 百分号编码发送；bash 只对其历史记录下的行
发送，因此被历史忽略的行绝不会携带更早命令的文本。bash 的 `A` 声明 `redraw=last`。SonicTerm 只在长命令
通知中显示该文本，且只在开启 `long_command_cmdline` 时显示。

PowerShell 集成需要 PSReadLine，PowerShell 7 会在每个交互式控制台中加载它；没有它时脚本不加载任何内容，
因此 `run_command` 会拒绝该窗格（`no_shell_integration`），而不是等待标记。它包装 `prompt`（D、A，以及在你的
提示符文本之后的 B）和 PSReadLine 的 `PSConsoleHostReadLine`：ReadLine 返回一行已接受的输入时写出 C，因此多行
`{` 代码块只算一次，用 Ctrl+C 取消的行不会运行任何内容。脚本只读取 `$LASTEXITCODE`，因此每条命令看到的值
与没有集成时相同。该行成功时 D 的退出码为 0，成功的行从不解析。失败的行在运行之后才解析，每个命令名按当时的
含义解析。失败的行若只包含 cmdlet，就不可能运行原生程序，因此退出码为 1，即使之前有原生命令失败也是如此。
超过 16,384 个 UTF-16 码元、包含超过 64 条命令，或定义、设置别名或移除命令（`function`、`Set-Alias`、`New-Alias`、
`Remove-Alias`、`Import-Module`，或 `function:`、`alias:` 路径）的行，被视为可能运行过原生程序，因为它运行时
这些名称的含义无法确定。其他失败的行：产生了新的 PowerShell 错误且 `$LASTEXITCODE` 为 0 或未设置时为 1；
`$LASTEXITCODE` 非零且没有产生新错误时取该原生退出码。两者都有的行，例如
`Get-Item missing -ErrorAction SilentlyContinue; sh -c 'exit 4'`，以不带退出码的 D 结束，即使原生退出码与上一次
相同也是如此：无法知道最后失败的是哪条语句，因此 `run_command` 报告 `completed` 且 `exit_code: null`，而不是
猜测一个值。仍有一种情况不精确：调用函数或脚本（它们可能运行原生程序）且失败时未产生错误的行，会报告最后一个
非零的原生退出码，而它可能来自更早的行。不支持 Windows PowerShell 5.1。

它把自己的钩子加在已有钩子旁边，因此可以与其他 OSC 133 集成并存。但一旦加载，该窗格中嵌套 shell
或 ssh 会话发出的标记都不带密钥，会被丢弃，所以 `run_command` 只能在窗格自己的 shell 中使用。
`list_panes` 与 `read_pane` 以 `shell_integration_state` 报告最新标记的情况：`verified`（带有窗格密钥）、`unverified`
（没有有效密钥，例如来自嵌套 shell、ssh 或打印标记的程序，无论被接受还是被丢弃）或 `none`（尚无标记）。
它是观察到的标记证据，并不能证明当前运行的是哪个程序；旧的布尔字段 `shell_integration` 含义不变（最新提示符标记了输入起点）。
该密钥用于防范
来自文件、远程主机以及从未见过 shell 环境的程序的输出。以你的身份在窗格中运行、能读取 shell 内存的
程序不在防范范围内：它本就拥有 agent 的权限。

## 管理 agent

命令面板中的 **Agent…**（`show_agents`，默认未绑定）列出已连接的 agent。无论服务器是否运行都能打开，
READONLY 下也可用，因为它不向任何窗格写入。服务器关闭时，它显示几行文字，说明如何开启。否则显示：

- 一行端点，以及一行 `control` 和 `read` 范围；
- 每个已连接会话一行，最新的在前：客户端名称、会话编号（`#3`）、已连接时长、工具调用次数、上次调用
  距今多久，以及它拥有的窗格数；
- **断开所有 agent**。

每一行都适合面板的宽度。放不下的行先省略上次调用的时间，再用省略号缩短客户端名称，因此窗格数总会显示；
过长的端点也以同样方式缩短。

输入文字会筛选会话行。列表是打开页面时的一次快照；最近半秒内关闭的会话可能仍在列表中。

在会话行或 **断开所有 agent** 上按 Enter 或点击，会打开确认页，默认高亮“取消”。它说明后果：该 agent
的 SonicTerm 工具停止；其客户端（Claude Code、Copilot CLI）会显示服务器已断开，直到你在客户端中重新
连接，例如使用 `/mcp`；它的窗格保持打开；已经启动的命令继续运行。只有该页上的 **断开** 才会执行，
按 Enter 或点击均可；点击 **取消** 或页面之外会取消。
SonicTerm 随后再次查找该会话（已经离开的会话不做任何事），并像客户端挂断一样关闭其连接：正在运行的调用
以 `revoked` 结束，它的窗格变为孤立窗格，可用其令牌认领，服务器继续运行。**断开所有 agent** 会结束确认
时所有已连接的会话。该页面只显示自己的确认结果，不另外显示断开通知。

## 确认是否生效

- agent 的第一次工具调用开始时，会显示一次 `Agent connected: <name>`，其中是客户端报告的名称。只做
  初始化并列出工具的连接（例如 `claude mcp list`）不显示任何通知。
- 仍拥有自己创建的窗格的 agent 离开时，显示 `Agent disconnected: <name>; <n> pane(s) left without an agent`；
  不拥有窗格（从未创建，或重新连接后已被认领）的 agent 离开时不显示任何通知。名称由客户端自报，两个
  agent 可能同名。同时等待显示的通知至多八条，每次连接和断开都会在 `mcp` 下以 `info` 级别记录。
- 设置 `[logging] level = "info"` 后，日志会记录 `control server started`、
  `control server stopped` 和 `control level changed`。服务器无法启动时，总会在 `mcp`
  target 下记录一条警告。见 [日志](Logging-zh-CN)。
- 在服务器启动后打开的窗格中，`SONICTERM_CONTROL` 保存端点的路径或管道名。
- 桥接程序报告找不到端点时，检查 `enabled = true`，以及保存文件后是否运行了 **Reload Config**。
