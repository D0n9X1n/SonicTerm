#!/usr/bin/env python3
"""Refuse any tmux or rmux started from first-party tooling or tests other than through its helper.

A tmux or rmux started without `-L <name>` or `-S <path>` talks to the default server of the
user running it, and a server kill there ends every session they have. So every command line
comes from one helper per language, which puts the private server first and refuses a value
that could be read as something else: `scripts/multiplexer.py` for Python and
`crates/sonicterm-types/src/multiplexer.rs` (the program names) with sonicterm-app's test-only
`multiplexer_command` for Rust. No tracked shell, PowerShell or workflow file starts a
multiplexer, so there is no shell helper. This check reads the code's structure, not its text,
and flags a program name only where it can start a process:

- Python, read with `ast`: a call to `subprocess.*`, `os.exec*`, `os.spawn*`, `os.system`,
  `os.popen` or a `Popen`, by any import alias, whose program is a tmux or rmux name: the first
  item of a list or tuple literal, or the first word of a string command. Also any string
  constant whose whole value is such a name. Docstrings, and all of `scripts/multiplexer.py`,
  are not read.
- Rust: comments and doc comments are skipped. `Command::new(` with a tmux or rmux literal is
  flagged, and so is any string literal whose whole value is such a name, outside
  `crates/sonicterm-types/src/multiplexer.rs`, the one place the names are written.
- Shell and workflow YAML: each logical command is read with `shlex` (comments dropped).
  Backslash continuations are joined as the shell joins them, but a backslash inside a comment
  never continues, and a quote left open continues onto the next line. A tmux or rmux word in
  command position is flagged: the first word, after `;` `&&` `||` `|` `&` `(` `$(` or a
  backtick, after `then`, `do`, `else`, `{` or `!`, after a redirection and its target, after
  leading `VAR=x` assignments, and after `env`, `exec`, `xargs`, `sudo`, `nohup`, `command` or
  `time` and their flags. A `$(` or backtick inside a quoted word is read as a command too. In
  YAML only `run:` values are read, a one-line value or a `|`/`>` block; other keys are data.
- PowerShell: the same, with a backtick as the escape and continuation, `<# #>` blocks dropped,
  and also after the `&` call operator, `{`, and as `Start-Process`'s program (its first
  non-flag word or `-FilePath` value).

A name is `tmux` or `rmux`, in any case, by any path, with or without `.exe`. Prose is never a
finding: comments, docstrings, a longer string that holds the word, and a word in argument
position (`echo install tmux`). There is no allow comment.

Limits: a program chosen at run time (a variable, a computed list, `getattr`) is not followed;
a Python program is read only from a literal in the call itself; a Rust string with escapes
that spell a name is not decoded; a wrapper flag that takes a value (`sudo -u user`) is read as
the command; a heredoc body is read as commands; a YAML `run:` value written as a quoted
scalar is one word. These miss only a program spelled indirectly, which code review catches.

Scanned: tracked `scripts/` and `.github/` files and the `src/`, `tests/`, `examples/` and
`benches/` trees of each crate (vendored trees are not), this checker and its tests included,
with the suffixes `.sh`, `.bash`, `.ps1`, `.yml`, `.yaml`, `.py` and `.rs`. Each finding prints
as `path:line reason`. Exits 1 on findings, 2 when the tracked-file list or a file cannot be
read or parsed, so an incomplete scan never passes.
"""

from __future__ import annotations

import argparse
import ast
from dataclasses import dataclass
import io
from pathlib import Path
import re
import shlex
import subprocess
import sys

import multiplexer

