# Usage

[简体中文](Usage-zh-CN)

### Install and first launch

Download the package for your platform from
[GitHub Releases](https://github.com/D0n9X1n/SonicTerm/releases):

- macOS Apple Silicon: `SonicTerm-<tag>-mac-aarch64.dmg`
- macOS Intel (unsupported; built and tested only at release): `SonicTerm-<tag>-mac-x86_64.dmg`
- Windows x64: `SonicTerm-<tag>-windows-x86_64.msi`
- Linux x86_64: `SonicTerm-<tag>-linux-x86_64.deb` or
  `SonicTerm-<tag>-linux-x86_64.tar.gz`

On macOS, open the DMG and move `SonicTerm.app` to Applications. Release builds
are ad-hoc signed but do not have an Apple Developer ID signature or
notarization. If macOS blocks the first launch, use Finder’s **Open** context-menu
action. Apple Silicon and Intel packages both require macOS 15.0+. Cairo and its native libraries are included; Homebrew is not required.

On Windows, run the MSI. It installs SonicTerm per machine under Program Files
and adds a Start-menu shortcut. It also registers SonicTerm as an available
handler for supported script files without changing the current default app.

Install the Debian package with:

```sh
sudo apt install ./SonicTerm-<tag>-linux-x86_64.deb
```

Linux packages require x86_64 and glibc 2.35 or newer. The
`.deb` installs the required linked libraries and desktop metadata. For the
portable archive, extract it and run `sonicterm` from the extracted payload so
its adjacent `assets/` directory remains available. The host must supply the
runtime libraries; X11 needs `libxkbcommon-x11.so.0`. Both X11 and Wayland are
supported.

The first normal launch creates `~/.sonicterm/`, writes `sonicterm.toml`, and
seeds editable theme and keymap examples. For local package building and release
asset details, see [Packaging](Packaging).

### Common workflows

The command palette is the quickest way to discover actions:

- macOS: `Cmd+Shift+P`
- Windows and Linux: `Alt+Shift+P`

It opens with the commands you ran most recently from it, then every command under
its group. Type to search all of them, and press Enter to run the selected one; see
[Keybindings](Keybindings) for its keys and rows.

Search **About SonicTerm** or **version** and press Enter, or choose **About
SonicTerm** in the app menu on macOS or the SonicTerm menu on Windows, to open the
About window. Opening it again focuses the window that is already open. It shows:

- the version, with the build commit and its date;
- the OS name, version and architecture;
- the renderer: GPU, software or GDI, with the adapter and graphics API the renderer
  selected;
- the font family and live size;
- the active theme and keymap: after a reload that named one that does not load, the one
  still in use, with that reload's error;
- the config file and whether it loaded, the last load error, or that it is missing;
- the log folder.

Paths under your home folder are shown with `~`. **[ Copy ]**, or `Cmd+Shift+C` on
macOS and `Alt+Shift+C` on Windows and Linux, copies those rows as plain text, and a
notification says whether the clipboard accepted them. `R` reads the facts again, and
`Esc` or `Cmd+W` closes the window. The button stays inside the window's width, laid out
again whenever the pane's size changes, in width or height (a window resize, font zoom or
reset, reload or display scale change), and a click works where it is drawn, also after long rows wrap or
the view scrolls. The rows
are plain text in the window's pane, so they can be selected, searched and copied, and a
screen reader reads each row as its label and value, then **Copy** as a button it can
press. The window has no shell, works in READONLY mode and never queries releases
online.

The build commit and date come from the Git checkout when SonicTerm is built: the
short commit and that commit's date in UTC, so every platform stamps the same date
for the same commit. A build outside a checkout can set `SONICTERM_BUILD_COMMIT` and
`SONICTERM_BUILD_DATE`, and `SOURCE_DATE_EPOCH` sets the date; when neither is known
the version row shows the version alone.

Choose **Check for Updates** in the command palette to compare your installed version
with the first stable release in GitHub's release list. The check skips drafts,
releases marked as prereleases, and prerelease tags such as `v1.2.3-rc.1` even if
marked stable. It compares semantic versions: `v1.2.3` is newer than `1.2.3-rc.1`,
but a difference in `+build` metadata alone is not an update. If the installed
version or the first otherwise eligible tag is malformed, the notification says
`Unable to check updates`, not `SonicTerm is up to date`. Nothing is installed.

Search **Memory Usage** (or `memory`, `ram`, `footprint`) and press Enter to open
a report of where SonicTerm's memory goes: OS figures, each renderer and pane,
threads, and each pane shell's processes. Select any lines and copy them, or
press `Cmd+Shift+C` on macOS or `Alt+Shift+C` on Windows and Linux to copy the
whole report. `R` takes a fresh sample and `Esc` closes the window. See
[Memory](Memory) for what each figure means.

Common defaults are:

| Action | macOS | Windows and Linux |
| --- | --- | --- |
| New tab | `Cmd+T` | `Alt+T` or `Ctrl+T` |
| Close active pane or tab | `Cmd+W` | `Alt+W` |
| Split right / down | `Cmd+D` / `Cmd+Shift+D` | `Alt+D` / `Alt+Shift+D` |
| Focus panes | `Cmd+Shift+H/J/K/L` | `Alt+Shift+H/J/K/L` |
| Search | `Cmd+F` | `Alt+F` |
| READONLY mode | `Cmd+[` | `Alt+[` |
| Quick select a URL, path or Git hash | `Cmd+Shift+Space` | `Alt+Shift+Space` |
| Broadcast to current tab | `Cmd+Shift+B` | `Alt+Shift+B` |
| Reload config | `Cmd+R` | `Alt+R` |

Each pane owns a separate child PTY. A tab can contain a split-pane tree. You can
reorder tabs, drag them between SonicTerm windows, or drag a tab away to create
a window. The live pane and PTY move with the tab; the shell does not restart.
Closing a split closes its PTY. Closing the final pane closes the tab.

To close a tab with the mouse, point at it and click the close icon at its right end.
The icon shows only on the tab under the pointer, active or not, also when it is the
only tab. It hides while you drag a tab. It is drawn over the tab: tab widths and
titles never change for it, and a long title fades out before it while you point at
the tab. The tab closes when you release the button on the icon. Move off the icon
before you release, and nothing closes. Pressing the icon does not select the tab.
Closing this way ends every pane of the tab. As with `Cmd+W`, SonicTerm asks first
when a program would end, and closing the last tab closes the window. In the Memory
Usage and About windows the icon closes that window.

SonicTerm asks once before you close a pane, a tab or a window, or quit, when a
program would end with it. The page is part of the command palette, opens in the window
that closes, and names up to five programs. **Cancel** is highlighted; `Escape` cancels
too, and only the button above it closes. A shell waiting at its prompt asks nothing,
nor does a job in its background. An editor, a build, `ssh`, a script or a second
shell counts as a program. So does a shell started to run one command, by a launcher
(`-e bash -c …`) or by `[terminal] shell_args`, and a `shell` that SonicTerm does not
know as a shell. SonicTerm only looks at which process holds the terminal
and never waits for it, so a program that does not respond can still be closed; one
that cannot be read counts as running. Windows has no foreground process to read, so
there anything the shell started counts, and a WSL pane is known to be busy only when
its shell marks commands with OSC 133. Set `[terminal] confirm_close` to `"never"` or
`"always"` to change this. A pane whose program ended by itself, and one an agent
closes, close without the page. So does an app that the system ends, for example
**Quit** in the macOS Dock menu or logging out.

Splitting a zoomed pane exits zoom, restores the split layout, and focuses the
new pane in both main and torn-out windows. A refused split leaves zoom and
focus unchanged; refusal in a live child window never redirects the split to
the main window.

Broadcast mode mirrors source-pane input to the other panes in the current tab
or in all tabs. Every participant—the fixed source and each eligible receiver—has
a thin red border on all four sides in main and torn-out windows. The top edge is
2 physical pixels, like the other edges; no banner or warning text covers the
terminal. A lone source is still marked while broadcast is armed. Disabling
broadcast or closing its source clears the highlights. The source is excluded
from mirrored delivery, so it does not receive input twice. READONLY windows are
excluded from broadcast receiving. Use broadcast carefully: input reaches every
receiver, with key encoding following each pane's negotiated terminal modes.

