#!/usr/bin/env python3
"""Refuse any multiplexer call in tracked tooling or tests that names no private server, unless allowed.

# scoped-mux-begin: this checker's own description of the forms it reads; no process is started
A tmux or rmux started without `-L <name>` or `-S <path>` talks to the default server of the
user running it. `TMUX_TMPDIR` or `RMUX_TMPDIR` alone does not isolate it: tmux ignores
`RMUX_TMPDIR`, and an emptied environment drops both, so a server kill then ends every session
the user has.

The check fails closed rather than reading shell. Scanned: the first-party tooling and tests,
that is tracked `scripts/` and `.github/` files and the `src/`, `tests/`, `examples/` and
`benches/` trees of each crate (vendored trees are not), this checker and its tests included:
shell, PowerShell and workflow files (`.sh`, `.bash`, `.ps1`, `.yml`, `.yaml`), Python scripts
and Rust sources. Every line, and every line with its backslash (or, in PowerShell, backtick)
continuations joined, is read as text:
- each `tmux` or `rmux` word, in any case, by any path, with or without `.exe`, is flagged
  unless the very next whole argument is `-V`, or `-L` or `-S` with a whole value after it,
  with nothing between. In a list, as in `["tmux", "-L", name]`, those items must each end at
  a comma or the list's end, and the value must be a string, a name or a simple call, so no
  expression can choose an unscoped call;
- each server kill is flagged unless a tmux or rmux word scoped that way comes before it on
  its line, with no command separator between them;
- each physical line is read on its own as well, so joining cannot hide a word in a longer one.
# scoped-mux-end
A flagged line that is not a call, or whose call is scoped another way, carries a
`scoped-mux: <reason>` comment (after `#` or `//`) on the line itself, or alone on the line
directly above it and not continued onto it; lines that cannot hold a comment (inside a
multi-line string) sit between `scoped-mux-begin: <reason>` and `scoped-mux-end` comment lines.
An allow is read only outside string literals and covers only those lines. An allow on a line
with no multiplexer word is a finding: that line names its program some other way, which no
allow may hide. Every allowed line is listed, and an allow comment or block with nothing to
allow, or a block left open, is a finding, so the list stays the set of lines that need one.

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
SUFFIXES = (".sh", ".bash", ".ps1", ".yml", ".yaml", ".py", ".rs")
# A multiplexer word: not part of a longer identifier, by any path, `.exe` or not, any case.
# scoped-mux: the pattern this checker matches; no process is started
_WORD = re.compile(r"(?<![A-Za-z0-9_])(?:tmux|rmux)(?:\.exe)?(?![A-Za-z0-9_])", re.IGNORECASE)
# A whole shell argument that names a server: quoted, or bare and not a flag, comment or splat.
_VALUE = r"""(?:"[^"]+"|'[^']+'|(?!//)[^\s;|&)`'"#*-][^\s;|&)`'"]*)"""
# Where a shell argument ends: a space, the line's end, or a command separator.
_ARGUMENT_END = r"(?=[ \t]|$|[;|&)`])"
# The shell form: `-V`, or `-L`/`-S` and a value, as the very next whole argument.
_SHELL_SCOPE = r"[ \t]+(?:-V|-[LS][ \t]*" + _VALUE + r")" + _ARGUMENT_END
# A list item that names a server: a string literal, or a name, attribute or simple call.
_ITEM = r"""(?:&?[fbr]?(?:"[^"]+"|'[^']+')|&?[A-Za-z_][A-Za-z0-9_.]*(?:\([^()]*\))?)"""
# The list form, as in `["tmux", "-L", name]`: the next items are exactly `"-V"`, `"-L", <item>`
# or `"-Lname"`, each ended by a comma or the list's end, so no expression can choose another.
_LIST_SCOPE = (r"""["'][ \t]*,[ \t]*["'](?:-V["']|-[LS]["'][ \t]*,[ \t]*""" + _ITEM
               + r"""|-[LS][^\s"',-][^\s"',]*["'])[ \t]*(?=[,\]])""")
_SCOPE = re.compile(f"(?:{_SHELL_SCOPE}|{_LIST_SCOPE})")
# The server kill, built so this file holds no bare one.
KILL = "-".join(("kill", "server"))
_KILL = re.compile(re.escape(KILL))
# Anything that starts a new command between a scoped word and a server kill.
_SEPARATOR = re.compile(r"[;&|`()]|\$\(")
_ALLOW = re.compile(r"(?:#|//)[ \t]*scoped-mux:[ \t]*(\S[^\n]*)")
_BEGIN = re.compile(r"^\s*(?:#|//)\s*scoped-mux-begin:[ \t]*(\S[^\n]*)")
_END = re.compile(r"^\s*(?:#|//)\s*scoped-mux-end\s*$")
# Where an allow comment starts on a line.
_ALLOW_MARK = re.compile(r"(?:#|//)[ \t]*scoped-mux(?:-begin|-end)?(?::|\s*$)")
# A line that holds nothing but a comment.
_COMMENT_ONLY = re.compile(r"^\s*(?:#|//)")
NO_WORD = "; an allow cannot cover a line with no tmux or rmux word"  # scoped-mux: a finding's message


