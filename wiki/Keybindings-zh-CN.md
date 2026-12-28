# 快捷键

[English](Keybindings)

### Keymap 文件

SonicTerm 的 keymap 是 TOML 文件。内置文件位于 `assets/keymaps/`。用户可编辑
副本位于：

```text
~/.sonicterm/keymaps/
```

首次启动会写入 `sonicterm-macos.toml`、`sonicterm-windows.toml` 和
`sonicterm-linux.toml`。当前文件由 `~/.sonicterm/sonicterm.toml` 中的
`keymap` 决定。逻辑名称会先查找用户目录，再查找内置资产；名称可以包含点，
所以 `sonicterm-v1.2` 仍按名称处理。可移植别名 `keymap = "user"` 在每个平台上
都选择该平台可编辑的默认 keymap 文件。

绝对路径以及包含 `/` 或 `\` 的字符串会直接使用；Windows 盘符/UNC 路径和以
`.toml` 结尾（不区分大小写）的名称也按路径处理。`custom.toml`、`./custom`、
`../custom` 等相对显式路径以 SonicTerm 进程的工作目录为基准。

**Edit keymap.toml** 打开当前平台的默认用户文件。如果 `keymap` 指向其它文件，
请直接编辑那个文件。保存后执行 **Reload Config**。SonicTerm 没有 keymap 文件 watcher。

### 默认快捷键

macOS 的应用修饰键是 `Cmd`。Windows 和 Linux 使用 `Alt`，这样大多数
`Ctrl+<字母>` 可以继续交给 shell 和终端程序。表中的 `Alt` 快捷键也会占用 shell
原有的 Meta 快捷键。

| 功能 | macOS | Windows | Linux |
| --- | --- | --- | --- |
| 新建标签页 | `Cmd+T`、`Cmd+Shift+T` | `Alt+T`、`Alt+Shift+T`、`Ctrl+T` | `Alt+T`、`Alt+Shift+T`、`Ctrl+T` |
| 关闭当前 pane 或标签页 | `Cmd+W` | `Alt+W` | `Alt+W` |
| 下一个标签页 | `Cmd+Shift+]`、`Cmd+Right` | `Alt+Shift+]`、`Alt+Right` | `Alt+Shift+]`、`Alt+Right` |
| 上一个标签页 | `Cmd+Shift+[`、`Cmd+Left` | `Alt+Shift+[`、`Alt+Left` | `Alt+Shift+[`、`Alt+Left` |
| 切换到标签页 1–8 | `Cmd+1` … `Cmd+8` | `Alt+1` … `Alt+8` | `Alt+1` … `Alt+8` |
| 切换到最后一个标签页 | `Cmd+9` | `Alt+9` | `Alt+9` |
| 向右分屏 | `Cmd+D` | `Alt+D` | `Alt+D` |
| 向下分屏 | `Cmd+Shift+D` | `Alt+Shift+D` | `Alt+Shift+D` |
| 关闭 pane | `Cmd+Shift+W` | `Alt+Shift+W` | `Alt+Shift+W` |
| 切换 pane zoom | `Cmd+Shift+Z` | `Alt+Shift+Z` | `Alt+Shift+Z` |
| 向左/下/上/右切换 pane | `Cmd+Shift+H/J/K/L` | `Alt+Shift+H/J/K/L` | `Alt+Shift+H/J/K/L` |
| 向左/右/上/下调整 pane | `Cmd+Shift+方向键` | `Alt+Shift+方向键` | `Alt+Shift+方向键` |
| 广播到当前标签页 | `Cmd+Shift+B` | `Alt+Shift+B` | `Alt+Shift+B` |
| 广播到所有标签页 | `Cmd+Ctrl+Shift+B` | `Ctrl+Alt+Shift+B` | `Ctrl+Alt+Shift+B` |
| 进入 READONLY 模式 | `Cmd+[` | `Alt+[` | `Alt+[` |
| 复制选区 | `Cmd+C` | `Alt+C`、`Ctrl+Shift+C` | `Alt+C`、`Ctrl+Shift+C` |
| 粘贴 | `Cmd+V` | `Ctrl+Shift+V` | `Alt+V`、`Ctrl+Shift+V` |
| 增大字号 | `Cmd+=`、`Cmd+Shift+=`、`Cmd++` | `Alt+=`、`Alt+Shift+=`、`Alt++` | `Alt+=`、`Alt+Shift+=`、`Alt++` |
| 减小字号 | `Cmd+-` | `Alt+-` | `Alt+-` |
| 把字号重置为配置值 | `Cmd+0` | `Alt+0` | `Alt+0` |
| 新建窗口 | `Cmd+N` | `Alt+N` | `Alt+N` |
| 切换全屏 | `Cmd+Shift+F`、`Cmd+Enter` | `Alt+Shift+F`、`Alt+Enter`、`F11` | `Alt+Shift+F`、`Alt+Enter`、`F11` |
| 搜索 | `Cmd+F` | `Alt+F` | `Alt+F` |
| 命令面板 | `Cmd+Shift+P` | `Alt+Shift+P` | `Alt+Shift+P` |
| 快速选择 | `Cmd+Shift+Space` | `Alt+Shift+Space` | `Alt+Shift+Space` |
| 滚动一行 | `Cmd+Up`、`Cmd+Down` | `Alt+Up`、`Alt+Down` | `Alt+Up`、`Alt+Down` |
| 滚动一页 | `Cmd+PageUp`、`Cmd+PageDown` | `Alt+PageUp`、`Alt+PageDown` | `Alt+PageUp`、`Alt+PageDown` |
| 滚动到顶部或底部 | `Cmd+Home`、`Cmd+End` | `Alt+Home`、`Alt+End` | `Alt+Home`、`Alt+End` |
| 清除回滚历史 | `Cmd+K` | `Ctrl+Shift+K` | `Ctrl+Shift+K` |
| 重载配置 | `Cmd+R`、`Cmd+Shift+R` | `Alt+R`、`Alt+Shift+R` | `Alt+R`、`Alt+Shift+R` |
| 用键盘退出 | 5 秒内按两次 `Cmd+Q` | — | — |

macOS 中，第一次按 `Cmd+Q` 会显示 **Press ⌘Q one more time to quit**。
按键自动重复不会确认退出。提示会在 5 秒后失效。原生菜单中的
**Quit SonicTerm** 不需要第二次按键。仍有程序在运行时，两者都会改为在一个页面上询问，
该页面代替第二次按键；见[用法](Usage-zh-CN)。

已有的 keymap 文件保留它自己的绑定，因此清除回滚历史等新的默认快捷键，只有在你添加绑定后才会生效。
命令面板始终列出该操作。

Windows 特意不绑定 `Alt+V`；该组合键会继续发送给 PTY。请使用
`Ctrl+Shift+V` 粘贴。Linux 同时绑定 `Alt+V` 和 `Ctrl+Shift+V`。

命令面板提示来自当前 keymap 中第一个匹配的绑定。macOS 显示 `⌘⇧P` 等修饰键符号；
Windows 使用 `Win+Shift+P` 等名称，Linux 使用 `Super+Shift+P`。Windows/Linux 上的
Control 和 Alt 显示为 `Ctrl`、`Alt`。字面 `+` 按键会保留，例如 `Alt++`。
这只改变提示文本，不改变按键匹配或现有搜索别名。

命令标签、分组标题、占位符、空结果文本、重命名/颜色选择提示和底部提示随当前英文、中文或日文语言设置显示。
搜索匹配本地化标签、英文标签与别名，
以及当前快捷键提示。缺少翻译时回退到英文。语言或 keymap 重载会保留查询、光标、文本选区，
以及仍然匹配的已选命令；重命名文本和颜色选择保持不变。具体绑定动作保留参数的字面值。

命令面板是一个整体：上方为查询框，下方为列表，只有需要时才有页脚。查询框左侧有一个较淡的标记
（macOS 为 `⌘`，其他系统为 `>`），右侧显示 `Esc`；两者都不属于查询文本，较长的查询在它们之间滚动。
窗口很窄时，先省去 `Esc`，再省去标记，为查询留出空间。每行只有一行文字。快捷键在右侧，较淡的文字
可以说明你可能需要知道的内容：被你改名的标签页所在的文件夹，或以 `✓` 标记当前字体或主题。
空间不足时先截短这段文字，然后标签在快捷键之前以 `…` 结尾。在此无法运行的命令显示原因，不显示快捷键；
空间不足时先截短原因，窗口很窄时标签也会截短，以保留原因的开头。选中行使用柔和的底色，
这一底色始终与面板不同，文字颜色不变。

面板宽 620 逻辑像素、最高 440 逻辑像素，受窗口限制，且高度只与列表内容相当。行高 32 逻辑像素，
分组标题高 26 逻辑像素。较长的列表末尾会露出半行，这一行也可以点击。
窗口较矮时，面板先占用四周的空白，再缩小自身的内边距，最后省去页脚；只要窗口能容纳查询框和一行，
选中行就保持可见。窗口较窄时，面板先占用两侧的空白，再缩小两侧的内边距，
使每行都能显示标签的开头和旁边原因的开头。标题、快捷键、说明文字和页脚
比标签小一号。所有颜色取自当前主题，并保证标签对比度至少为 4.5:1、较淡文字至少为 3:1；
前景色达不到时，标签改用更强的白色或黑色。

查询为空时，列表以 **最近使用** 开头：最近从面板运行的命令，最新的在前，最多五条。所有窗口共用，
只在 SonicTerm 运行期间保留；运行过命令之前不显示。在此窗口无法运行的最近命令会被略去，每条最近命令
也仍保留在自己的分组中。切换过的标签页不会列在其中。其下的命令按固定分类顺序排列，每个分类有一个标题，
并保留分类内的相对顺序。输入查询后显示为一个没有标题的列表，按模糊匹配分数排序。

`↑` 和 `↓` 每次移动一行并在两端循环；`Page Up` 和 `Page Down` 按屏幕上的行数移动，到两端为止。
任何按键、滚轮或点击都不会选中标题。不可用命令仍可搜索；在该行按 Enter 不会执行动作，也不会关闭面板。
上下文来自面板附着的窗口，而不是其他窗口的标签页数量。缺少标签页、窗格、选区、方向相邻窗格，
以及 READONLY 限制都会显示原因。复制要求非空选区，且所选单元格及连接各行的自动换行仍然匹配；
解析器忙时暂时禁用复制，而不阻塞 UI。同值重绘保留有效选区，除非它改变了自动换行连接所选各行的位置。

重命名标签页或窗口，选择颜色、字体、主题或状态栏段，查看 agent，或确认某项操作时，页脚显示按键说明。
窗口名称被拒绝时，原因也显示在那里。普通的命令列表和标签页列表没有页脚。

**关于 SonicTerm** 没有默认快捷键。在面板中搜索 `about`、`SonicTerm`、`version` 或本地化关键词
（例如“关于”“版本”），从应用菜单中选择，或绑定 `show_about`。它会打开“关于”窗口，已打开时则聚焦该窗口；
显示内容见[使用](Usage-zh-CN)。在窗口中，macOS 上 `Cmd+Shift+C`、Windows 和 Linux 上 `Alt+Shift+C`
复制这些行，`R` 重新读取，`Esc` 关闭。READONLY 模式下也可使用，不会向终端发送输入。

**Agent…**（`show_agents`）没有默认快捷键，并在 READONLY 下允许，因为它不向任何窗格写入。它列出
已连接的 MCP agent，并且只有在确认页确认后才断开其中一个或全部；见 [MCP 服务器](MCP-Server-zh-CN)。

**将 SonicTerm 设为默认…** 仅作为面板命令提供，没有默认快捷键；内置键位表从不绑定它。
它的标签在各系统上写明会更改什么：macOS 为 **将 SonicTerm 设为脚本、可执行文件和终端链接的默认打开方式…**，
Linux 为 **将 SonicTerm 设为 Shell 脚本的默认打开方式…**，Windows 为
**在“默认应用”中选择 SonicTerm…**。搜索 `default`、`handler`、`terminal`、`open with`
或本地化关键词（例如“默认”“打开方式”）。按 Enter 不会更改任何内容：它会打开一个确认页，
列出受影响的每个类型、scheme 或页面，并带有 **应用** 和 **取消** 两行。默认高亮 **取消**；
↑ 和 ↓ 在两者之间移动，Enter 确认选择，Esc 取消。确认页只能用键盘操作，其余行不可选择。
结果显示在原窗口已有的绿色通知中，五秒后关闭。READONLY 模式下也可使用。参见
[用法](Usage-zh-CN#将-sonicterm-设为默认程序)。

**Go to Tab** 按标题或显示位置搜索附着窗口的实时标签页，READONLY 下也可用。选择跟随
标签页身份跨越重排和重命名，激活前再次验证。目标关闭或不再匹配时清空选择；移动选择或修改
查询前，Enter 不执行动作。同名/同位置的替代项不会继承选择。

**Rename Active Tab** 和 **Update Tab Color** 修改编辑器打开时处于活动状态的标签页，
即使按 Enter 前已切换到其他标签页也是如此。若该标签页已先关闭或移到其他窗口，Enter
只会关闭编辑器，不会重命名或改色任何标签页；关闭编辑器所在窗口也会关闭编辑器。名称
留空仍会恢复自动标题。

当标签页无法按字体/缩放推导的可读宽度全部放入栏中时，标签栏显示包含活动标签页的区段，
并在右侧显示溢出控件。点击控件会在同一窗口打开 **所有标签页**。搜索标题或位置，
使用方向键和 Enter，或点击行进行切换。现有的上一个/下一个和编号快捷键仍然有效；
切换后所选标签页会显示在栏中。极窄窗口以较小的点击区域保留活动标签页和溢出控件。
选择器为空时会说明没有可用标签页。在 READONLY 中通过指针打开选择器后，主窗口和子窗口都
由选择器接收键盘输入；Escape 关闭选择器但不退出 READONLY。

只有按下和释放都指向同一行且实时上下文仍允许执行时，面板行才会激活；最近命令的两行视为不同的行。
重排或关闭标签页不会把按住的点击重定向到替代标签页。点击外部在释放时关闭面板；
点击查询区域或标题不会执行动作。滚轮每格移动一行；触控板按手指移动的距离移动，每个行高一行。两者在
两端都不循环；模态面板拥有指针时不会把滚轮事件发送到终端。IME 组合输入期间不激活行。面板打开前已开始的终端、标签页、滚动条或分隔线
手势继续接收其配对释放事件。

标签页拖放使用可见标签在完整列表中的位置，而不是区段内位置。拖到可见区段末尾空隙会在该处插入；
拖到溢出控件会追加到完整标签列表末尾。普通点击该控件打开选择器，不开始标签拖动。

### 重命名窗口

`rename_window` 在当前窗口打开**重命名窗口**，没有默认快捷键。只编辑自定义名称；
Enter 去除首尾空白并保存，留空重置，Escape 取消。标题为 `#N Name`；没有名称时为
`#N` 加活动标签页的标题，窗口没有带标题的标签页时为 `#N SonicTerm`。支持 Unicode、输入法及已配置的粘贴快捷键；控制字符、
换行及去除首尾空白后超过 128 个 Unicode 标量值的名称会显示拒绝原因。
在 macOS 上，**编辑 > 粘贴**及 Cmd+V 也优先插入接收窗口的重命名编辑器，而非其搜索框，
并先于 READONLY 拒绝逻辑处理。输入法组合期间只接收粘贴操作，不插入文字；被拒绝或
不可读取的剪贴板内容绝不会转为终端输入。发往另一个窗口的粘贴不会修改此名称。编辑器始终
绑定原窗口，包括 READONLY 模式下也不会向 PTY 或广播目标发送内容。编号在进程内
唯一、永不复用且不持久保存；名称不随标签页或终端输出改变。系统列表可能隐藏或截断
标题；macOS Cmd+Tab 仍按应用切换。生命周期及各平台显示限制见[用法](Usage-zh-CN)。

### TOML 格式

Keymap 必须有 `[meta]`，并可以包含任意数量的 `[[binding]]`：

```toml
[meta]
name = "my-keymap"
version = "1.0"

[[binding]]
keys = "super+shift+p"
action = "open_command_palette"

[[binding]]
keys = "super+1"
action = { activate_tab = 0 }
```

按键名使用小写。修饰键按以下顺序规范化：

```text
super+ctrl+alt+shift+key
```

| 名称 | 含义 |
| --- | --- |
| `super` | macOS 上的 Command；Windows 和 Linux 上的 Super/Windows 键 |
| `ctrl` | Control |
| `alt` | macOS 上的 Option；Windows 和 Linux 上的 Alt |
| `shift` | Shift |

命名按键使用 `enter`、`backspace`、`tab`、`escape`、`space`、`up`、`down`、
`left`、`right`、`home`、`end`、`pageup`、`pagedown`、`insert`、`delete`、
`menu`、`pause`、`printscreen`、`scrolllock`、`numlock`、`capslock`，以及
`f1` 到 `f35`。可打印按键使用其字符。带 Shift 的 ASCII 标点也会匹配未移位写法，
因此系统报告为 `{`、`}` 或 `+` 的事件可分别匹配 `shift+[`、`shift+]` 或
`shift+=`；移位后的字面写法仍可作为别名。

快捷键匹配不区分大小写。同一组合键出现多次时，第一个匹配的 binding 生效。
没有 binding 的按键会发送给终端。Windows 有一个保留例外：即使把 `alt+v`
绑定到 `paste_from_clipboard`，它仍会发送给终端。

### Action

不带参数的 action 使用字符串。当前有效名称如下：

| 分组 | Action |
| --- | --- |
| 标签页 | `new_tab`、`close_tab`、`close_active_pane_or_tab`、`next_tab`、`prev_tab`、`activate_last_tab` |
| Pane | `split_right`、`split_down`、`close_pane`、`toggle_pane_zoom`、`resize_pane_left`、`resize_pane_right`、`resize_pane_up`、`resize_pane_down` |
| 剪贴板与导航 | `copy_to_clipboard`、`paste_from_clipboard`、`enter_copy_mode`、`enter_quick_select` |
| 字体 | `increase_font_size`、`decrease_font_size`、`reset_font_size`、`increase_font_weight`、`decrease_font_weight`、`reset_font_weight`、`save_current_settings`、`choose_font_family` |
| 主题 | `choose_theme` |
| UI | `toggle_tab_bar`、`toggle_status_line`、`toggle_status_line_sensitive`、`toggle_status_line_clicks`、`toggle_integrated_titlebar`、`status_line_position_top`、`status_line_position_bottom`、`increase_status_line_font_scale`、`decrease_status_line_font_scale`、`reset_status_line_font_scale`、`choose_status_line_segments`、`focus_status_line`、`rename_tab`、`update_tab_color`、`open_search`、`open_command_palette` |
| 窗口与应用 | `new_window`、`rename_window`、`move_tab_to_new_window`、`toggle_fullscreen`、`quit_app` |
| 文件与维护 | `edit_config_file`、`open_keymap_file`、`reload_config`、`check_for_updates` |
| Shell 导航 | `scroll_to_prev_prompt`、`scroll_to_next_prompt` |
| 回滚历史 | `clear_scrollback` |
| 诊断 | `show_memory_usage`、`copy_memory_report`、`show_about` |
| Agent | `show_agents` |

`clear_scrollback`（命令面板：“清除回滚历史”）丢弃活动窗格的历史及其中的图像并保留其屏幕，与程序发送
`CSI 3 J` 相同。仍有一部分在屏幕上的图像会保留。回看中的视图会回到实时输出。备用屏幕不保留历史，在那里它不起作用；在
READONLY 下也不起作用。

`focus_status_line`（命令面板：“聚焦状态栏”）默认未绑定，并在 READONLY 下允许，因为它只
移动焦点。它聚焦窗口状态栏中第一个可点击的段，没有可点击的段时聚焦第一个段；状态栏关闭或
为空时不做任何事。状态栏拥有焦点时，Left 和 Right 在段之间移动，Home 和 End 跳到第一个和
最后一个，Enter 或 Space 像鼠标点击一样点击该段，Escape 或 Tab 把焦点还给终端。其它按键
同样归还焦点，且不会发送到终端；按住按键时的重复输入只对方向键、Home 和 End 移动焦点，其余不起
作用；退出仍然可用。获得焦点时会结束正在进行的输入法组字；之后预编辑被抑制，组字提交被丢弃并归还
焦点。窗口失去焦点、切换标签页、关闭状态栏、获得焦点的段消失、在状态栏外按下任意鼠标键或打开段清单
时，焦点也会结束。点击某个段会先归还焦点再执行其动作，因此它打开的编辑框、命令面板或浮层会立即
接收按键和输入法。重新加载的 `strong_focus` 会作用于已画出的焦点环。获得焦点
的段周围画有焦点环；`[accessibility] strong_focus` 会将其加粗一倍。

`show_memory_usage` 与 `copy_memory_report` 默认未绑定。在内存占用报告窗口中，macOS 上
`Cmd+Shift+C`、Windows 和 Linux 上 `Alt+Shift+C` 复制整份报告，`R` 重新采样，`Esc` 关闭
窗口。这些按键由报告窗口自身处理，不会成为全局绑定；已打开的搜索框、输入法组字或 READONLY
模式会优先接收它们。复制、搜索、滚动、字号与命令面板在报告窗口中照常可用；关闭标签页和
关闭 pane 会关闭报告；新建标签页、新建窗口、配置与主题 action 在主终端窗口中执行；粘贴、
分屏、切换标签页与广播不起作用。这样打开的标签页会为其窗口请求键盘焦点（窗口最小化时先恢复），因此下一次按键会进入新标签页；在 Wayland 上由合成器决定，窗口改为请求注意。

带参数的 action 使用 inline TOML table：

```toml
[[binding]]
keys = "super+3"
action = { activate_tab = 2 }

[[binding]]
keys = "super+shift+h"
action = { focus_pane = "left" }

[[binding]]
keys = "super+shift+right"
action = { resize_pane = { dir = "right", amount = 10 } }

[[binding]]
keys = "super+pageup"
action = { scroll = "page_up" }

[[binding]]
keys = "super+shift+b"
action = { toggle_broadcast = { scope = "tab" } }

[[binding]]
keys = "super+shift+1"
action = { apply_theme = "nord" }

[[binding]]
keys = "shift+enter"
action = { send_text = "\n" }
```

`activate_tab` 从 `0` 开始。方向值是 `left`、`right`、`up`、`down`。
每个命名 resize action 会把 divider 移动 5%。`resize_pane.amount` 表示重复这个
5% step 的次数；`0` 不执行调整。滚动值是 `line_up`、
`line_down`、`page_up`、`page_down`、`to_top`、`to_bottom`。广播范围是
`tab` 和 `all_tabs`。

`send_text` 把文字输入活动窗格，与你键入相同；该窗格是广播源时，也输入各广播接收窗格。控制字符
使用 TOML 基本字符串的转义：`\n`、`\r`（Enter 发送的字节）、`\t` 和 `\u001b`（Escape）。
READONLY 下不发送任何内容。搜索打开时，该按键保持它在搜索中的含义，因此没有内容到达窗格。文字从不
写入日志，也不显示：命令面板把每段绑定的文字列为“发送文字”，旁边是它的按键。keymap 文件按原样
保存这段文字，因此不要把密码放在那里。

字号 action 每次调整 `1` point，并把当前字号限制在 `8..=48`。字重 action
每次调整 `0.25`，范围是 `0.5..=5.0`。Reset 会回到最近加载或保存的配置值。
字重与保存 action 默认没有快捷键，但可从命令面板执行。

### 选区与显式复制

普通拖动按 cell 选择。双击选择单词，三击选择整行。双击或三击后继续拖动时，
会按完整单词或整行扩展。双击宽符号（如 emoji 或全角标点）的任意一半，都会选中整个符号。

| 鼠标操作 | 结果 |
| --- | --- |
| 拖动保持在窗格上边缘或下边缘之外 | 滚动历史记录并继续选择，离边缘越远越快 |
| `Shift` + 单击 | 移动选区终点；没有选区时开始新的选区 |
| `Alt` + 拖动（macOS 上为 Option） | 选择矩形：每一行的相同列 |
| `Alt+Shift` + 单击 | 把选区变为以点击处为角的矩形 |
| 单击中键 | Linux：把 primary selection 粘贴到所点窗格 |

`[terminal] copy_on_select` 在松开按键时复制选区：在 Linux 上复制到 primary selection，默认开启；
在 macOS 和 Windows 上复制到剪贴板，默认关闭。

终端程序启用 mouse tracking 后，未加修饰键的左键 gesture 归该程序处理。
从 `Shift+左键` 开始可以把整个 gesture 交给 SonicTerm，在本地选择文字；此时总是开始新的选区。
`Shift` 也能取得中键单击。
Gesture owner 在按下鼠标时确定；拖动过程中改变 Shift 状态或程序的 tracking mode
不会转移 owner。

`copy_to_clipboard` 会复制仍然有效的显式选区。在 primary screen 中，复制成功后
选区仍保持高亮。在 alternate screen 中，写入剪贴板成功后会清除显式选区并立即
重绘窗口。如果剪贴板写入失败，有效选区会保留，用户可以重试。如果复制前所选
cell 或连接所选各行的自动换行已经变化，SonicTerm 会清除过期选区，并保持剪贴板不变。

### READONLY 与快速选择

`enter_copy_mode` 会在终端光标处进入 READONLY 模式。它阻止向该窗口终端发送新的用户输入，
也不会创建选区。READONLY 窗口不会接收广播输入。
滚轮只滚动本地视图，不发送鼠标报告或方向键；备用屏幕没有本地滚动历史。
即使终端程序启用了鼠标跟踪，新的鼠标按下和未按住按键的移动也留在本地处理。
文件拖放会被直接消耗，不向终端或广播接收端发送路径。

进入 READONLY 前已接受的按键仍向原目标发送重复和释放事件；先前开始的鼠标操作
也保留原来的释放目标。终端回复和焦点报告仍会到达 PTY。以下本地控制仍可使用：

| 按键 | READONLY 行为 |
| --- | --- |
| `Left` / `h` | 向左移动一个 cell |
| `Down` / `j` | 向下移动一行 |
| `Up` / `k` | 向上移动一行 |
| `Right` / `l` | 向右移动一个 cell |
| `w` / `b` | 移到下一个 / 上一个单词 |
| `0` / `$` | 移到行首 / 行尾 |
| `g` / `G` | 移到顶部 / 底部 |
| `Escape` | 退出 READONLY 模式 |

READONLY 还允许执行切换或激活标签页、切换 pane 焦点、打开搜索或命令面板、重命名窗口、检查更新、选择状态栏段、保存
当前设置的 keymap action。搜索框仍可编辑，也可使用已配置的粘贴快捷键；无论窗口可写还是处于
READONLY，搜索粘贴都不会发送给任何 PTY 或广播窗格。除本地文本框接管的输入外，未在上文列出的
其它已绑定 action 会被直接拦截，不执行，也不会发送给 PTY。

`enter_quick_select` 会标记窗格当前显示的行上的 URL、文件路径和 Git 哈希。向上回滚后，
标记的是屏幕上显示的历史内容，而不是其下方的实时屏幕。键入标记即可复制对应文字并关闭 overlay。
按 `Escape` 取消。

- **标记。**最多 26 个匹配项时用 `a` 到 `z`。更多时，离光标所在行最近的匹配项保留一个字母，其余用
  两个字母：第一个字母只留下以它开头的标记，`Backspace` 撤回它。最近的 676 个匹配项有标记。光标不在
  屏幕上时，以最底行为准。
- **路径**按可点击路径的同一套规则识别，但不检查磁盘：绝对路径、`~/`、`./`、`../`，以及带分隔符的相对
  路径，例如 `src/main.rs`。复制的路径不含行号和列号（`src/main.rs:12:5`）、包裹符号和句末标点。含空格的
  路径不会拼接。Windows 版本使用 Windows 语法，因此不标记 WSL 窗格中的 `/home` 路径。
- **Git 哈希**是 7 到 40 个（或 64 个）小写十六进制字符，且至少含一个 `0` 到 `9` 的数字。UUID、颜色、小数和
  文件名中的片段不算。
- **换行的文字。**被终端自动换到后续行的匹配项只有一个标记，位于其首字符处，复制时得到完整文字。程序自行
  断开的行不会拼接。可能延续到最上或最下显示行之外的匹配项没有标记，因为屏幕上只有它的一部分。

### 应用文本框

搜索、命令面板筛选及标签页/窗口重命名使用同一套单行编辑控制。只有应用文本框接管输入时，
以下精确组合键才生效：

| 按键 | 行为 |
| --- | --- |
| `Ctrl+A` | Windows：全选文本框内容；macOS/Linux：移到开头 |
| `Ctrl+E` | 移到结尾 |
| `Ctrl+B` / `Ctrl+F` | 向左 / 向右移动一个 Unicode 字符 |
| `Ctrl+H` / `Ctrl+D` | 向后 / 向前删除一个 Unicode 字符 |
| `Ctrl+W` | 删除左侧空白，再删除前一个连续非空白片段 |
| `Ctrl+U` / `Ctrl+K` | 删除开头到光标 / 光标到结尾 |
| `Left`、`Right`、`Home`、`End`、`Delete` | 标准光标移动和向前删除 |
| `Shift+Left`、`Shift+Right`、`Shift+Home`、`Shift+End` | 扩展文本选区 |

配置的复制和粘贴 action 作用于当前文本框。Windows 默认使用 `Ctrl+Shift+C` 和
`Ctrl+Shift+V`，不会新增全局 `Ctrl+V` 绑定。文本框没有选区时，复制不执行任何操作，
也不会复制下方终端的选区。复制保留文本框选区；剪贴板读取或写入失败时，文本和选区
保持不变。文本框打开时，Windows 的 `Alt+V` 被接管，但不粘贴，也不发送给终端，
即使该组合键绑定了 Paste；没有文本框接管时，其原有终端行为不变。

键入、通过校验的粘贴及 IME 提交会一次替换选中的范围。所有删除命令优先删除非空选区；
没有选区时，仍按下列规则执行。普通 Left/Right 将选区收起到开头/结尾，Home/End 移到
文本框边界，不扩展选区的移动会清除选区。仅移动选区不会重新搜索，也不改变当前匹配项。
语言、keymap 和上下文刷新保留同一文本框的选区；打开、关闭或重新设置文本框内容时清除选区。

单击文本框放置光标，Shift+单击扩展选区，拖动鼠标选择文本。选区和光标限制在文本框内。
移动光标或选区时，只要整个光标仍能放入可见区域，就保留上次实际显示的水平位置；用键盘
越过边缘时，只滚动到刚好露出光标。反向拖选不会让文字在静止的指针下移动。边缘字形簇
只显示一部分时，指针会吸附到最近且能完整显示光标的查询边界，距离相同时选择较早的边界。
拖到任一边缘外仍停在这些可见边界内，不会自动滚动。没有符合条件的边界时，操作仍由文本框
接管，但不改变选区。搜索图标、提示符和匹配计数不可选择。文字、预编辑、文本框模式、字体、
缩放、内边距、尺寸、位置或设备变化时，会重置保存的水平位置；搜索匹配计数变化也会重置。
手势始终属于原窗口和原文本框；取消后仍接管该次手势剩余的移动和释放，不会把半个点击发送给终端。

IME 预编辑只改变显示中的替换内容，提交后才修改文本；取消组字保留已提交文本和选区。
主窗口和子窗口都按实际显示的文本框光标定位候选窗口。匹配的几何信息尚未显示时，保留
上次候选窗口位置，不估算新坐标。重命名窗口先校验完整替换结果，通过后才修改文本框，
原有控制字符和长度限制不变。

带修饰键的 Backspace 遵循相应平台的文本框编辑约定：

| 平台 | 按键 | 行为 |
| --- | --- | --- |
| macOS | `Option/Alt+Backspace` | 删除到 AppKit 判定的前一个单词边界 |
| macOS | `Cmd+Backspace` | 删除行首到光标的内容，保留光标右侧文本 |
| macOS | `Ctrl+Backspace` | 删除前一个字素的一个规范分解成分 |
| Windows/Linux | `Ctrl+Backspace` | 删除左侧空白，再删除前一个连续非空白片段 |

Option 删除使用 AppKit 的纯字符串单词边界 API，而不是根据 `Ctrl+W` 的纯空白边界猜测
macOS 的标点和语言规则。光标位于末尾时，`foo/bar!!!` 会变成 `foo/`，`保留你好` 会变成
`保留`。原生 UTF-16 边界会精确转换为 UTF-8 光标；若边界落在代理对内部或超出光标，
则拒绝操作，不删除文本。
分解删除会把 `é` 和 `e` 后接组合锐音符两种写法都变成 `e`，把 `ấ` 变成 `a` 加组合抑扬符
（`U+0061 U+0302`）。结果保留规范分解形式，不会重新合成，也不改动其余文本。与 AppKit
一样，从组合 emoji 删除最后一个图形后，会保留前面的图形及末尾 `U+200D` 连接符；
下一次分解删除才删除该连接符。

普通 Backspace 也接受单独的 Shift，因此输入大写字母后立即删除仍能删掉一个字符。
命令修饰键组合必须精确匹配。额外的 Shift、Alt、Control 或 Super 不会继承其它删除快捷键，
Windows/Super 键也不会继承 macOS Command 的编辑语义。IME 正在组字时保留输入所有权，
不会把这些操作应用到已提交的文本框内容。

没有 SonicTerm 文本框接管输入时，这些按键保留终端编码；SonicTerm 不会猜测目标是
shell、Vim 还是 tmux。默认旧式模式下，Option/Alt+Backspace 发送 Meta-DEL（`ESC` 后接
`0x7f`），Ctrl+Backspace 发送 `0x08`（DECBKM 会对调 Backspace 与 Control-Backspace），
未绑定的 Cmd/Super+Backspace 保留为独立编码的组合键。已协商的 Kitty、MOK 和 Win32 输入
继续遵守各自协议。由终端应用决定这些字节执行何种删除或是否删除，不会统一重映射成
`Ctrl+W` 或 `Ctrl+U`。`Ctrl+<字母>` 同样继续发送给 PTY。

可打印输入来自操作系统的 `KeyEvent.text`，因此 Unicode 键盘布局以及 Option/AltGr
组合生成的字符会按系统结果插入。Super 以及普通 Control、Alt 或 Ctrl+Alt 命令组合不会
变成文本框内容。只有 Option/Alt 或 AltGr 生成的字符不同于布局解析出的未修饰按键时，
才会把它视为组合输入；上表中明确列出的 Control 编辑组合仍优先执行。在 macOS 上，
`[terminal] macos_option_as_alt` 可让左侧、右侧或两侧 Option 键作为 Alt：该键随后发送
带 Alt 的未修饰字符（`Option+B` 发送 `ESC b`），不再组合字符；另一个 Option 键仍然组合字符。

方向键、功能键等具名非文本按键始终保留终端协议编码，即使 macOS 在原生事件中
附带了私用区字符。这些字符既不会插入应用文本框，也不会作为 Kitty 关联文本上报。
空格、组合输入以及真正的私用区字符输入仍按文本处理。

### 数字小键盘

默认 `[terminal].keypad_mode = "auto"` 时，操作系统解析为数字字符的物理小键盘数字键
保持普通数字文本，即使 `ESC =` 已启用应用小键盘模式。运算符、Enter 和非文本小键盘
导航保留协商的应用小键盘映射。操作系统逻辑数字文本不等于直接测量硬件 NumLock。

如果 shell 启用了应用小键盘模式，却不接受其运算符或 Enter 序列，可显式选择普通数字
输入并重载配置：

```toml
[terminal]
keypad_mode = "numeric"
```

此设置仅覆盖旧式输入的 DECKPAM：运算符使用普通文本规则，小键盘 Enter 使用 Return
的修饰键/newline 规则，导航遵循操作系统逻辑按键。数字键不变。依赖独立旧式小键盘映射
的程序应保留 `auto`。设置适用于主窗口、子窗口和广播目标，不改变终端已保存的模式。
已协商的 Kitty 编码保持不变。

### 加载失败

启动时，如果 TOML 无效或缺少 `[meta]`，SonicTerm 会回退到当前平台的内置 keymap。
重载时遇到同样错误，会继续使用内存中的当前 keymap。结构正确的 keymap 会按 binding
处理错误 action：SonicTerm 记录 warning，只跳过该 binding，并保留其它 binding。每种情况都会
显示一条通知，写明文件名、行号和原因；被跳过的 binding 写明其 action 所在的行。见
[配置](Configuration-zh-CN#无法加载的文件)。
重载成功后，命令面板中的快捷键提示也会更新。