For the complete default map, action names, and customization syntax, see
[Keybindings](Keybindings).

### Read scrollback

Scrolling back with the mouse wheel, the scrollbar, the scroll actions, prompt
navigation, search, or copy mode pins the row at the top of the view. While a
command keeps printing, the same text stays at the top even after history is full
and each new line evicts the oldest row. Lowering `terminal.scrollback` on reload
keeps the pinned text too. If the pinned row itself is dropped, the view moves to
the oldest row still retained; when no history remains, as after `CSI 3 J` erases
it (many `clear` commands send it) or you run **Clear Scrollback** (`Cmd+K` on macOS,
`Ctrl+Shift+K` elsewhere), the view follows live output again.

A full-screen program on the alternate screen shows its own screen. When it exits,
the view returns to the pinned row, shifted by any history dropped in the meantime.
The pinned row travels with its pane into other tabs and windows. Scrolling to the
bottom, or submitting input with Enter, follows live output again.

### Resize a pane

A new width wraps long lines again, in scrollback too, so a narrower pane shows the whole line on
more rows and a wider one joins them. A lower pane keeps the newest output and moves older rows
into scrollback; a higher one brings them back. The selection, a view scrolled into history, the
current search match and images stay on their text. A block selection is cleared when its text no longer
forms a rectangle. Full-screen programs draw themselves again.
The line you are typing is left to the shell when it marks its prompt; without the marks, some
prompts leave a part of the old one behind, as in other terminals.

On Windows a higher pane shows blank rows instead of bringing scrollback back.

### Search retained output

Search scans the active pane's retained scrollback and current screen, not just
its visible rows. After editing the query, the first match in the current viewport
is selected; otherwise the next match below it, or the last preceding match, is
selected. The counter uses the full match list: four earlier matches, the current
one, and two later matches show `5/7`.

Short searches can show matches and the total together. If the scan needs more
work, matches in the displayed rows can appear first, with `…` in place of the
count, even when the terminal is idle. The number and wraparound navigation
use only the complete list. While the counter is pending, search remembers the
last navigation direction. Editing the query cancels that request.

Search reads each cell's full stored text, including combining marks and other
zero-width characters. Substring mode converts the query and each cell's text
to NFC and then lowercases both unless the search is case-sensitive, so a
precomposed `é` and `e` followed by U+0301 find each other. Normalization is
per cell, and matching runs on the normalized text: a cell that stores `e`
followed by U+0301 holds a single `é` after NFC, so neither `e` nor U+0301 alone
finds it. Regex mode matches the raw characters without normalizing the pattern
or the text; a match that includes a combining mark highlights the cell that
holds it, and matches that start in the same cell count once.

Text that the terminal wrapped at the right edge is searched as one line, so a match
can continue on the next row. Every row it covers is highlighted and it counts once.
A match never crosses a real line break.

Typing, IME commits, and pasting update the selection without scrolling. Enter or
Down moves forward; Shift+Enter or Up moves backward, wrapping at either end.
If the selected match is offscreen, the first navigation press reveals it without
skipping it. Visible results do not recenter the viewport. Search paste stays in
the query and never reaches the shell or broadcast peers; control characters are
removed. Select query text with Shift+arrows or mouse dragging, then use the configured
Copy/Paste actions; Windows Ctrl+A selects the whole query. Moving the text selection
does not change the current search result. These field controls also apply to the
command palette and tab/window rename editors; see [Keybindings](Keybindings).
History already evicted by retention limits and other panes are not searched.

Long query fields keep their displayed horizontal position while the caret remains
fully visible, including during reverse selection. A partly clipped edge character
snaps pointer selection to a nearby query boundary where the caret fits; dragging
outside either edge does not automatically scroll. Text or layout changes reset this
position, and a changed search match counter resets it too. The prompt and counter
are never part of the selectable query.

### Tab names

Each tab is labelled `#N`, an icon for its foreground process, and a body: a
multiplexer's (tmux, screen, rmux, herdr) OSC 0/2 title, else the last two parts of
the shell's OSC 7 working directory, else a program's OSC 0/2 title, else the file
name of a program run directly in the tab (`-e`, MCP `create_pane` with `argv`),
else `shell`. That program's name also picks the icon until the foreground process
is known.
A program can name the tab with OSC 1, as oh-my-zsh and fish do at every prompt: a
nonempty `OSC 1 ; name` replaces the body, an empty or bare OSC 1 clears it, OSC 0
clears it while setting the title, OSC 2 leaves it, and RIS clears it; a name of only
spaces names nothing. In a split the label follows the active pane's OSC 1 name;
another pane's name is kept and shows when that pane becomes active. **Rename Active
Tab** wins over both, and clearing the rename brings back the automatic or OSC 1 body.
The window title never shows an OSC 1 name. This follows WezTerm and is an intentional
difference from kitty and Ghostty, which ignore OSC 1.

### Bell

When a program rings the bell in a tab you are not looking at, a bell icon appears
before that tab's title until you visit the tab. The status line does not have to be
on. A ring in the active tab adds no icon.

When the window does not have focus, a ring also asks the system for attention. On
macOS the Dock icon bounces once, but only while no SonicTerm window has focus. On
Windows the taskbar button flashes. On Linux the window manager gets an attention
request, which some ignore. This happens once, however often programs ring, until you
focus the window. SonicTerm plays no sound.

### Program status marker

A program can report what it is doing with OSC 7501, as Claude Code does (see
[Terminal IO and VT](Terminal-IO-and-VT)). The most urgent report from any pane in the tab appears before the title:

| State | Tab indicator |
| --- | --- |
| Working | Blue hourglass, with or without reported progress. Even 100% is still working until the program reports done. |
| Blocked (waiting for you) | Amber discussion bubbles |
| Error | Red circled cross |
| Done | Green circled check |
| Idle or no report | No indicator or extra space |

Only the indicator uses the theme’s corresponding ANSI color; the title, process icon and any
custom tab color stay unchanged. These are Octicons: the tab font supplies them when available,
otherwise the bundled Symbols Nerd Font Mono can supply them. Percentages are not drawn in the
tab; agents can still read the reported progress through [MCP](MCP-Server).

Ties go to the most recently changed report. The indicator updates for a background tab or an
inactive split, without changing the tab name or window title. Working, blocked and idle reports
end at the next shell prompt or when the program exits; done and error stay until you focus that
pane or type into it. The indicator never switches tabs, focuses a window, types or notifies.

### Window names and numbers

