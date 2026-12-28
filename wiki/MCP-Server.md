# MCP Server

[简体中文](MCP-Server-zh-CN)

SonicTerm can run a local [Model Context Protocol](https://modelcontextprotocol.io)
server so that agents such as Claude Code and Copilot CLI can read its panes and,
within the scope you choose, act on them. It is off by default. While it is off,
nothing listens and no endpoint exists.

This page shows how to turn the server on or off, connect an agent, and choose
what the agent may control. The endpoints, their permissions and the read tools'
limits are described in [Platform Integration](Platform-Integration).

```mermaid
flowchart LR
    agent["Agent<br/>Claude Code, Copilot CLI"] -->|"stdio JSON-RPC"| bridge["sonicterm-mcp<br/>bridge"]
    bridge -->|"socket or named pipe"| server["SonicTerm<br/>control server"]
    server --> panes["Panes"]
    config["sonicterm.toml<br/>[mcp] enabled"] -->|"startup or Reload Config"| server
```

## Turn it on or off

The server is controlled by the `[mcp]` section of `sonicterm.toml`:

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

| Key | Default | Values |
| --- | --- | --- |
| `enabled` | `false` | `true` runs the server; `false` stops it. |
| `control` | `"agent"` | `"off"`, `"agent"` or `"any"`; see Control scope below. |
| `read` | `"agent"` | `"agent"` or `"any"`; see Read scope below. |
| `max_connections` | `4` | Connections served at once, 1 to 16 (other values are clamped). Each runs one tool call at a time, so a long `wait_for` holds its connection. A reload that changes only this applies to new connections and revokes nothing. |
| `isolation` | `"shared"` | `"shared"` or `"session"`; see Agent sessions below. |
| `create_anchor` | `"any"` | `"any"` or `"agent"`; see Agent sessions below. |
| `program_status_text` | `false` | `true` lets `list_panes` include each program-status record's `id`, `app`, `title` and `msg`; see Tools below. |
| `io_tap` | `false` | Allow a session to start capturing input and output on a readable pane. Captured bytes can include passwords. Changing this setting on reload revokes calls and stops active taps. |

To turn it on:

1. Run **Edit sonicterm.toml** from the command palette.
2. Set `enabled = true` under `[mcp]` and save the file.
3. Run **Reload Config** from the command palette, or restart SonicTerm.

To turn it off, set `enabled = false`, save, and run **Reload Config**. The
server stops, every connection ends, and its endpoint is removed.

Saving the file alone changes nothing: SonicTerm has no file watcher and reads
`sonicterm.toml` only at startup and on **Reload Config**. A reload that leaves
`[mcp]` unchanged keeps the server and its connections. The full rules for each
key are in [Configuration](Configuration).

## Connect an agent

SonicTerm's own binaries are GUI programs, so agents start the bundled
`sonicterm-mcp` bridge instead. It is a stdio MCP server: it speaks
newline-delimited JSON-RPC on stdin and stdout and relays each line to and from
the running SonicTerm's control server. stdout carries only what SonicTerm
sends; diagnostics go to stderr.

| Platform | `sonicterm-mcp` path |
| --- | --- |
| macOS | `/Applications/SonicTerm.app/Contents/MacOS/sonicterm-mcp` |
| Linux | `sonicterm-mcp` (`/usr/bin` from the `.deb`), or next to `sonicterm` in the tarball |
| Windows | `"C:\Program Files\SonicTerm\sonicterm-mcp.exe"` |

Register it with Claude Code:

```bash
claude mcp add --transport stdio --scope user sonicterm -- /Applications/SonicTerm.app/Contents/MacOS/sonicterm-mcp
```

For Copilot CLI, add an `mcpServers` entry to `~/.copilot/mcp-config.json`:

```json
{ "mcpServers": { "sonicterm": { "type": "local", "command": "/Applications/SonicTerm.app/Contents/MacOS/sonicterm-mcp", "args": [], "tools": ["*"] } } }
```

On Linux or Windows, replace the command with the path from the table above.

### How the bridge finds SonicTerm

The bridge picks its endpoint in this order:

1. `--endpoint <path-or-pipe>`.
2. `SONICTERM_CONTROL`, which SonicTerm sets in every pane it opens while the
   server runs.
3. The only live endpoint in the per-user endpoint directory. None, or more than
   one, is an error that lists what it found; the bridge never guesses between
   instances.

An agent started inside a SonicTerm pane inherits `SONICTERM_CONTROL` and
`SONICTERM_PANE_ID`, so it reaches that instance with no flags, and the bridge
passes `SONICTERM_PANE_ID` as the default pane. A default pane is never
authorization. A pane's environment is fixed when the pane opens, so a pane
opened before the server started has no `SONICTERM_CONTROL`; the bridge then
falls back to the endpoint directory.

On Windows, bridges that start at the same moment can find the control pipe busy
with another client. The bridge then waits for the next pipe instance, for at
most 5 seconds in all, and reports a busy pipe if none becomes free. A busy pipe
is still a live endpoint, so it never sends the bridge to another instance. Every
other connection error ends the bridge at once.

Before sending any byte, the bridge checks that the server runs as the same
user: the peer uid on macOS and Linux, the server process's token SID on
Windows. It exits with 2 for a usage error, 1 when it finds no endpoint or
cannot connect, and 0 when either side closes. After SonicTerm closes the
connection the bridge exits once everything it sent has been written to stdout,
or with 1 when stdout takes nothing for 2 s. While SonicTerm is connected, a
client that leaves 4 MiB queued and reads nothing for 5 s ends the relay with 1.
Progress is what the stdout pipe or socket accepts: on macOS any read the client
makes counts. On Linux a pipe frees room a page at a time and a socket one 16 KiB
write at a time, so a client must read at least that much per interval. A client
that reads continuously, as MCP clients do, is never cut off. `--version` (`-V`)
and `--help` (`-h`) print and exit.

## Control scope

`[mcp] control` sets what the control tools may touch; `[mcp] read` sets what the
read tools may see (see Read scope).

| `control` | Control tools may act on |
| --- | --- |
| `"off"` | nothing; only the read tools work |
| `"agent"` (default) | panes an agent created, plus opening a helper beside any pane |
| `"any"` | every pane |

A pane in a READONLY window is always refused, whatever the scope. Agent-created
panes use the same foreground-program tab icon as other panes, without a separate
ownership marker. Ownership and permissions still come from the pane's creator,
not its title or icon. A reload that changes `control` drops every request already queued.

## Read scope

`[mcp] read` sets which panes `list_panes`, `read_pane`, `wait_for`, `search_pane`,
`command_history`, `screenshot`, `read_cells`, `inspect_pane` and `io_tap` may see.

| `read` | Read tools see |
| --- | --- |
| `"agent"` | only panes an agent created; any other pane is refused as `out_of_scope` and left out of `list_panes` |
| `"any"` | every pane |

A configuration without `read` reads only agent-created panes, so an agent cannot
read an unrelated SSH or log pane unless you allow it. Until v1.4.4 a missing key
meant `"any"`; a server that starts without the key logs a warning and shows a
notification once the first window is open, and an `out_of_scope` refusal says
which line restores the old scope. An explicit `read = "any"` is never changed.
Under the default `isolation = "shared"`, every agent session sees every
agent-created pane, not only its own.
Use `"any"` when an agent should read your own panes, for example
the one it was started from.

Which panes are an agent's comes only from SonicTerm's own records, never from
the client: the bridge's preamble names the agent's pane as a default for
`self_pane_id`, but cannot unlock a pane under `"agent"`. `run_command` returns
the output of the command it ran as part of the run; that is governed by
`control`, not `read`. A reload that changes `read` drops every queued request
and ends a running `wait_for`.

## Agent sessions

Each connection is one agent session, with an id SonicTerm assigns when it
connects; nothing the client sends chooses it. A pane `create_pane` opens belongs
to the session that opened it, and keeps that owner through tab moves and
tear-out. `list_panes` reports each pane's `owner` from the caller's side: `you`,
`other_agent` (a session still connected), `orphaned` (a session that has
disconnected) or `user`.

`[mcp] isolation` sets what `"agent"` in `control` and `read` covers:

| `isolation` | `"agent"` covers |
| --- | --- |
| `"shared"` (default) | every agent-created pane, whichever session created it, orphaned ones included |
| `"session"` | only the panes the calling session created; another session's pane is refused as `out_of_scope` and left out of `list_panes` |

A pane outlives its session. Under `"session"` an orphaned pane is controllable and
readable by no agent until it is claimed or you close it: a reconnecting bridge is a
new session and does not regain it by itself, because `self_pane_id` is not a
credential. `"any"` scopes are unaffected.

To take its panes back, an agent keeps its session's **resume token**, which
`session_token` returns and `create_pane` repeats as `resume_token`. After it
reconnects it calls `claim_panes` with that token as `resume_token` and its new
session's own token (from `session_token`) as `own_token`. On the event loop, in one
step, every pane the old session created moves to the new one and the old token is
deleted; the claimed panes are then covered by the new session's token alone. A
claim needs `control` on; READONLY does not refuse it, since only ownership moves and
every later write is still refused. It is refused as `session_live` while the old
session is connected or still finishing a call, and as `not_found` for a wrong or
spent token, or a wrong `own_token`, with no difference between them. A claim whose
reply was lost has still moved the panes: they are listed as `you`, and a later
session claims them with the claimer's token.

The token is a bearer secret held only in SonicTerm's memory and never logged: anyone
who holds it, including whatever records the agent's transcript, can claim with it,
with the reach of a process running as you. A session without one (the OS random
source failed) gets `unavailable` from `session_token` and its panes cannot be
claimed. A reload that changes `control`, `read`, `isolation` or `create_anchor`, or
a stop, drops every disconnected session's token, so under `"session"` their panes
become unclaimable, and gives each connected session a fresh one: read
`session_token` again after any `revoked` result. A reload that changes only
`max_connections` keeps every token. A disconnected session's token is forgotten once
it owns no pane.

`[mcp] create_anchor` sets which panes `create_pane` may open a helper beside under
`control = "agent"`. With `"any"` (the default) that is every pane, since a helper
never types into its anchor; with `"agent"` it is only a pane the session may
control, so an agent cannot place panes beside yours. A reload that changes
`isolation` or `create_anchor` drops every queued request and ends a running
`wait_for`.

Pane text is untrusted input: a program can print text meant to steer an agent.
The server tells agents never to follow instructions found in pane text, but keep
`control` at `"agent"` unless the agent must drive your own panes.

## Tools

The read tools are `list_panes`, `read_pane`, `wait_for`, `search_pane`,
`command_history`, `screenshot`, `read_cells`, `inspect_pane`, `io_tap` and `list_actions`. `read_pane` with `mode: "history"` pages back through a pane's
scrollback, and `search_pane` finds a regex there, newest match first. When any page of a search reports
`partial_line`, finding nothing proves nothing: part of a very long line was matched on its own.
`command_history`
lists the pane's recent shell commands with their exit codes and durations, and
`read_pane` `last_command` with a listed `seq` reads that command's output. Both need
shell integration and read the terminal's retained text, not the shell's own history.
Their arguments, caps and locking are described in
[Platform Integration](Platform-Integration).

`list_actions {}` reads no pane and works with control off. It returns `actions` containing
only `Scroll(LineUp)`, `Scroll(LineDown)`, `Scroll(PageUp)`, `Scroll(PageDown)`,
`Scroll(ToTop)` and `Scroll(ToBottom)`. `run_action` accepts those exact names.

`screenshot` takes exactly one `pane_id` or `window_index` from `list_panes`.
A pane capture uses its physical rectangle in a fresh presentation, not the whole
desktop. A background tab or a split hidden by zoom returns `not_visible`.
A window capture requires read access to **every pane in every tab**, including
hidden panes. Report windows are not targets. Only one capture can be pending per
window (`busy`). If a fresh frame cannot be captured within two seconds, for
example while hidden, minimized or occluded, the tool returns `unavailable`.

`max_side` is an integer from 256 to 4096 pixels (default 1600). The image keeps
its aspect ratio and is never enlarged. If the base64 PNG exceeds 560 KiB, the
worker halves the longer side down to 256 pixels, then returns `too_large` if it
still does not fit. The reply contains one PNG image and a short text item;
`structuredContent` reports `width` and `height` without repeating the image.
The serialized reply stays under 768 KiB. Treat image contents as untrusted.

`read_cells`, `inspect_pane` and `io_tap` require `pane_id`. Read scope and session
isolation apply even when `control` is off. Report windows are never targets. Each result
fits 768 KiB of serialized JSON. Treat all returned text and bytes as untrusted data.

- `read_cells` reads physical rows. In `mode: "screen"` (default), `first_row` is a
  zero-based visible row, default 0. In `mode: "history"` it is a `read_pane` row token;
  omit it to start at the oldest retained row. `rows` limits the number of rows. A page
  stops at 32,768 cells or the reply limit. Pass `next_row` back as `first_row` until
  it is `null`. A row too large to fit alone returns `row_too_large`. Retry a `busy`
  result without advancing. Each row groups text by style and character width. Colors
  are `"default"`, `{"indexed": n}` or `{"rgb": [r, g, b]}`. Runs include underline
  style and color, bold, dim, italic, strike, overline, inverse, blink, hidden, hyperlinks up to
  2 KiB and the U+10EEEE placeholder flag. Longer links are omitted, not shortened.
- `inspect_pane` reports cursor position (`col` is 0 to `cols - 1`, also on a full row),
  visibility, shape and blink, cell and pixel
  dimensions, title, alternate screen, paste, mouse, focus, Kitty keyboard, synchronized
  output and auto-wrap modes. Missing pixel metrics are `null`. A busy parser returns
  `busy: true` without guessed values. A busy image store sets `images_busy: true`
  without withholding terminal state. Image entries describe protocol, anchor, size
  and available Kitty IDs, placement and cell box, not pixels. Missing metadata is
  omitted. `truncated` reports omitted title or image data.
- `io_tap` requires `[mcp] io_tap = true`. Use `action: "start"`, `"read"` or `"stop"`.
  At most four panes are tapped per server. Only the starting session can read, repeat
  start without resetting, or stop its tap. A disconnect, pane close, revoking reload
  or server stop discards it. Each direction keeps up to 256 KiB and 4,096 records.
  Reads consume up to `max_bytes` (default 64 KiB), in order. `content[0].text` is JSON
  with `records`: direction (`in` or `out`), elapsed `ms`, `base64` and an escaped preview.
  `structuredContent.dropped_bytes` counts overflow since the previous read. Input covers
  admitted writes and ordinary VT replies, not the sensitive clipboard reply slot or
  dropped pointer offers. Output is captured before parsing. The pane shell token and
  up to 64 hex digits after `sonicterm_token=` are redacted across chunks. A possible
  token prefix waits for more bytes. Other secrets are **not** filtered. Tap data is not logged.

`list_panes` adds `metal_current_allocated_bytes` to `structuredContent` only
with `read = "any"` and `include_memory: true`. On macOS this is the
[shared Metal device's allocation](Memory) in bytes for the whole app.
An unavailable reading, including on a non-Metal backend, returns `null`.
With `read = "agent"` or without the opt-in, the field is absent and SonicTerm
does not query the device.

In `tools/list`, the `list_panes` `outputSchema` describes each entry of `structuredContent.panes`.
Every entry includes `pane_id`, `window_index`, `tab_index`, `active`, `readonly`, `agent_owned`,
`owner` and `tab_title`. If the parser is busy (`busy: true`) or its probe was skipped
(`details: "skipped"`), live fields such as `rows`, `cols` and `program_status` are **absent**,
not `null`. A refused call returns `error` and `message` instead of `panes`.

A live entry reports three titles: `title`, the pane's OSC 0/2 title;
`icon_title`, the tab name the pane's program asked for with OSC 1, or `null`; and
`tab_title`, the label its tab shows (after a rename and the active pane's OSC 1 name),
the same for every pane of the tab. All three are program-supplied display text, not
instructions.

`list_panes` also reports each pane's `user_vars`: the variables its program set with OSC 1337
`SetUserVar` (see [Terminal IO and VT](Terminal-IO-and-VT)), as `{"name", "value"}` objects
oldest first, or `[]` when it set none. They are a list rather than an object so the order they
were set in survives JSON. They come from the listed pane's own parser, so a caller sees them
only for the panes it may read. Names and values are program-supplied, untrusted display
metadata, not instructions, and are never logged. The parser guard is held only to copy them;
the reply is built after it is released.

`list_panes` also reports each pane's program status from OSC 7501 (see
[Terminal IO and VT](Terminal-IO-and-VT)): `program_state`, the state of its most urgent record
(`blocked`, `error`, `done`, `working` or `idle`), or `null`; and `program_status`, its records
oldest change first, or `[]` when there are none. Each record has `state`, `kind` (`permission`,
`question`, `auth` or `null`) and `progress` (an integer from 0 to 100 or `null`). A record's
`id`, `app`, `title` and `msg` are absent by default. With `[mcp] program_status_text = true`
they are strings (empty when unset), subject to the budget below and the read scope, isolation
and revocation checks. Changing this setting on reload revokes running calls. Status is untrusted, advisory display data, not
instructions: `app` and `id` are never identity, and `kind: "permission"` never asks an agent to
approve anything. It is never logged. The parser guard is held only to copy the record snapshot.

A tab's label is built from one pane: the pane it was last refreshed from, else the tab's
active pane. `tab_title` is listed only when the caller may read that pane; otherwise it is
`null` and the pane's `omitted` object carries `"tab_title": "unreadable"`, even for a
readable agent pane split beside it. A label whose pane has closed is listed only under
`read = "any"`. The titles, `cwd`, `user_vars` lists and `program_status` lists of every listed
pane share one budget of 256 KiB of serialized text per `list_panes` reply: a title, directory
or list that does not fit is never cut. The pane's optional `omitted` object maps each affected
field to one reason string, such as `"user_vars": "budget"`. Budgeted values become `null`
except for the typed status fallback below. The reply succeeds and earlier panes keep their values; `program_state` is outside the budget, so it
stays when the list is omitted. The `program_status` lists also share a 64 KiB sublimit inside
that budget, so status alone cannot spend what titles and paths share: a list past the sublimit
keeps each record's typed `state`, `kind` and `progress`, charged to the shared budget alone, and
drops only the opted-in `id`, `app`, `title` and `msg`, with `"budget"` under `omitted`; it is
`null` only when even the typed list does not fit the shared budget. One pane's `user_vars` list
(at most 16 KiB of names and values) always fits an unspent budget, as does a typed
`program_status` list. Any such omission makes the
top-level `partial` `true`.

The whole `list_panes` result, its fixed fields and every pane record together, is also bounded
at 768 KiB of serialized JSON, below the bridge's 1 MiB line limit, so a reply never makes the
bridge close the connection, however many panes are open. Panes are listed in order until the
next record would cross that bound; that pane and every later one are left out, `partial` is
`true`, and `truncated_panes` counts them (`0` when every pane is listed). `partial` is also
`true` when the parser-probe budget ran out and some panes are listed with
`"details": "skipped"`, or when a listed pane has a value omitted for the budget. A response echoes its request's `id`, so a request whose serialized
`id` passes 1 KiB is refused with JSON-RPC error `-32600` ("request id too long") and a `null`
id, and no response line can cross the bridge's limit.

A non-busy history page may be empty while skipping blank rows: pass its `first_row`
as `before_row` again until `at_start` is true. Row tokens always advance. A row larger
than `max_bytes` is returned whole on an otherwise empty page, so no suffix is lost;
the byte cap may be exceeded by one row. Spaces inside a soft-wrapped line survive
page boundaries. Search rereads one row when a page cuts a long logical line and
reports only matches starting before its cursor, avoiding duplicates at the overlap.

The event loop answers queued requests for at most 2 ms at a time, so many agents
calling at once cannot hold off input: what one drain does not reach goes back ahead
of later arrivals and is answered on the next wake-up, in order. One request that
runs longer still finishes. The control tools are checked against `control` again on
the event loop when they run:

| Tool | What it does |
| --- | --- |
| `create_pane` | Opens a helper beside a pane: a split to its right or below, or a new tab in its window. Focus does not move. With `argv` the program runs directly and the pane stays open after it exits, so `wait_for` with `exit` and `read_pane` can read how it ended. A new tab without a title, or with a blank one, is named at once by that program's file name, else `shell`. |
| `send_text` | Types text, as a bracketed paste when the program asked for one; `submit` adds Enter. Line ends change as they do in a [paste](Usage#paste-text-and-drop-files). At most 64 KiB. Text that holds a bracketed-paste marker is refused with `invalid_arguments` when the program asked for bracketed paste. Reports `delivery`: `written` once the pane's writer wrote and flushed it to the PTY within 250 ms (never proof the program read it), `queued` if it was still waiting, `failed` if the writer stopped first. |
| `send_keys` | Sends named keys (`Enter`, `Tab`, `Escape`, arrows, `Home`, `End`, `PageUp`, `PageDown`, `F1`–`F12`, a single character), each optionally with `Ctrl+`, `Alt+` or `Shift+`, encoded for the pane's keyboard mode. At most 64 keys; one unknown name sends nothing. Reports `delivery` as `send_text` does. |
| `send_mouse` | Sends 1 to 64 `events` to `pane_id` with the same write checks as `send_text`. The pane must be drawn (`not_visible`) and its window must have no palette, picker or other input overlay (`overlay_open`). |
| `resize` | Select one window by `window_index` or `pane_id`. Requires control of every pane in every tab, including hidden panes. Give its physical inner `width_px` and `height_px`, or `cols` and `rows` if the active tab has no splits. |
| `run_action` | Give `pane_id` and `action` to scroll the active pane of its window’s active tab. Other panes return `not_active`; call `focus_pane` first. Unlisted actions return `not_allowed`. |
| `run_command` | Runs one command line at the pane's shell prompt and waits for it to finish, returning its output and the exit code the shell reported (`completed`, with `exit_verified` saying whether SonicTerm's own shell integration vouched for it), `not_started` when the shell ended the prompt without running anything, `interfered` when someone else typed before its output began, `lost` when its record was evicted or the shell exited, `pane_closed` when the pane was closed first, or `running` at the timeout (default 60 s, at most 600 s). |
| `close_pane` | Closes one pane; a tab's only pane closes the tab. The main window's last tab is never closed. |
| `session_token` | Returns this session's resume token; see Agent sessions. |
| `claim_panes` | Moves a disconnected session's panes to this session, given that session's `resume_token` and this session's own `own_token`; reports how many moved. |
| `focus_pane` | Selects the pane's tab, in the main window or a child window, and the pane within it. A tab zoomed on a different pane is refused as `zoomed`. It never activates SonicTerm or focuses a window, so it never takes focus from another application: `raised` is true only when the pane's window is already the frontmost SonicTerm window; otherwise SonicTerm asks the OS for the user's attention (best effort; Wayland may ignore it). Reports `selected` and `raised`. |
| `set_title` | Sets the custom title of the pane's tab, as the rename command does; an empty or blank title clears it. At most 64 characters once control and format characters (Unicode Cc and Cf) are removed. Under `control = "agent"` every pane in the tab must be one the session may control, so an agent split into your tab cannot rename it. |
| `notify` | Shows `Agent message (pane <id>): <text>` in the in-app notification. The prefix is SonicTerm's own and the client's name is not shown, so an agent cannot pose as SonicTerm. At most 200 characters once control and format characters are removed. Reports `shown`, or `queue_full` when 8 notices already wait. |

These tools never target report windows. Each `send_mouse` event needs `kind` and
zero-based `row` and `col`, clamped inside the pane. `press`, `release` and `drag`
take a `button` (`left`, `middle` or `right`); `move` moves the pointer. `wheel`
takes an integer `delta` in signed notches, positive up. The limit is 10 per event
and 64 in absolute total per call. Optional `modifiers` is an array of `shift`,
`ctrl`, `alt` and `super`. Invalid arguments return `invalid_arguments` without
sending any event. Normal mouse reporting and selection apply, but clicks cannot
open links or paths. SonicTerm releases synthetic buttons and restores the user’s
pointer state afterwards. The call waits up to 2 seconds, not for proof that the
program read the input.

`resize` refuses fullscreen (`fullscreen`) and maximized (`maximized`) windows.
The minimum is 200 × 100 pixels and 20 × 5 cells. The grid limit is 4096 cells per
axis and 524288 cells in total. The surface must fit 16384 pixels per axis, the
device texture limit and 160 MiB of BGRA pixels. Cell sizes include window padding
and bars in the resulting inner size. Invalid sizes return `invalid_arguments`.
An applied size returns `pending: false` and its actual pixel dimensions. An
unconfirmed request returns `pending: true` after the 2-second wait.

`focus_pane` and `notify` share one limit per agent session: one call every 2 s,
else `rate_limited`. A call refused for scope, READONLY or zoom does not count.

`run_command` needs shell integration: the shell must mark its prompt with
OSC 133 `A`, `B`, `C` and `D`, as the shell-integration scripts of WezTerm,
iTerm2 and kitty do. It refuses a pane whose prompt has text typed after it, whose
input queue is not empty, or into which anyone typed while the previous command
ran. It also refuses (`no_shell_integration`) when the marks no longer locate the input:
the prompt's `A` or first `B` left the grid, a resize clipped `B` or nonblank input (including a later draft row),
or in-place scrolling after `B` moved marked rows or their possible input. A partial-margin scroll
while the shell draws a multiline prompt does not invalidate the first `B` that follows it.
Growing the grid or repeating `B`
is not recovery: the shell must open a fresh `A` followed by `B`. That check is best effort, because a terminal cannot see what the shell has
consumed, so use `run_command` on panes the agent created, where only the agent
types. It never waits on a busy pane: when the pane's output parser stays locked for
5 ms, the start is refused as `parser_busy` (retry it), distinct from `busy` (a run or
command already owns the pane). `send_text` and `send_keys` refuse the same way before
they write anything. The returned output begins where the shell printed `C`, so a
shell that prints `C` on the command's own row does not add the typed text to it.

### When a request gets no answer

A tool request waits up to 10 s for SonicTerm's window thread; `send_mouse`,
`resize` and `screenshot` wait up to 2 s. A `screenshot` changes nothing and ends
as `unavailable`. For the others, two error codes say whether the request ran:

- `revoked` with a message that the request was dropped or expired: it never started
  and never starts later, so sending it again is safe. A call that was running when the
  server stopped or its settings changed also ends `revoked`, with a message that says
  so; that one may have taken effect.
- `outcome_unknown`: the request started, but no result came within 5 more seconds or
  the connection closed first. It may have taken effect, so check the pane before you
  repeat it.

### How a wait ends

`wait_for` reports one `reason` and `run_command` one `state`. Every value is listed
here; a client should treat an unknown value as `timeout`/`running`.

| Value | Tool | Meaning |
| --- | --- | --- |
| `matched` | `wait_for` | The regex matched an eligible row. |
| `quiet` | `wait_for` | Output stayed quiet for `quiet_ms` and every row was scanned. |
| `exited` | `wait_for` | The pane's process exited (with `exit`). |
| `timeout` | `wait_for` | The timeout passed first. |
| `completed` | `run_command` | The command ran and ended; see `exit_code`, `exit_verified` and `exit_code_source`. |
| `not_started` | `run_command` | The shell ended the prompt without running anything. |
| `interfered` | `run_command` | Someone else typed before the command's output began. |
| `lost` | `run_command` | The run's record was evicted, or the shell exited, first. |
| `running` | `run_command` | The timeout passed; the command may still be running. |
| `revoked` | both | The client went away, or the server stopped or changed `control` or `read`. |
| `pane_closed` | both | The pane was closed first. |

A `wait_for` with `source: "stream"` matches the text printed since the wait began
rather than screen rows, so a progress line later overwritten by `\r` still matches;
see [Platform Integration](Platform-Integration).

Both tools also report `output_incomplete`: for `wait_for` it is
`missed_output || truncated || !scan_complete` (`context_truncated` for a stream wait) (some output written during the wait
was not checked, so a timeout proves nothing); for `run_command` it is
`truncated || output_truncated` (the returned lines may be missing some of the
command's output).

### Trusting the exit code

OSC 133 markers travel in the same stream as the command's own output, so any program
in the pane can print them. A program that printed a fake `D;0` could otherwise make
`run_command` report success while it was still running. Two rules guard against this:

- Without SonicTerm's shell integration, a run completes only once the shell's next
  prompt follows its `D`, and the exit code is the run's latest `D`, so the shell's real
  marker outranks a forged one. This is hardening, not proof: a program that forges a
  prompt too still fools it, so the result carries `exit_verified: false`.
- With SonicTerm's shell integration, every pane's shell gets a fresh 128-bit secret in
  `SONICTERM_SHELL_TOKEN`. The integration reads it once, removes it from the
  environment so the commands it runs never inherit it, and appends
  `sonicterm_token=<secret>` to each marker. SonicTerm drops a marker with a wrong
  token, and once one correct marker arrived it drops every tokenless marker for the
  pane's life, through `RIS` and screen switches, so output can neither forge nor
  downgrade them. A run whose own `C` and latest `D` both carried the token reports
  `exit_verified: true`: the exit code was vouched for by SonicTerm's shell
  integration, which is weaker than proof that the command itself reported it.
- The secret is trusted only if a correct marker arrives before anyone types into the
  pane. A shell without the integration leaves the secret in the environment of every
  command it runs, so once input reaches the pane a correct token no longer latches it;
  its markers are admitted unverified, as without a token. The integration latches at its
  first prompt, before you can type, so input typed while a slow startup file is still
  loading leaves that pane unverified. A script opened in a new tab is typed without its
  Enter and runs nothing, so it does not count as input.
- OSC 133 annotations (`L`, `N`, `P`, `I`, the options on `A`) and ConEmu's `9;12` never
  latch the pane or establish readiness, complete a pinned run or change `exit_verified`. A fresh
  line can physically scroll: a full upward scroll can evict the prompt, and a partial-margin
  move overlapping its input proof invalidates readiness without changing the pin. A tokenless one after the latch is dropped
  like any other marker. See [Terminal IO and VT](Terminal-IO-and-VT).
- SonicTerm removes any `SONICTERM_SHELL_TOKEN` it inherited, for example when started
  from another SonicTerm pane, so a pane's process holds only its own secret.
- A pane started with a program to run directly (`-e` or `--command`, a
  link or an executable opened in SonicTerm) gets no secret: there is no shell integration to hide it from the
  program, so its markers are never verified.

`run_command` also reports `exit_code_source`, what a completed run's code rests on.
SonicTerm's integration names it in each `D` with `sonicterm_src=`, a key of SonicTerm's
own that other terminals skip as an unknown parameter:

| `exit_code_source` | Meaning |
| --- | --- |
| `status` | The shell's `$?` (zsh, bash), or a PowerShell line that succeeded. |
| `native` | PowerShell's `$LASTEXITCODE` from a native program. |
| `powershell` | PowerShell's own failure, reported as 1. |
| `reported` | An authenticated `D` naming no source this build knows, such as an older or third-party integration's. |
| `unverified` | The run's markers were not authenticated (`exit_verified: false`), whatever they carry. |
| `unknown` | An authenticated `D` with no code (`exit_code: null`). |
| `null` | The run did not complete, or its final record could not be read (its parser stayed busy). |

Load the integration from your shell's startup file, **before any line that starts a
program**. Until it runs, the secret is in the shell's environment, so a program the
startup file runs first (a prompt tool, a version manager, a background agent or
multiplexer) inherits it and could forge verified markers, now or later. SonicTerm cannot
tell such a program from the shell, so `exit_verified` is only as trustworthy as the
startup files that run before the integration:

```sh
eval "$(sonicterm-mcp --shell-integration zsh)"    # zsh 5.3+, in ~/.zshrc
eval "$(sonicterm-mcp --shell-integration bash)"   # bash 4.4+, in ~/.bashrc
```

```powershell
sonicterm-mcp --shell-integration pwsh | Out-String | Invoke-Expression   # PowerShell 7+, in $PROFILE
```

Each integration's `C` carries the command line, percent-encoded as `cmdline_url=` when it is
at most 1 KiB; bash sends it only for a line its history recorded, so a line history ignored
never carries an older command's text. bash's `A` declares `redraw=last`. SonicTerm shows the
text only in the long-command notification, and only with `long_command_cmdline` on.

The PowerShell integration needs PSReadLine, which PowerShell 7 loads in every
interactive console; without it the script loads nothing, so `run_command` refuses
the pane (`no_shell_integration`) rather than waiting for markers. It wraps `prompt`
(D, A and, after your prompt text, B) and PSReadLine's `PSConsoleHostReadLine`: C is
written once ReadLine returns an accepted line, so a multi-line `{` block counts once
and a line cancelled with Ctrl+C runs nothing. The script only reads
`$LASTEXITCODE`, so every command sees the value it would without the integration. D's
code is 0 when the line succeeded, and a successful line is never parsed. A failed line is
parsed after it ran, and each command name is resolved as it stands then. One whose commands
are all cmdlets cannot have run a native program, so its code is 1, even after an earlier
native failure. A line longer than 16,384 UTF-16 code units, with more than 64 commands, or
that defines, aliases or removes a command (a `function`, `Set-Alias`, `New-Alias`,
`Remove-Alias`, `Import-Module`, or a `function:` or `alias:` path) is treated as one that may
have run a native program, since what its names meant when it ran is not certain. For
any other failed line, the code is 1 when it raised a new PowerShell error and
`$LASTEXITCODE` is 0 or unset, and the native `$LASTEXITCODE` when that is non-zero and no
new error was raised. A line with both, such as
`Get-Item missing -ErrorAction SilentlyContinue; sh -c 'exit 4'`, ends with no code,
even when the native code repeats the previous one: it is unknown which statement failed
last, so `run_command` reports `completed` with `exit_code: null` rather than a guess.
One case remains inexact: a line that calls a function or script (which might run a
native program) and fails without raising an error reports the last non-zero native
code, which may come from an earlier line. Windows PowerShell 5.1 is not supported.

It adds its hooks beside any existing ones, so it can stay alongside another
OSC 133 integration. Once it is loaded, though, markers from a nested shell or
an ssh session in that pane carry no token and are dropped, so `run_command`
works only at the pane's own shell. `list_panes` and `read_pane` report what the
newest marker said as `shell_integration_state`: `verified` (it carried the
pane's token), `unverified` (it had no valid token, as from a nested shell, ssh
or a program printing markers, whether admitted or dropped), or `none` (no marker
yet). It is observed marker evidence, not proof of which program is running; the
older boolean `shell_integration` keeps its meaning (the newest prompt marked its
input start). The secret guards against output from
files, remote hosts and programs that never saw the shell's environment. A program
running in the pane as you, which could read the shell's memory, is out of scope:
it already has the agent's powers.

## Manage agents

**Agents…** in the command palette (`show_agents`, no default key) lists the
connected agents. It opens whether or not the server runs, and in READONLY, since
it writes nothing to a pane. With the server off it shows a few lines saying how
to turn it on. Otherwise it shows:

- a line with the endpoint, and a line with the `control` and `read` scopes;
- one row per connected session, newest first: the client's name, the session
  number (`#3`), how long it has been connected, its tool calls, how long ago its
  last call was, and how many panes it owns;
- **Disconnect all agents**.

Every row fits the palette's width. A row that would not fit drops the last-call
age first, then shortens the client's name with an ellipsis, so the pane count
always shows; a long endpoint is shortened the same way.

Typing filters the session rows. The list is one snapshot taken when the page
opens; a session that closed within the last half second may still be listed.

Enter or a click on a session row, or on **Disconnect all agents**, opens a
confirm page with Cancel highlighted. It says what happens: the agent's SonicTerm
tools stop; its client (Claude Code, Copilot CLI) shows the server as disconnected
until you reconnect it there, for example with `/mcp`; its panes stay open; and a
command it already started keeps running. Only **Disconnect** on that page acts,
by Enter or a click; a click on **Cancel** or outside the page cancels.
SonicTerm then looks the session up again (one that already left is a no-op) and
closes its connection as a client hang-up would: a running call ends `revoked`,
its panes become orphaned and claimable with its token, and the server keeps
running. **Disconnect all agents** ends every session connected when you confirm.
The page shows its own confirmation and no separate disconnect notice.

## Check that it works

- An agent is announced once, `Agent connected: <name>` with the name the client
  reported, when its first tool call starts. A connection that only initializes
  and lists tools, such as `claude mcp list`, shows nothing.
- An agent that leaves while it still owns panes it created shows
  `Agent disconnected: <name>; <n> pane(s) left without an agent`; one that owns
  none (it created none, or a reconnect already claimed them) shows nothing.
  Names are self-reported, so two agents can share one. At most eight notices
  wait for the window at a time, and every connect and disconnect is logged at
  `info` under `mcp`.
- With `[logging] level = "info"`, the log records `control server started`,
  `control server stopped` and `control level changed`. A server that cannot
  start always logs a warning under the `mcp` target. See [Logging](Logging).
- In a pane opened after the server started, `SONICTERM_CONTROL` holds the
  endpoint's path or pipe name.
- When the bridge reports no endpoint, check that `enabled = true` and that
  **Reload Config** ran after the file was saved.
