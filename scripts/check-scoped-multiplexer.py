#!/usr/bin/env python3
"""Fail on any multiplexer program name or kind written in first-party code outside its helper modules.

A multiplexer started without `-L <name>` or `-S <path>` talks to the default server of the user
running it, and a server kill there ends every session they have. So every command line comes
from one helper per language, which puts the private server first and refuses anything that
could name another: `scripts/multiplexer.py` for Python, and for Rust the kinds in
`crates/sonicterm-types/src/multiplexer.rs` with sonicterm-app's test-only
`multiplexer_command.rs`. A caller names the multiplexer by its kind (`Kind` in Python,
`Multiplexer` in Rust) and passes it only to the helper, which maps it to the program.

This check is deny by default. A name is one of the lowercase `multiplexer.Kind` member names,
matched as a whole word in any case: letters, digits and `_` may not touch it, so a path,
`.exe`, a hyphenated word, a quoted literal and an identifier spelled that way all match, and
`TMUX_PANE` does not. Every occurrence fails, in code, strings, comments and prose alike, in:

- tracked `.py`, `.rs`, `.sh`, `.bash` and `.ps1` files, except the vendored trees the Rust
  comment gate skips (`rust_comment_model.py`'s `EXCLUDED_PREFIXES`, with its authored files
  inside them kept);
- the whole text of every tracked `.github/workflows/*.yml` or `*.yaml` file, so a `run` key
  however it is spelled or quoted, and every other key, is read.

Not scanned: the helper modules and their own test files (`HELPER_MODULES`). The one form that
passes is a kind as the first argument of a helper call (`HELPER_CALLS`): in Python
`multiplexer_argv(Kind.<NAME>, ...)`, with any module prefix or as `kind=`, and in Rust
`multiplexer_command(Multiplexer::<Name>, ...)`, with any path prefix; the call may span lines.
A kind anywhere else, bound to a variable, compared, or passed to anything else, fails, and so
does any identifier spelled as a name, such as the removed name constants. A rename on import
fails too, across whitespace and newlines: any `as` in `from multiplexer import`, `import
multiplexer as`, and any `as` in a Rust `use` whose path reaches `RUST_MODULES`, so review and
search follow every use to the helper.

`-S` is refused next to a multiplexer, since a socket path may be a real server's and the
helpers accept only `-L` with a generated name: in Python and Rust, a string starting with `-`
and holding `S` in its option letters (`"-S"`, `"-S<path>"`, `("-S", path)`) inside a helper
call, and Rust's `Server::Socket`; in shell, `.ps1` and workflow text, such a word after the
multiplexer word in one command (lines continued by `\\` or a backtick are joined, and `;`,
`&&`, `||`, `|` and `&` end a command). Another program's `-S` (`python -I -S`, `man -S 1`) is
not flagged. No allowlist entry allows a socket line.

The one exception is `ALLOWLIST` below: entries of (path, the exact text of one line with its
leading and trailing whitespace stripped, the reason), for prose, messages, doc strings, recorded
data and process-name matching. An entry allows only lines of its path equal to its text, so
anything added to an allowed line fails. There is no allow comment. An entry whose path is
scanned but that allows no line is a finding too, so the list cannot go stale.

Limits: a name spelled indirectly (escapes, concatenation, `chr`) is not seen, nor is a kind
reached without its name (`Kind["..."]`, iterating `Kind` or `Multiplexer::ALL`) and passed on;
review catches those.

Each finding prints as `path:line reason`. Exits 1 on findings, 2 when the tracked-file list or
a file cannot be read, so an incomplete scan never passes.
"""

from __future__ import annotations

import argparse
import ast
from dataclasses import dataclass
from pathlib import Path
import re
import subprocess
import sys

import multiplexer
from rust_comment_model import AUTHORED_VENDOR_FILES, EXCLUDED_PREFIXES

