#!/usr/bin/env python3
"""Refuse a tmux or rmux call in tracked tooling or tests that could reach the user's own server.

A multiplexer started without `-L <name>` or `-S <path>` talks to the default server of the
user running it. `TMUX_TMPDIR` or `RMUX_TMPDIR` alone does not isolate it: tmux ignores
`RMUX_TMPDIR`, and an emptied environment drops both, so `tmux kill-server` then ends every
session the user has. Every call here must name its own server.

Scanned: the first-party tooling and tests, that is tracked `scripts/` and `.github/` files and
the `src/`, `tests/`, `examples/` and `benches/` trees of each crate (vendored trees are not):
shell, PowerShell and workflow files (`.sh`, `.bash`, `.ps1`, `.yml`, `.yaml`), Python scripts
and Rust sources. A shell line is split at every command separator, and each command is checked
on its own.
Flagged:
- shell: `tmux` or `rmux` at a command position, or `kill-server` anywhere, on a line without
  `-L` or `-S`;
- Python: a list whose first item is the string `"tmux"` or `"rmux"`, or any list holding
  `"kill-server"`, without `"-L"` or `"-S"` in it or in the list it is added to (a name bound
  to a list in the same scope is read through);
- Rust: `Command::new("tmux")` or `Command::new("rmux")`, or a `"kill-server"` literal, whose
  statement holds neither `"-L"` nor `"-S"`.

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

PROGRAM = "check-scoped-multiplexer"
GIT_TIMEOUT_S = 60
MULTIPLEXERS = ("tmux", "rmux")
SCOPE_FLAGS = ("-L", "-S")
# This checker and its tests hold the unscoped forms as data.
SELF = ("scripts/check-scoped-multiplexer.py", "scripts/check-scoped-multiplexer_tests.py")
SHELL_SUFFIXES = (".sh", ".bash", ".yml", ".yaml", ".ps1")
# A multiplexer word at a command position: line start, after a separator, `$(`, a backtick,
# `exec`, `sudo` or an `env` with its options and assignments.
# Wrappers that run the command after them unchanged, with their options and assignments.
# `command -v`/`-V` and `type` only look a program up, so they are not wrappers.
_WRAPPER = (
    r"(?:(?:exec|sudo|command(?!\s+-[vV])|nohup|nice|xargs|timeout|stdbuf|time|builtin)"
    r"(?:\s+-\S+)*(?:\s+\d+\S*)?\s+|env(?:\s+(?:-\S+|\w+=\S*))*\s+|\w+=\S*\s+)"
)
# A multiplexer word at the start of a command, after any wrappers: a separator split the line, so
# a command is what is left after leading space, a workflow `run:` and wrappers.
_SHELL_CALL = re.compile(
    r"^\s*(?:-\s+)?(?:run:\s*)?" + _WRAPPER + r"*[\"']?(?:\S*/)?(tmux|rmux)[\"']?(?![\w.-])"
)
_SHELL_SCOPED = re.compile(r"(?:^|\s)-[LS](?:\s|\S)")
# Command separators: `;`, `&&`, `||`, `|`, a lone `&` (PowerShell's call operator or a background
# job), and `$(` / backtick command substitution, each of which starts a new command.
_SEPARATOR = re.compile(r"&&|\|\||;|\||&|\$\(|`|\)")
_RUST_CALL = re.compile(r'Command::new\(\s*"(tmux|rmux)"\s*\)')


@dataclass(frozen=True)
class Finding:
    """One unscoped call."""

    path: str
    line: int
    reason: str


def logical_lines(source: str) -> list[tuple[int, str]]:
    """`source`'s lines with trailing-backslash (shell) or backtick (PowerShell) continuations
    joined, each with the number of its first line. A here-doc body is read line by line, as the
    shell it feeds runs it."""
    joined: list[tuple[int, str]] = []
    pending: tuple[int, str] | None = None
    for number, raw in enumerate(source.splitlines(), 1):
        line = raw.rstrip()
        continued = line.endswith("\\") or line.endswith(" `")
        text = line[:-1] if continued else line
        start, prefix = pending if pending else (number, "")
        if continued:
            pending = (start, prefix + text + " ")
            continue
        joined.append((start, prefix + text))
        pending = None
    if pending:
        joined.append(pending)
    return joined


def shell_findings(path: str, source: str) -> list[Finding]:
    """Unscoped calls on the lines of a shell script, PowerShell script or workflow: each command a
    separator starts is checked on its own, so a scoped command never scopes the next one."""
    findings = []
    for number, line in logical_lines(source):
        code = line.split(" #", 1)[0] if not line.lstrip().startswith("#") else ""
        for command in _SEPARATOR.split(code):
            called = _SHELL_CALL.search(command)
            killed = "kill-server" in command
            if (called or killed) and not _SHELL_SCOPED.search(command):
                reason = "kill-server" if killed else f"{called.group(1)} call"
                findings.append(Finding(path, number, f"{reason} without -L or -S"))
                break
    return findings


def _strings(node: ast.List) -> list[str]:
    """The string constants among `node`'s items."""
    return [item.value for item in node.elts if isinstance(item, ast.Constant) and isinstance(item.value, str)]


