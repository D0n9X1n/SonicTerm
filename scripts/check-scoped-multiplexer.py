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
  `os.popen` or a `Popen`, by any import alias, or to a function the file defines that passes a
  parameter on to one (such as `run_bounded`), whose program or argv is raw: a list or tuple
  literal or a concatenation whose first item is a tmux or rmux literal, the helper's `TMUX`,
  `RMUX` or `PROGRAMS`, a name assigned from one or looping over one, or a parameter named like
  `binary`, `program` or `multiplexer`; a name assigned such an argv; or a string command with a
  multiplexer in any command position, read as shell. An argv from `multiplexer_argv` or
  `multiplexer_version_argv` is not raw. A name in any other position is data. Docstrings, and
  all of `scripts/multiplexer.py`, are not read.
- Rust: comments and doc comments are skipped. `Command::new(` with a tmux or rmux literal, the
  `TMUX` or `RMUX` constant by any path, or `program_name(..)` is flagged outside
  sonicterm-app's `multiplexer_command.rs`, and any string literal whose whole value is a name is
  flagged outside `crates/sonicterm-types/src/multiplexer.rs`, the one place the names are
  written.
- Shell and workflow YAML: each logical command is read with `shlex` (comments dropped).
  Backslash continuations are joined as the shell joins them, but a backslash inside a comment
  never continues, and a quote left open continues onto the next line. A tmux or rmux word in
  command position is flagged: the first word, after `;` `&&` `||` `|` `&` `(` `$(` or a
  backtick, after a `case` arm's `pattern)`, after `then`, `do`, `else`, `{` or `!`, after a
  redirection and its target, after leading `VAR=x` assignments, and after `env`, `exec`,
  `xargs`, `sudo`, `nohup`, `command` or `time` and their flags (sudo's `-u`, `-g` and other
  value flags with their value). A `$(` or backtick inside double quotes is read as a command;
  inside single quotes it is data. An unquoted heredoc body is read as commands; a quoted one
  (`<<'EOF'`, `<<"EOF"`) is data. In YAML only `run:` values are read: a one-line value, unquoted
  as YAML first when quoted, or a `|`/`>` block; other keys are data.
- PowerShell: the same, with a backtick as the escape and continuation, `<# #>` blocks outside
  strings dropped (inside a string they are data), and also after the `&` call operator, `{`,
  and as `Start-Process`'s program (its first non-flag word or `-FilePath` value).

A name is `tmux` or `rmux`, in any case, by any path, with or without `.exe`. Prose is never a
finding: comments, docstrings, a string that is not a program, and a word in argument position
(`echo install tmux`, `["echo", "tmux"]`). There is no allow comment.

Limits: a Python program reached through `getattr`, a container, another module's function or
an argument not named for a program is not followed; a Rust program held in a variable is not
followed (`Command::new(program)`), nor is a Rust string with escapes that spell a name; a
wrapper flag that takes a value is skipped only for `sudo`. These miss only a program spelled
indirectly, which code review catches.