PROGRAM = "check-scoped-multiplexer"
GIT_TIMEOUT_S = 60
SHELL_SUFFIXES = (".sh", ".bash", ".yml", ".yaml")
POWERSHELL_SUFFIX = ".ps1"
SUFFIXES = (*SHELL_SUFFIXES, POWERSHELL_SUFFIX, ".py", ".rs")
PYTHON_HELPER = "scripts/multiplexer.py"
RUST_NAMES = "crates/sonicterm-types/src/multiplexer.rs"
# The punctuation shlex splits off a word; a token of only these is an operator.
_PUNCTUATION = ";&|()<>`"
_POWERSHELL_PUNCTUATION = ";&|(){}<>"
# Operator characters after which the next word is a command.
_SEPARATING = set(";&|(`{")
# Words after which the next word is still in command position.
_KEYWORDS = frozenset({"then", "do", "else", "elif", "if", "while", "until", "{", "!"})
_WRAPPERS = frozenset({"env", "exec", "xargs", "sudo", "nohup", "command", "time"})
_ASSIGNMENT = re.compile(r"[A-Za-z_][A-Za-z0-9_]*\+?=")
_REDIRECTION = re.compile(r"[0-9]*[<>]+&?")
_YAML_RUN = re.compile(r"^(\s*)(?:-\s+)?run:[ \t]*(.*)$")
_YAML_BLOCK = re.compile(r"[|>][-+0-9]*[ \t]*(?:#.*)?")
_HEREDOC = re.compile(r"<<-?\s*(['\"]?)([A-Za-z_][A-Za-z0-9_]*)\1")
_POWERSHELL_BLOCK = re.compile(r"<#.*?#>", re.DOTALL)
_SUBSTITUTION = re.compile(r"\$\(|`")
_POWERSHELL_SUBSTITUTION = re.compile(r"\$\(")
_PROCESS_MODULES = ("subprocess", "os")


@dataclass(frozen=True)
class Finding:
    """One flagged line."""

    path: str
    line: int
    reason: str


class Unreadable(Exception):
    """A file this check cannot parse, so its scan would be incomplete."""


def is_program(text: str) -> bool:
    """Whether `text` as a whole names tmux or rmux, by any path, `.exe` or not, in any case."""
    try:
        multiplexer.program_name(text)
    except (ValueError, TypeError):
        return False
    return True


# ---- Shell and PowerShell -------------------------------------------------------------------


def comment_start(line: str, powershell: bool) -> int | None:
    """Where an unquoted `#` comment starts on `line`, read as the shell reads it: only at the
    start of a word, outside quotes and not escaped. `None` when the line has none."""
    escape = "`" if powershell else "\\"
    quote = None
    index = 0
    while index < len(line):
        char = line[index]
        if quote is None and char == escape:
            index += 2
            continue
        if quote == '"' and char == escape:
            index += 2
            continue
        if quote is not None:
            if char == quote:
                quote = None
        elif char in "\"'":
            quote = char
        elif char == "#" and (index == 0 or line[index - 1] in " \t;&|(){}"):
            return index
        index += 1
    return None


def open_quote(text: str, powershell: bool) -> bool:
    """Whether `text` ends inside a quoted string, as the shell would read it."""
    escape = "`" if powershell else "\\"
    quote = None
    index = 0
    while index < len(text):
        char = text[index]
        if char == escape and quote != "'":
            index += 2
            continue
        if quote is not None:
            if char == quote:
                quote = None
        elif char in "\"'":
            quote = char
        elif char == "#" and (index == 0 or text[index - 1] in " \t\n;&|(){}"):
            end = text.find("\n", index)
            if end < 0:
                return False
            index = end
            continue
        index += 1
    return quote is not None


def yaml_run_source(source: str) -> str:
    """The shell in the workflow `source`: each `run:` value, a plain one-line scalar or a `|`
    or `>` block (its lines indented deeper than the key), with every other line blanked so line
    numbers stay. Other keys are data, not commands."""
    lines = source.splitlines()
    out = [""] * len(lines)
    index = 0
    while index < len(lines):
        match = _YAML_RUN.match(lines[index])
        index += 1
        if not match:
            continue
        value = match.group(2)
        if not _YAML_BLOCK.fullmatch(value):
            out[index - 1] = value
            continue
        indent = len(match.group(1))
        while index < len(lines) and (not lines[index].strip()
                                      or len(lines[index]) - len(lines[index].lstrip()) > indent):
            out[index] = lines[index]
            index += 1
    return "\n".join(out)


