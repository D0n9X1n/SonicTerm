# Themes

[简体中文](Themes-zh-CN)

### Theme files and selection

SonicTerm themes are TOML files. Bundled themes live in `assets/themes/`:

- `catppuccin-latte` (light)
- `catppuccin-mocha`
- `dracula`
- `github-light` (light)
- `gruvbox-dark-hard`
- `monokai-pro`
- `nord`
- `one-dark`
- `rose-pine-dawn` (light)
- `solarized-dark`
- `tokyo-night`
- `tokyo-night-day` (light)
- `wezterm`

Editable user themes live in:

```text
~/.sonicterm/themes/
```

Select a theme in `~/.sonicterm/sonicterm.toml`:

```toml
theme = "wezterm"
```

A name first checks `~/.sonicterm/themes/<name>.toml`, then bundled assets. A
path-like value is used directly. See [Configuration](Configuration) for config
reload rules.

### Follow the system

To follow the system's light and dark mode, name a theme for each:

```toml
theme = { light = "github-light", dark = "wezterm" }
```

Both names are required and resolve like a single name. SonicTerm uses the one for
the system's present mode at startup and switches every window when the mode changes.
A program that turned on color-scheme updates (DEC mode 2031) is told, as after any
theme change. If the new theme does not load, the present one stays and a
notification says why.

- On macOS and Windows the system reports its mode for apps.
- On Linux the desktop's settings portal reports it. Only an explicit dark preference
  is dark, because GNOME reports no preference for its light style. The first window
  can show the dark theme for a moment before the portal answers. Without the portal,
  the dark theme stays.

A theme chosen in the picker or with `apply_theme` stays for the session. The next
**Reload Config** follows the system again.

### Preview and switch themes

**Theme: Choose…** (`choose_theme`) in the command palette lists every bundled
theme and every `*.toml` theme in `~/.sonicterm/themes/`, light themes first,
then dark, each by name. A user theme replaces a bundled theme of the same name.
Each row shows the theme name and its kind, `light` or `dark` in English; the
live theme is marked `✓`. Typing filters the rows, so typing the kind as the row
shows it narrows the list to light or dark themes.

Moving the highlight with the arrow keys applies the highlighted theme live to
every window. Enter or a click keeps it for the session, and Escape or a click
outside restores the theme the picker opened with, even if that theme's file
changed or was deleted meanwhile. A file that does not parse is left out of the
list and named in the log. **Reload Config** while the picker is open closes it
and applies the theme `sonicterm.toml` names. The picker does not write
`sonicterm.toml`; to keep a theme across restarts, set `theme` there.

### Create and apply a theme

Copy the seeded default, edit it, select it, then reload:

```sh
cp ~/.sonicterm/themes/wezterm.toml ~/.sonicterm/themes/my-theme.toml
```

```toml
theme = "my-theme"
```

Run **Reload Config** after saving. SonicTerm re-reads the selected theme file on
every reload, so its name does not need to change.

An `apply_theme` keymap action can change the active theme for the current
session:

```toml
[[binding]]
keys = "super+shift+1"
action = { apply_theme = "nord" }
```

This action does not write `sonicterm.toml`. The next config reload uses the
theme named in that file. See [Keybindings](Keybindings) for binding syntax.

### Schema

A complete theme has this shape:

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
palette_bg = "#141617"  # optional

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

`appearance` accepts `light` or `dark`. It is a palette hint used when SonicTerm
derives UI colors such as hyperlink tint strength. Window transparency and
native materials belong to `[appearance]` in `sonicterm.toml`, not to the theme.

Use six-digit RGB strings in `#rrggbb` form. The TOML loader accepts any string. A color is
read one two-digit channel at a time, so a pair that is not hex draws as 0 while the other
channels keep their values, and a value that is not six characters after its `#` draws black. A
malformed `background` clears the window to black at the `[appearance]` `opacity`. A program's
color query (OSC 4, 10-12, 17, 19, the OSC 21 `cursor_text` key) answers the color drawn.
Missing required fields make the theme fail to parse. `colors.tab.hover_fg` is the only color slot with a schema
default; when omitted, it becomes `#d5c4a1`.

### Color application

| Slot | Current use |
| --- | --- |
| `background` | Terminal background and the base for application chrome; also the command palette's panel when the theme sets no `palette_bg` |
| `foreground` | Default terminal and application text |
| `cursor` | Cursor, link underline, and link tint source |
| `cursor_text` | Character under a block cursor, unless the pane's program set its own |
| `selection_bg` | Selection overlay, drawn at 50% alpha; a pane's program can set its own color, which keeps that 50% alpha; also the background of selected text in the palette and search fields |
| `selection_fg` | Selected text in the palette and search fields; a terminal selection keeps its glyph colors unless the pane's program set a selection foreground |
| `palette_bg` | Optional. Background of the command palette, exactly as the theme sets it; its query field is slightly darker. Left out, the palette uses `background` |
| `colors.ansi` | ANSI colors 0–7 and derived UI accents |
| `colors.bright` | ANSI colors 8–15 and derived UI accents |
| `colors.tab.bar_bg` | Background of the tab bar, the status strip, the integrated titlebar band and the search panel, used exactly as the theme sets it. SonicTerm derives no shade from the terminal background and applies no contrast filter, so pick a `bar_bg` on which `foreground` and `colors.tab.active_fg` read. |
| `colors.tab.active_bg` / `active_fg` | Active tab. `active_fg` also draws the bar, the label and the shortcut's key caps of the command palette's selected row; where it would be hard to read there, the label and the key names keep their usual color. A tab's close icon uses `active_fg` under the pointer, on a soft fill of the same color; while held, the icon takes the bar's background on an `active_fg` fill |
| `colors.tab.inactive_bg` / `inactive_fg` | Inactive tabs and separators; `inactive_fg` also draws a tab's close icon while the pointer is elsewhere on the tab |

Search uses `colors.ansi.yellow` for every match and
`colors.bright.green` for the current match. Both use `background` for the text
on top of the highlight.

Keep `colors.tab.hover_bg`, `colors.tab.hover_fg`, and
`colors.tab.close_button_fg` in custom files: the schema requires all except
`hover_fg`, although none affects rendering. The close icon takes its colors from
`active_fg`, `inactive_fg` and the bar's background, not from `close_button_fg`.

`accessibility.high_contrast = true` is applied after theme loading. It replaces
`foreground` with `#ffffff` and `background` with `#000000`, and sets the
`colors.tab` slots to white text on black: `bar_bg`, `active_bg` and
`inactive_bg` `#000000`, `hover_bg` `#333333`, `active_fg` and `hover_fg`
`#ffffff`, `inactive_fg` `#c0c0c0`. It ignores `palette_bg`, so the command
palette is black too. The ANSI, cursor and selection colors remain
from the theme.

### Reload and failure behavior

A successful reload applies the palette to every window and pane. It also
updates terminal OSC color replies and invalidates text and line caches so the
next frame uses the new colors.

At startup, a missing, unreadable, or malformed selected theme logs a warning
and falls back to bundled `wezterm`. During **Reload Config** or an
`apply_theme` action, a failed theme load logs the error and leaves the current
rendered theme active. A failure at startup or on a reload also shows a
notification; see [Configuration](Configuration#files-that-do-not-load).