Scanned: tracked `scripts/`, `.github/` and `crates/` files, this checker and its tests
included, except the vendored trees the Rust comment gate skips (`rust_comment_model.py`'s
`EXCLUDED_PREFIXES`, with its authored files inside them kept), with the suffixes `.sh`,
`.bash`, `.ps1`, `.yml`, `.yaml`, `.py` and `.rs`. Each finding prints as `path:line reason`.
Exits 1 on findings, 2 when the tracked-file list or a file cannot be read or parsed, so an
incomplete scan never passes.
"""

from __future__ import annotations

import argparse
import ast
from dataclasses import dataclass
from pathlib import Path
import re
import shlex
import subprocess
import sys

import multiplexer
from rust_comment_model import AUTHORED_VENDOR_FILES, EXCLUDED_PREFIXES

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
# A wrapper's options that take the next word as their value, so that word is not the command.
_WRAPPER_VALUE_FLAGS = {
    "sudo": frozenset({"-u", "-g", "-U", "-C", "-D", "-R", "-T", "-p", "-r", "-t", "-h", "--user", "--group",
                       "--other-user", "--close-from", "--chdir", "--chroot", "--command-timeout",
                       "--prompt", "--role", "--type", "--host"}),
}
_PROCESS_MODULES = ("subprocess", "os")
_HELPER_MODULE = "multiplexer"
_HELPER_NAMES = frozenset({"TMUX", "RMUX", "PROGRAMS"})
# A parameter whose name says it holds a multiplexer program.
_PROGRAM_PARAMETER = re.compile(r"binary|program|multiplexer", re.IGNORECASE)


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


def blank_powershell_blocks(source: str) -> str:
    """`source` with each `<# #>` block comment outside a string and a line comment blanked
    (line breaks kept, so line numbers stay); `<#` or `#>` inside a string is data."""
    out = list(source)
    quote = None
    index = 0
    while index < len(source):
        char = source[index]
        if quote is not None:
            if char == "`" and quote == '"':
                index += 2
                continue
            if char == quote:
                quote = None
            index += 1
            continue
        if char == "`":
            index += 2
        elif char in "\"'":
            quote = char
            index += 1
        elif source.startswith("<#", index):
            end = source.find("#>", index + 2)
            end = len(source) if end < 0 else end + 2
            for blank in range(index, end):
                if out[blank] != "\n":
                    out[blank] = " "
            index = end
        elif char == "#":
            end = source.find("\n", index)
            index = len(source) if end < 0 else end
        else:
            index += 1
    return "".join(out)


def yaml_unquoted(value: str) -> str:
    """A one-line YAML scalar's value: a single- or double-quoted scalar unquoted as YAML reads
    it (a trailing comment dropped), anything else as written."""
    if not value or value[0] not in "\"'":
        return value
    quote = value[0]
    out = []
    index = 1
    escapes = {"n": "\n", "t": "\t", "\\": "\\", '"': '"', "/": "/", "0": "\0", " ": " "}
    while index < len(value):
        char = value[index]
        if quote == "'" and char == "'":
            if value.startswith("''", index):
                out.append("'")
                index += 2
                continue
            break
        if quote == '"' and char == "\\" and index + 1 < len(value):
            out.append(escapes.get(value[index + 1], value[index + 1]))
            index += 2
            continue
        if quote == '"' and char == '"':
            break
        out.append(char)
        index += 1
    return "".join(out)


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
            out[index - 1] = yaml_unquoted(value)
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
        source = blank_powershell_blocks(source)
    if yaml:
        source = yaml_run_source(source)
    commands: list[tuple[str, list[tuple[int, int]]]] = []
    text = ""
    starts: list[tuple[int, int]] = []
    # Each pending heredoc's delimiter, and whether it was quoted, which makes its body data.
    heredocs: list[tuple[str, bool]] = []
    for number, raw in enumerate(source.splitlines(), 1):
        line = raw.rstrip("\r")
        if heredocs and not text:
            delimiter, quoted = heredocs[0]
            if line.strip() == delimiter:
                heredocs.pop(0)
                continue
            if not quoted:
                # When: the heredoc is unquoted, its body is read as commands, flagging only more.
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
            heredocs += [(match.group(2), bool(match.group(1))) for match in _HEREDOC.finditer(text)]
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


def quoted_substitutions(text: str, powershell: bool) -> list[tuple[int, int]]:
    """Where each `$(...)` (and in a POSIX shell each backtick pair) inside a double-quoted
    string of `text` holds its command, as `(start, end)`. One inside single quotes is data, and
    an unquoted one is read with the words around it."""
    escape = "`" if powershell else "\\"
    found = []
    quote = None
    index = 0
    while index < len(text):
        char = text[index]
        if char == escape and quote != "'":
            index += 2
            continue
        if quote == "'":
            quote = None if char == "'" else quote
            index += 1
            continue
        if quote is None:
            if char in "\"'":
                quote = char
            index += 1
            continue
        if char == '"':
            quote = None
            index += 1
        elif text.startswith("$(", index):
            depth, cursor = 1, index + 2
            while cursor < len(text) and depth:
                depth += {"(": 1, ")": -1}.get(text[cursor], 0)
                cursor += 1
            found.append((index + 2, cursor - 1 if not depth else cursor))
            index = cursor
        elif char == "`" and not powershell:
            close = text.find("`", index + 1)
            close = len(text) if close < 0 else close
            found.append((index + 1, close))
            index = close + 1
        else:
            index += 1
    return found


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
    for start, stop in quoted_substitutions(text, powershell):
        found += [(inner, start + end) for inner, end in command_words(text[start:stop], powershell)]
    position = True
    wrapper = None
    # Open `(` operators; a `)` with none open ends a `case` arm's pattern.
    depth = 0
    index = 0
    while index < len(words):
        word, end = words[index]
        operator = all(char in (_POWERSHELL_PUNCTUATION if powershell else _PUNCTUATION) for char in word)
        if operator and _REDIRECTION.fullmatch(word):
            index += 2
            continue
        if operator:
            opened = word.count("(")
            closed = word.count(")")
            arm = closed > depth + opened
            depth = max(depth + opened - closed, 0)
            position = position or arm or any(char in _SEPARATING for char in word)
            index += 1
            continue
        if position and _REDIRECTION.fullmatch(word + (words[index + 1][0] if index + 1 < len(words) else "")):
            # When: a descriptor number precedes a redirection, both and the target are skipped.
            index += 3
            continue
        if not position:
            index += 1
            continue
        if is_program(word):
            found.append((word, end))
            position = False
        elif word in _KEYWORDS or _ASSIGNMENT.match(word):
            pass
        elif word in _WRAPPERS:
            wrapper = word
        elif wrapper is not None and word.startswith("-"):
            if word in _WRAPPER_VALUE_FLAGS.get(wrapper, ()):
                # When: the flag takes a value, the value is skipped with it.
                index += 1
        elif powershell and word.lower() == "start-process":
            found += start_process_program(words[index + 1:])
            position = False
        else:
            position = False
        if not position:
            wrapper = None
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


def import_names(tree: ast.AST) -> tuple[dict[str, str], set[str], set[str]]:
    """Each local name bound by an import of `subprocess` or `os` (or a name from them), mapped
    to its full dotted name; the local names of the `multiplexer` module; and the local names
    bound to its `TMUX`, `RMUX` or `PROGRAMS`."""
    names = {}
    helpers: set[str] = set()
    programs: set[str] = set()
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            for alias in node.names:
                if alias.name.split(".")[0] in _PROCESS_MODULES:
                    names[alias.asname or alias.name] = alias.name
                if alias.name == _HELPER_MODULE:
                    helpers.add(alias.asname or alias.name)
        elif isinstance(node, ast.ImportFrom) and node.module in _PROCESS_MODULES:
            for alias in node.names:
                names[alias.asname or alias.name] = f"{node.module}.{alias.name}"
        elif isinstance(node, ast.ImportFrom) and node.module == _HELPER_MODULE:
            programs |= {alias.asname or alias.name for alias in node.names if alias.name in _HELPER_NAMES}
    return names, helpers, programs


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


@dataclass
class _Python:
    """What one Python file binds: its process imports, its helper module names, and the
    functions it defines that pass a parameter on as a process's argv, by that parameter's index."""

    names: dict[str, str]
    helpers: set[str]
    wrappers: dict[str, int]

    def program(self, node: ast.AST, programs: set[str]) -> bool:
        """Whether `node` is a multiplexer program: a name literal, the helper's `TMUX`,
        `RMUX` or `PROGRAMS` (or an item of it), or a name bound to one."""
        if isinstance(node, ast.Constant) and isinstance(node.value, (str, bytes)):
            value = node.value.decode("utf-8", "replace") if isinstance(node.value, bytes) else node.value
            return is_program(value)
        if isinstance(node, ast.Name):
            return node.id in programs
        if isinstance(node, ast.Attribute):
            return (isinstance(node.value, ast.Name) and node.value.id in self.helpers
                    and node.attr in _HELPER_NAMES)
        if isinstance(node, ast.Subscript):
            return self.program(node.value, programs)
        return False

    def argv(self, node: ast.AST, programs: set[str], argvs: set[str]) -> bool:
        """Whether `node` is an argv built without the helper whose program is a multiplexer: a
        list or tuple literal or a concatenation starting with one, a name bound to such an argv,
        or a shell string with a multiplexer in any command position."""
        if isinstance(node, (ast.List, ast.Tuple)):
            return bool(node.elts) and self.program(node.elts[0], programs)
        if isinstance(node, ast.BinOp) and isinstance(node.op, ast.Add):
            return self.argv(node.left, programs, argvs)
        if isinstance(node, ast.Name):
            return node.id in argvs
        if isinstance(node, ast.Constant) and isinstance(node.value, str):
            try:
                return bool(command_words(node.value, False))
            except Unreadable:
                words = node.value.split()
                return bool(words) and is_program(words[0])
        return False

    def bindings(self, scope: ast.AST, programs: set[str]) -> tuple[set[str], set[str]]:
        """The names in `scope` bound to a multiplexer program (by assignment or a loop over
        one) and to a raw multiplexer argv, starting from `programs`."""
        programs = set(programs)
        argvs: set[str] = set()
        for _ in range(3):
            for node in ast.walk(scope):
                if isinstance(node, (ast.Assign, ast.AnnAssign)) and node.value is not None:
                    targets = node.targets if isinstance(node, ast.Assign) else [node.target]
                    bound = [target.id for target in targets if isinstance(target, ast.Name)]
                    if self.program(node.value, programs):
                        programs.update(bound)
                    elif self.argv(node.value, programs, argvs):
                        argvs.update(bound)
                elif isinstance(node, (ast.For, ast.comprehension)) and self.program(node.iter, programs) \
                        and isinstance(node.target, ast.Name):
                    programs.add(node.target.id)
        return programs, argvs

    def argv_arguments(self, call: ast.Call) -> list[ast.AST] | None:
        """The arguments of `call` that carry a process's program or argv, or `None` when it
        starts no process."""
        name = dotted(call.func, self.names)
        if name in self.wrappers:
            index = self.wrappers[name]
            return call.args[index:index + 1]
        if not starts_process(name):
            return None
        if name.startswith(("os.exec", "os.spawn", "os.posix_spawn")):
            return list(call.args)
        return [*call.args[:1], *(keyword.value for keyword in call.keywords if keyword.arg == "args")]

    def raw(self, call: ast.Call, programs: set[str], argvs: set[str]) -> bool:
        """Whether `call` starts a multiplexer from a raw program or argv."""
        arguments = self.argv_arguments(call)
        return arguments is not None and any(
            self.program(argument, programs) or self.argv(argument, programs, argvs) for argument in arguments)


def wrappers(tree: ast.AST, python: _Python) -> dict[str, int]:
    """The functions `tree` defines that pass one of their parameters on as the program or argv
    of a process call, or of another such function, each with that parameter's index."""
    found: dict[str, int] = {}
    for _ in range(3):
        python.wrappers = dict(found)
        for function in ast.walk(tree):
            if not isinstance(function, (ast.FunctionDef, ast.AsyncFunctionDef)) or function.name in found:
                continue
            parameters = [argument.arg for argument in function.args.args]
            for call in ast.walk(function):
                arguments = python.argv_arguments(call) if isinstance(call, ast.Call) else None
                passed = [argument.id for argument in arguments or [] if isinstance(argument, ast.Name)]
                indexes = [parameters.index(name) for name in passed if name in parameters]
                if indexes:
                    found[function.name] = indexes[0]
                    break
    return found