PROGRAM = "check-scoped-multiplexer"
GIT_TIMEOUT_S = 60
CODE_SUFFIXES = (".py", ".rs", ".sh", ".bash", ".ps1")
WORKFLOW_PREFIX = ".github/workflows/"
WORKFLOW_SUFFIXES = (".yml", ".yaml")
HELPER_MODULES = frozenset({
    "scripts/multiplexer.py",
    "scripts/multiplexer_tests.py",
    "crates/sonicterm-app/src/app/multiplexer_command.rs",
    "crates/sonicterm-app/src/app/multiplexer_command_tests.rs",
    "crates/sonicterm-types/src/multiplexer.rs",
    "crates/sonicterm-types/src/multiplexer_tests.rs",
})
# The program names, one per kind, so this file writes none.
WORDS = tuple(kind.name.lower() for kind in multiplexer.Kind)
NAME = re.compile(r"(?<![A-Za-z0-9_])(?:" + "|".join(map(re.escape, WORDS)) + r")(?![A-Za-z0-9_])",
                  re.IGNORECASE)
# The calls a kind may be the first argument of.
HELPER_CALLS = ("multiplexer_argv", "multiplexer_version_argv", "multiplexer_command", "multiplexer_version_command")
_CALL = r"(?<![A-Za-z0-9_])(?:" + "|".join(HELPER_CALLS) + r")\s*\(\s*"
_PYTHON_KIND = re.compile(_CALL + r"(?:kind\s*=\s*)?(?:[A-Za-z_][A-Za-z0-9_]*\s*\.\s*)*Kind\s*\.\s*(?P<kind>"
                          + "|".join(word.upper() for word in WORDS) + r")\s*[,)]")
_RUST_KIND = re.compile(_CALL + r"(?:[A-Za-z_][A-Za-z0-9_]*\s*::\s*)*Multiplexer\s*::\s*(?P<kind>"
                        + "|".join(word.capitalize() for word in WORDS) + r")\s*[,)]")
_KIND_PREFIX = re.compile(r"(?:Kind\s*\.|Multiplexer\s*::)\s*$")
# `-S` names a socket path, which may be a real server's; the helpers accept only `-L <name>`.
# In code: a string starting `-S` (or an option cluster holding `S`) inside a helper call, or
# Rust's `Server::Socket`. In shell text: such a word after the multiplexer word on one command.
_SOCKET_WORD = r"-[A-Za-z]*S"
_CODE_SOCKET = re.compile(r"[\"']" + _SOCKET_WORD)
_RUST_SOCKET = re.compile(r"(?<![A-Za-z0-9_])Server\s*::\s*Socket(?![A-Za-z0-9_])")
_SHELL_SOCKET = re.compile(r"(?<![A-Za-z0-9_-])" + _SOCKET_WORD)
_CALL_START = re.compile(r"(?<![A-Za-z0-9_])(?:" + "|".join(HELPER_CALLS) + r")\s*\(")
# What ends one shell command: a separator, a pipe or the end of a line not continued.
_COMMAND_END = re.compile(r";|&&|\|\||[|&]")
SHELL_SUFFIXES = (".sh", ".bash", ".ps1")

# The helper modules a caller imports: Python's `multiplexer`, Rust's `multiplexer` (the kinds)
# and `multiplexer_command`. Any rename in an import that reaches one of them fails.
PYTHON_MODULE = "multiplexer"
RUST_MODULES = ("multiplexer", "multiplexer_command")
_RUST_USE = re.compile(r"(?<![A-Za-z0-9_])use\s[^;]*;")
_RUST_HELPER_PATH = re.compile(r"(?<![A-Za-z0-9_])(?:" + "|".join(RUST_MODULES) + r")\s*::")
_RENAMED = re.compile(r"(?<![A-Za-z0-9_])[A-Za-z_][A-Za-z0-9_]*\s+as\s+[A-Za-z_]")
_PYTHON_MODULE_RENAMED = re.compile(r"(?<![A-Za-z0-9_.])(?:[A-Za-z_][A-Za-z0-9_]*\s*\.\s*)*" + PYTHON_MODULE
                                    + r"\s+as\s+[A-Za-z_]")


@dataclass(frozen=True)
class Allowed:
    """A named exception: every flagged line of `path` whose stripped text is exactly `text` is
    allowed, for `reason`."""

    path: str
    text: str
    reason: str


