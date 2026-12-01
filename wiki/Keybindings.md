# Keybindings

[简体中文](Keybindings-zh-CN)

### Keymap files

SonicTerm keymaps are TOML files. Bundled files live in `assets/keymaps/`.
Editable copies live in:

```text
~/.sonicterm/keymaps/
```

The first launch seeds `sonicterm-macos.toml`, `sonicterm-windows.toml`, and
`sonicterm-linux.toml`. The active file comes from `keymap` in
`~/.sonicterm/sonicterm.toml`. A logical name checks the user directory before
bundled assets; dots are allowed, so `sonicterm-v1.2` remains a name. The portable
alias `keymap = "user"` selects the editable platform-default file on every OS.

Absolute paths and strings containing `/` or `\` are used directly. So are
Windows drive/UNC paths and names whose suffix is `.toml` (case-insensitive).
Relative explicit paths such as `custom.toml`, `./custom`, and `../custom` are
anchored to SonicTerm's process working directory.

**Edit keymap.toml** opens the platform-default user file. If `keymap` names a
different file, edit that file directly. Run **Reload Config** after saving.
SonicTerm has no keymap file watcher.

### Default shortcuts

The macOS application modifier is `Cmd`. Windows and Linux use `Alt`, which
leaves most `Ctrl+<letter>` input available to shells and terminal applications.
The listed `Alt` chords can therefore replace shell Meta bindings.

| Action | macOS | Windows | Linux |
| --- | --- | --- | --- |
| New tab | `Cmd+T`, `Cmd+Shift+T` | `Alt+T`, `Alt+Shift+T`, `Ctrl+T` | `Alt+T`, `Alt+Shift+T`, `Ctrl+T` |
| Close active pane or tab | `Cmd+W` | `Alt+W` | `Alt+W` |
| Next tab | `Cmd+Shift+]`, `Cmd+Right` | `Alt+Shift+]`, `Alt+Right` | `Alt+Shift+]`, `Alt+Right` |
| Previous tab | `Cmd+Shift+[`, `Cmd+Left` | `Alt+Shift+[`, `Alt+Left` | `Alt+Shift+[`, `Alt+Left` |
| Activate tabs 1–8 | `Cmd+1` … `Cmd+8` | `Alt+1` … `Alt+8` | `Alt+1` … `Alt+8` |
| Activate last tab | `Cmd+9` | `Alt+9` | `Alt+9` |
| Split right | `Cmd+D` | `Alt+D` | `Alt+D` |
| Split down | `Cmd+Shift+D` | `Alt+Shift+D` | `Alt+Shift+D` |
| Close pane | `Cmd+Shift+W` | `Alt+Shift+W` | `Alt+Shift+W` |
| Toggle pane zoom | `Cmd+Shift+Z` | `Alt+Shift+Z` | `Alt+Shift+Z` |
| Focus pane left/down/up/right | `Cmd+Shift+H/J/K/L` | `Alt+Shift+H/J/K/L` | `Alt+Shift+H/J/K/L` |
| Resize pane left/right/up/down | `Cmd+Shift+Arrow` | `Alt+Shift+Arrow` | `Alt+Shift+Arrow` |
| Broadcast to current tab | `Cmd+Shift+B` | `Alt+Shift+B` | `Alt+Shift+B` |
| Broadcast to all tabs | `Cmd+Ctrl+Shift+B` | `Ctrl+Alt+Shift+B` | `Ctrl+Alt+Shift+B` |
| Enter READONLY mode | `Cmd+[` | `Alt+[` | `Alt+[` |
| Copy selection | `Cmd+C` | `Alt+C`, `Ctrl+Shift+C` | `Alt+C`, `Ctrl+Shift+C` |
| Paste | `Cmd+V` | `Ctrl+Shift+V` | `Alt+V`, `Ctrl+Shift+V` |
| Increase font size | `Cmd+=`, `Cmd+Shift+=`, `Cmd++` | `Alt+=`, `Alt+Shift+=`, `Alt++` | `Alt+=`, `Alt+Shift+=`, `Alt++` |
| Decrease font size | `Cmd+-` | `Alt+-` | `Alt+-` |
| Reset font size to config | `Cmd+0` | `Alt+0` | `Alt+0` |
| New window | `Cmd+N` | `Alt+N` | `Alt+N` |
| Toggle fullscreen | `Cmd+Shift+F`, `Cmd+Enter` | `Alt+Shift+F`, `Alt+Enter`, `F11` | `Alt+Shift+F`, `Alt+Enter`, `F11` |
| Search | `Cmd+F` | `Alt+F` | `Alt+F` |
| Command palette | `Cmd+Shift+P` | `Alt+Shift+P` | `Alt+Shift+P` |
| Quick-select URLs | `Cmd+Shift+Space` | `Alt+Shift+Space` | `Alt+Shift+Space` |
| Scroll one line | `Cmd+Up`, `Cmd+Down` | `Alt+Up`, `Alt+Down` | `Alt+Up`, `Alt+Down` |
| Scroll one page | `Cmd+PageUp`, `Cmd+PageDown` | `Alt+PageUp`, `Alt+PageDown` | `Alt+PageUp`, `Alt+PageDown` |
| Scroll to top or bottom | `Cmd+Home`, `Cmd+End` | `Alt+Home`, `Alt+End` | `Alt+Home`, `Alt+End` |
| Reload config | `Cmd+R`, `Cmd+Shift+R` | `Alt+R`, `Alt+Shift+R` | `Alt+R`, `Alt+Shift+R` |
| Quit from keyboard | Press `Cmd+Q` twice within 5 seconds | — | — |

On macOS, the first `Cmd+Q` displays **Press ⌘Q one more time to quit**. Auto-repeat
does not confirm the quit. The prompt expires after 5 seconds. The native
**Quit SonicTerm** menu item quits immediately.

Windows deliberately does not bind `Alt+V`; that chord continues to the PTY.
Use `Ctrl+Shift+V` for paste. Linux binds both `Alt+V` and `Ctrl+Shift+V`.

Command-palette hints come from the first matching binding in the live keymap.
macOS displays modifier glyphs such as `⌘⇧P`; Windows uses names such as
`Win+Shift+P`, and Linux uses `Super+Shift+P`. Control and Alt use `Ctrl` and
`Alt` on Windows/Linux. Literal `+` keys remain visible, for example `Alt++`.
This changes hint text only, not key matching or existing search aliases.

Command labels, placeholders, empty-state text, rename/color-picker prompts,
and footer hints follow the active English, Chinese, or Japanese locale. Search
matches localized labels, English labels and aliases, and live shortcut hints.
Missing translations fall back to English. Locale or keymap reload preserves
the query, caret, text selection, and selected command when it still matches;
rename text and color-picker selection remain unchanged. Concrete bound actions retain their
literal arguments.

Command rows allocate 25 logical pixels plus 16 pixels for details, with an
8-pixel row gap and 12-pixel horizontal text insets. Label and subtitle form a
vertically centered block with a 4-pixel internal gap. At the 13/12-pixel font
sizes, this leaves equal 6-pixel top and bottom em-box margins. The footer is 42 pixels
high with symmetric 18-pixel insets; the preferred panel height is 440 pixels,
still limited by the viewport. Category/availability subtitles and the footer
use the existing native font one point smaller than the command label. Subtitles,
shortcut hints, and footer text are dimmed; command label size stays unchanged.

With an empty query, commands appear in a fixed category order, preserving their
relative order inside each category. A typed query retains fuzzy-score ranking.
Each command row shows its category and, when disabled, its reason. Unavailable
commands remain searchable; Enter on one keeps the palette open without
executing it. Context follows the palette's attached window, not another
window's tab count. Missing tabs, panes, selection, focus neighbors, and READONLY
restrictions are reported. Copy requires a nonempty selection whose cells, and
the automatic wraps joining its rows, still match; a busy parser temporarily
leaves Copy disabled rather than blocking the UI. Same-value repaints preserve
valid selections unless they change where automatic wrapping joins the selected
rows.

**About SonicTerm** has no default shortcut. Search `about`, `SonicTerm`,
`version`, or their localized equivalents in the palette, choose it from the app
menu, or bind `show_about`. It opens the About window, or focuses it when it is
already open; see [Usage](Usage) for what it shows. Inside it, `Cmd+Shift+C` on
macOS or `Alt+Shift+C` on Windows and Linux copies the rows, `R` reads them again,
and `Esc` closes it. It is available in READONLY mode and does not send input to
the terminal.

**Agents…** (`show_agents`) has no default shortcut and is allowed in READONLY,
because it writes nothing to a pane. It lists the connected MCP agents and
disconnects one, or all, only after a confirm page; see [MCP Server](MCP-Server).

**Set SonicTerm as Default…** is a palette-only command with no default
shortcut; the bundled keymaps never bind it. Its label names what it changes on
each OS: **Set SonicTerm as Default for Scripts, Executables and Terminal
Links…** on macOS, **Set SonicTerm as Default for Shell Scripts…** on Linux, and
**Choose SonicTerm in Default Apps…** on Windows. Search `default`, `handler`,
`terminal`, `open with`, or their localized equivalents. Enter does not change
anything: it opens a confirmation page listing every type, scheme or page
affected, with **Apply** and **Cancel** rows. Cancel is highlighted first;
↑ and ↓ move between the two, Enter chooses, and Esc cancels. The page is
keyboard only, and nothing else on it can be selected. The result appears in the
originating window's existing green notification, which closes after five
seconds. The command is available in READONLY mode. See
[Usage](Usage#choose-sonicterm-as-the-default).

**Go to Tab** searches live tabs in the attached window by title or displayed
position, including in READONLY. Selection follows tab identity across reorder
and rename, and is revalidated before activation. A closed or no-longer-matching
target leaves no selection; Enter does nothing until you move or edit the query.
A replacement at the same title/position never inherits selection.

**Rename Active Tab** and **Update Tab Color** change the tab that was active
when the editor opened, even if another tab becomes active before Enter. If
that tab closed or moved to another window first, Enter only closes the editor
and renames or recolors nothing; closing the editor's window closes the editor.
A blank name still restores the automatic title.

When tabs no longer fit at the font/scale-derived readable width, the strip
shows a segment containing the active tab and a right-edge overflow control.
Click the control to open **All tabs** in the same window. Search a title or
position, use arrows and Enter, or click a row to switch. Existing next/previous
and numbered shortcuts still work; switching reveals the chosen tab. Very
narrow windows retain the active tab and the overflow control with smaller hit
zones. An empty selector explains that no tabs are available. A selector opened
by pointer in READONLY owns its keyboard input in both main and child windows;
Escape closes it without leaving READONLY.

Palette rows activate only when press and release identify the same entry and
its live context still permits execution. Reordering or closing a tab cannot
retarget a held click to a replacement. Clicking outside dismisses on release;
query-field clicks do not execute. Wheel input moves selection without wrapping
at either end and never reaches the terminal while the modal owns the pointer.
IME composition suppresses row activation. A terminal, tab, scrollbar, or divider
gesture that began before the palette opened keeps its paired release.

Tab drops use the visible tabs' absolute positions, not positions within the
segment. Dropping in the trailing visible gap inserts there; dropping a dragged
tab on the overflow control appends to the complete tab list. Ordinary clicks
on that control open the selector instead of starting a tab drag.

### Rename Window

`rename_window` opens **Rename Window** in the current window; it has no default
shortcut. Edit only the custom name, then Enter trims and saves, blank resets,
and Escape cancels. The title is `#N Name`; without a name it is `#N` and the
active tab's title, or `#N SonicTerm` when the window has no titled tab.
Unicode/IME and the configured paste shortcut are supported; controls, line breaks,
and names longer than 128 trimmed Unicode scalar values show rejection feedback.
On macOS, **Edit > Paste** and Cmd+V also insert into the receiving window's rename
editor before its search field or READONLY rules. Paste during IME composition is
consumed without insertion; rejected or unavailable clipboard text never becomes
terminal input. A paste directed at another window does not edit this name.
The editor remains bound to its original window and sends nothing to PTYs or
broadcast targets, including in READONLY. Numbers are process-local, never reused,
and not persisted; window names do not follow tabs or terminal output. OS lists
may hide or truncate titles; macOS Cmd+Tab remains application-level. See
[Usage](Usage) for lifecycle and platform display details.

### TOML syntax

A keymap needs a `[meta]` table and zero or more `[[binding]]` tables:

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

Key names are lower case. Modifiers are normalized in this order:

```text
super+ctrl+alt+shift+key
```

| Name | Meaning |
| --- | --- |
| `super` | Command on macOS; the Super/Windows key on Windows and Linux |
| `ctrl` | Control |
| `alt` | Option on macOS; Alt on Windows and Linux |
| `shift` | Shift |

Named keys use `enter`, `backspace`, `tab`, `escape`, `space`, `up`, `down`,
`left`, `right`, `home`, `end`, `pageup`, `pagedown`, `insert`, `delete`,
`menu`, `pause`, `printscreen`, `scrolllock`, `numlock`, `capslock`, and
`f1` through `f35`. Printable keys use their character. Shifted ASCII
punctuation also matches its unshifted spelling, so an event reported as `{`,
`}`, or `+` can satisfy `shift+[`, `shift+]`, or `shift+=` respectively. The
literal shifted spelling remains an alias.

Chord lookup is case-insensitive. If the same chord appears more than once, the
first matching binding wins. Keys with no binding go to the terminal. One
Windows exception is preserved: an `alt+v` binding to `paste_from_clipboard`
still passes through to the terminal.

### Actions

Actions without arguments use a string. The active action names are:

| Group | Actions |
| --- | --- |
| Tabs | `new_tab`, `close_tab`, `close_active_pane_or_tab`, `next_tab`, `prev_tab`, `activate_last_tab` |
| Panes | `split_right`, `split_down`, `close_pane`, `toggle_pane_zoom`, `resize_pane_left`, `resize_pane_right`, `resize_pane_up`, `resize_pane_down` |
| Clipboard and navigation | `copy_to_clipboard`, `paste_from_clipboard`, `enter_copy_mode`, `enter_quick_select` |
| Font | `increase_font_size`, `decrease_font_size`, `reset_font_size`, `increase_font_weight`, `decrease_font_weight`, `reset_font_weight`, `save_current_settings`, `choose_font_family` |
| Theme | `choose_theme` |
| UI | `toggle_tab_bar`, `toggle_status_line`, `toggle_status_line_sensitive`, `toggle_status_line_clicks`, `toggle_integrated_titlebar`, `status_line_position_top`, `status_line_position_bottom`, `increase_status_line_font_scale`, `decrease_status_line_font_scale`, `reset_status_line_font_scale`, `choose_status_line_segments`, `focus_status_line`, `focus_next_needs_you`, `rename_tab`, `update_tab_color`, `open_search`, `open_command_palette` |
| Window and app | `new_window`, `rename_window`, `move_tab_to_new_window`, `toggle_fullscreen`, `quit_app` |
| Files and maintenance | `edit_config_file`, `open_keymap_file`, `reload_config`, `check_for_updates` |
| Shell navigation | `scroll_to_prev_prompt`, `scroll_to_next_prompt` |
| Diagnostics | `show_memory_usage`, `copy_memory_report`, `show_about` |
| Agents | `show_agents` |

`focus_status_line` (palette: "Focus Status Line") has no default binding and is
allowed in READONLY, because it only moves focus. It focuses the first clickable
segment of the window's status line, or the first segment when none is clickable,
and does nothing while the strip is off or empty. While the strip has focus,
Left and Right move between segments, Home and End go to the first and last,
Enter or Space clicks the segment as a mouse click would, and Escape or Tab
returns focus to the terminal. Any other key also returns focus and is not sent
to the terminal, and a held key's repeat moves focus only for an arrow, Home or
End and otherwise does nothing; quit still works. Taking focus ends an IME
composition in progress; preedit is then suppressed, and a composition commit is
discarded and returns focus. Focus also ends when the window loses focus, the tab
changes, the strip turns off, the focused segment disappears, any mouse button is
pressed outside the strip, or the segment checklist opens. Clicking a segment
returns focus before its action runs, so an editor, palette or overlay it opens
receives keys and IME at once. A reload of `strong_focus` applies to a ring
already drawn. A ring marks the focused segment; `[accessibility] strong_focus` doubles it.

`focus_next_needs_you` (palette: "Go to Next Agent Needing You") has no default
binding and is allowed in READONLY, because it only moves focus. It goes to an
agent that reports blocked or error over OSC 7501 (see [Usage](Usage)): first to
another waiting split of the active tab, then to the later tabs, wrapping, then
to such a tab of another terminal window, in the order the windows opened, and
it never stays on the active pane. For another window it asks the platform to
bring that window forward, restoring it first if it is minimized; the platform may
refuse (on Wayland a program cannot take focus), and then focus stays where it was
and the window asks for your attention instead (a bouncing Dock icon on macOS, a
flashing taskbar button on Windows, an urgency hint on Linux). It runs
only from a key, a palette entry or a click you made in SonicTerm, so SonicTerm is
already the active app; an agent's MCP `focus_pane` never brings a window forward.
Inside the tab, the split whose agent is waiting becomes the active pane, and a
zoom that hides it is undone. When no agent in any window is blocked or in error,
it follows bell and notification marks instead, the only signal from a tab running
tmux or rmux; working, done and finished commands are never followed. With nothing
to go to, it does nothing. A connected screen reader hears where focus went, for
example "Alerts tab 3: needs you", as an `alerts` announcement, even when the
`needs_you` source is left out of the alerts segment; with no reader on the window
it went to, the window where you pressed the key says it. Who says it is decided
when it is said, under the tab's number then, and a tab that leaves its window
before then is not said. Within the same window it is said at once, subject to the half-second spacing
between announcements and the `alerts` interval (`announce_min_interval_ms`),
since a jump is an `alerts` announcement; it is never dropped as a repeat. A jump into
another window, whether it changes that window's tab or only raises it, is said
once that window takes focus within 2 s; otherwise the window where you pressed
the key says once "Could not bring the window forward: tab 3 needs you" instead.
A newer jump replaces one still waiting. Such a jump counts as a visit, which
clears the tab's marks, only once that window takes focus within 2 s; with the
fallback, the tab's marks stay, since the tab never became visible (see
[Usage](Usage), Program status marker).

![SonicTerm after focus_next_needs_you: the tab marked [!] is active and its right split, where an agent asks to allow an edit, holds the cursor](https://raw.githubusercontent.com/D0n9X1n/SonicTerm/main/assets/screenshots/needs-you-jump.png)

`show_memory_usage` and `copy_memory_report` are unbound by default. Inside the
Memory Usage report window, `Cmd+Shift+C` on macOS or `Alt+Shift+C` on Windows
and Linux copies the whole report, `R` takes a fresh sample, and `Esc` closes the
window. The report window handles those keys itself, so they never become
global bindings, and an open search field, IME composition or READONLY mode
receives them first. Copy, search, scrolling, font size and the command palette
work there as in any window; close-tab and close-pane close the report; new tab,
new window, config and theme actions run in the main terminal window, and a tab
opened that way takes keyboard focus as `focus_next_needs_you` does; if that
window has not taken focus within 2 seconds, the report shows "The new tab opened
in the terminal window, which could not come forward: switch to it to type there";
paste,
splits, tab switching and broadcast do nothing.

Parameterized actions use inline TOML tables:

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
```

`activate_tab` is zero-based. Directions are `left`, `right`, `up`, and `down`.
Each named resize action moves the divider by 5%. `resize_pane.amount` repeats
that 5% step; `0` does nothing. Scroll values are
`line_up`, `line_down`, `page_up`, `page_down`, `to_top`, and `to_bottom`.
Broadcast scopes are `tab` and `all_tabs`.

#### Run a program in a new tab

`run_in_new_tab` opens one new tab in the focused window running a program you
configure, and focuses it. It has no default binding; each configured binding is
also listed in the command palette as "Run: <title>"; two keys bound to the
same action share one entry. Pick a key no bundled binding uses: the first
binding for a key wins.

```toml
[[binding]]
keys = "super+shift+a"
action = { run_in_new_tab = { argv = ["/opt/homebrew/bin/mux-agent", "board"], cwd = "current", title = "Agents" } }
```

- `argv` is the program and its arguments, passed exactly as written. They never
  go through a shell, so quotes, `$VARIABLES`, `~` and `*` are not expanded. An
  empty `argv` skips the binding with a warning, as an unknown action does.
- `cwd` is where the program starts: `"current"` (the default) uses the folder the
  focused pane reports over OSC 7, as New Tab does, or your home folder if that
  folder no longer exists; `"home"` uses your home folder;
  or an absolute path. A relative path skips the binding.
- `title` names the tab, as a rename does, so the program's own title never
  replaces it, and names the palette entry. Without it, the tab is titled like any
  other tab, from the program and its folder, and the palette entry uses the
  program's file name.

The program is found as New Tab's `-e` finds one: on macOS and Linux through
`PATH`, on Windows an explicit path or a `.exe`/`.com` on `PATH`, never a batch
file. If it cannot start, the tab stays open and says why, and it also shows as a
notification; SonicTerm never falls back to running a shell. A SonicTerm started
from the Finder or the Dock on macOS inherits launchd's short `PATH`
(`/usr/bin:/bin:/usr/sbin:/sbin`), so give the program's absolute path, as in the
example. On Windows, run a `.cmd` or `.bat` shim through `cmd`, for example
`argv = ["cmd", "/c", "mux-agent.cmd", "board"]`. READONLY refuses the action
because it creates a pane.

On macOS and Linux the program inherits no descriptor of SonicTerm's but the
terminal on 0-2. Before it starts, the new process closes the others: through
`close_range` on Linux 5.11 and later, else the process's own descriptor list on
macOS, else the `/proc/self/fd` (Linux) or `/dev/fd` (macOS) listing. If none of
these works, the program does not run, and the tab says "cannot close inherited
descriptors safely on this system": a launch error rather than a program that
could hold a file, socket or pipe of SonicTerm's.

![SonicTerm after one key press: a new tab named Watch runs a build watcher directly, with no shell](https://raw.githubusercontent.com/D0n9X1n/SonicTerm/main/assets/screenshots/run-in-new-tab.png)

Font-size actions step by `1` point and clamp the live size to `8..=48`.
Font-weight actions step by `0.25` and clamp to `0.5..=5.0`. Reset returns to
the last loaded or saved config value. The weight and save actions have no
default shortcut, but they are available in the command palette.

### Selection and explicit copy

A normal drag selects cells. A double-click selects a word, and a triple-click
selects a line. Continuing to drag after a double- or triple-click extends by
whole words or lines. Releasing a drag does not copy automatically.

When a terminal application enables mouse tracking, an unmodified left-button
gesture belongs to that application. Start with `Shift+Left` to give the whole
gesture to SonicTerm and select local text instead. The owner is fixed on the
button press, so changing Shift or the application’s tracking mode during the
drag does not transfer it.

`copy_to_clipboard` copies a valid explicit selection. On the primary screen,
the selection remains highlighted after a successful copy. On the alternate
screen, a successful clipboard write clears the explicit selection and redraws
the window immediately. A clipboard failure keeps that valid selection so the
copy can be retried. If selected cells, or the automatic wraps joining the
selected rows, changed before the copy, SonicTerm clears the stale selection and
leaves the clipboard unchanged.

### READONLY and quick select

`enter_copy_mode` opens READONLY mode at the terminal cursor. It blocks new user
input to that window's terminals and does not create a selection. READONLY windows are excluded from broadcast receiving.
The wheel scrolls the local viewport instead of sending mouse reports or arrow
keys; the alternate screen has no local scrollback. New mouse presses and unheld
motion stay local even when the terminal application enables tracking. File drops are consumed
without sending paths to the terminal or broadcast peers.

Key presses already accepted before READONLY keep their original repeat and
release destinations; an earlier pointer gesture keeps its release owner.
Terminal replies and focus reports still reach the PTY. These local controls remain active:

| Key | READONLY action |
| --- | --- |
| `Left` / `h` | Move one cell left |
| `Down` / `j` | Move one row down |
| `Up` / `k` | Move one row up |
| `Right` / `l` | Move one cell right |
| `w` / `b` | Move to the next / previous word |
| `0` / `$` | Move to the start / end of the row |
| `g` / `G` | Move to the top / bottom |
| `Escape` | Exit READONLY mode |

READONLY also permits keymap actions that switch or activate tabs, focus panes,
open search or the command palette, rename windows, check for updates, choose status line segments, or save current settings.
Search text is still editable, including with the configured paste shortcut; in
writable and READONLY windows alike, search paste never reaches a PTY or broadcast
peer. Any other bound action not listed above is consumed without running or
reaching the PTY unless a local text field handles it.

`enter_quick_select` labels up to 26 URLs on the rows the pane displays with `a`
through `z`. When you have scrolled back, that is the history on screen, not the
live screen below it. Press a label to copy that URL and close the overlay. Press
`Escape` to cancel.

### App text fields

Search, command-palette filtering, and tab/window renaming support the same single-line
editing controls. These exact chords work only while an app text field owns
input:

| Key | Action |
| --- | --- |
| `Ctrl+A` | Windows: select all field text; macOS/Linux: move to start |
| `Ctrl+E` | Move to end |
| `Ctrl+B` / `Ctrl+F` | Move left / right by one Unicode character |
| `Ctrl+H` / `Ctrl+D` | Delete backward / forward by one Unicode character |
| `Ctrl+W` | Delete left whitespace, then the previous non-whitespace run |
| `Ctrl+U` / `Ctrl+K` | Delete from start to caret / caret to end |
| `Left`, `Right`, `Home`, `End`, `Delete` | Standard caret movement and forward deletion |
| `Shift+Left`, `Shift+Right`, `Shift+Home`, `Shift+End` | Extend the text selection |

Configured Copy and Paste act on the focused field. Windows defaults to
`Ctrl+Shift+C` and `Ctrl+Shift+V`; this adds no global `Ctrl+V` binding. Copy without
selected field text does nothing, never copying the terminal selection underneath.
Copy keeps the field selection, and clipboard read/write failures preserve the text
and selection. An open field consumes Windows `Alt+V` without pasting or sending it
to the terminal, even when bound to Paste; outside fields its terminal behavior is unchanged.

Typing, accepted paste and IME commit replace the selected range once. Every deletion
command removes a nonempty selection first; without one it keeps the behavior below.
Plain Left/Right collapse the selection to its start/end; Home/End go to the field
boundary. Non-extending movement clears the selection. Selection-only movement does
not rerun search or change its current match. Locale, keymap and context refresh keep
the same field's selection; opening, closing or reseeding the field clears it.

Click a field to place its caret, Shift-click to extend, or drag to select. Selection
and caret are clipped to the field. Moving the caret or selection keeps the last
presented horizontal position while the whole caret fits; crossing an edge with the
keyboard scrolls only enough to reveal it. Reverse dragging does not move the text
under a stationary pointer. At a partly clipped character cluster, the pointer snaps
to the nearest query boundary whose caret fits, preferring the earlier boundary on a
tie. Dragging beyond either edge stays within those visible boundaries without automatic
scrolling. If none fits, the gesture is consumed without changing the selection.
The search icon, prompt and match counter are not selectable. Changing text, preedit,
field mode, font, scale, padding, size, placement or device resets the saved horizontal
position; a changed search match counter also resets it. A gesture stays with its
source window and field; cancellation consumes the remaining movement and release
instead of sending a partial click to the terminal.

IME preedit changes only the displayed replacement until commit; cancellation keeps
the committed text and selection. Main and child candidate placement follows the
presented field caret. Until matching geometry is presented, the previous candidate
position is retained rather than estimated. Rename Window validates the whole
replacement before changing its field, preserving its control-character and length limits.

Modified Backspace follows the platform's field-editing convention:

| Platform | Key | Action |
| --- | --- | --- |
| macOS | `Option/Alt+Backspace` | Delete to AppKit's previous word boundary |
| macOS | `Cmd+Backspace` | Delete from line start to the caret; keep the text after it |
| macOS | `Ctrl+Backspace` | Delete one canonical component of the preceding grapheme |
| Windows/Linux | `Ctrl+Backspace` | Delete left whitespace, then the previous non-whitespace run |

Option deletion uses AppKit's string-only word-boundary API, rather than guessing
macOS punctuation and language rules from `Ctrl+W`'s whitespace-only boundary.
With the caret at the end, `foo/bar!!!` becomes `foo/`, and `保留你好` becomes `保留`.
The native UTF-16 boundary is converted exactly to a UTF-8 caret; a boundary inside
a surrogate pair or beyond the caret is refused without deleting text.
Decomposing deletion makes both `é` and `e` followed by a combining acute accent
become `e`; `ấ` becomes `a` plus combining circumflex (`U+0061 U+0302`). It retains
the canonical decomposition without recomposing it and leaves other text unchanged.
As in AppKit, deleting the final pictograph from a joined emoji leaves the preceding
pictograph and trailing `U+200D` joiner; the next decomposing deletion removes that joiner.

Plain Backspace also accepts Shift alone, so deleting just after typing a capital
still removes one character. The command-modifier combinations are exact. Extra Shift, Alt, Control, or Super modifiers
do not inherit another deletion shortcut, and the Windows/Super key does not
inherit macOS Command editing behavior. Active IME composition retains ownership
instead of applying these edits to committed field text.

When no SonicTerm text field owns input, these keys retain their terminal encoding;
SonicTerm does not guess whether the destination is a shell, Vim, or tmux. In default
legacy modes, Option/Alt+Backspace emits Meta-DEL (`ESC` then `0x7f`), Ctrl+Backspace
emits `0x08` (DECBKM reverses the Backspace/Control-Backspace pair), and an unbound
Cmd/Super+Backspace remains a distinct encoded chord. Negotiated Kitty, MOK and Win32
input continue to preserve their protocol semantics. The terminal application decides
what deletion, if any, those bytes perform; they are not remapped to `Ctrl+W` or
`Ctrl+U`. `Ctrl+<letter>` likewise continues to the PTY.

Printable input comes from the operating system's `KeyEvent.text`, so Unicode
keyboard layouts and composed Option/AltGr characters are inserted as produced.
Super and ordinary Control, Alt, or Ctrl+Alt command chords never become field
text. An Option/Alt or AltGr event is accepted as composed input only when its
produced character differs from the layout-resolved unmodified key; the exact
Control editing chords above still take precedence. On macOS, `[terminal]
macos_option_as_alt` makes the left, right or both Option keys act as Alt: such a
key then sends the unmodified character with Alt (`Option+B` sends `ESC b`) and
never composes; the other Option key keeps composing.

Named non-text keys, including arrows and function keys, retain their terminal
protocol encoding even when macOS attaches private-use characters to the native
event. Those characters are neither inserted into app text fields nor reported
as Kitty associated text. Space, composed text, and genuine private-use character
input remain text.

### Numeric keypad

With the default `[terminal].keypad_mode = "auto"`, physical keypad digits that
the operating system resolves as numeric character keys retain ordinary digit
text, even after `ESC =` enables application-keypad mode. Operators, Enter, and
non-text keypad navigation retain their negotiated application-keypad mappings.
OS logical digit text is not a direct measurement of hardware NumLock.

If a shell enables application-keypad mode but does not accept its operator or
Enter sequences, select ordinary numeric input explicitly and reload the config:

```toml
[terminal]
keypad_mode = "numeric"
```

This overrides DECKPAM only for legacy input: operators use normal text rules,
keypad Enter uses Return's modifier/newline rules, and navigation follows the OS
logical key. Digits remain unchanged. Applications that need distinct legacy
keypad mappings should keep `auto`. The preference applies across main/child
windows and broadcast destinations without changing the terminal's stored modes.
Negotiated Kitty encoding is unchanged.

### Load failures

At startup, invalid TOML or a missing `[meta]` table falls back to the bundled
platform keymap. During reload, the current in-memory keymap remains active
instead. A structurally valid keymap handles bad actions per binding: SonicTerm
logs a warning, skips that binding, and keeps the rest. A successful reload also
updates command-palette shortcut hints.
