#!/usr/bin/env python3
"""Fail on any multiplexer program name written in first-party code outside its helper modules.

A multiplexer started without `-L <name>` or `-S <path>` talks to the default server of the user
running it, and a server kill there ends every session they have. So every command line comes
from one helper per language, which puts the private server first and refuses anything that
could name another: `scripts/multiplexer.py` for Python, and for Rust the names in
`crates/sonicterm-types/src/multiplexer.rs` with sonicterm-app's test-only
`multiplexer_command.rs`. Callers import the helper's `TMUX` or `RMUX` constant and pass it only
to the helper.

This check is deny by default and reads no call forms. A name is one of the words in
`multiplexer.PROGRAMS`, matched as a whole word in any case: letters, digits and `_` may not touch
it, so a path, `.exe`, a hyphenated word and a quoted literal all match, and `TMUX_PANE` does not.
Every occurrence fails, in code, strings, comments and prose alike, in:

- tracked `.py`, `.rs`, `.sh`, `.bash` and `.ps1` files, except the vendored trees the Rust
  comment gate skips (`rust_comment_model.py`'s `EXCLUDED_PREFIXES`, with its authored files
  inside them kept);
- every `run:` value of a tracked `.github/workflows/*.yml` or `*.yaml` file: the rest of its
  line, and each following line indented past the `run` key (a `|` or `>` block, or a
  continued scalar). Other keys are data.

Not scanned: the helper modules and their own test files (`HELPER_MODULES`). In `.py` and `.rs`
files the helper's constant names, the names written in capitals as a bare identifier, are not
a match; quoted, after `/` or `\\`, or followed by `.exe`, they are. Renaming one on import, in
a `use` or a Python `import`, fails too, so the constant keeps the one name review and search
follow to the helper.

The one exception is `ALLOWLIST` below: entries of (path, a stable substring of the line, the
reason), for prose, messages, doc strings and recorded data. An entry allows every flagged line
of its path that holds its substring. There is no allow comment. An entry whose path is scanned
but that allows no line is a finding too, so the list cannot go stale.

Limits: a name spelled indirectly (escapes, concatenation, `chr`) is not seen, nor is the
helper's constant passed to something other than the helper; review catches those.

Each finding prints as `path:line reason`. Exits 1 on findings, 2 when the tracked-file list or
a file cannot be read, so an incomplete scan never passes.
"""

from __future__ import annotations

import argparse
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
# Languages whose identifiers are case-sensitive, so the helper's capitalised constant is a name.
CONSTANT_SUFFIXES = (".py", ".rs")
HELPER_MODULES = frozenset({
    "scripts/multiplexer.py",
    "scripts/multiplexer_tests.py",
    "crates/sonicterm-app/src/app/multiplexer_command.rs",
    "crates/sonicterm-app/src/app/multiplexer_command_tests.rs",
    "crates/sonicterm-types/src/multiplexer.rs",
    "crates/sonicterm-types/src/multiplexer_tests.rs",
})
NAME = re.compile(r"(?<![A-Za-z0-9_])(?:" + "|".join(map(re.escape, multiplexer.PROGRAMS)) + r")(?![A-Za-z0-9_])",
                  re.IGNORECASE)
_CONSTANTS = frozenset(name.upper() for name in multiplexer.PROGRAMS)
_RENAMED = re.compile(r"(?<![A-Za-z0-9_])(?:" + "|".join(sorted(_CONSTANTS | {"PROGRAMS"})) + r")\s+as\s")
_YAML_RUN = re.compile(r"^(\s*(?:-\s+)?)run:(.*)$")


@dataclass(frozen=True)
class Allowed:
    """A named exception: every flagged line of `path` that holds `text` is allowed, for `reason`."""

    path: str
    text: str
    reason: str


# The allowed lines are written with the helper's constants, so this file names no multiplexer itself.
TMUX_NAME, RMUX_NAME = multiplexer.TMUX, multiplexer.RMUX
_APP = "crates/sonicterm-app/src/app/"
_FIXTURE = _APP + "test_hooks_path_target_recording_fixture.rs"
_FIXTURE_TESTS = _APP + "test_hooks_path_target_recording_fixture_tests.rs"
_DRAWING = "doc comment: how that multiplexer draws panes, wraps or links, which the code reproduces"
_RECORDING = "recording data: the multiplexer a committed recording came from, named in its case id"
_URL = "recorded URL text, mirrored byte for byte between the capture script and the Rust fixture"