def scan_python(path: str, source: str) -> list[Finding]:
    """The process calls in the Python `source` whose program or argv names tmux or rmux without
    the helper: a literal, the helper's own names, or a name bound to either or to a parameter
    named for a program, directly or through a wrapper the file defines."""
    if path == PYTHON_HELPER:
        return []
    try:
        tree = ast.parse(source, filename=path)
    except SyntaxError as error:
        raise Unreadable(f"cannot parse: {error}") from error
    names, helpers, imported = import_names(tree)
    python = _Python(names, helpers, {})
    python.wrappers = wrappers(tree, python)
    results = {}
    scopes = [(tree, imported)]
    for function in ast.walk(tree):
        if isinstance(function, (ast.FunctionDef, ast.AsyncFunctionDef, ast.Lambda)):
            arguments = function.args
            parameters = [*arguments.posonlyargs, *arguments.args, *arguments.kwonlyargs]
            scopes.append((function, imported | {argument.arg for argument in parameters
                                                 if _PROGRAM_PARAMETER.search(argument.arg)}))
    for scope, programs in scopes:
        bound, argvs = python.bindings(scope, programs)
        for node in ast.walk(scope):
            if isinstance(node, ast.Call) and python.raw(node, bound, argvs):
                results.setdefault(node.lineno, f"{dotted(node.func, names)} starts a multiplexer directly; "
                                                 "build its argv with multiplexer.py")
    return [Finding(path, line, reason) for line, reason in sorted(results.items())]


