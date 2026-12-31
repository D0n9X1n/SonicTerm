# Configuration

[简体中文](Configuration-zh-CN)

### Files and lookup

SonicTerm uses one cross-platform config file:

```text
~/.sonicterm/sonicterm.toml
```

The first launch creates this file and seeds editable examples under
`~/.sonicterm/themes/` and `~/.sonicterm/keymaps/`.

Set `SONICTERM_CONFIG_DIR` to an absolute path to use that directory instead of
`~/.sonicterm` for the config file, themes and keymaps; an empty value is
ignored. It exists for diagnostic runs against a scratch copy of the config:
`HOME` stays unchanged, so the shell inside the terminal behaves as usual. Logs
have their own override, `SONICTERM_LOG_DIR` (see [Logging](Logging)).

`theme` and `keymap` accept either a name or a TOML path. A named value first
checks the matching user directory, then the bundled `assets/` directory. A
path-like value is used directly.

Unknown TOML keys are inert unless implemented. Runtime saves preserve them,
comments, and formatting. The Rust `Config` serializer is different: it retains
top-level unknown keys but loses comments, formatting, and nested unknown keys.

### Supported keys and defaults

#### Top level

| Key | Default | Behavior |
| --- | --- | --- |
| `theme` | `"wezterm"` | Selects a theme, or one for each system appearance: `{ light = "github-light", dark = "nord" }`. See [Themes](Themes#follow-the-system). |
| `keymap` | `"sonicterm-macos"`, `"sonicterm-windows"`, or `"sonicterm-linux"` | Selects the platform keymap. See [Keybindings](Keybindings). |
| `locale` | `""` | Selects `en`, `zh-CN`, or `ja`. Empty uses `SONIC_LOCALE`, then the OS locale, then `en`. |
| `quit_on_last_window_close` | `true` | Accepted for compatibility and ignored. SonicTerm exits when its last window closes, on every platform and whatever the value. |
| `tab_min_width` | `240` | Minimum width of one tab in logical pixels, so a short title such as `A` still gets a comfortable tab while the bar has room. It wins over a smaller `tab_max_width`, and the font/scale-derived readable minimum wins over it. When the tabs do not fit, they shrink below it, down to the readable minimum, before the bar shows an overflow selector, so it never moves the overflow threshold. Non-finite or non-positive values are ignored. |
| `tab_max_width` | `320` | Maximum width of one tab in logical pixels. Each tab sizes to its content, measured in the tab font: the `#N` index and process icon, the privilege marker, the title, and the command-status badge while it is shown. That width is clamped between `tab_min_width` and this maximum; a larger `tab_min_width` wins over a smaller maximum, and the font/scale-derived readable minimum wins over both. A title is cut, with `…` at a grapheme boundary, only when its tab reaches this maximum or the bar is full. When the tabs do not fit, the widest tabs shrink first to one common width, which may go below `tab_min_width` down to the readable minimum, so short titles stay whole; when even the readable minimum does not fit, the bar shows an active-tab segment and an overflow selector, and extremely narrow windows relax the minimum to retain both hit zones. While a tab is pressed or dragged, its close icon is held, or the pointer rests on the bar, a changed title, badge, privilege marker or program-status marker keeps the current tab widths; they update once the button is released and the pointer leaves the bar. A tab's close icon is drawn over the tab and changes no width. A config written by an earlier version still sets `tab_max_width = 240` and keeps that cap, so every tab is then 240 wide while the bar has room; remove the line or raise it to use the new default. Non-finite or non-positive values are ignored. Width-policy changes invalidate retained tab chrome even when terminal content is idle. |
| `tab_close_button_color` | unset | Accepted so that older files load; it has no effect. A tab's close icon takes its colors from the theme; see [Themes](Themes). |

#### `[tab_icons]`

Defaults live in code; this table is empty unless you override an icon. The starter
config includes only commented examples. See the [built-in mapping](Rendering-and-Fonts#tab-title-process-icons).

```toml
[tab_icons]
claude = ""
nvim = ""
```

Keys are exact executable names or built-in family keys. Both path separators
reduce to the basename; one login-shell `-` and one `.exe` suffix are removed,
and ASCII letters become lowercase. A process-name override wins over its family
key; otherwise the built-in icon applies. `folder` and `default` override the
known-directory and generic-terminal fallbacks. For example, `python` covers the
Python family, while `pip` can override only that executable.

Each value must contain one Unicode scalar. Empty or multi-scalar strings,
non-string values, whitespace, controls, ASCII letters/digits, `#`, `/` and `~`
are rejected. An empty normalized key is rejected. When several keys normalize
to the same name, all those entries are rejected. Each rejected entry emits a
warning; valid entries and unrelated settings still load. A non-table value for
`tab_icons` is a config parse error. Raw entries, including rejected ones, survive
config serialization.

Use **Reload Config** after editing the table. Once a tab's label has been
generated, it refreshes even while inactive. Unformatted restored or newly opened
tabs retain their text until their first normal title refresh. Removing an
override restores its default.
Raw launch titles, manual names, OSC 1 bodies and report-window titles are
preserved. Widths still follow the normal hover/drag hold until the bar is
released. Invalid entries are reported at startup and on reload.

#### `[font]`

| Key | Default | Behavior |
| --- | --- | --- |
| `family` | platform monospace | Primary font family. The default is the platform's own monospace face: `"Menlo"` on macOS, `"Cascadia Mono"` on Windows (Consolas where Cascadia Mono is not installed), and fontconfig's `"monospace"` on Linux. SonicTerm bundles no text face. The starter config leaves `family` commented out. When the config names no family and the platform default is missing, the face SonicTerm resolved for regular text in its place (Consolas when Cascadia Mono is absent) becomes the session's family, in memory only; nothing is written until **Save Current Settings**. Installed families are enumerated only the first time **Font: Choose Family…** opens. A family that is not installed falls back to that default, and the log names the miss and the face used instead once per process. Missing glyphs use the fallback chain, which reaches the bundled Symbols Nerd Font Mono for Powerline and Nerd Font icons before system fallback. |
| `fallback` | `[]` | Font families for characters the primary lacks, such as Chinese, Japanese or symbols: `["PingFang SC", "Hiragino Sans"]`. They are tried in this order, before the built-in fallbacks. A family that is not installed is skipped, and an error on the `config` target names it once per process. The cell size still comes from the primary family, or from the platform default when the primary is missing. |
| `features` | `[]` | OpenType features for every font, in HarfBuzz syntax: `"ss01"` turns one on, `"-calt"` turns one off, `"cv05=2"` picks a variant. `["-calt", "-liga"]` turns ligatures off. An entry that is not a feature is ignored and named once per process. |
| `size` | `13` | Font size in points. |
| `line_height` | `1.3` | Line-height multiplier. |
| `weight_scale` | `1.0` | Post-selection weight for all monochrome glyphs, including bold, italic, and fallback faces. Valid values are `0.5..=5.0`; other values become `1.0`. At a fixed size/DPI, cell metrics, bitmap dimensions, bearings, and advances do not change. Color artwork is unchanged. |
| `subpixel_aa` | `"off"` | LCD coverage order: `off`, `rgb`, or `bgr`. See the eligibility rules below. |

Font changes apply to terminal text and regular application text. Changes to
`family`, `size`, or `line_height` resize every visible pane and its PTY.
A reload applies `fallback` and `features` to every open window. The font
commands and **Save Current Settings** keep both keys as they are.
`weight_scale` keeps the existing metrics. `subpixel_aa` is effective only on
Windows when the configured backdrop is `opaque`, effective opacity is `1`, and
either the Windows software presenter is active or the GPU exposes dual-source
blending. Every other combination—including Mica, Acrylic, Tabbed, opacity below
`1`, unsupported GPUs, and non-Windows hosts—uses deterministic grayscale.
`off` preserves the alpha-max grayscale output; `rgb` maps logical red, green,
and blue coverage to matching display channels; `bgr` swaps red and blue.
For shaping and fallback details, see [Rendering and Fonts](Rendering-and-Fonts).

**Font: Choose Family…** (`choose_font_family`) enumerates the installed
monospace families on a worker thread the first time the picker opens and lists
them in the palette, with the live family marked `✓` at the right; typing filters them. Moving the highlight with the arrow keys applies the
highlighted family live to every window, Enter or a click keeps it for the session,
and Escape or a click outside restores the family the picker opened with. Rows are
drawn in the palette's own face; the terminal text previews the family. Before the
catalog is ready the picker lists only the live family. **Save Current Settings**
writes `[font] family` by the rule in [Saving current settings](#saving-current-settings).

#### `[window]`

| Key | Default | Behavior |
| --- | --- | --- |
| `cols` | `100` | Initial columns for a new window. |
| `rows` | `30` | Initial rows for a new window. |
| `padding_left` | `12` | Left content padding in logical pixels. |
| `padding_right` | `12` | Right content padding in logical pixels. |
| `padding_top` | `8` | Top content padding in logical pixels. |
| `padding_bottom` | `4` | Bottom content padding in logical pixels. |
| `decorations` | `true` | Accepted so existing files load, but nothing reads it. Use `titlebar` to choose the title bar. |
| `titlebar` | `"integrated"` on macOS and Windows | `"integrated"` paints one titlebar band with the window name centred beside the window buttons; a status line at the top shares it. `"native"` keeps the system titlebar on macOS. Windows terminal windows always use the integrated band: `"native"` is replaced at startup and on reload, with a warning in the log. Linux always uses its native titlebar. Read when a terminal window opens, so a change applies to windows opened afterwards. On macOS, **Toggle Integrated Titlebar** (`toggle_integrated_titlebar`) switches every open terminal window for the session; a window in full screen switches when it leaves full screen. The toggle is not saved: set `titlebar` here to keep a choice, and a reload sets it again for windows opened afterwards. Report windows always keep the system titlebar. Any other value fails the load. See [Integrated titlebar](#integrated-titlebar). |
| `warm_window_pool` | `1` | Target number of hidden child windows for fast tab tear-out. `0` disables the pool. Hardware rendering caps it at `5`; software rendering caps any nonzero value at `1`. On macOS, starting at `0` defers pressure monitoring until the pool is enabled. Setting `0` later keeps the existing monitor. Warnings pause refill; critical pressure releases unused spares. Refill can resume 30 seconds after maintenance processes a return to normal. The setting does not change. See [Memory](Memory). |

`cols` and `rows` set startup size and the fallback when no usable source window exists.
Such a window holds exactly that grid: once the fonts are measured, and while the window is still
hidden, it is resized for the real cell size, the padding, the tab bar, the status line and the
titlebar band. A grid larger than the screen has room for is cut down to it.
New and torn-out windows inherit the initiating window's logical client size,
including warm-pool adoption. Size is captured before deferred creation; later
focus changes do not replace it. Maximized/fullscreen state is not inherited.
A missing, minimized, or zero-size source uses the configured fallback. Destination
DPI, native minimums, and accepted resize dimensions still apply; moving a tab into
an existing window does not resize that window. Every native terminal window has a
hard, non-configurable minimum inner size equal to 30 columns by 10 rows. The
pixel floor is recomputed from the live font, DPI, padding, titlebar, and tab-bar
geometry, including after live font/padding reloads and tab-bar visibility
changes.

Grid dimensions are never allowed to allocate without bounds. Each axis is at
most `4096`, the visible grid is at most `524288` cells, and the complete grid
including history is at most `1048576` cells.

#### `[terminal]`

| Key | Default | Behavior |
| --- | --- | --- |
| `shell` | omitted | Shell for new panes. Windows tries `pwsh.exe` from `PATH`, registered PowerShell 7, the real Microsoft Store package, Windows PowerShell, then `cmd.exe`. Unix tries an executable `$SHELL`, the current user’s executable passwd shell, then `/bin/sh`. An explicit non-empty value wins. It is one program, never a command line; its arguments go in `shell_args`. |
| `shell_args` | `[]` | Arguments for the shell, one string each, such as `["-d", "Ubuntu"]` with `shell = "wsl.exe"`, or `["new", "-A"]` with `shell = "tmux"`. The program gets them as they are: no other shell splits, expands or unquotes them. Any value replaces the arguments SonicTerm adds by itself: the login flag on macOS, and the UTF-8 and link setup for PowerShell on Windows. New tabs, splits and windows use them; a command given with `-e` does not. |
| `term_program` | `"SonicTerm"` | `TERM_PROGRAM` for new child PTYs. `TERM_PROGRAM_VERSION` is SonicTerm’s version, except `term_program = "WezTerm"` advertises `20230712-072601`. |
| `scrollback` | `10000` | History rows per pane, at any width. `0` disables history. At most 250,000 are kept, and fewer when they need more memory than one pane may hold. |
| `keypad_mode` | `"auto"` | `auto` preserves negotiated legacy keypad mappings and OS-resolved digit text. Opt-in `numeric` makes keypad operators and Enter use normal text/Return rules regardless of DECKPAM, and navigation follows its logical key. Kitty input is unchanged. See [Keybindings](Keybindings). |
| `macos_option_as_alt` | `"none"` | macOS only: which Option keys act as Alt instead of composing characters. `"none"` keeps composed characters such as `∫`; `"left"`, `"right"` or `"both"` make that Option key send Alt chords (Meta-prefixed keys, or the Alt-modified key under the kitty keyboard protocol), which shells' Meta bindings and herdr's Alt bindings need. The other Option key keeps composing. Open windows follow a reload at once. The key parses on every platform and is ignored outside macOS, so one config file loads everywhere. Any other value fails the load. See [Keybindings](Keybindings). |
| `clickable_local_targets` | `true` | Allows validated local directories to open and files to be selected in their containing folder on every platform. Includes local file URIs and native-path OSC 8 links; web/mail links are independent. |
| `clickable_bare_names` | `true` | Allows contextual names to resolve against the exact pane’s trusted local working directory (OSC 7, OSC 9;9 or a `CurrentDir` URI). Separator-relative paths require that same trusted pane CWD. Neither resolves on the alternate screen, where a full-screen program may show several panes. It only works when `clickable_local_targets` is also `true`. |
| `clickable_path_max_chars` | `1024` | Longest auto-detected path candidate considered, counted in Unicode characters of the displayed candidate; longer candidates are ignored. Values are clamped to `1`–`1024`, so the default is the maximum. The 16 KiB logical-text cap, eight spaced parts, and 32 rows still apply, as does the scanner’s 4 KiB per-target cap. OSC 8 and file-URI destinations are not limited by it. Reloading a changed value revokes current path results. |
| `cursor_blink` | `false` | Blinks the cursor: drawn at its exact theme colour for 530 ms, then hidden for 530 ms. Each key, paste, IME event, focus gained or cursor move restarts it shown, and 15 s after the last one it rests solid, so an idle window draws no blink frames. Only a focused window whose cursor is visible, at the live view and not in read-only mode blinks; main and torn-out windows alike. A program that asks for a steady cursor (DECSCUSR 2, 4 or 6) is never blinked; a program cannot turn blinking on while this is `false`. |
| `cursor_shape` | `"block"` | Accepts `block`, `bar`, or `underline`. A program can choose another shape for its pane with DECSCUSR (`CSI Ps SP q`, as vim, nvim and herdr do); `CSI 0 SP q` and a terminal reset (RIS) restore this setting. |
| `cursor_animation` | `"none"` | `"smooth"` glides the cursor to its new cell over 90 ms, easing out, instead of jumping; its position and width move, its height follows the shape at once, and a block passes over text and recolours its glyph when it lands. It still jumps to another pane or screen, after a resize or font change, over a jump longer than half the pane, through sustained output (4 of the last 6 frames with no key, paste or IME event in 250 ms, so a typed character's echo still glides), while a synchronized update is open, under an overlay, and on the software presenters. Applies on reload. |
| `click_to_move` | `"any-prompt"` | Whether a plain left click inside a shell prompt marked with OSC 133 moves the shell's cursor there. `"any-prompt"` (as kitty) moves at every marked prompt: a click report when the prompt asks for `click_events`, else cursor keys. `"declared"` (as Ghostty) moves only at prompts that declare `click_events` or `cl`. `"off"` never moves. Clicks with Ctrl, Alt or Super, drags, multi-clicks and clicks that start a selection never move; Shift-click moves even while a program tracks the mouse. Any other value fails the load. See [Usage](Usage). |
| `copy_on_select` | `true` on Linux, `false` on macOS and Windows | Copies a selection as soon as the mouse button is released. On Linux it goes to the primary selection, which a middle-click pastes, and never touches the clipboard. macOS and Windows have no primary selection, so there it goes to the clipboard. A plain click, a blank selection and a program's own mouse drag copy nothing. Applies on reload. |
| `confirm_close` | `"running"` | When closing a pane, a tab or a window, or quitting, asks first. `"running"` asks only when a program other than an idle shell would end with it, `"always"` asks every time, and `"never"` closes at once. See [Usage](Usage) for what counts. Applies on reload. |
| `osc52` | `"allow"` | Whether programs may set the clipboard with OSC 52: `"allow"`, `"ask"` or `"deny"`. With `"ask"` each write waits for Allow on a consent page in the requesting pane's window, the same page reads use; Deny, Escape or two minutes without an answer drop it, Any change to `osc52` or `osc52_read` drops every program write not yet committed, approved or not, and on Windows cancels a pending reassertion; an approved write is also dropped when its pane closes or moves, its command changes or its window enters READONLY before it commits. With `"deny"` every write is refused before the clipboard is touched; the `clip` status segment shows `write denied`. Reads follow `osc52_read`. Use `"deny"` for panes that run untrusted remote programs. |
| `osc52_read` | `"ask"` | How an OSC 52 clipboard read (`52;<kinds>;?`) is answered: `"ask"`, `"allow"` or `"deny"`. `"allow"` sends the clipboard's text, at most 8 MiB, one ST-terminated reply per requested destination (`c` then `p` for `cp`). `"ask"` holds the read and opens a consent page in the requesting pane's window, naming its tab and pane by number: Allow sends the text as `"allow"` does, and Deny, Escape, a click outside the page or 120 s without an answer send an empty reply. The page opens only while that window is frontmost and the command palette is closed; it never raises a window or takes focus. `"deny"` drops reads silently. Changing `osc52` or `osc52_read` cancels every read still waiting or being read. The `clip` status segment shows `read refused` for every read. OSC 5522 reads follow the same policy (`deny` answers `EPERM`); see [Terminal IO and VT](Terminal-IO-and-VT). |
| `clipboard_write_limit_bytes` | `67108864` | Most decoded bytes one OSC 52 or OSC 1337 `Copy=:` write, or one OSC 5522 write transaction, may hold, in memory only; values above 536870912 (512 MiB) are clamped. A reload applies to writes that start afterwards, at most half the process clipboard staging budget. macOS refuses program writes over 512 KiB. |

A pane keeps the rows you ask for while they fit in about 24 MiB, which it shares with the
screen. A row of plain text costs about one byte per character, so 50,000 rows of ordinary output
fit. Rows with many colors, links or combining marks cost more. When the memory runs out, the oldest
rows go, the log says so once per pane, and the `history` segment of the status line shows
`History: trimmed`. See [Memory](Memory).

#### `[appearance]`

| Key | Default | Behavior |
| --- | --- | --- |
| `backdrop` | `"opaque"` | Accepts `opaque`, `mica`, `acrylic`, or `tabbed`. Windows applies the named DWM material on a best-effort basis. Linux normalizes every startup and explicit reload to `opaque`, warning once when another value is requested. macOS treats non-opaque values as alpha-capable windows; the Windows material names do not select a macOS material. |
| `opacity` | `1.0` | Terminal background opacity, clamped to `0.0..=1.0`. |
| `scrollbar` | `"auto"` | Accepts `auto`, `always`, or `never`. `always` is still hidden when there is no history to scroll. |
| `panel_padding` | `2.0` | Extra inner padding of the command palette in logical pixels, added to a base of 16. A small window can shrink the total to keep the selected row visible. Negative values act as `0`. |
| `software_render_mode` | `"auto"` | `auto` degrades when the adapter is software-rendered, `force` always degrades, and `off` never degrades. |

Software degradation lowers frame and animation cost. On Windows,
`software_render_mode = "force"` also makes new windows opaque because the
software presenter cannot composite transparency. If a non-opaque backdrop was
configured, SonicTerm logs a warning with the configured and applied values.
`auto` does not override the configured backdrop.

The scrollbar thumb can be dragged. Clicking its track moves one viewport.
`auto` shows it during scrolling, dragging, or pointer proximity to the pane’s
right edge.

#### `[render]`

| Key | Default | Behavior |
| --- | --- | --- |
| `alt_screen_bg_fill` | `"v2"` | Accepts `v1` or `v2` so existing files load, but nothing reads it. |

#### `[accessibility]`

| Key | Default | Behavior |
| --- | --- | --- |
| `high_contrast` | `false` | Replaces the active theme foreground with `#ffffff` and its background with `#000000`, and draws the tab bar as white text on black (see [Themes](Themes)). |
| `reduced_motion` | `false` | Parsed and retained, but currently has no presentation effect. |
| `strong_focus` | `false` | Doubles the thickness of the keyboard focus ring drawn around the focused status line segment. |

#### `[notifications]`

| Key | Default | Behavior |
| --- | --- | --- |
| `long_command` | `false` | Raises a desktop notification on every platform when a command that ran longer than `threshold_secs` finishes (OSC 133 shell integration), whatever `osc9` says. It has no source window, so no focus rule applies. See [Platform Integration](Platform-Integration) for the services each platform uses. |
| `threshold_secs` | `10` | A reported command duration must be greater than this value. |
| `long_command_cmdline` | `false` | Appends the command's text to the long-command notification, with control and format characters replaced by spaces and cut to 120 characters. The text comes only from an authenticated OSC 133 `C` (SonicTerm's shell integration) and is never evaluated; it is off by default because a command line can hold secrets. |
| `osc9` | `"app"` | Where program notifications (OSC 9 text, OSC 777 `notify` and kitty's OSC 99, which herdr's `delivery = "terminal"` sends) go: `"app"` shows SonicTerm's in-app notification in the pane's window, `"desktop"` also raises a desktop notification while that window is not focused (on macOS, while SonicTerm is not the active app, since macOS hides a banner from the active app), and `"off"` ignores them. herdr's terminal notifications need both herdr's `delivery = "terminal"` and `osc9 = "desktop"` here. Any other value fails the load. |
| `taskbar_progress` | `true` | Mirrors `OSC 9;4` progress to the Windows taskbar, the macOS Dock badge and the Linux launcher entry; see [Platform Integration](Platform-Integration). A reload that sets `false` clears every surface at once. |

#### `[status_line]`

The status line is a strip at the top or bottom of the window that shows SonicTerm's own state: what it detected under the pointer, which input modes are on, how far the focused pane is scrolled back, problems with SonicTerm itself, and its own memory. It shows only what SonicTerm knows and the shell prompt, tmux or the program cannot report. It is off by default.

| Key | Default | Behavior |
| --- | --- | --- |
| `enabled` | `false` | Shows the strip. **Toggle Status Line** (`toggle_status_line`, also in the View menu) changes it for the session. |
| `preset` | `"developer"` | Lists and segment defaults to start from: `"minimal"`, `"developer"` or `"diagnostics"`. |
| `left`, `center`, `right` | the preset's lists | Each list, when present, replaces that list of the preset. An id outside the catalog, an id listed twice, or an id this build does not implement fails the load. |
| `icons` | `"unicode"` | Symbols only: `"unicode"`, `"ascii"` or `"nerd"`. `nerd` uses the whole Unicode set, since this build defines no Nerd Font symbols for its segments; there is no per-glyph fallback. Segments have no tooltips; each has a plain-words spoken name and value for assistive technology. |
| `hide_sensitive` | `false` | Hides every sensitive segment, such as the link under the pointer, for screen sharing. **Toggle Status Line Sensitive Content** (`toggle_status_line_sensitive`) changes it for the session. |
| `clickable` | `false` | Lets a mouse click on a segment, or on the window name in the integrated titlebar, run its click, such as **Memory Usage** on `mem` or **Rename Window** on the name. While `false` a left click there does nothing: on a strip the press is still the strip's, and in the titlebar band it drags the window. Enter or Space on a focused segment, a screen reader's Click and a right-click work either way. **Toggle Status Line Clicks** (`toggle_status_line_clicks`) and the checklist's **Allow segment clicks** row change it in every window and write only this key to the config file at once; a failed write keeps the change for the session and says so. |
| `position` | `"top"` | The window edge the strip sits on: `"top"`, above the panes, or `"bottom"`, between the panes and the tab bar. Any other value fails the load. |
| `titlebar_segments` | `"right"` | What a top strip shows when it is an integrated titlebar band: `"right"`, the window name and the right list, or `"all"`, the name and every list. Any other value fails the load. |
| `font_scale` | `1.0` | The strip's text size as a share of the tab titles' size (the live terminal font size plus 1 pt), `0.3` to `1.0`, used exactly as written; the default matches the tab bar. Text in the integrated titlebar band, including a top strip merged into it, is always the terminal font's size, one point under the tab titles, whatever this is. It follows a Cmd+= zoom and the display scale. Any other value fails the load. The strip's height does not change, and the font family is the terminal's. |

The command palette changes the strip for the session in every window, as **Toggle Status Line** does: **Status Line: Move to Top** (`status_line_position_top`) and **Status Line: Move to Bottom** (`status_line_position_bottom`) move it and refit the panes once; **Status Line: Larger Text** (`increase_status_line_font_scale`) and **Status Line: Smaller Text** (`decrease_status_line_font_scale`) step `font_scale` to the next multiple of 0.05 within 0.3 to 1.0; **Status Line: Reset Text Size** (`reset_status_line_font_scale`) returns it to 1.0. Each action can be bound in the keymap. **Save Current Settings** writes `enabled`, `position` and `font_scale` by the rule in [Saving current settings](#saving-current-settings): a key already in the file is updated in place, even to its default, and an absent key is written only when the session differs from its default.

| `update_interval_ms` | `2000` | Sampling interval of sampled segments (memory), `500` to `60000`. |

A reload applies `enabled`, `hide_sensitive` or `clickable` only when that key's value in the file changed, so a session toggle survives unrelated reloads.

Presets in this build:

| Preset | `left` | `center` | `right` | Segment defaults |
| --- | --- | --- | --- | --- |
| `developer` | `mode`, `font`, `scroll`, `input`, `paste` | `window`, `link`, `sel` | `alerts`, `clip`, `health`, `glyphs`, `history`, `mem` | — |
| `minimal` | — | `window` | `alerts`, `clip`, `health`, `mem` | — |
| `diagnostics` | as `developer` | as `developer` | `alerts`, `clip`, `health`, `glyphs`, `history`, `cpu`, `frame`, `out`, `path_check`, `tab_mem`, `mem` | `mem.sparkline = true` |

Every segment except `mem` and `window` shows only while it has something to say, so an idle window shows only its name and `Mem: 412 MB`.

| Segment | Shows | Default priority | Default click |
| --- | --- | --- | --- |
| `alerts` | `Alerts: #2 #3`, the numbers of this window's tabs that need you, in tab order: a bell rang there, or a command that ran at least `min_secs` finished there (OSC 133 shell integration), while the tab was not active. More than four read `#2 #3 #5 #6 +2`; marks in other windows add `+1 window`. Alert marks add nothing to the tab title. The bell on a tab that rang shows whether or not this segment is listed (see [Usage](Usage#bell)); program-status icons remain independent. Visiting the tab clears its mark, and a bell or command end that happened while you were looking at the tab never marks it later. The spoken value names each source ("bell", "finished after 2m14s"); it never says a program is waiting for input. The `notify` source is accepted but marks nothing until SonicTerm parses program notifications; ConEmu OSC 9 subcommands such as `9;4` progress are never notifications. Kept when the window is narrow. | 990 | Goes to the next marked tab after the active one, wrapping, then to the next window with marks. |
| `clip` | For `hold_secs` after a program sent OSC 52 clipboard requests, what SonicTerm did with the last one and which tab sent it: `Clip: 2.10 KB by #2` (written), `Clip: ✗ failed by #2` (the native clipboard refused the write), `Clip: ⚠ write denied by #2` (`[terminal] osc52 = "deny"`), `Clip: ⚠ read refused by #2` (`osc52_read = "deny"`; no clipboard contents are sent), `Clip: ⚠ waiting for you by #2` (a read or an `osc52 = "ask"` write waits for its consent page; shown until it is answered, past `hold_secs`), or, dim, `refused (selection p)`, `refused (too large)` (over `clipboard_write_limit_bytes` decoded), `refused (invalid)` (malformed Base64) or `refused (busy)` (the clipboard staging budget, the 8 pending program writes, or the consent tickets are full). `×N` counts the requests the hold covers. The source reads `by another window` or `by a closed tab` when the tab is not in this window. It never shows clipboard text and does not claim the clipboard still holds what was written. Inside tmux the source is the tab running tmux. Refusals are logged at debug, at most one line per pane per second. | 760 | Goes to the source tab in its window. |
| `cpu` | `CPU: 14%`, SonicTerm's own CPU use (user plus system time of every thread; child processes excluded) over the last `update_interval_ms`. `core` makes 100% one busy core, as Activity Monitor's `% CPU` and `top`'s `%CPU` show it; `total` makes 100% every logical core, as Task Manager's `CPU` column shows it. It appears at `min_percent` and hides only after `hold_samples` consecutive samples below `min_percent × hide_ratio`. The first sample after enabling or waking shows nothing. The strip's own redraws are part of what it measures. Only in `diagnostics`. | 380 | Opens the Memory Usage report. |
| `frame` | `Frame: 4.1 ms · GPU`: the mean CPU-side time, from the start of collection to settlement, of the content frames this window presented in the last interval, and the presenter (`GPU`, `GPU (software)` for wgpu on a CPU adapter, or `GDI`, only on Windows). It is not GPU completion time. A frame counts only when it settled a change other than the strip or the cursor blink, so a blinking cursor in an idle shell reads as idle; a strip-only attempt that has to retry does not count, and a content attempt that retries counts once. The frame rate is in the spoken value. It never requests a frame to measure. With `always` an idle window reads `idle · GPU`. Only in `diagnostics`. | 360 | None. |
| `out` | `Out: 14.0 MB/s`, PTY output bytes received before parsing over the last interval, for the focused pane (`scope = "pane"`) or every pane of the window. Counting runs only while a shown strip lists `out`. A pane moved to another window keeps its count, so a move is never counted twice. Same hysteresis as `cpu`. Only in `diagnostics`. | 340 | None. |
| `path_check` | `Path check: 3s`: the oldest path probe or path open that has run past `show_after_ms`, timed from when the worker started it (queue wait is not counted), with `· 2 queued` while more checks wait behind it. While checks wait, it rechecks every `show_after_ms` until the queue drains. After every check ends and none waits it stays for `hold_ms`; a check that starts during the hold continues the display. Past `warn_after_secs` it turns amber with `⚠`, so a dead network volume shows a growing time. A check submitted to a stopped worker is not counted, and a stopped worker has no running check. Only in `diagnostics`. | 700 | None. |
| `tab_mem` | `Tab mem: 38 MB`: the terminal state SonicTerm keeps for the active tab's panes (grid, history, hyperlinks, inline media), as last charged by the 30 s retention pass. **It is not the program's memory.** It never measures a pane itself. When some pane's charge is older than two passes it reads `84 MB · 40s ago`; when a pane was never charged it hides, because no sum covers the tab. Only in `diagnostics`. | 330 | None. |
| `glyphs` | `Glyphs: ⚠ 3 missing`, dim: the number of distinct characters this window's presented terminal rows draw as boxes because no font SonicTerm can find covers them (the configured family, `font_dirs`, the built-in faces and the platform's system fallback all ran and none covered them). A character still waiting for fallback, one whose lookup failed, a glyph that rasterized nothing, a tile too large to place, whitespace, chrome text and rows not on screen are not counted; it counts characters, not cells. Past a cap (64 per row, 1,000 per window) it reads `≥ 1,000 missing`; when the unresolved set itself overflowed it reads `count capped`. Install a covering font or choose another `[font].family`; see [Rendering and Fonts](Rendering-and-Fonts). | 320 | Shows one notification listing up to 16 codepoints as `U+0378`, with the font hint; never writes the clipboard. |
| `health` | Only when something is wrong: `Config: ✗ line 12` (also `Theme:`, `Keymap:`) for the last failed load of each file, at startup or on a reload, kept until that file reloads cleanly; `Render: ⚠ software (GDI)`, `software adapter` or `software (forced)`; `GPU: ⚠ recovering`. | 950 | With a reload error, opens the config file; otherwise none. |
| `mem` | SonicTerm's own process memory without GPU memory where the OS separates it, `Mem: 412 MB`, in binary units with three significant figures, with `↑` or `↓` when it moved by at least 1% since the previous sample. Amber with `⚠` at `warn_mib`, red with `✗` at `critical_mib`. | 900 | Opens the Memory Usage report. |
| `mode` | Mode chips, drawn as bold colored text with no background and separated by spaces: broadcast input `⇶ 3` with its receiver count in the theme's `ansi.yellow`, `COPY` for copy mode and `MOUSE` when a program captured the mouse in the active tab title color. Each falls back to the theme foreground when it has less than 3:1 contrast against the strip background. | 800 | None. |
| `input` | Input SonicTerm refused or blocked for a pane in this window, for `hold_secs`: `Input: ✗ not sent (busy)` (the pane's input queue was full), `not sent (closed)` (its writer had stopped), `not sent (too large)` (over 16 MiB), `Input: ✗ write failed (3 not sent)` (the writer stopped on a native error with that many accepted writes undelivered), `Input: ⚠ paste refused` (`paste refused (2/5)` with broadcast: refused and attempted panes), dim `Input: ⊘ blocked (read-only)` (READONLY consumed a paste, drop or write; `blocked 2 panes` when it skipped broadcast receivers) or, on Windows, `Input: ✗ key not sent`. While the oldest accepted write to a pane has been outstanding for `held_after_ms`, `Input: ⚠ held 4s` shows its age, with `· 12.0 MB queued` from 1 MiB queued; it hides when the write completes. `held` states only that one accepted write has not completed: it never claims the program is hung or waiting, and inside tmux the writer is feeding tmux. `write failed` replaces `held`, and `held` outranks other records. Notifications are unchanged; no input bytes are kept, drawn, logged or spoken. Typing arms one check per pane per `held_after_ms`, which finds nothing outstanding and draws nothing. | 780 | None. |
| `link` | What detection found under the pointer, shown only while the open modifier is held (Cmd on macOS, Ctrl on Windows and Linux, the same key that underlines and opens a target), so ordinary hovering adds nothing to the strip: `Link: github.com/…`; for an OSC 8 link whose visible text names another host, or whose text or target carries userinfo, `Link: ⚠ evil.example ≠ bank.example` (a heuristic warning, not spoof protection); `Link: … · label not checked` when the text reaches the view's top or bottom row, passes 32 fragments or 2 KiB, so it was not read whole and is never reported as matching; for a local path, only a failed detection: `Path: ✗ ~/proj/src · not found`, or `Path: ⚠ … · blocked` with its reason. A path that resolves is already underlined and one still being checked shows nothing. | 600 | None. |
| `sel` | The size of what copying the window's selection (or copy mode's range) would put on the clipboard: `Sel: 3 lines`, or `Sel: 142 chars` for one line, counted with the copy's own rules (wrapped rows join, trailing padding and a detached right frame are dropped). A selection over 50,000 rows, or one whose walk would visit more than 200,000 cells, shows its exact row span instead: `Sel: 12,345 rows · count capped`. After `copy_to_clipboard` or copy mode's `y`/Enter it shows `Sel: ✓ copied` or, in red, `Sel: ✗ copy failed` for `copied_secs`, even when the copy cleared the selection. Copies a program makes with OSC 52 are not shown. The count is taken in the frame pass and reused until the selection's pane, endpoints, screen or scrollback eviction change; for copy mode's range, also until a row inside it changes. | 520 | Copies the window's selection; inert while a copy result is shown. |
| `paste` | `Paste: ⚠ raw` in amber when a paste into the focused pane would be unbracketed: bracketed paste is off, the pane is on its primary screen, and its shell reported a prompt with OSC 133 (see [Terminal IO and VT](Terminal-IO-and-VT)). A pane without OSC 133, or one running a command, never shows it. Its spoken value is "paste is unbracketed and may run lines": SonicTerm cannot know what the shell does with a newline. `cmd.exe` sends no OSC 133, so it never shows the warning even though its pastes always run line by line; PowerShell shows it only with a prompt that sends OSC 133. | 560 | None. |
| `ime` | Only an input-method problem: `IME: ⚠ discarded (copy mode)` for `hold_secs` after copy mode dropped a commit, or `IME: → search` / `IME: → palette` while a composition will commit to the search field or the command palette instead of the pane. An ordinary composition into the pane shows nothing. Where the platform reports no composition events (some Wayland setups), only the copy-mode warning can appear. Not in a preset. | 500 | None. |
| `scroll` | `Scroll: ↑ 340` while the focused pane is scrolled back. | 400 | Returns the pane to the bottom. |
| `window` | The window's name, `#2 Work`: the same text its native title shows, as last written to it, so a program's rapid retitles reach it at most four times a second. The `#N` is dim. Its centre sits on the window's midline; segments listed before it in the centre list run to its left, those after it to its right, and the group moves only as far as the side lists push it. With `hide_sensitive` a tab's title (which can hold a path or host) reads `SonicTerm`, in the drawn and spoken text; a name set with Rename Window stays. The native title is not redacted. On a narrow strip `#N` goes first, then the name shortens in the middle. | 700, protected | Opens **Rename Window**. |
| `history` | `History: trimmed` in amber after SonicTerm dropped rows from the focused pane's scrollback because its history passed the grid's memory budget; the spoken value gives the row count. Scrolling past the `[terminal] scrollback` limit, a clear, a resize or a lowered limit never shows it. It stays until a click on it, until you run **Clear Scrollback**, or until a program clears scrollback (`CSI 3 J`, as `clear` does in most shells), and shows again after a later trim. | 300 | Acknowledges the trim. |
| `font` | `Scale: 115%`: the live font size as a percent of the configured size, rounded to a whole percent, shown only while that is not 100%. The spoken value is "115 percent". Every preset that lists `scroll` puts it directly before `scroll`, so a zoomed, scrolled-back pane in copy mode reads `COPY | Scale: 115% | Scroll: ↑ 340`. The size is app-wide, so every window shows the same value. | 280 | Resets the font size (`reset_font_size`). |
| `zoom` | Opt-in. A `ZOOM` chip (bold text in the active tab title color, or the theme foreground under 3:1, no background), with no name, while a split pane of the active tab is zoomed to fill it. | 260 | Toggles pane zoom (`toggle_pane_zoom`). |
| `size` | Opt-in. `Size: 120×40`, the focused pane's columns and rows, for `hold_ms` after its grid was resized (a window resize, a split, a font-size or display-scale change). A pane's first frame, a new tab, a restored session, a tear-out and a focus change to another pane show nothing. | 80 | None. |

The memory figure starts from the one the Memory Usage report shows and leaves out GPU memory where the operating system separates it. On macOS it is the physical footprint (Activity Monitor's Memory column) minus the graphics memory charged to that footprint (`graphics in footprint` in the report's `GPU (OS)` row), never below zero; graphics memory not charged to the footprint was never in it. On Windows it is the private committed bytes (Task Manager's **Commit size** column), unchanged: DXGI reports video memory by segment group, not as a share of private commit, so SonicTerm cannot tell how much of the commit is graphics and subtracts nothing. On Linux it is the resident set (`top`'s RES), unchanged, because no graphics figure is available. The trend arrow, the sparkline, `warn_mib` and `critical_mib` all follow this figure. When the graphics query gives no figure, the footprint is shown as is. Child processes are not counted. A failed query shows `n/a`.

Each `[status_line.segment.<id>]` table takes:

| Key | Values | Behavior |
| --- | --- | --- |
| `show` | `"always"` or `"active"` | `always` keeps the slot with idle text (`n/a`, `bottom`, `normal`, `none`); `active` hides the segment when it has nothing to say. `alerts`, `clip`, `glyphs`, `input`, `path_check`, `tab_mem`, `link`, `paste`, `ime`, `history`, `font`, `zoom` and `size` accept only `active`. |
| `priority` | `0` to `1000` | Higher survives longer when the window is narrow. |
| `click` | `"default"`, `"none"` or an action name | `default` runs the segment's own click; `none` makes it inert; a keymap action that takes no arguments, such as `"show_memory_usage"`, runs for the clicked window. `paste`, `ime` and `size` take only `default` or `none`, both inert. A mouse click runs it only while `[status_line] clickable` is `true`. |

`[status_line.segment.window]` takes `number` (`true`); `false` leaves out the `#N`. `[status_line.segment.mem]` also takes `show_trend` (`true`), `sparkline` (`false`, `true` in `diagnostics`: eight dim cells of the last two minutes after the figure, each the largest sample of a wall-clock 15 s bucket, scaled between the drawn cells' smallest and largest; only completed buckets are drawn, so it changes only when a bucket ends, and a span with no sample, such as a covered window or a sleeping machine, stays blank), `warn_mib` (`1024`) and `critical_mib` (`2048`, at least `warn_mib`), each `1` to `1048576`. `[status_line.segment.sel]` also takes `copied_secs` (`2`, `1` to `10`), how long a copy result stays shown. `[status_line.segment.paste]` takes `paste` (`"when_off"`, the default, or `"never"`). `[status_line.segment.ime]` takes `hold_secs` (`8`, `1` to `60`), how long the copy-mode warning stays shown. `[status_line.segment.size]` takes `hold_ms` (`1500`, `250` to `10000`). `[status_line.segment.clip]` takes `hold_secs` (`10`, `1` to `600`). `[status_line.segment.path_check]` takes `show_after_ms` (`300`, `100` to `5000`), `hold_ms` (`1000`, `0` to `10000`) and `warn_after_secs` (`10`, `1` to `600`). `[status_line.segment.cpu]` takes `scale` (`"auto"`: `"total"` on Windows, `"core"` elsewhere), `min_percent` (`5`, `0` to `1000`), `hide_ratio` (`0.7`, `0.1` to `1.0`) and `hold_samples` (`2`, `0` to `10`). `[status_line.segment.out]` takes `scope` (`"pane"`, the focused pane, or `"window"`), `min_bytes_per_sec` (`1048576`, `1024` to `1073741824`), `hide_ratio` and `hold_samples` as for `cpu`. `[status_line.segment.glyphs]` takes `min_count` (`1`, `1` to `1000`), below which it hides, and `ignore_private_use` (`false`; `true` stops counting Private Use Area codepoints such as Nerd Font icons). `[status_line.segment.input]` takes `hold_secs` (`8`, `1` to `600`), how long a refusal or failure stays shown, and `held_after_ms` (`1500`, `250` to `60000`), how long an accepted write must stay outstanding before `held` shows. `[status_line.segment.alerts]` takes `min_secs` (`10`, `0` to `86400`) and `sources` (`["bell", "notify", "finished"]`; listing fewer turns the others off). Unknown keys under `[status_line]` and inside segment tables are ignored and logged once per load as one `sonicterm-cfg` warning that names them all.

Inside each list (left, center, right) a dim `|` is drawn centered between adjacent shown segments; none goes at a list's edge or between lists. A separator is not part of any segment, so a click or right-click on it does nothing and assistive technology never reads it, and fitting counts its width, so a dropped segment takes its separator with it.

When the window is too narrow, the strip first uses compact forms (memory drops its arrow and sparkline, `mode` drops `MOUSE`), then shortens a link's path in the middle, then drops whole segments, lowest priority first. Health errors, the broadcast chip and a link's destination host go last.

The strip is 0.6 times the tab bar's height, at least 20 logical pixels, and follows font zoom and display scale. It shares the tab bar's background, with a thin line only on its terminal side. Its text is centered vertically by the font's cap height in the part of the band outside that line. With `position = "top"` (the default) it sits above the panes, and its line is on its lower edge; in an [integrated titlebar](#integrated-titlebar) it is the titlebar band and its text centres on the window buttons' centre line; with `"bottom"` it sits between the panes and the tab bar, on the bottom edge when the tab bar is hidden, and its line is on its upper edge. Torn-out windows place it the same way. The top-right stack of the READONLY badge, the search bar and notifications starts below a top strip and below the titlebar band, so it never covers either. Turning it on or off, or a reload that changes `position`, resizes the panes once; a window opened with `[window]` `rows` keeps that many rows. A press or wheel over the strip never reaches a pane or the program. It appears in terminal windows only, not in the Memory Usage report.

#### Integrated titlebar

With `[window] titlebar = "integrated"` a terminal window has one top band instead of a system titlebar. It is drawn in the tab bar's background with a thin line on its terminal side, and the window name sits centred in it.

- **macOS:** the titlebar is transparent over the window's content, with the traffic lights where macOS puts them. The band is twice the traffic lights' centre tall, so its text and the lights share one centre line. The left list starts 8 pt after the zoom button.
- **Windows:** the window has no system frame and keeps its shadow. SonicTerm draws minimise, maximise/restore and close at the band's right as 46-pixel buttons with thin strokes. The strokes use the theme's text color. A hovered or pressed button gets the same faint neutral fill, and a held button's strokes quieten; close turns red with white strokes. An unfocused window draws the strokes in the band's quiet text color. A button acts when the press is released over it; moving off it cancels the press. Close closes the window as the system button does. The 6-pixel edge of a window that is not maximised resizes it, with the matching cursor. Resting the pointer on maximise shows the Windows 11 snap layouts flyout, as on a system titlebar; the button still highlights, and a click still maximises or restores. Windows 10 shows no flyout. Win+Arrow and Win+Z work on both. Screen readers see the three buttons as named buttons (Minimize, Maximize or Restore, Close) that a click action presses, whether or not the status line is shown.
- **Status line at the top:** the strip is the band, `max(button band, strip)` tall. It shows the window name and, with `titlebar_segments = "right"`, the right list. On Windows, where the window buttons are on the right, the right list moves to the band's left side in its configured order, after the left list when `titlebar_segments = "all"`; the name stays centred. Those side segments are drawn in the command palette footer's smaller size and the band's quiet text color, on the name's baseline, so the name is the band's largest and brightest text; cautions and failures keep their colors. Two adjacent side segments sit 16 pixels apart, plus their `|`, closer than the 20 pixels around the name and between lists. The quiet text color is the dim name color when it reads at 4.5:1 on the band, else the theme's secondary text, else its foreground, its `bright.white` or its active tab color, the first that reads at 4.5:1; else black or white. While the window is not focused, the name dims to that color too, as Windows dims an inactive title. macOS keeps the right list on the right. Every full-size text in the band is the terminal font's size, one point under the tab titles, whatever `font_scale` is. In the band the name outranks every other segment: a name too long for the window first hides the right segments, then drops `#N`, then shortens in the middle.
- **Status line at the bottom or off:** the band shows only the name, at least the strip's text height. A bottom strip keeps its place and leaves the name to the band.
- **Pointer:** a left press on empty band space drags the window. A double-click runs the system's titlebar action: macOS follows **Double-click a window's title bar to** (zoom by default, minimise, or nothing); Windows maximises or restores, using the system's double-click time. While `[status_line] clickable` is `true`, a press on a segment runs its click; while it is `false`, the default, a press on a segment, the window name included, is empty band space. A right press opens the segment checklist as on any strip. The release of a press the band took is never sent to a pane.
- **Full screen:** there are no window buttons, so the band holds only the strip, or nothing when the strip is off.
- **Native title:** the window's title is still set, so Mission Control, the taskbar, Alt+Tab, the Window menu and screen readers keep the name. On macOS its text is hidden in the integrated band.

A new window's size counts the band once, so `[window] rows` keeps its row count.

#### Choosing segments while SonicTerm runs

**Status Line: Choose Segments** (`choose_status_line_segments`), or a right-click on the strip, opens a checklist in the palette of that window. A right-click highlights the segment under the pointer, clickable or not, or the first row between segments; a right-click outside the strip does nothing, as before, and a right-click on the strip never reaches a pane or its program. On macOS a Control-click is not a right-click; use the command or a key binding. The command is allowed in READONLY panes.

The checklist lists **Show status line**, **Hide sensitive segments**, **Allow segment clicks**, every implemented segment under its group heading (Core, Pointer, Input, Display, Other tabs, Diagnostics, Program-reported; a group with no segment is not shown), and **Reset to configuration**. A shown segment has a check mark and names its list; a sensitive one is tagged `sensitive`, and `sensitive · hidden` while sensitive segments are hidden. Typing filters the segment rows by id and by localized name. Enter or a click toggles the highlighted row and keeps the page open; on a shown segment Left and Right move it to the neighbouring list (`right`, `center`, `left`), at the end of that list; Escape closes the page. Each change applies at once to every terminal window. **Allow segment clicks** is also written to the config file at once, as `[status_line] clickable`; every other row is a session choice until **Save Current Settings**.

Enabling a segment adds it to the list the active preset puts it in, else to its home list, after the file's segments on that side; disabling removes it wherever it is. Enabling a segment the file lists, after you disabled it, returns it to its place in the file: only segments the file does not list are appended. Moving a segment with Left or Right puts it at the end of the target list, even when that is the list the file gives it. These are session choices on top of the file, kept per segment, never as a copy of the lists: segments you did not touch follow the file's order, and the ones you placed follow them in the order you placed them. A reload keeps a choice unless the file changed what that choice is about: a hidden segment's choice only when the file adds or removes it, a placed segment's choice when the file adds, removes or moves it (a `preset` change counts for the segments it changes); `enabled` and `hide_sensitive` choices are dropped only when their own key changed. Reordering the file keeps every choice, a choice the file now satisfies is dropped, and a failed reload keeps everything. **Reset to configuration** drops every choice.

The strip does not keep the event loop awake: memory is sampled only while a terminal window that can draw frames shows `mem`, and a window redraws only when its strip's pixels change. On the hardware path such a frame damages only the strip's band, because the strip's glyphs and missing-glyph boxes are clipped to it; software rendering (including every GDI frame) and frames with an open overlay repaint the whole window as before.

#### `[status_line.accessibility]`

| Key | Default | Behavior |
| --- | --- | --- |
| `expose` | `true` | Exposes the strip to screen readers. The accessibility adapter is installed in every terminal window regardless; with `false` the window's tree has no status line group, and turning it back on restores the group without a new window. |
| `announce` | `["health", "alerts"]` | Catalog ids allowed to announce through the announcement node. `health` announces when it enters a warning or an error and once when it clears; `alerts` announces a new bell, notification or finished-command mark. Other segments never announce, and `mem`, `cpu` and the other figures are never live. |
| `announce_min_interval_ms` | `5000` | At most one announcement per segment in this many milliseconds, `1000` to `60000`; identical text is never repeated. |

An unknown id in `announce` or an interval out of range fails the load. Unknown keys in the table are ignored and named in the `[status_line]` unknown-keys warning.

#### `[logging]`

| Key | Default |
| --- | --- |
| `level` | `"warn"` |
| `max_file_size_mb` | `10` |
| `max_rotated_files` | `3` |
| `max_age_days` | `2` |
| `max_crash_dumps` | `10` |
| `max_crash_age_days` | `2` |
| `max_crash_bytes` | `10485760` |
| `max_breadcrumb_files` | `10` |
| `max_breadcrumb_age_days` | `2` |
| `max_breadcrumb_bytes` | `1048576` |

`level` accepts `error`, `warn`, `info`, or `debug`. Logging is initialized at
startup, so logging changes require a restart. For file locations, cleanup
rules, and diagnostics, see [Logging](Logging).

#### `[mcp]`

The local control server that agents such as Claude Code and Copilot CLI connect
to. It is off by default; while it is off nothing listens and no endpoint exists.

| Key | Default | Behavior |
| --- | --- | --- |
| `enabled` | `false` | Starts the server. Saving `true` and reloading starts it at once; saving `false` stops it, ends every connection and removes its endpoint. |
| `control` | `"agent"` | Which panes control tools may act on: `"off"` (none), `"agent"` (panes an agent created) or `"any"` (every pane). A reload that changes it drops every request already queued. Any other value fails the load. |
| `max_connections` | `4` | Connections the MCP server serves at once, 1 to 16 (other values are clamped). A reload that changes only this applies to new connections. |
| `isolation` | `"shared"` | What `"agent"` in `control` and `read` covers: `"shared"` (every agent's panes) or `"session"` (only panes the calling connection created). A reload that changes it drops queued requests and ends a running `wait_for`. Any other value fails the load. |
| `create_anchor` | `"any"` | Which panes `create_pane` may open a helper beside under `control = "agent"`: `"any"` (every pane) or `"agent"` (only a pane the agent may control). A reload that changes it drops queued requests. Any other value fails the load. |
| `program_status_text` | `false` | Whether `list_panes` includes each OSC 7501 program-status record's `id`, `app`, `title` and `msg` for panes the agent may read. Off lists only typed state, kind and progress. A reload that changes it revokes running calls. |
| `io_tap` | `false` | Allow a session to start capturing input and output on a readable pane. Captured bytes can include passwords. Changing this setting on reload revokes calls and stops active taps. |
| `read` | `"agent"` | Which panes read tools may see: `"agent"` (panes an agent created) or `"any"` (every pane). A config without the key reads only agent-created panes (before v1.4.5 it read every pane); a server started without it says so once in a notification and the log. A reload that changes it drops queued requests and ends a running `wait_for`. Any other value fails the load. |

A reload that leaves `[mcp]` unchanged keeps the server and its connections, so
a running `wait_for` continues. [MCP Server](MCP-Server) shows how to connect
an agent and what each tool does; the endpoints and their permissions are
described in [Platform Integration](Platform-Integration).

### Editing and reloading

Use **Edit sonicterm.toml** in the command palette to open the standard config
file. SonicTerm reads it at startup and when you run **Reload Config**. There is
no file watcher.

A reload always re-reads the selected theme and keymap files, even when their
names did not change. The following settings apply to existing windows:

- theme, keymap, and locale;
- font family, size, line height, weight, and LCD subpixel mode;
- content padding, opacity, scrollbar, and panel padding;
- cursor shape and blink;
- scrollback, keypad mode, and local-target policy, including the path length cap;
- tab width, warm-window target, software degradation, accessibility, and
  notification settings.

Some settings affect only objects created after the reload:

- `cols`, `rows`, `titlebar`, and the native `backdrop` affect new windows;
- `shell`, `shell_args` and `term_program` affect new panes;
- logging settings require a restart.

Platform capability normalization runs before a startup or reload config becomes
the session baseline. On Linux, an unsupported backdrop is therefore never stored:
existing state and every later warm, new, or torn-out window read `opaque` from the
normalized config. The warning appears once on the pass that changes the value;
normalizing the already-opaque result is silent.

Changing `backdrop` or `software_render_mode` can involve native window setup.
Restart SonicTerm when you need the complete native-window change, not only the
live renderer policy. A live `subpixel_aa` change invalidates and redraws the
presented frame without rebuilding fonts, raster tiles, or either atlas.

### Files that do not load

At startup, a config file with a mistake is not used: SonicTerm starts with the
defaults. On a reload it changes nothing, and the settings in use stay. Either way
the frontmost window shows a notification with the file's name, the line and the
reason, such as `sonicterm.toml, line 12: wrong type: string, expected f32`. It never
shows text from the file. The theme and keymap files are reported the same way, one
line for each file. The notification closes after five seconds, or as soon as a
reload loads every file. The [status line](#status_line)'s `health` segment and the
About window keep the error until that file loads. A check of `[status_line]` values
names the key instead of the line.

### Saving current settings

Save also writes `[font] family` when the file already names one, updating it in
place, or when the live family differs from the one the session started with, as
**Font: Choose Family…** changes it; an unchanged family is not added.

**Save Current Settings** writes the live font values in
`~/.sonicterm/sonicterm.toml`:

```toml
[font]
size = 13
weight_scale = 1.0
```

Save writes the live font size and effective `weight_scale`, preserving comments,
order, line endings, and every other key. It also writes the status line the
session shows, compared with the file on disk under the save lock: `[status_line]`
`enabled`, `hide_sensitive`, `clickable`, `position`, `font_scale`, and `left`, `center` and `right` as explicit lists,
by one rule: a key already in the file is updated in place whenever the session's
value differs from it, even when the new value is the default; a key absent from the
file is written only when the session's value differs from its default (for a list,
the preset's list). `preset` and
per-segment keys are never written, so a save that changed only the font adds no
`[status_line]` key, and a key edited in the file since the last reload is kept
when the session agrees with it. The saved document must load and resolve to
exactly what the session shows, or nothing is written. A list that is already an
array is edited in place, and Save removes items but never comments: the items that
stay keep their comments, and every comment of a removed item is kept as its own
line before the closing `]`, in its original order, even when the list becomes
empty. The written `[status_line]`
becomes the baseline for session choices, so every choice it now holds is dropped
and a following reload changes nothing. It saves no theme or other runtime state
and does not reload values that are already active.

If the file is missing, SonicTerm creates the starter file first. A
process-local lock and the persistent `sonicterm.toml.save.lock` sidecar prevent
two SonicTerm saves from running together. SonicTerm also compares the exact
file bytes again before replacement. A concurrent editor change, malformed
TOML, invalid font value, or lock conflict refuses the write. The existing file
and reset baselines remain unchanged, and an Error notification appears.

A successful save writes a temporary file in the config directory and replaces
the config atomically. An Info notification confirms the save. This guarantees
that readers see a complete old or new file; it does not guarantee survival of
a sudden power loss.

### Errors and recovery

At startup, an unreadable or malformed config logs a warning and uses defaults
so SonicTerm can still open. An invalid selected theme falls back to bundled
`wezterm`. An invalid selected keymap falls back to the bundled platform
keymap.

During **Reload Config**, an unreadable or malformed existing `sonicterm.toml`
leaves the entire current config active. A missing file loads defaults instead.
If the config itself parses but its theme or keymap fails, SonicTerm keeps the
current theme or keymap, logs the error, and
applies the other valid settings. A structurally valid keymap skips only
bindings whose action cannot be parsed; the other bindings remain active.