def logical_commands(source: str, yaml: bool, powershell: bool) -> list[tuple[str, list[tuple[int, int]]]]:
    """`source` as logical commands, each with where each physical line starts in it, as
    `(offset, line number)`. A line ending in an unquoted, uncommented escape continues, with
    the escape and line break removed as the shell removes them; one left inside a quote
    continues with its line break kept; a heredoc body line is a command of its own."""
    escape = "`" if powershell else "\\"
    if powershell:
        # A block comment is blanked line by line, so line numbers stay.
        source = _POWERSHELL_BLOCK.sub(lambda block: re.sub(r"[^\n]", " ", block.group(0)), source)
    if yaml:
        source = yaml_run_source(source)
    commands: list[tuple[str, list[tuple[int, int]]]] = []
    text = ""
    starts: list[tuple[int, int]] = []
    heredocs: list[str] = []
    for number, raw in enumerate(source.splitlines(), 1):
        line = raw.rstrip("\r")
        if heredocs and not text:
            if line.strip() == heredocs[0]:
                heredocs.pop(0)
                continue
            commands.append((line, [(0, number)]))
            continue
        starts.append((len(text), number))
        comment = comment_start(line, powershell) if not open_quote(text, powershell) else None
        code = line if comment is None else line[:comment]
        if comment is None and code.endswith(escape) and not code.endswith(escape * 2):
            text += code[:-1]
            continue
        text += code
        if open_quote(text, powershell):
            text += "\n"
            continue
        if not powershell:
            heredocs += [match.group(2) for match in _HEREDOC.finditer(text)]
        commands.append((text, starts))
        text, starts = "", []
    if starts:
        commands.append((text, starts))
    return commands


class _CountingReader:
    """A text stream that hands `shlex` one character per read and counts what it has handed
    out, so a token's end is known from public behavior alone: `shlex` reads characters one at a
    time with `read(1)` and keeps no private buffer this has to look into."""

    def __init__(self, text: str) -> None:
        self._text = text
        self.position = 0

    def read(self, size: int = -1) -> str:
        """Up to `size` characters (all with a negative `size`), advancing the count."""
        end = len(self._text) if size < 0 else min(len(self._text), self.position + size)
        chunk = self._text[self.position:end]
        self.position = end
        return chunk

    def readline(self) -> str:
        """The rest of the current line, which `shlex` asks for only to skip a comment."""
        end = self._text.find("\n", self.position)
        end = len(self._text) if end < 0 else end + 1
        chunk = self._text[self.position:end]
        self.position = end
        return chunk


def tokens(text: str, powershell: bool) -> list[tuple[str, int]]:
    """`text`'s shell words and operators, each with the offset where it ends."""
    stream = _CountingReader(text)
    lexer = shlex.shlex(stream, posix=True,
                        punctuation_chars=_POWERSHELL_PUNCTUATION if powershell else _PUNCTUATION)
    lexer.whitespace_split = True
    lexer.commenters = ""
    if powershell:
        lexer.escape = "`"
        lexer.escapedquotes = '"'
    out = []
    while True:
        token = lexer.get_token()
        if token is None or token == lexer.eof:
            return out
        # The offset of the token's last character, or of the one delimiter read after it: the
        # count of characters handed to `shlex`, less the one it read to see the token end.
        out.append((token, max(stream.position - 1, 0)))


def command_words(text: str, powershell: bool) -> list[tuple[str, int]]:
    """Each word of `text` in command position, with the offset where it ends."""
    try:
        words = tokens(text, powershell)
    except ValueError:
        # When: a quote is still open at the file's end, the command is read as if it closed.
        try:
            words = tokens(text + ('"' if text.count('"') % 2 else "'"), powershell)
        except ValueError as error:
            raise Unreadable(f"cannot read as shell: {error}") from error
    found: list[tuple[str, int]] = []
    position = True
    wrapped = False
    index = 0
    while index < len(words):
        word, end = words[index]
        operator = all(char in (_POWERSHELL_PUNCTUATION if powershell else _PUNCTUATION) for char in word)
        if operator and _REDIRECTION.fullmatch(word):
            index += 2
            continue
        if operator:
            position = position or any(char in _SEPARATING for char in word)
            index += 1
            continue
        if position and _REDIRECTION.fullmatch(word + (words[index + 1][0] if index + 1 < len(words) else "")):
            # When: a descriptor number precedes a redirection, both and the target are skipped.
            index += 3
            continue
        for match in (_POWERSHELL_SUBSTITUTION if powershell else _SUBSTITUTION).finditer(word):
            found += [(inner, end) for inner, _ in command_words(word[match.end():], powershell)]
        if not position:
            index += 1
            continue
        if is_program(word):
            found.append((word, end))
            position = False
        elif word in _KEYWORDS or _ASSIGNMENT.match(word):
            pass
        elif word in _WRAPPERS:
            wrapped = True
        elif wrapped and word.startswith("-"):
            pass
        elif powershell and word.lower() == "start-process":
            found += start_process_program(words[index + 1:])
            position = False
        else:
            position = False
        if not position:
            wrapped = False
        index += 1
    return found


