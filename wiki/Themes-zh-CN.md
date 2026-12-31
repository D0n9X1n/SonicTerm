# 主题

[English](Themes)

### 主题文件与选择

SonicTerm 的主题是 TOML 文件。内置主题位于 `assets/themes/`：

- `catppuccin-latte`（浅色）
- `catppuccin-mocha`
- `dracula`
- `github-light`（浅色）
- `gruvbox-dark-hard`
- `monokai-pro`
- `nord`
- `one-dark`
- `rose-pine-dawn`（浅色）
- `solarized-dark`
- `tokyo-night`
- `tokyo-night-day`（浅色）
- `wezterm`

用户可编辑主题位于：

```text
~/.sonicterm/themes/
```

在 `~/.sonicterm/sonicterm.toml` 中选择主题：

```toml
theme = "wezterm"
```

使用名称时，SonicTerm 先查找 `~/.sonicterm/themes/<name>.toml`，再查找内置
资产。看起来像路径的值会直接使用。配置重载规则见 [配置](Configuration-zh-CN)。

### 跟随系统

要跟随系统的浅色和深色模式，请为每种模式各写一个主题：

```toml
theme = { light = "github-light", dark = "wezterm" }
```

两个名称都必须写，查找方式与单个名称相同。SonicTerm 启动时使用系统当前模式对应的主题，并在模式
改变时切换所有窗口。开启了配色方案更新（DEC 模式 2031）的程序会收到通知，与其它主题变化后相同。
如果新主题无法加载，当前主题保持不变，并有一条通知说明原因。

- 在 macOS 和 Windows 上，系统报告应用的外观模式。
- 在 Linux 上，桌面的设置 portal 报告它。只有明确的深色偏好才算深色，因为 GNOME 对浅色样式报告
  “无偏好”。portal 回答之前，第一个窗口可能短暂显示深色主题。没有 portal 时，保持深色主题。

在选择器中或用 `apply_theme` 选择的主题在本次会话中保持不变。下一次 **Reload Config** 会重新
跟随系统。

### 预览和切换主题

命令面板中的 **Theme: Choose…**（`choose_theme`）列出所有内置主题，以及
`~/.sonicterm/themes/` 中的所有 `*.toml` 主题：先浅色、后深色，各自按名称排序。
同名的用户主题会替换内置主题。每一行显示主题名和“浅色”或“深色”；当前主题标有
`✓`。输入文字可以筛选，输入“浅色”或“深色”可只看一类主题。

用方向键移动高亮时，高亮的主题会立即应用到所有窗口。按 Enter 或点击会在本次会话中
保留它；按 Escape 或点击面板外会恢复打开选择器时的主题，即使该主题文件在此期间被修改
或删除。无法解析的文件不会列出，日志会写明文件名。选择器打开时执行 **Reload Config**
会关闭选择器，并应用 `sonicterm.toml` 指定的主题。选择器不会写入 `sonicterm.toml`；
要在重启后保留主题，请在其中设置 `theme`。

### 创建并应用主题

复制初始主题，修改文件，选择它，再重载：

```sh
cp ~/.sonicterm/themes/wezterm.toml ~/.sonicterm/themes/my-theme.toml
```

```toml
theme = "my-theme"
```

保存后执行 **Reload Config**。每次重载都会重新读取当前主题文件，所以不需要修改
主题名称。

也可以通过 keymap 中的 `apply_theme` action 临时切换当前会话主题：

```toml
[[binding]]
keys = "super+shift+1"
action = { apply_theme = "nord" }
```

该 action 不会写入 `sonicterm.toml`。下次重载仍使用配置文件中指定的主题。
Binding 格式见 [快捷键](Keybindings-zh-CN)。

### Schema

完整主题使用以下结构：

```toml
name = "My Theme"
appearance = "dark"

[colors]
background = "#141617"
foreground = "#d5c4a1"
cursor = "#fabd2f"
cursor_text = "#141617"
selection_bg = "#3c3836"
selection_fg = "#d5c4a1"
palette_bg = "#141617"  # 可选

[colors.ansi]
black = "#1d2021"
red = "#fb4934"
green = "#b8bb26"
yellow = "#fabd2f"
blue = "#83a598"
magenta = "#d3869b"
cyan = "#8ec07c"
white = "#d5c4a1"

[colors.bright]
black = "#665c54"
red = "#fb4934"
green = "#b8bb26"
yellow = "#fabd2f"
blue = "#83a598"
magenta = "#d3869b"
cyan = "#8ec07c"
white = "#fbf1c7"

[colors.tab]
bar_bg = "#141617"
active_bg = "#141617"
active_fg = "#fabd2f"
inactive_bg = "#141617"
inactive_fg = "#928374"
hover_bg = "#1c1f20"
hover_fg = "#d5c4a1"
close_button_fg = "#ff5555"
```