Terminal windows receive process-local numbers starting at 1. A window without
a custom name is titled after its active tab, for example `#1 code/sonicterm`:
the text the tab bar shows for that tab, without the tab's own `#N` and icon
and never a program's OSC 1 tab name,
or the tab's custom title when it has one. It follows the active tab as you
switch, close, move or retitle tabs, and falls back to `#1 SonicTerm` when the
window has no titled tab. Control characters in a program's title are replaced
with U+FFFD. Icon glyphs the system's title font cannot draw, such as Nerd Font
icons, are left out of the window title (the tab bar still shows them), and a name
or tab title made only of such icons falls through to the next source. The tab part
is cut to 128 Unicode scalar values, and a title that
changes rapidly, such as a progress display in an OSC title, is written at most
four times a second, always ending on its latest text. Switching, closing or
dragging out a tab, and renaming the window, update the title at once. A hidden or covered
window refreshes its tab's working-directory or OSC title when it is next shown.
The same text appears centred in the status line's `window` segment, and in the
titlebar band of an [integrated titlebar](Configuration#integrated-titlebar);
with `[status_line] clickable` on, clicking it opens **Rename Window**.
Use **Rename Window** in the command palette to set a custom name, for example
`#2 Work`, which replaces the tab part. Edit only the name: Enter trims surrounding whitespace
and saves, blank input returns the title to the active tab, and Escape cancels. Names
support Unicode and IME, with at most 128 Unicode scalar values after trimming;
control characters, line breaks, and overlong input are rejected with feedback.
The configured paste shortcut replaces selected name text, or inserts at the caret,
never into the shell. Copy uses only this field's selection; invalid replacement
text leaves the existing name text and selection unchanged.
On macOS this also covers **Edit > Paste** and Cmd+V when the receiving window
owns the rename editor. The name field takes priority over search underneath it
and READONLY. Rejected, empty, or unavailable clipboard text never falls through
to search, a shell, or broadcast peers; paste is ignored during IME composition.
Pasting in another window follows that window's own input routing and does not
edit the name field left open in the first window.

Numbers are never reused or reassigned within a process. New windows and torn-out
tabs get fresh numbers and blank names; moving tabs into an existing window or
hiding/restoring a retained window preserves its identity. Warm helper windows
remain unnumbered until adopted. Names and numbers are not saved across restarts;
separate processes may each start at 1. Tab names, shell commands, OSC titles,
working directories, focus changes, and config reload never change a window's
custom name; without one, they change only the tab part of its title.
The editor targets the window where it opened and cancels when that window closes.
Rename Window and the command palette remain available in READONLY mode; terminal
input and unsafe commands remain blocked.

Titles appear in applicable OS window lists, previews, and switchers. Windows
uses taskbar previews and Alt+Tab; macOS uses window lists, Dock window menus,
and Mission Control, not application-level Cmd+Tab. Linux display depends on the
X11/Wayland desktop. The OS may hide or truncate labels; app grouping, icons,
application IDs, and the Dock application label are unchanged.

### Select and copy text

Drag to select cells. Double-click to select a word. Triple-click to select a
line. Continue dragging after a double- or triple-click to extend by whole words
or lines.

To select more than one screen, hold the drag past the pane's top or bottom edge:
the pane scrolls through its history and the selection grows with it, faster the
farther out the pointer is. It stops when the pointer comes back inside, the button
is released, or no more lines are left. The alternate screen has no history, so it
does not scroll.

**Shift-click** moves the end of the selection to the clicked cell and keeps its
start, so you can select a line, scroll away with the wheel, and Shift-click the
last one. Whole words, whole lines and blocks stay whole. With nothing selected,
Shift-click starts a new selection.

**Alt-drag** (Option on macOS) selects a block: the same columns of every row. A
block copies with a line break between rows, wrapped rows included, without the
blanks at each row's end, and never cuts a wide character in half. Alt-Shift-click
turns the current selection into a block. Some Linux desktops keep Alt-drag for
moving windows; change that setting there.

A drag belongs to the pane where it started. Over another pane, a gap, or outside
the window, the selection extends only to that pane's nearest cell. If the parser
is busy when SonicTerm captures the press's selection snapshot, or a resize removed
the pressed cell before the window redrew, the press starts no new selection and
keeps the current selection and pane focus. This snapshot does not wait for the
parser; the earlier terminal mouse-profile read can still wait. Switching tabs,
closing the pane or tab, or a resize that changes the pane's rows or columns ends
the drag.

Mouse-aware terminal applications can request the left button and drag motion.
In such a TUI, start with **Shift-drag** to bypass mouse reporting and make a
local SonicTerm selection, or **Alt-Shift-drag** for a block. There Shift always
starts a new selection instead of extending one. The choice is made on the initial
button press and lasts until release.

On Linux a finished selection is also copied to the primary selection, and a
middle-click pastes it; the clipboard keeps what you copied with the shortcut. On
macOS and Windows, which have no primary selection, `[terminal] copy_on_select = true`
copies it to the clipboard instead; it is off there by default. A plain click or a
blank selection copies nothing. See [Configuration](Configuration).

Use the platform copy shortcut after selecting. A successful explicit copy on
the alternate screen clears that selection and removes its highlight. A failed
clipboard write leaves a still-valid selection in place so you can retry. A
primary-screen selection remains after a successful copy. Repainting selected
cells to the same complete character/style/hyperlink/wide/combining identity
keeps the selection; an actual selected-cell change clears it before copy, and so
does a change to where automatic wrapping joins the selected rows.
Terminal applications may also write the clipboard through OSC 52 and OSC 1337
`Copy=:`, up to `[terminal] clipboard_write_limit_bytes` decoded (64 MiB by default); an
empty write clears it, and on Linux `p` writes PRIMARY. Malformed Base64 and oversized writes
are ignored. Under `[terminal] osc52 = "ask"` each write waits for Allow on a consent page,
`Let tab N, pane M write to the clipboard?`, and is dropped on Deny, Escape or after two
minutes; while a page waits, the `clip` status segment shows `waiting for you`. A clipboard read (`52;c;?`) returns the clipboard's text only under
`[terminal] osc52_read = "allow"`, or after you choose Allow on its consent page under the
default `"ask"`. That page opens in the command palette of the requesting pane's window, once
the window is frontmost and the palette is closed, and asks `Let tab N, pane M read the
clipboard?`; Deny is highlighted first. Deny, Escape, a click outside the page, or two minutes
without an answer send the program an empty reply. Under `"deny"` the read is silently dropped. See
[Terminal IO and VT](Terminal-IO-and-VT).

Copy follows the wraps the terminal recorded. A row that continues the previous
one because output reached the right edge joins it with no line break, and a
space at the wrap point is kept, so a long command, path, or URL pastes as one
line. A real line break copies as a newline, with trailing spaces trimmed there
and at the end of the selection. A row stops counting as wrapped, and copies as
its own line, when an edit changes the last column of the row above it, or when
a line-feed control, scrolling, an inserted or deleted line, a screen erase, or a
change of width reaches it. Rewriting or erasing the continuation row itself from its first
column keeps the wrap, as xterm and WezTerm do, so a shell that redraws a wrapped
command line, such as zsh with syntax highlighting, still copies it as one line.
A wide character that does not fit in the last column wraps early and leaves that
column blank; the blank copies as a space.

Click inside a shell prompt to move its cursor there, when the shell marks its prompt with
OSC 133 (fish, or SonicTerm's shell integration). A plain single click sends the shell a click
report if the prompt asked for one, or the arrow keys that reach the clicked cell. Drags,
double- and triple-clicks, link clicks and clicks with Ctrl, Alt or Super keep their usual
meaning and move nothing. When a program tracks the mouse, Shift-click still moves the cursor.
Nothing moves while a palette, search, copy mode or READONLY is open, or when the prompt, the
pane's layout or the view changed between press and release. The keys go to the clicked pane
only, never to broadcast receivers. `[terminal] click_to_move` chooses `"any-prompt"` (the
default), `"declared"` or `"off"`; see [Configuration](Configuration).

READONLY mode blocks terminal input while you inspect history. Arrow keys or
`h/j/k/l` move its reading cursor; `w/b`, `0/$`, and `g` / `G` move by word, line, and buffer. Press `Escape` to exit. READONLY does not create a text
selection. Search, tab switching, pane focus, update checks, and saving current
font settings, the command palette, and window renaming remain available. See [Keybindings](Keybindings) for the exact
controls and whitelist.

### Paste text and drop files

A paste goes to the active pane. When that pane is the broadcast source, the
paste also goes to each broadcast receiver. Dropped files go to the active pane
of the window they land on, not to the pane under the pointer, and to that
pane's broadcast receivers when it is the broadcast source. SonicTerm encodes
the paste separately for each pane that receives it.

On Linux a middle-click pastes the primary selection into the pane under the
pointer and focuses that pane. It does nothing in READONLY, and a program that
tracks the mouse gets the click instead unless you hold Shift.

Only the line ends of pasted text change, so text copied on Windows pastes the
same as any other. A pane whose program has turned on bracketed paste gets the text
inside bracketed-paste markers, with each Windows line end (CR LF) sent as one LF.
Other panes get plain text in which every line end is one CR, as if you pressed
Enter, so a shell runs each complete line.

A program can ask for paste events instead (mode 5522 of kitty's clipboard
protocol). A paste then sends that pane a notice listing the clipboard's types,
never its contents, and the program asks for what it wants. That one request
needs no confirmation when it comes within 60 seconds, from the same pane,
while the clipboard still holds what you pasted; otherwise it asks as any
clipboard read does. With `osc52_read = "deny"` the pane gets the text as
usual, and other panes receiving the same paste, such as broadcast receivers
without the mode, get the text. See
[Terminal IO and VT](Terminal-IO-and-VT#kitty-clipboard-protocol-osc-5522).

On Windows and macOS, when the clipboard holds files copied in Explorer or
Finder, a paste sends their paths as a drop of those files would: the same
quoting and the same refusals described below. It never sends the files'
contents, and it ignores the bare file name such a copy also offers as text.
On Linux a paste still sends only clipboard text. Search still takes only text.

On Windows, a file dragged from Explorer onto SonicTerm running as administrator
never arrives: Windows blocks drag and drop from a program running without
administrator rights, such as Explorer, into one running with them. Copy the
file in Explorer and paste instead; clipboard contents cross that boundary, so
the paste sends the quoted path in an administrator window too.

Files dropped together become one line of quoted paths, separated by spaces.
SonicTerm adds no Enter, so you can check the line before you run it. Each pane
quotes the paths for the shell it was started with:

| Shell the pane was started with | Path quoting |
| --- | --- |
| `sh`, `bash`, `zsh`, `dash`, `ksh` | POSIX shell quoting |
| `pwsh`, `powershell` | PowerShell single quotes; a single quote inside a path, including a typographic one, is doubled |
| `cmd` | Double quotes |
| `fish` | Single quotes; a backslash or a single quote inside a path gets a backslash before it, because fish reads both as escapes there |
| Any other shell, such as `nu` | POSIX shell quoting |

Names match with or without `.exe`, in any letter case. Quoting follows the
shell the pane was started with: a shell you start inside it, or one you reach
over SSH, does not change it.

A pane refuses a paste rather than send input that could be misread or cut off:

- a dropped path that is not valid Unicode, or that contains a control
  character;
- for `cmd`, a dropped path that contains `"`, `%`, or `!`;
- text that contains a bracketed-paste marker (`ESC [ 200 ~` or `ESC [ 201 ~`),
  when the program in the pane turned bracketed paste on. The marker would end
  the paste early, and the rest would run as if you had typed it. SonicTerm
  refuses such text rather than change it;
- a paste larger than 16 MiB after encoding, counting quotes, spaces, and
  bracketed-paste markers.

One refused path refuses the whole drop for that pane, and a refusal in one pane
does not stop the others. The window where you pasted or dropped shows one
warning. It says how many of the receiving panes refused the paste, names each
reason with the number of panes it affected, and, for an oversized paste, gives
the size it needed and the limit. The warning never shows the paths or the
pasted text.

When the status line lists `input` (the default `developer` preset does), it
keeps the outcome after the notification fades: `Input: ⚠ paste refused`, with
refused and attempted panes when broadcast; `Input: ⊘ blocked (read-only)` when
READONLY consumed the paste or drop; and `Input: ⚠ held 4s` while a paste the
pane accepted is still waiting for its program to read it. See
[Configuration](Configuration).

In a READONLY window, pastes and file drops send nothing to the terminal. While
search is open in either a writable or READONLY window, clipboard paste belongs
only to that window's search query and never reaches the shell or broadcast peers.
If its active pane is temporarily unavailable, the query is unchanged and the paste
is consumed; see Search retained output. On Linux X11, if any dropped file name is
not valid UTF-8, the drop delivers no files.

### The status line with a keyboard or screen reader

Bind `focus_status_line` (see [Keybindings](Keybindings)) to move keyboard focus
to the status line: arrows move between segments, Enter clicks one, and Escape
returns to the terminal; nothing you type there reaches the shell.

Screen readers (VoiceOver on macOS, Narrator and NVDA on Windows, Orca on Linux)
read each visible segment as a button when it can be clicked and as a label
otherwise, named in plain words such as "Memory 412 MB rising", with
"Warning:" or "Error:" in front when it warns. Moving a screen reader to a
segment never activates it; activating it clicks it like the mouse, through the
same READONLY rules, in that segment's window. A request runs only while the
window still exposes the segment it named with the same pane and action, and no
reload or resize came between; otherwise it is dropped.
The tree's segments are the ones the last presented frame drew; their names come
from the current values, so memory and CPU stay current while the window is
covered. Health warnings and new tab alerts are announced, even while the strip
is off; health that is already wrong when a screen reader connects is not
announced. When a reader connects while tabs are marked, the update after its
first tree says them once ("Tabs already marked", the first four with what
marked them, then how many more, then other windows), outside the alerts
interval, so a new mark right after is said at once; every mark that lands before
that update is part of it, merged into its tab's entry, even when you visit the
tab first. The summary is said when the window's adapter
activates; on macOS and Windows the adapter never reports a reader leaving, so a
reader that reconnects to a window it already read does not hear it again. A
segment announces at most once per `announce_min_interval_ms`, and a change
inside that interval waits and is said when it ends, errors first; a later change
replaces it, so only the current state is said, and a reload that removes a
segment from `announce` drops what it had waiting. Figures such
as memory and CPU are read when you move to them but never announced. With
`hide_sensitive` on, sensitive segments are not in the tree at all. Nothing is
built for the accessibility tree until a screen reader connects, and the tree is
built once per event-loop pass, never while a frame is drawn. `[status_line.accessibility]`
in [Configuration](Configuration) controls exposure and announcements.

### Terminal multiplexers

tmux, rmux, GNU screen and Zellij decide which links, working directories, keys
and clipboard writes reach SonicTerm. See [Terminal Multiplexers](Terminal-Multiplexers)
for what each one passes through, recommended tmux and rmux settings, and how
links, paths, the mouse and the clipboard behave in panes.

### Open URLs and local targets

Hold `Cmd` on macOS or `Ctrl` on Windows and Linux while pointing at a target.
A valid target becomes underlined; click it to open. OSC 8 links and plain-text
`http://`, `https://`, `mailto:`, and `file://` URIs take priority over raw
filesystem detection. Unrelated terminal output and same-value repaints do not
blink an unchanged target; changing the pointed row, target, CWD, viewport, or
openability identity revokes authorization and requires a fresh probe.

Detection reads only the rows on screen. When you have scrolled back, the row
just below the view is not read, and it could continue the bottom row's text, so
a plain-text target whose wrap chain reaches the view's bottom row is not linked; scroll it up one row
to use it. On the live view nothing changes, because no row
exists below the bottom one. OSC 8 links keep their stored destination at the
edge; only their underline stops at the view. Quick select also labels only the
rows on screen, history included when you have scrolled back.

Plain hover underlines both detected URLs and OSC 8 labels with the theme's yellow
hint; the open modifier switches to the action accent. Plain hover leaves glyph
foreground colors unchanged. A temporarily busy parser does not remove an
unchanged hint. A busy hover lookup requests a later coherent frame, so moving
the pointer or changing Cmd/Ctrl does not leave feedback waiting for unrelated
terminal output. This applies to main and child windows in GPU and software
rendering; clicks still require fresh target validation. OSC 8 coverage follows the
contiguous label across recorded automatic wraps, including wide cells. On the
alternate screen it also continues into the next row's fragment of the same link
when, inside one pane, at most two blank cells follow the upper fragment before the
pane's right edge and only blank indentation of at most eight cells precedes the
lower fragment from the pane's left edge; a rule or border glyph there is not blank. This covers multiplexer pane edges and
apps such as Claude Code that wrap a long link with a hanging indent and a small
right margin. Repeated short links on consecutive rows, which leave more blank cells
after the upper one, keep separate underlines. On the primary screen only a recorded
soft wrap continues an underline. Coverage never crosses other hard line breaks or
gaps into another occurrence, and a click always opens the stored destination. At
most 32 visible fragments are painted, always retaining the pointed fragment of an
overlong label.
URLs inside prose parentheses or square brackets are detected without including
the surrounding wrappers in the destination or underline. Plain-text URLs also
join across recorded automatic margin wraps: pointing at any fragment resolves
the complete destination and highlights every fragment. Reconstruction requires
the complete logical line to remain visible, within 32 rows and 16 KiB;
incomplete or oversized chains are inert rather than opening a truncated prefix.
An application-hard-wrapped HTTP(S) URL can also join when `(` or `[` directly
precedes its scheme and the matching closer is visible. Until the next whitespace
or row edge, only ordinary sentence punctuation may follow that closer; adjacent
URL text makes the boundary ambiguous and prevents reconstruction. Its complete authority
and first path slash must appear before the first break; every non-final fragment
must reach the right edge, and continuation rows must have the same indentation
of at most eight ASCII spaces. The same 32-row limit applies, and the joined URL
is capped at 4 KiB. Only the
indentation and line boundaries are removed; query text, percent escapes, and
hyphens remain literal. Whitespace inside a fragment, nested wrappers, unsafe
cells, mixed wrap kinds, and multiple schemes prevent reconstruction. Incomplete
recognized fragments never fall back to a truncated URL. Non-ASCII text such as
`。` or `了解` may also follow the closer, since no URL character is non-ASCII,
unless that text runs to the right edge and the row soft-wraps into more text.

A URL inside Claude Code's numbered diff or markdown view is also joined when
the view wraps it at its own box width, short of the pane edge. The URL can sit
anywhere in the line: a markdown `](https://…` target, a quoted argument such
as `"https://…"`, a parenthesis, a code comment, or bare text, and it can start
on the line's first row or on a continuation row. A source line starts with a
line number (one to six digits and one blank). In a markdown view its text
starts in the next column; in a diff view that column holds the line's sign
(`+`, `-` or blank), which every continuation row repeats, and the text starts
one column further. A box is a markdown view when any of its rows holds other
text in that column, and a diff when it shows a line removed and then added, or
unsigned rows beside a signed row markdown rarely writes: a `+` row other than a
rule of repeated signs (`+++`), or a `-` row that is neither a list item (`-`,
then one or two blanks before text) nor a rule (`---`). Any other box may be
either, so a joined URL opens only when both readings find the same one, with
two exceptions: a continuation of the line that writes another character where a
diff line repeats its sign, which no diff shows, makes the line markdown whatever
other rows of the box suggest (when the line itself is signed, a URL it breaks
across rows is inert, while one on a single row keeps opening); and a
markdown `](…)` target the diff reading joins opens that way, as SonicTerm has
always read a signed line's leading sign. A `+` list item whose URL wraps just
before a `+`, or a `-` list item whose link wraps just before a `-`, is then read
as a diff and loses that character, a rare coincidence the hover preview shows.
A URL that one row holds whole, after a blank or an opener and before a closer
or a blank followed by more text, opens from that row whatever the rows around
it show, such as a wrapped link label, an emoji in the label, or a label whose
first row scrolled out of view. Continuation rows leave the line number blank and start their text at
that same text column. Rows are read as a view only when the view shows a line
removed and then added, or two consecutive line numbers in a diff or with every
row that reaches the box's widest column continuing below: indented tool output
that merely opens with a number is not a view, so its URLs stay single-row
links. In rows the view does not prove, only a markdown `](`…`)` pair joins,
and only when both readings agree; a wrapped link with a title after its URL
stays inert. The view
cuts every wrapped row at the same column, so SonicTerm rebuilds the source
line: a row that reaches the widest text column of any displayed row of the box
joins the next row directly, a row that stops before it, or a continuation that
starts right of the text column, adds a blank, and the line number and repeated
signs are dropped. A `+` or `-` at the text column is
source text. The URL under the pointer is then found in the rebuilt line, so a
closing quote, `)` or space ends it as it would on one row. A URL opened by `(`,
`](`, `[`, a quote, a backtick or `<` runs to its matching closer, so a `)` the
URL holds, as in `Function_(mathematics)`, stays, and markdown after the closer,
such as `**` or a link destination after a URL label, does not join. A quoted
URL ended by another character, such as an apostrophe no URL may hold or a
doubled quote, stays inert, and so does a URL in prose parentheses that ends in
`!` or `?`, which may be the URL's or the sentence's.
A joined URL is at most 32 rows and 4 KiB; the limits bound the URL, not the
source line, so a URL deep in a long wrapped line still joins. Once the URL text
under the pointer spans two rows it opens whole or not at all: a URL that may
continue past the displayed rows, passes either limit, holds a cell with
combining marks, an OSC 8 link or a stray wide-character half, or meets a second
scheme on a later row stays inert rather than opening a truncated prefix. So
does a URL at the edge of a row whose line cannot be read: a continuation that
starts with digits, a row below that looks like a continuation but does not
repeat the line's sign, or a continuation the two readings of an all-signed or
all-unsigned box join differently. A URL on one row is left to the single-row
rules, and so is a bare URL in rows the view does not prove: a line whose
numbered head scrolled out of view with no numbered row below it, or a view
that shows a single line number. Those rows cannot be told from other indented
output, so a broken URL there may offer only the visible row's part. The rule is a heuristic: a source line whose
text ends exactly at the cut followed by a continuation that starts with a
word joins them, and the modifier-hover preview shows the full destination
before activation.

A URL or absolute path that a program breaks across rows itself, as Claude Code
does, is also joined, on the primary and the alternate screen, inside tmux, rmux
and without a multiplexer. URLs use `http://`, `https://` or `file://`; paths
start with `/`, `~/` or a drive such as `C:\` or `C:/`. The target must start its
row's content, after the indent or one bullet (`⏺ `, `- `, `* `, `• `, `1. `);
every row but the last must end exactly at the pane's right edge, since even one
blank cell there means the program did not break the target; and every
continuation row must start at the target's own column. A target that starts
mid-row after other text is not joined. Text after the last fragment on its row
leaves the whole target inert rather than opening a truncated prefix. A joined
path goes through the same path checks as a single-row path, and the joined path
is checked before the first row's own fragment, which is used only when the
joined path does not exist; each hover over such a target adds at most one
background check. Targets containing non-ASCII characters or parentheses are not
joined, and UNC and network paths are never joined. The rule is a heuristic: a
target that starts its row and ends exactly at the edge by coincidence, followed
by a single word at its column, is joined. Other unwrapped hard rows and relative
paths are not joined; applications can use OSC 8 for arbitrary label layouts.
On the alternate screen, a full-screen program such as a multiplexer can continue a
line on the next row with a cursor move that records no wrap. There, a pane segment
whose last column holds text also continues into the next visible row when that row
has a segment with the same left and right pane edges that starts with text, unless
a wrap the terminal recorded between those two rows joins different panes. Such a chain stops at
32 rows and at the top and bottom of the view. These joins carry both paths and plain
URLs. tmux separates rows with CR LF when it redraws a pane (on refresh, resize, or a
window switch), so a long URL in tmux relies on them. A path that crosses a join is
offered only when the joined file exists. Unrelated rows that exactly fill a pane edge
can join into a longer URL; the modifier-hover preview shows the full destination
before anything opens. A candidate that reaches
a pane edge where the chain stopped is refused, since its text may continue out of
view; when the unspaced text under the pointer reaches such an edge, nothing there is
linked. A bracketed URL still joins as above in a full-width pane, but not in a split
pane, where the next row begins with another pane's text. The primary screen joins
only recorded wraps, so full-width `ls` columns never join; see
[Terminal Multiplexers](Terminal-Multiplexers).

Modifier-hover shows a local destination only after its current filesystem probe
validates it. Only the selected existing path is underlined and previewed. Pending,
missing, blocked, or rejected local targets have no preview, so directory-listing
columns are never shown as unverified paths. It adds no action labels or
error messages, and does not change the clipboard or authorize navigation. It uses
the same placement, escaping, wrapping, and dismissal as URL previews.

Holding the same modifier over any URL shows its destination beside the pointer,
including labeled OSC 8 links, links whose label already equals the destination,
and auto-detected plain-text URLs. Click while holding the modifier to open it.
Query separators such as `&` are preserved unchanged, so links with multiple query
parameters (including repository file and line links) can be opened. Scheme,
length, control-character, and other forbidden-character checks still apply.

Terminal underline styling continues across explicitly printed spaces that carry
the same underline style and color. Unstyled cells remain gaps; clearing cells
does not paint new underline ink even when underline mode is active.

The preview does not fetch a website or authorize navigation. Local file URIs
require the same path validation; control and directional formatting characters are escaped for display.
Failures are explained in click-triggered error notifications, not in the preview. Long destinations wrap,
with an explicit ellipsis if they cannot fit. Release the modifier or leave the
link to hide it; focus, modal, pane, viewport, and content changes refresh or clear
it. GPU and Windows software rendering use the same preview overlay.

Raw local targets include:

- native absolute paths such as `/usr/local/etc`, `C:/Users/name`, and
  `C:\\Users\\name`;
- current-user home paths such as `~/notes` and Windows `~\\notes`;
- separator-relative paths such as `src/main.rs` and Windows `src\\main.rs`;
- explicit relative paths such as `./file`, `../file`, and `../../file`;
- contextual names such as `sonicterm`, `.DS_Store`, or `My Folder`.

These forms can contain ordinary spaces. Relative and contextual forms require
the exact pane to report a trustworthy absolute local working directory through
OSC 7. A missing, malformed, or foreign-host OSC 7 value fails closed. SonicTerm
never substitutes the process working directory, another pane’s directory, or a
named user’s home.

On the alternate screen, relative and contextual forms are not linked: a
full-screen program such as a multiplexer can show several panes while it
reports one directory, and the screen cannot show which pane holds the text. The
rule covers every full-screen program; see
[Terminal Multiplexers](Terminal-Multiplexers).

The background probe checks at most 37 candidates, and each candidate spans at
most eight non-space parts. Candidates longer than
`terminal.clickable_path_max_chars` (1024 by default), counted in Unicode
characters of the displayed text, are ignored. Logical display-line reconstruction
is capped at 16 KiB and 32 consecutive rows, so a path or URL of up to 1024
characters can be detected and underlined at ordinary widths (about 13 rows at 80
columns); the scanner still caps each target at 4 KiB. On the primary screen,
SonicTerm joins path fragments only across recorded automatic margin wraps, and a
hard line break is never joined; the alternate screen also joins the pane-edge
continuations described above. The complete chain must remain visible. Every
fragment then shares one authorization and underline. A 33rd recorded-wrap row,
an offscreen edge, or an evicted predecessor leaves the chain inert.

A candidate must contain the pointed cell. It ends at whitespace or at trimmed
punctuation, including full-width `，。；：`, never in the middle of a word.
SonicTerm probes candidates shortest first, by the number of Unicode characters in
the displayed candidate; candidates of equal length are tried from the earlier
start. A length whose candidates all name no file is skipped. At the first length
with any existing candidate, a blocked candidate ends the probe with the blocked
refusal; otherwise the earliest actionable candidate wins. Directories count. With
both `/usr/A` and `/usr/A B` present, pointing inside `/usr/A` opens `/usr/A`. For a
path ending in prose punctuation such as `src/main.rs,`, the candidate without the
trailing comma, semicolon, period, colon, exclamation mark, or question mark is
shorter, so it wins when it exists; the underline then excludes the prose
punctuation. Within one space-delimited token beginning with a native absolute,
current-home, or dot-relative path, the first eligible Unicode Other Punctuation
character can also separate a leading path from prose. For example,
`~/.claude/settings.json，将` opens `~/.claude/settings.json`. The active span
excludes the separator and prose, but their cells remain part of safety validation.
Unicode filename characters are preserved; path syntax characters are not
separators. This does not add prose splitting for spaced paths or change the OSC 7
requirement for `./` and `../`. Current-home paths do not require OSC 7.

Shortest first can choose a shorter existing prefix: pointing at `OneDrive` in
`OneDrive - Microsoft` opens `OneDrive` when a folder of that name exists. Point at
a later word, or use an explicit path or an OSC 8 link, to reach the longer name.

When you click, the open worker repeats the selection over every candidate at or
before the selected length. It opens only when that still yields the same path and
action, so a shorter or earlier file that appeared or became blocked since hover
stops the open, and the failure is reported in the window. A new candidate at or
before the selected length also drops a cached authorization.

A complete standalone single-quoted contextual name, such as `'My Folder'`
from `ll`, is treated as `My Folder`. Explicit paths also accept one complete
single-quote, double-quote, or backtick pair, including paths with spaces such as
`'C:\work\My Folder'`. The quotes are excluded from the active span but included
in cell safety checks. Quote contents are literal: no shell unescaping or variable
expansion. Unmatched/mixed quotes, concatenated text, padded contents, `$`/`%`
expansions, other quoted bare names, `ls -F` suffixes (`*`, `@`, `=`, `|`), and
raw paths containing broken wide-cell pairs, combining extras, control characters, or OSC 8-owned cells remain inert. Valid wide-character pairs retain their exact filename and cell span.

Terminal messages can contain actionable file references, including a balanced
identifier-style tool heading such as `Update(src/main.rs)` or `Read(./notes.txt)`.
The detected inner path excludes the heading and its enclosing parentheses.
Wrapped paths and source locations also accept following sentence punctuation,
such as `(src/main.rs:97).`, `[src/main.rs:97:4],`, `{src/main.rs};`, or
`Read(src/main.rs:97–100)!`. The wrapper and outer punctuation are excluded from
the active span; punctuation inside the wrapper still follows shortest-first probing.
Paired structures are recognized before surrounding prose: `(reports/flight.html)，内容`
and `【reports/flight.html】，内容` keep the same inner target. Supported pairs include
`()`/`[]`/`{}`, ASCII quotes/backticks, `（）`/`【】`/`《》`/`「」`/`『』`,
`“”`/`‘’`/`«»`, and identifier-style calls. Outer separators use Unicode's
Other Punctuation and Dash Punctuation categories, not a language-specific list.
Path separators, mismatched closers, direct concatenation, and dot/colon suffix
continuations such as `(src/main.rs).bak` remain ambiguous and inert. This does
not interpret raw Markdown or strip invisible characters. Valid wide characters
retain both cells in safety validation, including filename content. A missing or
unsafe boundary never permits a shorter inner fragment.

Rooted log-field values such as `path=C:\work\file.exe` and
`file="C:\My Folder\report.md"` exclude the key and matching quotes from their
active span. Relative assignments and concatenated or incomplete quotes do not
receive this rule. Existing `=` characters inside a filename remain literal.

Unwrapped lists such as `src/a.rs、b.rs` offer the pointed file member and the
complete literal filename. The member is shorter, so it wins when it exists, even
if the literal exists too; the literal wins only when the member names no file.
The second name resolves only against this pane's CWD, never an inferred `src`
directory. Hyphens are not list separators.
In prose such as `src/main.rs and focused tests/main.rs. Require stable`, point
at either filename to resolve it independently. `and` is not a reserved word:
existing filenames containing spaces or parentheses are still found by probing the
filesystem. Pending or blocked contextual paths use the pointed filename for
feedback, not an unverified multiword prose guess. Unverified rooted spaced paths retain
spaces only when the final component has an extension and no earlier filename-like
word makes their extent ambiguous; other multiword guesses require validation.
Validated files always retain their complete path.

Source references such as `install.sh:889–919`, `src/main.rs:12`, and
`src/main.rs:12:4` retain the full underline but resolve only the filename.
Line and column values must be positive; ranges accept `-` or `–` and must not
run backwards. Relative source names still require the exact pane's trusted CWD.
Windows, macOS, and Linux select the referenced file in its containing folder.
Line metadata does not launch an editor or restrict the file's type or contents.
Grouped citations such as `(src/main.rs:924, :934, :375).` share one explicit path
and accept up to eight validated locations. Pointing at a location selects its
metadata; pointing at the filename selects the first location. The complete group
is underlined and validated together; separators and outer punctuation do not
initiate navigation. Malformed members invalidate the whole group. Group anchors
use unquoted paths without spaces; quoted individual references support spaces.
A spaced anchor carrying grouped locations is entirely inert, including the
anchor itself, rather than falling back to a shorter filename. Unwrapped groups
start a segment or follow another complete group; after prose, use `()`/`[]`/`{}`
to make the anchor boundary explicit. A wrapper after plain words is read as
prose; it is not a continuation of a spaced relative filename.

### PowerShell directory links

Interactive PowerShell 7.2 or newer started by SonicTerm adds full local file-URI
links to the default directory display. A name split across display rows retains
the same target on each fragment; padding and following entries are not linked.
Mode, date, length, and name colors are preserved. `ls` remains `Get-ChildItem` and
object pipelines remain unchanged. Explicit `Format-Table` keeps its native view.
Plain-text/redirection output omits terminal decoration.

The integration is process-local, embedded in SonicTerm, and writes no profile or
format file. Custom file-name getters or nonstandard file views are left alone;
legacy PowerShell and constrained-language hosts keep their original formatting.
Existing output is not rewritten. Local-target validation still applies; clicking
an executable reveals it rather than runs it.

### Manual link checks

From the repository root, run `./scripts/test-local-link-actions.ps1` inside
SonicTerm on Windows. It prints numbered cases with expected previews and click
results, and creates inert files in a unique temporary directory. It does not
open targets, change configuration, or write the clipboard. Delete the printed
fixture directory after testing.

Use `-Group Web`, `Osc8`, `Paths`, `Wrappers`, `Source`, `Negative`, `Wrapping`,
or `KnownGaps` to inspect one group at a time; the default is `All`. Known gaps
are labeled separately, not represented as supported behavior. For wrapping
checks, resize the window and keep the complete target visible. Report the group,
case ID, preview, and observed click result. This manual matrix complements the
scanner/app regression tests; it is not exhaustive proof over arbitrary text.

### Local target behavior

Use Ctrl+click on Windows/Linux or Cmd+click on macOS.

| Target or state | Expected behavior |
| --- | --- |
| Existing ordinary directory | Navigate into the directory in the file manager. |
| Existing regular file, including scripts, executables, installers, and shortcut files | Open its containing folder and select the file itself. Never execute it, follow a shortcut, or invoke its associated application. |
| macOS application/package directory | Select the package in Finder without launching it. |
| Existing bare filename in a listing or prose | Resolve against the exact pane's trusted local working directory; underline and select only the validated filename, including spaces. |
| Unverified bare name or ordinary text | No preview, file action, error notification, or clipboard write. Listing metadata is not a filepath. |
| Detected path text whose candidates all name no file | No underline or preview. A modifier-click is an ordinary terminal click: no notification and no clipboard write. A debug log line is still written. |
| Explicit filepath clicked before validation finishes | Show the filepath and the validation-pending reason on modifier-click. Do not navigate or copy on the first click. |
| Local file URI or OSC 8 link naming no file | Show the filepath and the missing reason on modifier-click. Do not navigate or copy on the first click. |
| Explicit blocked or rejected filepath | Show its filepath and refusal reason; never bypass identity or locality checks. |
| First file-manager action failure | Show the attempted filepath, reason, and second-click copy instruction. Leave the clipboard unchanged. |
| Second modifier-click on the same failed filepath while its error is visible | Copy that filepath instead of retrying, and report copy success or failure. |
| Dismissed, expired, or replaced error | A subsequent click starts a new attempt rather than confirming the previous error. |
| HTTP/HTTPS or mail URL | Keep URL preview and browser/mail navigation. |

Explicit filepaths include native absolute paths, `./`/`../`/`~/` paths,
relative paths containing separators, source-location references, and local file-URI
or native-path OSC 8 destinations. Explicit paths retain spaces in their filenames.
For unverified source references with a bare filename, failure feedback excludes
surrounding prose; spaced bare filenames require filesystem validation or an
explicit path/OSC 8 destination. Bare names become filepath targets only after
filesystem validation. File extensions, executable permissions, and file contents
do not prevent selection. On Windows, SonicTerm must be able to read each part of the
path or, where reading is denied, execute it (traverse it, for a folder); a part that
allows neither, or one another program holds without read sharing, is refused, and while
a check runs, other programs cannot rename or delete the parts it holds. Symlinks anywhere
in the path are followed, and the target they resolve to decides whether a file is
selected or a folder navigated; a dangling or looping link is refused. On Windows,
resolving a link to a network share contacts that server, so paths are checked part by
part from a drive letter that maps exactly to a `\Device\HarddiskVolume<N>` volume whose
root reports a local disk, holding each checked part open; a symlink or junction is
followed only between local fixed disks, and no remote volume is opened. Paths on mapped
network drives, `subst` drives, optical or RAM drives, and dynamic-disk volumes or shadow
copies mounted on a letter, and paths through a folder where a volume is mounted by GUID,
are not linked, and a path on a letter that names no drive is refused rather than reported
missing. Links to a UNC path or a device path, links on removable drives, and other
reparse points such as cloud-file placeholders are refused before anything they name is
opened. At dispatch, Windows walks the path again and hands the shell the link-free
path it walked while every part stays held, so no folder above the final file or folder
can be renamed, removed or turned into a link, and a file reached through a link is
selected in its real folder. The shell, Explorer and the file's handler then open that
path themselves: the final part can still change in place, and nothing is held once the
shell call returns. A process in your own logon session can redefine drive letters and
reach the network directly, so it is out of scope. Special devices and unsupported
remote/network paths remain protected. Every platform revalidates target identity and kind, following the whole link
chain again, immediately before dispatch.
All platforms navigate directories and reveal files with the file selected,
without invoking the file's application. Windows selects files through
`SHOpenFolderAndSelectItems`; Finder uses `/usr/bin/open -R -- <target>`; Linux
uses `org.freedesktop.FileManager1.ShowItems`. Unavailable or rejected selection
is reported in the requesting window without falling back to file opening or
parent-only navigation. Only a validated local target invokes a native file action.
Explicit filepaths that are pending, blocked, or rejected, and local links that name
no file, receive click-triggered feedback; detected text that names no file and
guessed bare-name spans do not.
The first failed action shows the attempted filepath, reason, and an instruction to
click the same link again while the error is visible. It does not change the clipboard.
The second modifier-click on that same failed filepath copies it instead of retrying
navigation, then reports copy success or failure. Dismissed, expired, or replaced
notifications and clicks on another target do not confirm a previous failure.
Short notifications fit their longest shaped line. Notifications preserve newlines
and wrap Unicode graphemes; content exceeding the viewport is marked with an ellipsis.
Hover never copies. Native file-manager errors return only while the initiating
pane still belongs to its window. A click without the modifier keeps normal selection.
Directory navigation retains each platform's ordinary directory opener. Path-based
file-manager requests still have the normal pathname race after revalidation.

OSC 8 destinations with native absolute paths (including Windows `C://…`),
Windows drive-rooted `file:c://…` links, and local `file://` URIs enter the same
filesystem authorization path. Local `#3`, `#L3`, and ascending `#L3-L7` fragments
are source-line metadata, not filename content; selection uses the file alone.
This convention also applies to native absolute OSC 8 destinations. For a literal
filename ending in `#3` or `#L3`, use a file URI with `%23` for the hash. Plain-text
native filename scanning retains its existing literal-hash behavior. File URI escapes
are decoded once; native-path percent characters remain literal. Remote authorities,
UNC/device paths and malformed destinations are rejected without using the displayed
label as a substitute. HTTP/HTTPS and mail links retain their existing behavior. The
URI opener itself accepts only `http`, `https`, and `mailto` and refuses every
`file:` URI, so a file link reaches the filesystem only through this authorization path.

Opening a URI on Windows takes the same shell-free boundary as a validated
local target: `ShellExecuteExW` receives the URI as one NUL-terminated UTF-16
string, so no command interpreter parses it. Environment substitution stays disabled, so a
percent-delimited URI such as `https://example.com/%20space` or one containing
`%USERNAME%` reaches your browser or mail client exactly as shown on screen
rather than expanding to an environment value.

Set `terminal.clickable_bare_names = false` to disable contextual names. Set
`terminal.clickable_local_targets = false` to disable every raw local target.
Set `terminal.clickable_path_max_chars` to change the longest detected candidate.
The local-target setting also applies to local file URIs and native-path OSC 8 links;
web/mail URI links remain enabled. For exact defaults and reload
behavior, see [Configuration](Configuration).

### Run a command from a launcher

A launcher (or you) can ask SonicTerm to run one program in a new window.

```text
sonicterm [OPTION...] [(-e | --command | --) PROGRAM [ARG...]]
sonicterm --open-script PATH
sonicterm --help
```

The Windows executable is `sonicterm-windows.exe` and the macOS one is
`SonicTerm.app/Contents/MacOS/sonicterm-mac`; both take the same options. On macOS,
`open -na SonicTerm --args -e PROGRAM` starts it too.

| Option | Meaning |
| --- | --- |
| `-T TITLE`, `--title=TITLE` | Window title and first tab label. The value is taken verbatim, even `-T -e`. |
| `--dir=PATH`, `--working-directory=PATH` | First tab's working directory. A relative path resolves against the current directory; it must exist. |
| `--hold` | Keep the first pane open after its process exits, even after a clean exit. |
| `-e`, `--command`, `--` | Run `PROGRAM` with every later argument, unchanged. |
| `--open-script PATH` | Open `PATH` as a draft (below). Cannot be combined with any other option. |
| `--help` | Print usage and exit. |

Options are read only before `-e`, `--command` or `--`; everything after belongs
to the program, so `sonicterm -e ls -T x` passes `-T x` to `ls`.

- **No shell.** `PROGRAM` runs directly with its exact arguments. `-e` takes one
  program name: `-e "cmd args"` names a program called `cmd args`. To use shell
  syntax, run the shell yourself: `sonicterm -e sh -c 'make && make test'`.
- **Program lookup.** A bare name is searched on `PATH` (absolute entries only); a
  path runs as given, relative to the first tab's directory. On Linux and macOS a
  text file runs only when it starts with `#!` naming an interpreter, and a file
  the system cannot run is refused, never handed to a shell. On Windows `.exe` and `.com` are
  found; `.bat` and `.cmd` files are refused, because Windows would run them through
  `cmd.exe` with quoting SonicTerm cannot make safe. Run them with
  `sonicterm-windows.exe -e cmd /c script.bat`.
- **Errors.** An unknown option, a stray argument, a missing or repeated value,
  conflicting options, or a `--dir` that is not a directory prints usage and exits
  with status `2` (on Windows, usage appears only when started from a console). A
  program that cannot start still opens its tab, which shows the reason; no shell
  starts in its place.
- **Working directory.** Without `--dir`, Linux starts the first tab in the
  current directory (else `$HOME`), for a shell or a command. Windows and macOS do that
  for a command; a plain shell starts in the home directory. On macOS a command started
  from `/`, where the system starts every app, also starts at home. A missing `--dir` is an
  error, never silently `$HOME`.
- **Exit.** A pane closes when its program exits with status `0`. Any other exit,
  a signal, an unknown status, or `--hold` keeps the pane and adds one line such as
  `[process exited with code 1]` or `[process killed by signal SIGKILL]` to its
  output. The line is written by SonicTerm, not sent to the program.
- **Arguments macOS adds.** The macOS build ignores the arguments the system itself passes
  to an app before `-e`, `--command` or `--`: `-psn_…`, and `-NS…` or `-Apple…` settings with
  their value.
- **One window per launch.** Each invocation starts a new process and window.

To make SonicTerm the terminal other Linux programs open, see
[Platform Integration](Platform-Integration) and [Packaging](Packaging).

### Open script files as drafts

Installed macOS builds can appear in Finder’s **Open With** menu for `.sh`,
`.command`, and `.tool`. The Windows MSI registers SonicTerm as an available
handler for `.ps1`, `.cmd`, `.bat`, and `.sh`. Linux packages install a hidden
entry that offers SonicTerm for shell scripts; it runs
`sonicterm --open-script %f`. Installation does not replace the current default
handler.

Opening a supported file creates a tab whose working directory is the file’s
parent. SonicTerm safely quotes an absolute path and inserts a command at the
prompt **without Enter or another control byte**:

- POSIX `sh`, `bash`, `zsh`, `dash`, or `ksh`: `.sh`, `.command`, `.tool`;
- PowerShell or `pwsh`: `.ps1`, `.cmd`, `.bat`;
- Command Prompt: `.cmd`, `.bat`, provided the path contains none of `%`, `!`,
  or `"`.

Review, edit, submit, or clear the draft yourself. An unknown shell, unsupported
shell/script pair, relative or non-Unicode path, control character, or unsafe
Command Prompt path still opens the tab but shows a warning and inserts no
command.

This is a draft-input feature, not a sandbox. Shell startup files run first and
can read PTY input. A startup profile that reads and evaluates input can execute
or consume the draft without Enter. Do not select SonicTerm as a script handler
when your shell startup code does that. SonicTerm itself does not run the script
or interpreter for the open action.

On Linux and Windows, each file-association invocation starts a new SonicTerm
process. On macOS, later open requests go to the running app and add tabs.
A draft is never run; only `-e`, `--command` or `--` runs a program.

### Open executables and terminal links on macOS

Installed macOS builds also appear in **Open With** for Unix executables, and can
handle `ssh:` and `x-man-page:` links. Installing changes no default.

- **Native programs.** Opening a native Mach-O executable runs it directly in a new
  tab whose working directory is the program's folder. The tab stays open after the
  program exits so its output stays visible. A program that is quarantined because
  it was downloaded is not run: a shell opens in its folder with "Not run: <name> is
  quarantined (downloaded). Run it yourself after review." A program without the
  execute permission is not run either. SonicTerm never changes either.
- **Scripts are never run by an open.** A `.sh`, `.command` or `.tool` file gets the
  draft described below; an executable script without an extension (`#!` first)
  opens a tab with a warning and no draft. Folders, application bundles and
  anything inside a bundle open a shell beside them with a warning.
- **`ssh://[user@]host[:port]`** runs `/usr/bin/ssh [-l user] [-p port] -- host` in
  your home folder. The host is an ASCII name, an IPv4 address or a bracketed IPv6
  address; passwords, queries, paths and percent-encoded `%`, `/`, `@`, `:` or
  control characters are refused.
- **`x-man-page:///page`, `x-man-page://page` and `x-man-page://section/page`** run
  `/usr/bin/man [-S section] -- page`.
- A rejected link opens no tab and shows a warning naming the scheme and the part
  that failed, never its value. `telnet:` links are not handled.

### Choose SonicTerm as the default

Installing SonicTerm never changes a default handler. To choose it, run the
palette-only command for your OS (see [Keybindings](Keybindings)). It first
shows what will change; nothing changes until you choose **Apply**, and
**Cancel** or Esc changes nothing. The result appears in the green notification.

- **macOS.** Lists the content types (`public.shell-script`,
  `com.apple.terminal.shell-script`, `public.unix-executable`) and the URL
  schemes (`ssh`, `x-man-page`) that the installed bundle declares, and makes
  SonicTerm their default. macOS may ask you to confirm some of them. The report
  lists each item as changed, denied, cancelled, failed (with the error domain and
  code) or pending, and says when only part was applied. Run it from
  `/Applications`: a copy running from the disk image or a translocated copy
  is refused with "Move SonicTerm.app to /Applications", a copy Launch Services
  has not registered is refused, and a `cargo run` build reports "Missing bundle".
  Afterwards `open ssh://host` opens SonicTerm, a `.sh` opens as a draft, and a
  native executable runs as described above.
- **Linux.** Makes the hidden `com.d0n9x1n.SonicTerm.open-script.desktop` entry the
  default for `application/x-shellscript` and `text/x-shellscript`, so shell
  scripts open in SonicTerm as drafts. It then reads each type back and reports
  whether it now names that entry. This is not the terminal choice: the report
  lists the `update-alternatives`, `xdg-terminals.list` and KDE steps for you to
  take yourself. Without xdg-utils it reports "xdg-mime not found (install
  xdg-utils)"; with the entry missing (an uninstalled tarball) it points to
  [Packaging](Packaging).
- **Windows.** Windows lets only you change default apps, so SonicTerm changes
  nothing. The command opens Settings › Apps › Default apps at SonicTerm's page
  when the per-app link works, otherwise the general page, and tells you to choose
  SonicTerm for `.ps1`, `.cmd`, `.bat` and `.sh`. If Settings does not open, the
  notification gives the steps as text.

### Let an agent act on SonicTerm

Agents such as Claude Code and Copilot CLI can read panes and, within the scope
you choose, act on them through SonicTerm's local MCP server. It is off by
default. [MCP Server](MCP-Server) shows how to turn it on with
`[mcp] enabled = true`, connect an agent through the bundled `sonicterm-mcp`
bridge, and choose what the agent may control.

### Configure and troubleshoot

Use these canonical pages instead of duplicating their detailed rules here:

- Preferences, defaults, reload, and save: [Configuration](Configuration)
- Shortcuts, actions, and READONLY controls: [Keybindings](Keybindings)
- Theme schema and colors: [Themes](Themes)
- Logs, crash files, and diagnostics: [Logging](Logging)