# The allowed lines are written with these, so this file names no multiplexer itself: each
# name, in capitals as the removed constant and the Python kind spell it, and capitalised as the
# Rust kind does.
TMUX_NAME, RMUX_NAME = WORDS
TMUX_CONST, RMUX_CONST = TMUX_NAME.upper(), RMUX_NAME.upper()
TMUX_KIND, RMUX_KIND = TMUX_NAME.capitalize(), RMUX_NAME.capitalize()
_APP = "crates/sonicterm-app/src/app/"
_FIXTURE = _APP + "test_hooks_path_target_recording_fixture.rs"
_FIXTURE_TESTS = _APP + "test_hooks_path_target_recording_fixture_tests.rs"
_DRAWING = "doc comment: how that multiplexer draws panes, wraps or links, which the code reproduces"
_RECORDING = "recording data: the multiplexer a committed recording came from, named in its case id"
_URL = "recorded URL text, mirrored byte for byte between the capture script and the Rust fixture"
_RERECORD = "doc comments, the ignore reason and the skip message of the test that re-records from both"
_PROCESS = "test data: a process table row named by the kind's process name, which starts nothing"
_CAPTURE_DOC = "doc string: how each kind's client builds its session"

# Each entry is the exact text of one line, stripped of leading and trailing whitespace.
ALLOWLIST: tuple[Allowed, ...] = (
    Allowed(_APP + "event_loop_tests.rs",
            f"/// Each language file names both requirements for explicit {RMUX_NAME} application passthrough.",
            f"doc comment: the locale strings name {RMUX_NAME}'s passthrough setting"),
    Allowed(_APP + "memory_report.rs",
            f"\"  A process that left its shell's tree (a daemonized {TMUX_NAME} server, for example) is not listed;\",",
            "user-facing report text: an example of a process outside the shell's tree"),
    Allowed(_APP + "memory_report_tests.rs",
            f"name: sonicterm_types::multiplexer::Multiplexer::{TMUX_KIND}.name().to_string(),",
            _PROCESS),
    Allowed(_APP + "memory_report_tests.rs",
            f"- {TMUX_NAME} (101)                  12.0 MB",
            "golden report row: a child process's name"),
    Allowed(_APP + "memory_report_tests.rs",
            f"A process that left its shell's tree (a daemonized {TMUX_NAME} server, for example) is not listed;",
            "golden copy of that report text"),
    Allowed(_APP + "path_target.rs",
            f"/// rows itself. Claude Code 2.1.306, measured in {TMUX_NAME} at 64, 80, 103 and 120 columns, ends every",
            _DRAWING),
    Allowed(_APP + "path_target.rs",
            f"/// Vertical box-drawing glyphs that {TMUX_NAME}, {RMUX_NAME} and Zellij draw down the column between two panes.",
            _DRAWING),
    Allowed(_APP + "path_target_activate_tests.rs",
            f"// A 21-column alternate screen split at column 10, as {TMUX_NAME} draws it: the left pane is columns",
            _DRAWING),
    Allowed(_APP + "path_target_activate_tests.rs",
            f"// The right pane keeps one {TMUX_NAME}-style id and reopens it after each cursor move.",
            _DRAWING),
    Allowed(_APP + "path_target_activate_tests.rs",
            f"// The left pane uses an anonymous link and moves with CR LF, as {TMUX_NAME} does for the leftmost pane.",
            _DRAWING),
    Allowed(_APP + "path_target_activate_tests.rs",
            f"// {RMUX_NAME} closes the link before each cursor move; Zellij reopens it without closing.",
            _DRAWING),
    Allowed(_APP + "path_target_osc8_tests.rs",
            f"/// {TMUX_NAME} redraws a wrapped line row by row with CR LF on the alternate screen, recording no soft",
            _DRAWING),
    Allowed(_APP + "path_target_osc8_tests.rs",
            f"/// without {TMUX_NAME} popup borders around the pane.",
            _DRAWING),
    Allowed(_APP + "path_target_pane_spans.rs",
            f"/// On the alternate screen a full-screen program such as {TMUX_NAME} or {RMUX_NAME} can show several panes while",
            _DRAWING),
    Allowed(_APP + "path_target_tests.rs",
            f"/// Draw a vertical pane border down one 1-based column on every row, as {TMUX_NAME} does for a split.",
            _DRAWING),
    Allowed(_APP + "privilege_tests.rs",
            f"name: sonicterm_types::multiplexer::Multiplexer::{RMUX_KIND}.name().into(),",
            _PROCESS),
    Allowed(_APP + "tab_state_tests.rs", f'for name in ["zsh", Multiplexer::{TMUX_KIND}.name()] {{', _PROCESS),
    Allowed(_APP + "tab_state_tests.rs",
            f"pane.launched_program = Some(Multiplexer::{TMUX_KIND}.name().into());",
            _PROCESS),
    Allowed(_FIXTURE, f"/// Every committed recording, {TMUX_NAME} and {RMUX_NAME}.", _RECORDING),
    Allowed(_FIXTURE, f'recorded_case!("{TMUX_NAME}-plain-full", Plain, false, 0),', _RECORDING),
    Allowed(_FIXTURE, f'recorded_case!("{TMUX_NAME}-plain-split", Plain, true, 0),', _RECORDING),
    Allowed(_FIXTURE, f'recorded_case!("{TMUX_NAME}-claude-edge-full", Claude, false, 0),', _RECORDING),
    Allowed(_FIXTURE, f'recorded_case!("{TMUX_NAME}-claude-edge-split", Claude, true, 0),', _RECORDING),
    Allowed(_FIXTURE, f'recorded_case!("{TMUX_NAME}-claude-margin1-full", Claude, false, 1),', _RECORDING),
    Allowed(_FIXTURE, f'recorded_case!("{TMUX_NAME}-claude-margin2-full", Claude, false, 2),', _RECORDING),
    Allowed(_FIXTURE, f'recorded_case!("{TMUX_NAME}-claude-margin3-full", Claude, false, 3),', _RECORDING),
    Allowed(_FIXTURE, f'recorded_case!("{TMUX_NAME}-paren-full", Paren, false, 0),', _RECORDING),
    Allowed(_FIXTURE, f'recorded_case!("{RMUX_NAME}-plain-full", Plain, false, 0),', _RECORDING),
    Allowed(_FIXTURE, f'recorded_case!("{RMUX_NAME}-plain-split", Plain, true, 0),', _RECORDING),
    Allowed(_FIXTURE, f'recorded_case!("{RMUX_NAME}-claude-edge-full", Claude, false, 0),', _RECORDING),
    Allowed(_FIXTURE, f'recorded_case!("{RMUX_NAME}-claude-edge-split", Claude, true, 0),', _RECORDING),
    Allowed(_FIXTURE, f'recorded_case!("{RMUX_NAME}-claude-margin1-full", Claude, false, 1),', _RECORDING),
    Allowed(_FIXTURE, f'recorded_case!("{RMUX_NAME}-claude-margin2-full", Claude, false, 2),', _RECORDING),
    Allowed(_FIXTURE, f'recorded_case!("{RMUX_NAME}-claude-margin3-full", Claude, false, 3),', _RECORDING),
    Allowed(_FIXTURE, f'recorded_case!("{RMUX_NAME}-paren-full", Paren, false, 0),', _RECORDING),
    Allowed(_FIXTURE, f"/// rows indented two, as measured with Claude Code 2.1.306 in {TMUX_NAME}.", _DRAWING),
    Allowed(_FIXTURE,
            f"/// The URL Claude Code was asked to print when its {TMUX_NAME} output was recorded.",
            _RECORDING),
    Allowed(_FIXTURE,
            f'pub(super) const CLAUDE_OSC8_URL: &str = "https://github.com/D0n9X1n/SonicTerm/issues/1669#hard-wrapped-bare-urls-in-{TMUX_NAME}-and-{RMUX_NAME}-are-joined-across-rows-when-a-program-breaks-them?from=claude-code&case=multiplexer-panes";',
            _URL),
    Allowed(_FIXTURE,
            f"/// One wrapped OSC 8 link as {TMUX_NAME} redraws Claude Code's reply when the client has the",
            _DRAWING),
    Allowed(_FIXTURE_TESTS,
            f"/// recorded, the bracketed hard wrap, and Claude Code's own edge-exact break in {TMUX_NAME} and {RMUX_NAME},",
            _RERECORD),
    Allowed(_FIXTURE_TESTS, f"/// to nothing, in {TMUX_NAME} and {RMUX_NAME}.", _RERECORD),
    Allowed(_FIXTURE_TESTS,
            f"/// Re-records every case from the installed {TMUX_NAME} and {RMUX_NAME} and checks the rows that show the URL",
            _RERECORD),
    Allowed(_FIXTURE_TESTS, f'#[ignore = "re-records from the installed {TMUX_NAME} and {RMUX_NAME}"]', _RERECORD),
    Allowed(_FIXTURE_TESTS,
            f'eprintln!("skipped: {TMUX_NAME} and {RMUX_NAME} must both be installed");',
            _RERECORD),
    Allowed(_FIXTURE_TESTS,
            f"/// Claude Code's OSC 8 link, wrapped at the right edge of a full-width {TMUX_NAME} pane with a",
            _DRAWING),
    Allowed(_FIXTURE_TESTS,
            f"/// Synthetic equivalent of a recording of the real CLI through {TMUX_NAME} 3.8 with `hyperlinks`.",
            _DRAWING),
    Allowed(_FIXTURE_TESTS,
            f"/// The same link in the right pane of a {TMUX_NAME} split (border in column 52, pane from column 53)",
            _DRAWING),
    Allowed("crates/sonicterm-gpu/src/core_frame_identity.rs",
            f"/// WRONG for an alternate-screen app (vim/nvim/less/{TMUX_NAME}). Those apps",
            "doc comment: examples of alternate-screen programs"),
    Allowed("crates/sonicterm-logging/src/process_report_tests.rs",
            f"(20, (Multiplexer::{TMUX_KIND}.name(), 200, vec![21], 2_000)),",
            _PROCESS),
    Allowed("crates/sonicterm-ui/src/tab_title.rs",
            f"//! OSC 0/2 titles take priority for {RMUX_NAME}/{TMUX_NAME}/screen/herdr sessions; other processes",
            "module doc: which programs' titles take priority"),
    Allowed("crates/sonicterm-ui/src/tab_title_tests.rs",
            f"const {TMUX_CONST}: &str = Multiplexer::{TMUX_KIND}.name();",
            "test data: the process names the tab-title tests match, taken from the kind"),
    Allowed("crates/sonicterm-ui/src/tab_title_tests.rs",
            f"const {RMUX_CONST}: &str = Multiplexer::{RMUX_KIND}.name();",
            "test data: the process names the tab-title tests match, taken from the kind"),
    Allowed("crates/sonicterm-ui/src/tab_title_tests.rs",
            f'application: "{RMUX_NAME} / {TMUX_NAME} / herdr",',
            "test data: the icon table's human-readable application label"),
    Allowed("crates/sonicterm-ui/src/tab_title_tests.rs",
            f'aliases: &[{RMUX_CONST}, {TMUX_CONST}, "herdr"],',
            "test data: the process names the icon table matches"),
    Allowed("crates/sonicterm-ui/src/tab_title_tests.rs",
            f'for process in [{RMUX_CONST}, &{RMUX_CONST}.to_uppercase(), {TMUX_CONST}, "screen", "herdr"] {{',
            "test data: process names that must match a multiplexer, in any case"),
    Allowed("crates/sonicterm-ui/src/tab_title_tests.rs",
            f'for process in ["zsh", "{RMUX_NAME}-helper", &format!("/bin/{{{RMUX_CONST}}}"), "herdr-core"] {{',
            "test data: a process name that must not match a multiplexer"),
    Allowed("scripts/capture-multiplexer-url-wrap.py",
            f'"https://github.com/D0n9X1n/SonicTerm/issues/1669#hard-wrapped-bare-urls-in-{TMUX_NAME}-and-{RMUX_NAME}-"',
            _URL),
    Allowed("scripts/capture-multiplexer-url-wrap.py",
            f"`multiplexer.Kind.{TMUX_CONST}` runs a `;`-chained command line, so one client both builds and shows the",
            _CAPTURE_DOC),
    Allowed("scripts/capture-multiplexer-url-wrap.py",
            f"session. `multiplexer.Kind.{RMUX_CONST}` runs only the first command of such a chain, so its session is",
            _CAPTURE_DOC),
    Allowed("scripts/capture-multiplexer-url-wrap.py",
            f"if kind is multiplexer.Kind.{TMUX_CONST}:",
            "process-free comparison: the capture script picks its session layout by kind"),
)