# ---- Rust -----------------------------------------------------------------------------------

_RUST_RAW = re.compile(r'(?:b|c)?r(#*)"')
_RUST_STRING = re.compile(r'(?:b|c)?"')
_COMMAND_NEW = re.compile(r"Command\s*::\s*new\s*\(\s*$")
# `Command::new(` of the names module's constant, by any path, or of `program_name(..)`.
_COMMAND_NEW_NAME = re.compile(
    r"Command\s*::\s*new\s*\(\s*&?\s*(?:[A-Za-z_]\w*\s*::\s*)*(TMUX|RMUX|program_name\s*\()")
RUST_COMMAND_HELPER = "crates/sonicterm-app/src/app/multiplexer_command.rs"


def rust_strings(source: str, comments: list[tuple[int, int]] | None = None) -> list[tuple[int, int, str]]:
    """Each string literal in the Rust `source` outside comments, as `(start, end, value)`; the
    value is the text between the quotes, escapes left as written. Each comment's span is added
    to `comments` when it is given."""
    found = []
    comments = [] if comments is None else comments
    index = 0
    length = len(source)
    while index < length:
        char = source[index]
        if source.startswith("//", index):
            end = source.find("\n", index)
            comments.append((index, length if end < 0 else end))
            index = length if end < 0 else end
            continue
        if source.startswith("/*", index):
            opened = index
            depth, index = 1, index + 2
            while index < length and depth:
                if source.startswith("/*", index):
                    depth, index = depth + 1, index + 2
                elif source.startswith("*/", index):
                    depth, index = depth - 1, index + 2
                else:
                    index += 1
            comments.append((opened, index))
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