def start_process_program(words: list[tuple[str, int]]) -> list[tuple[str, int]]:
    """`Start-Process`'s program among the words after it: the `-FilePath` value, or the first
    word that is not a flag, when it is a tmux or rmux name."""
    for index, (word, end) in enumerate(words):
        if word.lower() == "-filepath" and index + 1 < len(words):
            program = words[index + 1]
            return [program] if is_program(program[0]) else []
        if not word.startswith("-"):
            return [(word, end)] if is_program(word) else []
    return []


def scan_shell(path: str, source: str) -> list[Finding]:
    """The tmux or rmux words in command position in the shell, YAML or PowerShell `source`."""
    powershell = path.endswith(POWERSHELL_SUFFIX)
    yaml = path.endswith((".yml", ".yaml"))
    results = []
    for text, starts in logical_commands(source, yaml, powershell):
        for word, end in command_words(text, powershell):
            number = next(line for start, line in reversed(starts) if start <= end)
            results.append(Finding(path, number, f"{word} started directly; build it with the multiplexer helper"))
    return results


# ---- Python ---------------------------------------------------------------------------------


def docstrings(tree: ast.AST) -> set[int]:
    """The ids of the string constants that are docstrings in `tree`."""
    found = set()
    for node in ast.walk(tree):
        if isinstance(node, (ast.Module, ast.ClassDef, ast.FunctionDef, ast.AsyncFunctionDef)) and node.body:
            first = node.body[0]
            if isinstance(first, ast.Expr) and isinstance(first.value, ast.Constant) \
                    and isinstance(first.value.value, str):
                found.add(id(first.value))
    return found


def import_names(tree: ast.AST) -> dict[str, str]:
    """Each local name bound by an import of `subprocess` or `os` (or a name from them), mapped
    to its full dotted name."""
    names = {}
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            for alias in node.names:
                if alias.name.split(".")[0] in _PROCESS_MODULES:
                    names[alias.asname or alias.name] = alias.name
        elif isinstance(node, ast.ImportFrom) and node.module in _PROCESS_MODULES:
            for alias in node.names:
                names[alias.asname or alias.name] = f"{node.module}.{alias.name}"
    return names


def dotted(node: ast.AST, names: dict[str, str]) -> str:
    """The full dotted name `node` calls, imports resolved, or `""` when it is not a name."""
    parts = []
    while isinstance(node, ast.Attribute):
        parts.append(node.attr)
        node = node.value
    if not isinstance(node, ast.Name):
        return ""
    parts.append(names.get(node.id, node.id))
    return ".".join(reversed(parts))


def starts_process(name: str) -> bool:
    """Whether a call to the dotted `name` starts a process from its arguments."""
    last = name.rsplit(".", 1)[-1]
    return (name.startswith("subprocess.") or last == "Popen" or name in ("os.system", "os.popen")
            or name.startswith(("os.exec", "os.spawn", "os.posix_spawn")))


def call_program(call: ast.Call) -> ast.AST | None:
    """The argument of `call` whose literal names a tmux or rmux program, if any: the first item
    of a list or tuple literal, or the first word of a string command."""
    for argument in [*call.args, *(keyword.value for keyword in call.keywords)]:
        if isinstance(argument, (ast.List, ast.Tuple)) and argument.elts:
            first = argument.elts[0]
            if isinstance(first, ast.Constant) and isinstance(first.value, str) and is_program(first.value):
                return first
        if isinstance(argument, ast.Constant) and isinstance(argument.value, str):
            try:
                words = shlex.split(argument.value)
            except ValueError:
                words = argument.value.split()
            if words and is_program(words[0]):
                return argument
    return None


def scan_python(path: str, source: str) -> list[Finding]:
    """The process calls with a tmux or rmux program, and the constants that are only such a
    name, in the Python `source`."""
    if path == PYTHON_HELPER:
        return []
    try:
        tree = ast.parse(source, filename=path)
    except SyntaxError as error:
        raise Unreadable(f"cannot parse: {error}") from error
    skipped = docstrings(tree)
    names = import_names(tree)
    results = {}
    for node in ast.walk(tree):
        if isinstance(node, ast.Call) and starts_process(dotted(node.func, names)):
            program = call_program(node)
            if program is not None:
                results.setdefault(node.lineno, f"{dotted(node.func, names)} starts a multiplexer directly; "
                                                 "build its argv with multiplexer.py")
        if isinstance(node, ast.Constant) and id(node) not in skipped:
            value = node.value.decode("utf-8", "replace") if isinstance(node.value, bytes) else node.value
            if isinstance(value, str) and is_program(value):
                results.setdefault(node.lineno, f"{value!r} names a multiplexer; use multiplexer.py's names")
    return [Finding(path, line, reason) for line, reason in sorted(results.items())]