@dataclass(frozen=True)
class Finding:
    """One flagged line."""

    path: str
    line: int
    reason: str


_NAME_REASON = ("names a multiplexer outside its helper; build the command with the helper, or add a "
                "reasoned ALLOWLIST entry")
_KIND_REASON = ("names a multiplexer kind outside the first argument of a helper call ("
                + ", ".join(HELPER_CALLS) + ")")
_RENAME_REASON = "renames a name the multiplexer helpers export; import it under its own name"
SOCKET_REASON = ("passes -S to a multiplexer; the helpers accept only -L with a generated name, and no "
                 "ALLOWLIST entry allows this")


def _line_number(source: str, offset: int) -> int:
    return source.count("\n", 0, offset) + 1


def helper_kind_spans(path: str, source: str) -> set[tuple[int, int]]:
    """The spans of the kind words in `source` that are the first argument of a helper call."""
    if path.endswith(".py"):
        pattern = _PYTHON_KIND
    elif path.endswith(".rs"):
        pattern = _RUST_KIND
    else:
        return set()
    return {match.span("kind") for match in pattern.finditer(source)}


def _python_imports(source: str) -> list[tuple[int, str, re.Pattern[str]]]:
    """Each Python import that reaches the helper module in `source`, as its start offset, its
    text and the pattern of a rename in it: any name in `from multiplexer import`, the module
    itself in `import`. The whole source, read as one such `from` import, when it does not parse."""
    try:
        tree = ast.parse(source)
    except (SyntaxError, ValueError):
        return [(0, source, _RENAMED)]
    starts = [0]
    for line in source.split("\n"):
        starts.append(starts[-1] + len(line) + 1)
    found = []
    for node in ast.walk(tree):
        if isinstance(node, ast.ImportFrom) and (node.module or "").split(".")[-1] == PYTHON_MODULE:
            pattern = _RENAMED
        elif isinstance(node, ast.Import):
            pattern = _PYTHON_MODULE_RENAMED
        else:
            continue
        first, last = starts[node.lineno - 1], starts[node.end_lineno or node.lineno] - 1
        found.append((first, source[first:last], pattern))
    return found