@dataclass(frozen=True)
class Finding:
    """One flagged line, or with `allowed` set, one line allowed by its comment."""

    path: str
    line: int
    reason: str
    allowed: bool = False


def blank_strings(line: str) -> str:
    """`line` with the inside of each string literal blanked, so a marker in a string is not read.
    A backslash escapes the next character, and a string left open runs to the line's end: both
    only ever blank more, so a string can never expose a marker."""
    out = []
    quote = None
    escaped = False
    for char in line:
        if quote is None:
            out.append(char)
            if char in "\"'":
                quote = char
        elif escaped:
            out.append(" ")
            escaped = False
        elif char == "\\":
            out.append(" ")
            escaped = True
        elif char == quote:
            out.append(char)
            quote = None
        else:
            out.append(" ")
    return "".join(out)


def allow_at(line: str) -> re.Match[str] | None:
    """The allow comment on `line` outside its string literals, if any."""
    mark = _ALLOW_MARK.search(blank_strings(line))
    return _ALLOW.match(line, mark.start()) if mark else None


def code_of(line: str) -> str:
    """`line` up to its allow comment, read outside string literals, so a reason may name the
    program it allows."""
    mark = _ALLOW_MARK.search(blank_strings(line))
    return line[:mark.start()] if mark else line


def logical_lines(source: str, powershell: bool) -> list[tuple[list[tuple[int, int]], str]]:
    """`source`'s code (allow comments cut per physical line) with continuations joined as the
    shell joins them, the escaped line break removed, so a word split across lines is one word
    again. Each comes with where each physical line starts in it, as `(offset, line number)`. A
    line that does not continue is its own logical line."""
    joined: list[tuple[list[tuple[int, int]], str]] = []
    mark = "`" if powershell else "\\"
    starts: list[tuple[int, int]] = []
    text = ""
    for number, raw in enumerate(source.splitlines(), 1):
        line = code_of(raw.rstrip("\r"))
        starts.append((len(text), number))
        if line.endswith(mark) and line == raw.rstrip("\r"):
            text += line[:-1]
            continue
        joined.append((starts, text + line))
        starts, text = [], ""
    if starts:
        joined.append((starts, text))
    return joined


def line_reason(text: str, kills: bool = True) -> tuple[str, int] | None:
    """Why `text` (code, allow comments cut) is flagged and where: an unscoped multiplexer word,
    or (with `kills`) a server kill that no scoped word before it on the line names; `None` if
    neither."""
    scoped_ends = []
    for word in _WORD.finditer(text):
        if not _SCOPE.match(text, word.end()):
            return f"{word.group(0)} without -L, -S or -V right after it", word.start()
        scoped_ends.append(word.end())
    for kill in _KILL.finditer(text) if kills else ():
        owner = [end for end in scoped_ends if end <= kill.start()]
        if not owner or _SEPARATOR.search(text, owner[-1], kill.start()):
            return f"{KILL} without a scoped tmux or rmux before it", kill.start()  # scoped-mux: a finding's message
    return None


def scan_file(path: str, source: str) -> list[Finding]:
    """The findings and allowed lines in `source`, read as the tracked file `path`."""
    if not path.endswith(SUFFIXES):
        return []
    physical = source.splitlines()
    mark = "`" if path.endswith(".ps1") else "\\"
    results: list[Finding] = []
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

    def allow_for(number: int) -> str | None:
        """The reason that allows physical line `number`: the block it sits in, an allow comment
        on it, or one alone on the line directly above that does not continue onto it; marks it
        used."""
        if number in blocks:
            reason, begin = blocks[number]
            used.add(begin)
            return reason
        match = allow_at(physical[number - 1])
        if match:
            used.add(number)
            return match.group(1).strip()
        above = physical[number - 2] if number >= 2 else ""
        if _COMMENT_ONLY.match(above) and not above.rstrip("\r").endswith(mark):
            match = allow_at(above)
            if match:
                used.add(number - 1)
                return match.group(1).strip()
        return None

    # The physical lines flagged, each with its first reason: what the joined line shows, and
    # what each physical line shows on its own, since joining can hide a word in a longer one.
    flagged: dict[int, str] = {}
    for starts, text in logical_lines(source, path.endswith(".ps1")):
        hit = line_reason(text)
        if hit:
            reason, offset = hit
            number = next(line for start, line in reversed(starts) if start <= offset)
            flagged.setdefault(number, reason)
        for _, number in starts:
            own = line_reason(code_of(physical[number - 1]), kills=False)
            if own:
                flagged.setdefault(number, own[0])
    for number in sorted(flagged):
        reason = allow_for(number)
        if reason and _WORD.search(code_of(physical[number - 1])):
            results.append(Finding(path, number, reason, allowed=True))
        elif reason:
            # When: an allow covers a line with no multiplexer word, the program is named some
            # other way, which no allow may hide, so the line stays a finding.
            results.append(Finding(path, number, flagged[number] + NO_WORD))
        else:
            results.append(Finding(path, number, flagged[number]))
    for number, line in enumerate(physical, 1):
        unused = number not in used and (allow_at(line) or _BEGIN.match(line))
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