# ---- Rust -----------------------------------------------------------------------------------

_RUST_RAW = re.compile(r'(?:b|c)?r(#*)"')
_RUST_STRING = re.compile(r'(?:b|c)?"')
_COMMAND_NEW = re.compile(r"Command\s*::\s*new\s*\(\s*$")


def rust_strings(source: str) -> list[tuple[int, int, str]]:
    """Each string literal in the Rust `source` outside comments, as `(start, end, value)`; the
    value is the text between the quotes, escapes left as written."""
    found = []
    index = 0
    length = len(source)
    while index < length:
        char = source[index]
        if source.startswith("//", index):
            end = source.find("\n", index)
            index = length if end < 0 else end
            continue
        if source.startswith("/*", index):
            depth, index = 1, index + 2
            while index < length and depth:
                if source.startswith("/*", index):
                    depth, index = depth + 1, index + 2
                elif source.startswith("*/", index):
                    depth, index = depth - 1, index + 2
                else:
                    index += 1
            continue
        identifier_before = index > 0 and (source[index - 1].isalnum() or source[index - 1] == "_")
        raw = None if identifier_before else _RUST_RAW.match(source, index)
        if raw:
            closing = '"' + raw.group(1)
            end = source.find(closing, raw.end())
            end = length if end < 0 else end
            found.append((index, end + len(closing), source[raw.end():end]))
            index = end + len(closing)
            continue
        plain = None if identifier_before else _RUST_STRING.match(source, index)
        if plain:
            cursor = plain.end()
            while cursor < length and source[cursor] != '"':
                cursor += 2 if source[cursor] == "\\" else 1
            found.append((index, cursor + 1, source[plain.end():cursor]))
            index = cursor + 1
            continue
        if char == "'":
            # A char literal ('x', '\n', '"') is skipped whole; a lifetime is one quote.
            if source.startswith("\\", index + 1):
                close = source.find("'", index + 3)
                index = length if close < 0 else close + 1
            elif index + 2 < length and source[index + 2] == "'":
                index += 3
            else:
                index += 1
            continue
        index += 1
    return found


def scan_rust(path: str, source: str) -> list[Finding]:
    """The `Command::new` calls and the string literals that name a tmux or rmux program in
    the Rust `source`, comments skipped."""
    if path == RUST_NAMES:
        return []
    results = {}
    for start, _, value in rust_strings(source):
        if not is_program(value.replace("\\\\", "\\")):
            continue
        line = source.count("\n", 0, start) + 1
        if _COMMAND_NEW.search(source, 0, start):
            results.setdefault(line, f"Command::new({value!r}) starts a multiplexer directly; "
                                     "use multiplexer_command")
        results.setdefault(line, f"{value!r} names a multiplexer; use sonicterm_types::multiplexer")
    return [Finding(path, line, reason) for line, reason in sorted(results.items())]


# ---- Files ----------------------------------------------------------------------------------


def scan_file(path: str, source: str) -> list[Finding]:
    """The findings in `source`, read as the tracked file `path`; `Unreadable` when it cannot be
    parsed."""
    if path.endswith(".py"):
        return scan_python(path, source)
    if path.endswith(".rs"):
        return scan_rust(path, source)
    if path.endswith((*SHELL_SUFFIXES, POWERSHELL_SUFFIX)):
        return scan_shell(path, source)
    return []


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
    findings = []
    for path in paths:
        if not in_scope(path):
            continue
        try:
            findings += scan_file(path, (arguments.root / path).read_text(encoding="utf-8"))
        except (OSError, UnicodeDecodeError, Unreadable) as error:
            print(f"{PROGRAM}: cannot read {path}: {error}", file=sys.stderr)
            return 2
    for finding in findings:
        print(f"{finding.path}:{finding.line} {finding.reason}")
    print(f"{PROGRAM}: {len(findings)} finding(s)", file=sys.stderr)
    if findings:
        print(f"{PROGRAM}: build every tmux or rmux command line with the multiplexer helper, "
              "which names the private server first", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