class _PythonScan(ast.NodeVisitor):
    """Visits lists in each scope, reading names bound to lists in that scope."""

    def __init__(self, path: str) -> None:
        self.path = path
        self.findings: list[Finding] = []
        self.scopes: list[dict[str, list[str]]] = [{}]

    def visit_FunctionDef(self, node: ast.FunctionDef) -> None:
        self.scopes.append({})
        self.generic_visit(node)
        self.scopes.pop()

    visit_AsyncFunctionDef = visit_FunctionDef

    def visit_Assign(self, node: ast.Assign) -> None:
        bound = self.items(node.value)
        if bound is not None:
            for target in node.targets:
                if isinstance(target, ast.Name):
                    self.scopes[-1][target.id] = bound
        self.generic_visit(node)

    def items(self, node: ast.AST) -> list[str] | None:
        """The string items a list expression is known to hold, through `+` and bound names."""
        if isinstance(node, ast.List):
            return _strings(node)
        if isinstance(node, ast.Name):
            for scope in reversed(self.scopes):
                if node.id in scope:
                    return scope[node.id]
            return None
        if isinstance(node, ast.BinOp) and isinstance(node.op, ast.Add):
            left, right = self.items(node.left), self.items(node.right)
            if left is None and right is None:
                return None
            return (left or []) + (right or [])
        return None

    def visit_BinOp(self, node: ast.BinOp) -> None:
        self.check(node)
        # The parts of a sum are checked as the sum, not one by one.

    def visit_List(self, node: ast.List) -> None:
        self.check(node)
        self.generic_visit(node)

    def check(self, node: ast.AST) -> None:
        held = self.items(node) or []
        first = node.elts[0] if isinstance(node, ast.List) and node.elts else None
        called = isinstance(first, ast.Constant) and first.value in MULTIPLEXERS
        if (called or "kill-server" in held) and not any(flag in held for flag in SCOPE_FLAGS):
            reason = "kill-server" if "kill-server" in held else f"{first.value} call"
            self.findings.append(Finding(self.path, node.lineno, f"{reason} without -L or -S"))


def python_findings(path: str, source: str) -> list[Finding]:
    """Unscoped multiplexer argument lists in a Python script."""
    scan = _PythonScan(path)
    scan.visit(ast.parse(source, path))
    return scan.findings


def _statement(source: str, at: int) -> str:
    """The Rust statement around offset `at`: from the last `;`, `{` or `}` before it to the next `;`."""
    start = max(source.rfind(mark, 0, at) for mark in (";", "{", "}")) + 1
    end = source.find(";", at)
    return source[start: end if end != -1 else len(source)]


def rust_findings(path: str, source: str) -> list[Finding]:
    """Unscoped `Command::new` multiplexer calls and `kill-server` literals in a Rust source."""
    code = re.sub(r"//[^\n]*", lambda match: " " * len(match.group(0)), source)
    findings = []
    hits = [(match.start(), f"{match.group(1)} call") for match in _RUST_CALL.finditer(code)]
    hits += [(match.start(), "kill-server") for match in re.finditer(r'"kill-server"', code)]
    for offset, reason in sorted(hits):
        statement = _statement(code, offset)
        if not any(f'"{flag}"' in statement for flag in SCOPE_FLAGS):
            findings.append(Finding(path, code.count("\n", 0, offset) + 1, f"{reason} without -L or -S"))
    return findings


_FIRST_PARTY = re.compile(r"^(?:scripts/|\.github/|crates/[^/]+/(?:src|tests|examples|benches)/)")


def in_scope(path: str) -> bool:
    """Whether the tracked file `path` is first-party tooling or tests this check reads."""
    return bool(_FIRST_PARTY.match(path)) and path.endswith(SHELL_SUFFIXES + (".py", ".rs"))


def scan_file(path: str, source: str) -> list[Finding]:
    """The findings in `source`, read as the tracked file `path`."""
    if path in SELF:
        return []
    if path.endswith(SHELL_SUFFIXES):
        return shell_findings(path, source)
    if path.endswith(".py"):
        return python_findings(path, source)
    if path.endswith(".rs"):
        return rust_findings(path, source)
    return []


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
    findings = []
    for path in paths:
        if not in_scope(path):
            continue
        try:
            source = (arguments.root / path).read_text(encoding="utf-8")
            findings += scan_file(path, source)
        except (OSError, UnicodeDecodeError, SyntaxError, ValueError) as error:
            print(f"{PROGRAM}: cannot read {path}: {error}", file=sys.stderr)
            return 2
    for finding in findings:
        print(f"{finding.path}:{finding.line} {finding.reason}")
    if findings:
        print(f"{PROGRAM}: {len(findings)} unscoped multiplexer call(s); add -L <name> or -S <path>",
              file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