def renamed_lines(path: str, source: str) -> set[int]:
    """The lines of `source` where a Python import or a Rust `use`, which may span lines, renames
    something the helpers export; each is the line of the renamed name."""
    if path.endswith(".py"):
        imports = _python_imports(source)
    elif path.endswith(".rs"):
        imports = [(match.start(), match.group(0), _RENAMED) for match in _RUST_USE.finditer(source)
                   if _RUST_HELPER_PATH.search(match.group(0))]
    else:
        return set()
    return {_line_number(source, offset + match.start())
            for offset, text, pattern in imports for match in pattern.finditer(text)}


def _call_extent(source: str, start: int) -> int:
    """The offset just past the `)` that closes the call whose `(` ends at `start`; quoted text
    is skipped, and the end of `source` when the call does not close."""
    depth, index = 1, start
    while index < len(source) and depth:
        character = source[index]
        if character in "\"'":
            index += 1
            while index < len(source) and source[index] != character and source[index] != "\n":
                index += 2 if source[index] == "\\" else 1
        elif character == "(":
            depth += 1
        elif character == ")":
            depth -= 1
        index += 1
    return index


def _shell_commands(source: str) -> list[tuple[int, str]]:
    """Each shell command in `source` with the offset it starts at: lines continued by a
    trailing `\\` or a PowerShell backtick are joined, then split at `;`, `&&`, `||`, `|` and `&`."""
    commands = []
    start = 0
    for match in re.finditer(r"(?<![\\`])\n", source + "\n"):
        logical, cursor = source[start:match.start()], start
        for separator in _COMMAND_END.finditer(logical):
            commands.append((cursor, source[cursor:start + separator.start()]))
            cursor = start + separator.end()
        commands.append((cursor, source[cursor:match.start()]))
        start = match.end()
    return commands