def rust_code(source: str, strings: list[tuple[int, int, str]], comments: list[tuple[int, int]]) -> str:
    """`source` with its string literals and comments blanked, line breaks kept."""
    out = list(source)
    for start, end in [*((start, end) for start, end, _ in strings), *comments]:
        for index in range(start, min(end, len(out))):
            if out[index] != "\n":
                out[index] = " "
    return "".join(out)


def scan_rust(path: str, source: str) -> list[Finding]:
    """The `Command::new` calls of a tmux or rmux literal, of the names module's constants or of
    `program_name(..)`, and the string literals that name one, in the Rust `source`, comments
    skipped."""
    if path == RUST_NAMES:
        return []
    results = {}
    comments: list[tuple[int, int]] = []
    strings = rust_strings(source, comments)
    if path != RUST_COMMAND_HELPER:
        for match in _COMMAND_NEW_NAME.finditer(rust_code(source, strings, comments)):
            line = source.count("\n", 0, match.start(1)) + 1
            results.setdefault(line, f"Command::new({match.group(1).rstrip('( ')}) starts a multiplexer "
                                     "directly; use multiplexer_command")
    for start, _, value in strings:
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


_FIRST_PARTY = ("scripts/", ".github/", "crates/")


def in_scope(path: str) -> bool:
    """Whether the tracked file `path` is first-party tooling or tests this check reads: every
    file under `scripts/`, `.github/` and `crates/` but the vendored trees the comment gate
    skips, with the authored files it keeps inside them."""
    if not path.startswith(_FIRST_PARTY) or not path.endswith(SUFFIXES):
        return False
    return path in AUTHORED_VENDOR_FILES or not path.startswith(EXCLUDED_PREFIXES)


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