ALLOWLIST: tuple[Allowed, ...] = (
    Allowed(_APP + "event_loop_tests.rs", f"explicit {RMUX_NAME} application passthrough",
            f"doc comment: the locale strings name {RMUX_NAME}'s passthrough setting"),
    Allowed(_APP + "memory_report.rs", f"a daemonized {TMUX_NAME} server",
            "user-facing report text: an example of a process outside the shell's tree"),
    Allowed(_APP + "memory_report_tests.rs", f"a daemonized {TMUX_NAME} server", "golden copy of that report text"),
    Allowed(_APP + "memory_report_tests.rs", f"- {TMUX_NAME} (101)", "golden report row: a child process's name"),
    Allowed(_APP + "path_target.rs", f"measured in {TMUX_NAME} at", _DRAWING),
    Allowed(_APP + "path_target.rs", f"that {TMUX_NAME}, {RMUX_NAME} and Zellij draw", _DRAWING),
    Allowed(_APP + "path_target_activate_tests.rs", f"as {TMUX_NAME} draws it", _DRAWING),
    Allowed(_APP + "path_target_activate_tests.rs", f"one {TMUX_NAME}-style id", _DRAWING),
    Allowed(_APP + "path_target_activate_tests.rs", f"as {TMUX_NAME} does for the leftmost pane", _DRAWING),
    Allowed(_APP + "path_target_activate_tests.rs", f"{RMUX_NAME} closes the link", _DRAWING),
    Allowed(_APP + "path_target_osc8_tests.rs", f"{TMUX_NAME} redraws a wrapped line", _DRAWING),
    Allowed(_APP + "path_target_osc8_tests.rs", f"without {TMUX_NAME} popup borders", _DRAWING),
    Allowed(_APP + "path_target_pane_spans.rs", f"such as {TMUX_NAME} or {RMUX_NAME} can show", _DRAWING),
    Allowed(_APP + "path_target_tests.rs", f"as {TMUX_NAME} does for a split", _DRAWING),
    Allowed(_FIXTURE, "recorded_case!(\"", _RECORDING),
    Allowed(_FIXTURE, f"Every committed recording, {TMUX_NAME} and {RMUX_NAME}", _RECORDING),
    Allowed(_FIXTURE, f"as measured with Claude Code 2.1.306 in {TMUX_NAME}", _DRAWING),
    Allowed(_FIXTURE, f"when its {TMUX_NAME} output was recorded", _RECORDING),
    Allowed(_FIXTURE, f"as {TMUX_NAME} redraws Claude Code's reply", _DRAWING),
    Allowed(_FIXTURE, "hard-wrapped-bare-urls-in-", _URL),
    Allowed("scripts/capture-multiplexer-url-wrap.py", "hard-wrapped-bare-urls-in-", _URL),
    Allowed(_FIXTURE_TESTS, f"{TMUX_NAME} and {RMUX_NAME}",
            "doc comments, the ignore reason and the skip message of the test that re-records from both"),
    Allowed(_FIXTURE_TESTS, f"full-width {TMUX_NAME} pane", _DRAWING),
    Allowed(_FIXTURE_TESTS, f"through {TMUX_NAME} 3.8", _DRAWING),
    Allowed(_FIXTURE_TESTS, f"right pane of a {TMUX_NAME} split", _DRAWING),
    Allowed("crates/sonicterm-gpu/src/core_frame_identity.rs", f"(vim/nvim/less/{TMUX_NAME})",
            "doc comment: examples of alternate-screen programs"),
    Allowed("crates/sonicterm-ui/src/tab_title.rs", f"{RMUX_NAME}/{TMUX_NAME}/screen/herdr sessions",
            "module doc: which programs' titles take priority"),
    Allowed("crates/sonicterm-ui/src/tab_title_tests.rs", f"\"{RMUX_NAME} / {TMUX_NAME} / herdr\"",
            "test data: the icon table's human-readable application label"),
    Allowed("crates/sonicterm-ui/src/tab_title_tests.rs", f"\"{RMUX_NAME}-helper\"",
            "test data: a process name that must not match a multiplexer"),
)


@dataclass(frozen=True)
class Finding:
    """One flagged line."""

    path: str
    line: int
    reason: str


def is_constant_name(path: str, line: str, match: re.Match[str]) -> bool:
    """Whether `match` is the helper's capitalised constant used as a bare identifier in a
    case-sensitive language, rather than a program name."""
    if not path.endswith(CONSTANT_SUFFIXES) or match.group(0) not in _CONSTANTS:
        return False
    before = line[match.start() - 1] if match.start() else ""
    after = line[match.end():]
    return before not in "\"'/\\" and not after.startswith(("\"", "'")) and not after.lower().startswith(".exe")


def names_a_multiplexer(path: str, line: str) -> bool:
    """Whether `line` of `path` writes a multiplexer program name."""
    if path.endswith(CONSTANT_SUFFIXES) and _RENAMED.search(line):
        return True
    return any(not is_constant_name(path, line, match) for match in NAME.finditer(line))


def _indent(line: str) -> int:
    return len(line) - len(line.lstrip(" \t"))


def workflow_run_lines(source: str) -> list[tuple[int, str]]:
    """Each line of a `run:` value in the workflow `source`, with its 1-based number: the rest of
    the `run:` line and every following blank line or line indented past the `run` key."""
    lines = source.splitlines()
    found: list[tuple[int, str]] = []
    index = 0
    while index < len(lines):
        match = _YAML_RUN.match(lines[index])
        index += 1
        if not match:
            continue
        key_column = len(match.group(1))
        found.append((index, match.group(2)))
        while index < len(lines) and (not lines[index].strip() or _indent(lines[index]) > key_column):
            found.append((index + 1, lines[index]))
            index += 1
    return found


def is_workflow(path: str) -> bool:
    return path.startswith(WORKFLOW_PREFIX) and path.endswith(WORKFLOW_SUFFIXES)


def scanned_lines(path: str, source: str) -> list[tuple[int, str]]:
    """The numbered lines of `path` this check reads."""
    if is_workflow(path):
        return workflow_run_lines(source)
    return list(enumerate(source.splitlines(), 1))


def scan_file(path: str, source: str, allowlist: tuple[Allowed, ...] = ALLOWLIST,
              used: set[Allowed] | None = None) -> list[Finding]:
    """The lines of `source`, read as the tracked file `path`, that name a multiplexer and no
    allowlist entry allows; each entry that allows one is added to `used`."""
    if path in HELPER_MODULES:
        return []
    entries = [entry for entry in allowlist if entry.path == path]
    findings = []
    for number, line in scanned_lines(path, source):
        if not names_a_multiplexer(path, line):
            continue
        allowing = [entry for entry in entries if entry.text in line]
        if allowing:
            if used is not None:
                used.update(allowing)
            continue
        findings.append(Finding(path, number, "names a multiplexer outside its helper; build the command "
                                              "with the helper, or add a reasoned ALLOWLIST entry"))
    return findings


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