def socket_lines(path: str, source: str) -> set[int]:
    """The lines of `source`, read as `path`, that pass `-S` to a multiplexer."""
    if path.endswith((".py", ".rs")):
        found = set()
        for call in _CALL_START.finditer(source):
            end = _call_extent(source, call.end())
            found |= {_line_number(source, match.start()) for match in _CODE_SOCKET.finditer(source, call.end(), end)}
        if path.endswith(".rs"):
            found |= {_line_number(source, match.start()) for match in _RUST_SOCKET.finditer(source)}
        return found
    if not (path.endswith(SHELL_SUFFIXES) or is_workflow(path)):
        return set()
    found = set()
    for offset, command in _shell_commands(source):
        name = NAME.search(command)
        if name and _SHELL_SOCKET.search(command, name.end()):
            found.add(_line_number(source, offset + name.start()))
    return found


def flagged_lines(path: str, source: str) -> dict[int, str]:
    """Each line of `source`, read as `path`, that names a multiplexer, with the reason."""
    allowed = helper_kind_spans(path, source)
    flagged: dict[int, str] = {}
    for match in NAME.finditer(source):
        if match.span() in allowed:
            continue
        kind = path.endswith((".py", ".rs")) and _KIND_PREFIX.search(source[max(0, match.start() - 64):match.start()])
        flagged.setdefault(_line_number(source, match.start()), _KIND_REASON if kind else _NAME_REASON)
    for number in renamed_lines(path, source):
        flagged.setdefault(number, _RENAME_REASON)
    return flagged


