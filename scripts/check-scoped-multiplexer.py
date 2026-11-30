#!/usr/bin/env python3
"""Refuse any tmux or rmux word in tracked tooling or tests that is not scoped or explicitly allowed.

A multiplexer started without `-L <name>` or `-S <path>` talks to the default server of the
user running it. `TMUX_TMPDIR` or `RMUX_TMPDIR` alone does not isolate it: tmux ignores
`RMUX_TMPDIR`, and an emptied environment drops both, so `tmux kill-server` then ends every
session the user has.

The check fails closed rather than reading shell. Scanned: the first-party tooling and tests,
that is tracked `scripts/` and `.github/` files and the `src/`, `tests/`, `examples/` and
`benches/` trees of each crate (vendored trees are not): shell, PowerShell and workflow files
(`.sh`, `.bash`, `.ps1`, `.yml`, `.yaml`), Python scripts and Rust sources. Every line, and
every line with its backslash (or, in PowerShell, backtick) continuations joined, is read as
text:
- each `tmux` or `rmux` word, in any case, by any path, with or without `.exe`, is flagged
  unless the very next argument is `-L <name>`, `-S <path>` or `-V`, with nothing between (a
  list's quotes and commas, as in `["tmux", "-L", name]`, separate arguments too);
- each `kill-server` is flagged unless a multiplexer word scoped that way comes before it on
  its line, with no command separator between them.
A flagged line that is not a call, or whose call is scoped another way, carries an allow
comment, `# scoped-mux: <reason>` or `// scoped-mux: <reason>`, on the line itself or alone on
the line directly above it; lines that cannot hold a comment (inside a multi-line string) sit
between `scoped-mux-begin: <reason>` and `scoped-mux-end` comment lines. Every allowed line is
listed, and an allow comment or block with nothing to allow, or a block left open, is a
finding, so the list stays the set of lines that need one.

Each finding prints as `path:line reason`, each allowed line as `path:line allowed: reason`.
Exits 1 on findings, 2 when the tracked-file list or a file cannot be read, so an incomplete
scan never passes.
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
from pathlib import Path
import re
import subprocess
import sys

PROGRAM = "check-scoped-multiplexer"
GIT_TIMEOUT_S = 60
# This checker and its tests hold the unscoped forms as data.
SELF = ("scripts/check-scoped-multiplexer.py", "scripts/check-scoped-multiplexer_tests.py")
SUFFIXES = (".sh", ".bash", ".ps1", ".yml", ".yaml", ".py", ".rs")
# A multiplexer word: not part of a longer identifier, by any path, `.exe` or not, any case.
_WORD = re.compile(r"(?<![A-Za-z0-9_])(?:tmux|rmux)(?:\.exe)?(?![A-Za-z0-9_])", re.IGNORECASE)
# What separates two arguments: space, or a list's closing quote, comma and opening quote.
_GAP = r"""["']?(?:[ \t]+|[ \t]*,[ \t]*)["']?"""
# The argument right after a multiplexer word that scopes it: `-L` or `-S` and a value, or `-V`.
_SCOPE = re.compile(_GAP + r"""(?:-[LS](?:["']?""" + _GAP + r""")?[^\s,;|&)\]'"-]|-V(?![A-Za-z0-9_-]))""")
_KILL = re.compile(r"kill-server")
# Anything that starts a new command between a scoped word and a `kill-server`.
_SEPARATOR = re.compile(r"[;&|`()]|\$\(")
_ALLOW = re.compile(r"(?:#|//)[ \t]*scoped-mux:[ \t]*(\S[^\n]*)")
_BEGIN = re.compile(r"^\s*(?:#|//)\s*scoped-mux-begin:[ \t]*(\S[^\n]*)")
_END = re.compile(r"^\s*(?:#|//)\s*scoped-mux-end\s*$")
# Where an allow comment starts on a line.
_ALLOW_MARK = re.compile(r"(?:#|//)[ \t]*scoped-mux(?:-begin|-end)?(?::|\s*$)")
# A line that holds nothing but a comment.
_COMMENT_ONLY = re.compile(r"^\s*(?:#|//)")


@dataclass(frozen=True)
class Finding:
    """One flagged line, or with `allowed` set, one line allowed by its comment."""

    path: str
    line: int
    reason: str
    allowed: bool = False


def logical_lines(source: str, powershell: bool) -> list[tuple[int, int, str]]:
    """`source`'s lines with continuations joined as the shell joins them, the escaped line break
    removed, so a word split across lines is one word again; each with its first and last line
    numbers. A line that does not continue is its own logical line."""
    joined: list[tuple[int, int, str]] = []
    mark = "`" if powershell else "\\"
    start: int | None = None
    text = ""
    for number, raw in enumerate(source.splitlines(), 1):
        line = raw.rstrip("\r")
        if start is None:
            start, text = number, ""
        if line.endswith(mark):
            text += line[:-1]
            continue
        joined.append((start, number, text + line))
        start = None
    if start is not None:
        joined.append((start, len(source.splitlines()), text))
    return joined


def line_reason(text: str, kills: bool = True) -> str | None:
    """Why `text` is flagged: an unscoped multiplexer word, or (with `kills`) a `kill-server` no
    scoped word before it on the line names; `None` if neither. An allow comment and what follows
    it are not read, so its reason may name the program it allows."""
    text = _ALLOW_MARK.split(text, maxsplit=1)[0]
    scoped_ends = []
    for word in _WORD.finditer(text):
        if not _SCOPE.match(text, word.end()):
            return f"{word.group(0)} without -L, -S or -V right after it"
        scoped_ends.append(word.end())
    for kill in _KILL.finditer(text) if kills else ():
        owner = [end for end in scoped_ends if end <= kill.start()]
        if not owner or _SEPARATOR.search(text, owner[-1], kill.start()):
            return "kill-server without a scoped tmux or rmux before it"
    return None


def scan_file(path: str, source: str) -> list[Finding]:
    """The findings and allowed lines in `source`, read as the tracked file `path`."""
    if path in SELF or not path.endswith(SUFFIXES):
        return []
    physical = source.splitlines()
    results: list[Finding] = []
    seen: set[int] = set()
    used: set[int] = set()
    # Each line inside a begin/end block, with the block's reason and its begin line.
    blocks: dict[int, tuple[str, int]] = {}
    opened: tuple[str, int] | None = None
    for number, line in enumerate(physical, 1):
        begin, end = _BEGIN.match(line), _END.match(line)
        if begin:
            if opened:
                results.append(Finding(path, opened[1], "scoped-mux-begin without scoped-mux-end"))
            opened = (begin.group(1).strip(), number)
        elif end:
            if opened is None:
                results.append(Finding(path, number, "scoped-mux-end without scoped-mux-begin"))
            opened = None
        elif opened:
            blocks[number] = opened
    if opened:
        results.append(Finding(path, opened[1], "scoped-mux-begin without scoped-mux-end"))

    def allow_for(first: int, last: int):
        """The reason that allows lines `first`..`last`: an allow comment on them, alone on the
        line above, or the block they sit in; marks it used."""
        if first in blocks:
            reason, begin = blocks[first]
            used.add(begin)
            return reason
        for number in range(first, last + 1):
            match = _ALLOW.search(physical[number - 1])
            if match:
                used.add(number)
                return match.group(1).strip()
        above = first - 1
        if above >= 1 and _COMMENT_ONLY.match(physical[above - 1]):
            match = _ALLOW.search(physical[above - 1])
            if match:
                used.add(above)
                return match.group(1).strip()
        return None

    for first, last, text in logical_lines(source, path.endswith(".ps1")):
        reason = line_reason(text)
        if reason is None:
            # When: the joined line is clean, a physical line of it can still hold a multiplexer
            # word that joining hid in a longer one, so each one is read on its own as well.
            reasons = [(number, line_reason(physical[number - 1], kills=False))
                       for number in range(first, last + 1)]
            hit = next(((number, why) for number, why in reasons if why), None)
            if hit is None:
                continue
            first, reason = hit
        if first in seen:
            continue
        seen.add(first)
        allow = allow_for(first, last)
        if allow:
            results.append(Finding(path, first, allow, allowed=True))
        else:
            results.append(Finding(path, first, reason))
    for number, line in enumerate(physical, 1):
        unused = number not in used and (_ALLOW.search(line) or _BEGIN.match(line))
        if unused:
            results.append(Finding(path, number, "scoped-mux allow comment with nothing to allow"))
    return sorted(results, key=lambda result: result.line)


_FIRST_PARTY = re.compile(r"^(?:scripts/|\.github/|crates/[^/]+/(?:src|tests|examples|benches)/)")


def in_scope(path: str) -> bool:
    """Whether the tracked file `path` is first-party tooling or tests this check reads."""
    return bool(_FIRST_PARTY.match(path)) and path.endswith(SUFFIXES)


def tracked_files(root: Path) -> list[str]:
    """Every tracked path under `root`."""
    completed = subprocess.run(["git", "-C", str(root), "ls-files", "-z"], stdout=subprocess.PIPE,
                               stderr=subprocess.PIPE, check=True, timeout=GIT_TIMEOUT_S)
    return [name for name in completed.stdout.decode("utf-8").split("\0") if name]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog=PROGRAM, description=__doc__.split("\n", 1)[0])
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent)
    arguments = parser.parse_args(argv)
    try:
        paths = tracked_files(arguments.root)
    except (OSError, subprocess.SubprocessError, UnicodeDecodeError) as error:
        print(f"{PROGRAM}: cannot list tracked files: {error}", file=sys.stderr)
        return 2
    results = []
    for path in paths:
        if not in_scope(path):
            continue
        try:
            results += scan_file(path, (arguments.root / path).read_text(encoding="utf-8"))
        except (OSError, UnicodeDecodeError) as error:
            print(f"{PROGRAM}: cannot read {path}: {error}", file=sys.stderr)
            return 2
    allowed = [result for result in results if result.allowed]
    findings = [result for result in results if not result.allowed]
    for result in allowed:
        print(f"{result.path}:{result.line} allowed: {result.reason}")
    for result in findings:
        print(f"{result.path}:{result.line} {result.reason}")
    print(f"{PROGRAM}: {len(allowed)} allowed line(s), {len(findings)} finding(s)", file=sys.stderr)
    if findings:
        print(f"{PROGRAM}: scope each call with -L <name> or -S <path> right after the program, "
              "or add `# scoped-mux: <reason>`", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