`appearance` 可选 `light` 或 `dark`。SonicTerm 用它作为 palette 提示，推导 link
tint 强度等 UI 颜色。窗口透明度和原生材质属于 `sonicterm.toml` 中的
`[appearance]`，不属于主题文件。

颜色应使用六位 RGB 字符串 `#rrggbb`。TOML loader 会接受任意字符串。颜色按每两位一个通道读取，
不是十六进制的一对显示为 0，其余通道保持原值；`#` 之后不是六个字符的值显示为黑色。格式错误的
`background` 以 `[appearance]` 的 `opacity` 把窗口清除为黑色。程序的颜色查询（OSC 4、10-12、17、19
以及 OSC 21 的 `cursor_text` 键）回答实际绘制的颜色。缺少必需字段会导致主题解析失败。只有
`colors.tab.hover_fg` 有 schema 默认值；省略时为 `#d5c4a1`。

### 颜色应用

| 字段 | 当前用途 |
| --- | --- |
| `background` | 终端背景和应用 UI 的基础背景；主题未设置 `palette_bg` 时，也用作命令面板的底色 |
| `foreground` | 默认终端文字和应用文字 |
| `cursor` | 光标、link 下划线和 link tint 来源 |
| `cursor_text` | 块状光标下的字符，除非窗格中的程序设置了自己的颜色 |
| `selection_bg` | 选区 overlay，以 50% alpha 绘制；窗格中的程序可以设置自己的颜色，仍保持 50% alpha；也是命令面板和搜索框中选中文字的背景 |
| `selection_fg` | 命令面板和搜索框中选中的文字；终端选区保持字形自身颜色，除非窗格中的程序设置了选区前景色 |
| `palette_bg` | 可选。命令面板的底色，按主题设置的值原样使用；其中的查询框略深一些。省略时命令面板使用 `background` |
| `colors.ansi` | ANSI 颜色 0–7 和派生 UI accent |
| `colors.bright` | ANSI 颜色 8–15 和派生 UI accent |
| `colors.tab.bar_bg` | 标签栏、状态栏、集成标题栏带和搜索面板的背景，按主题设置的值原样使用。SonicTerm 不会从终端背景色推导更暗的颜色，也不做对比度筛选，因此请选择能让 `foreground` 和 `colors.tab.active_fg` 清晰可读的 `bar_bg`。 |
| `colors.tab.active_bg` / `active_fg` | 当前标签页。`active_fg` 也用于命令面板选中行的竖条、文字和快捷键键帽；如果在那里难以看清，文字和键名保持平常的颜色。指针在标签页的关闭图标上时，图标使用 `active_fg`，并带有同色的淡色底；按住时，图标使用标签栏背景色，底色为 `active_fg` |
| `colors.tab.inactive_bg` / `inactive_fg` | 非当前标签页和分隔线；指针在标签页其它位置时，关闭图标也使用 `inactive_fg` |

搜索的所有命中使用 `colors.ansi.yellow`，当前命中使用
`colors.bright.green`。两者上方的文字都使用 `background`。

自定义主题应保留 `colors.tab.hover_bg`、`colors.tab.hover_fg` 和
`colors.tab.close_button_fg`：除 `hover_fg` 外都为 schema 必需字段，尽管它们均不影响渲染。
关闭图标的颜色取自 `active_fg`、`inactive_fg` 和标签栏背景，而不是 `close_button_fg`。

主题加载后还会应用 `accessibility.high_contrast = true`。该设置把
`foreground` 改为 `#ffffff`、把 `background` 改为 `#000000`，并把 `colors.tab`
各字段改为黑底白字：`bar_bg`、`active_bg`、`inactive_bg` 为 `#000000`，`hover_bg`
为 `#333333`，`active_fg`、`hover_fg` 为 `#ffffff`，`inactive_fg` 为 `#c0c0c0`。
它忽略 `palette_bg`，因此命令面板也是黑色。
ANSI、光标和选区颜色仍来自主题。

### 重载与失败行为

重载成功后，palette 会应用到所有窗口和 pane。终端的 OSC 颜色回复也会更新。
SonicTerm 还会清除文字与行 cache，让下一帧使用新颜色。

启动时，如果所选主题不存在、不可读或 TOML 格式错误，SonicTerm 会记录 warning，
并回退到内置 `wezterm`。执行 **Reload Config** 或 `apply_theme` action 时，主题
加载失败会记录错误，并继续显示当前主题。启动或重载时的失败还会显示一条通知；见
[配置](Configuration-zh-CN#无法加载的文件)。