def is_workflow(path: str) -> bool:
    return path.startswith(WORKFLOW_PREFIX) and path.endswith(WORKFLOW_SUFFIXES)


def scan_file(path: str, source: str, allowlist: tuple[Allowed, ...] = ALLOWLIST,
              used: set[Allowed] | None = None) -> list[Finding]:
    """The lines of `source`, read as the tracked file `path`, that name a multiplexer and no
    allowlist entry allows; each entry that allows one is added to `used`."""
    if path in HELPER_MODULES:
        return []
    entries = {entry.text: entry for entry in allowlist if entry.path == path}
    lines = source.split("\n")
    sockets = socket_lines(path, source)
    findings = [Finding(path, number, SOCKET_REASON) for number in sorted(sockets)]
    for number, reason in sorted(flagged_lines(path, source).items()):
        if number in sockets:
            continue
        entry = entries.get(lines[number - 1].strip())
        if entry is not None:
            if used is not None:
                used.add(entry)
            continue
        findings.append(Finding(path, number, reason))
    return sorted(findings, key=lambda finding: finding.line)


def in_scope(path: str) -> bool:
    """Whether the tracked file `path` is first-party code this check reads."""
    if path in HELPER_MODULES or not (path.endswith(CODE_SUFFIXES) or is_workflow(path)):
        return False
    return path in AUTHORED_VENDOR_FILES or not path.startswith(EXCLUDED_PREFIXES)


def tracked_files(root: Path) -> list[str]:
    """Every tracked path under `root`."""
    completed = subprocess.run(["git", "-C", str(root), "ls-files", "-z"], stdout=subprocess.PIPE,
                               stderr=subprocess.PIPE, check=True, timeout=GIT_TIMEOUT_S)
    return [name for name in completed.stdout.decode("utf-8").split("\0") if name]


def scan_tree(root: Path, paths: list[str], allowlist: tuple[Allowed, ...] = ALLOWLIST) -> list[Finding]:
    """The findings in the tracked `paths` under `root`, then one per allowlist entry whose path
    is scanned but that allows no line; `OSError` or `UnicodeDecodeError` when a file cannot be read."""
    used: set[Allowed] = set()
    scanned = [path for path in paths if in_scope(path)]
    findings = []
    for path in scanned:
        findings += scan_file(path, (root / path).read_text(encoding="utf-8"), allowlist, used)
    present = set(scanned)
    for entry in allowlist:
        if entry.path in present and entry not in used:
            findings.append(Finding(entry.path, 0, f"ALLOWLIST entry {entry.text!r} allows no line; remove it"))
    return findings


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog=PROGRAM, description=__doc__.split("\n", 1)[0])
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent)
    arguments = parser.parse_args(argv)
    try:
        paths = tracked_files(arguments.root)
    except (OSError, subprocess.SubprocessError, UnicodeDecodeError) as error:
        print(f"{PROGRAM}: cannot list tracked files: {error}", file=sys.stderr)
        return 2
    try:
        findings = scan_tree(arguments.root, paths)
    except (OSError, UnicodeDecodeError) as error:
        print(f"{PROGRAM}: cannot read a tracked file: {error}", file=sys.stderr)
        return 2
    for finding in findings:
        print(f"{finding.path}:{finding.line} {finding.reason}")
    print(f"{PROGRAM}: {len(findings)} finding(s)", file=sys.stderr)
    if findings:
        print(f"{PROGRAM}: build every multiplexer command line with its helper, which names the private "
              "server first", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
