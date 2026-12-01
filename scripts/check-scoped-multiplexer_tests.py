#!/usr/bin/env python3
"""Contract tests for check-scoped-multiplexer.py: the deny-by-default rule, its allowlist, its
exempt helper modules and its exits.

Every fixture is a string handed to `scan_file`, or a file written into a private temporary
repository and scanned; none is run. Program names come from the helper's constants, so this
file writes none."""

from __future__ import annotations

import ast
import contextlib
import importlib.util
import io
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import multiplexer

TMUX_NAME, RMUX_NAME = (kind.name.lower() for kind in multiplexer.Kind)
# The old constants and the Python kind members are the names in capitals, the Rust variants capitalised.
TMUX_CONST, RMUX_CONST = TMUX_NAME.upper(), RMUX_NAME.upper()
TMUX_KIND, RMUX_KIND = TMUX_NAME.capitalize(), RMUX_NAME.capitalize()

_CHECKER = Path(__file__).with_name("check-scoped-multiplexer.py")
_SPEC = importlib.util.spec_from_file_location("scoped_multiplexer", _CHECKER)
scoped_multiplexer = importlib.util.module_from_spec(_SPEC)
# Registered before it runs, as an import would be: `dataclasses` resolves the module's annotations through it.
sys.modules[_SPEC.name] = scoped_multiplexer
_SPEC.loader.exec_module(scoped_multiplexer)
Allowed = scoped_multiplexer.Allowed
CAPTURE_SCRIPT = Path(__file__).with_name("capture-multiplexer-url-wrap.py")


def flagged(path: str, source: str, allowlist: tuple = ()) -> list[int]:
    """The line numbers the checker flags in `source` read as `path`, with `allowlist`."""
    return [finding.line for finding in scoped_multiplexer.scan_file(path, source, allowlist)]


class MissedFormTests(unittest.TestCase):
    """The call forms the structural checker missed are all flagged, since any name fails."""

    def test_a_keyword_argv_through_a_wrapper(self):
        source = f'binary = "{TMUX_NAME}"\nrun_bounded(command=[binary, "ls"])\n'
        self.assertEqual(flagged("scripts/x.py", source), [1])

    def test_a_subprocess_executable(self):
        source = f'import subprocess\nsubprocess.run(["x", "ls"], executable="{TMUX_NAME}")\n'
        self.assertEqual(flagged("scripts/x.py", source), [2])
        local = f'PROGRAM = "/usr/bin/{RMUX_NAME}"\nsubprocess.run(["x"], executable=PROGRAM)\n'
        self.assertEqual(flagged("scripts/x.py", local), [1])

    def test_a_rust_alias_of_the_constant(self):
        source = (f"use sonicterm_types::multiplexer::{TMUX_CONST} as MUX;\n"
                  "fn f() { std::process::Command::new(MUX); }\n")
        self.assertEqual(flagged("crates/a/src/x.rs", source), [1])
        python = f"from multiplexer import {TMUX_CONST} as MUX\nsubprocess.run([MUX, 'ls'])\n"
        self.assertEqual(flagged("scripts/x.py", python), [1])
        literal = f'const MUX: &str = "{TMUX_NAME}";\nfn f() {{ std::process::Command::new(MUX); }}\n'
        self.assertEqual(flagged("crates/a/src/x.rs", literal), [1])


class KindTests(unittest.TestCase):
    """The old name constants are denied everywhere, and a kind is allowed only as the first
    argument of a helper call (I2a)."""

    def test_the_old_constant_is_denied_in_any_use(self):
        executable = f'from multiplexer import {TMUX_CONST}; subprocess.run(["x"], executable={TMUX_CONST})\n'
        self.assertEqual(flagged("scripts/x.py", executable), [1])
        self.assertEqual(flagged("scripts/x.py", f"argv(multiplexer.{TMUX_CONST}, server)\n"), [1])
        self.assertEqual(flagged("crates/a/src/x.rs", f"use sonicterm_types::multiplexer::{TMUX_CONST};\n"), [1])
        self.assertEqual(flagged("crates/a/src/x.rs", f"[{TMUX_CONST}, {RMUX_CONST}]\n"), [1])

    def test_a_kind_outside_a_helper_call_is_denied(self):
        executable = f"subprocess.run(['x'], executable=multiplexer.program(Kind.{TMUX_CONST}))\n"
        self.assertEqual(flagged("scripts/x.py", executable), [1])
        variable = f"mux = multiplexer.Kind.{TMUX_CONST}\nmultiplexer.multiplexer_argv(mux, server)\n"
        self.assertEqual(flagged("scripts/x.py", variable), [1])
        self.assertEqual(flagged("scripts/x.py", f"# pass Kind.{RMUX_CONST} here\n"), [1])
        rust = (f"let p = Multiplexer::{TMUX_KIND}.name();\nCommand::new(p);\n"
                f"let q = Multiplexer::{RMUX_KIND};\nmultiplexer_command(q, &server, args);\n")
        self.assertEqual(flagged("crates/a/src/x.rs", rust), [1, 3])

    def test_a_kind_inside_a_helper_call_but_not_its_first_argument_is_denied(self):
        for line in (f"multiplexer_argv(kind, server, str(Kind.{TMUX_CONST}))",
                     f"multiplexer_argv(Kind.{TMUX_CONST}.name, server)",
                     f"multiplexer_argv(program(Kind.{TMUX_CONST}), server)"):
            self.assertEqual(flagged("scripts/x.py", line + "\n"), [1], line)
        self.assertEqual(flagged("crates/a/src/x.rs", f"multiplexer_command(Multiplexer::{TMUX_KIND}.name(), &s, a)\n"), [1])

    def test_a_kind_as_the_first_argument_of_a_helper_call_is_allowed(self):
        for source in (f'multiplexer.multiplexer_argv(multiplexer.Kind.{TMUX_CONST}, ("-L", name), "ls")\n',
                       f"multiplexer_version_argv(kind=Kind.{RMUX_CONST})\n",
                       f"argv = multiplexer.multiplexer_argv(\n    Kind.{RMUX_CONST},\n    server,\n)\n"):
            self.assertEqual(flagged("scripts/x.py", source), [], source)
        for source in (f"crate::app::multiplexer_command::multiplexer_command(Multiplexer::{TMUX_KIND}, &server, args)\n",
                       f"multiplexer_version_command(\n    sonicterm_types::multiplexer::Multiplexer::{RMUX_KIND})\n"):
            self.assertEqual(flagged("crates/a/src/x.rs", source), [], source)

    def test_a_kind_is_the_word_in_other_languages(self):
        self.assertEqual(flagged("scripts/x.sh", f"echo Kind.{TMUX_CONST}\n"), [1])
        self.assertEqual(flagged("scripts/x.py", f"multiplexer_argv(Multiplexer::{TMUX_KIND}, s)\n"), [1])


class RenameTests(unittest.TestCase):
    """Renaming any name the helpers export fails, across whitespace and newlines (I2b)."""

    def test_a_python_rename_split_across_lines(self):
        source = "from multiplexer import (\n    Kind\n    as MUX)\n"
        self.assertEqual(flagged("scripts/x.py", source), [2])
        self.assertEqual(flagged("scripts/x.py", "from multiplexer import multiplexer_argv as build\n"), [1])
        self.assertEqual(flagged("scripts/x.py", "import multiplexer as mx\n"), [1])
        self.assertEqual(flagged("scripts/x.py", "import scripts.multiplexer as mx\n"), [1])
        self.assertEqual(flagged("scripts/x.py", "from multiplexer import (Kind,\n    installed as present)\n"), [2])

    def test_a_rust_rename_split_across_lines(self):
        source = "use crate::app::multiplexer_command::{\n    multiplexer_command as build};\n"
        self.assertEqual(flagged("crates/a/src/x.rs", source), [2])
        variant = "use sonicterm_types::multiplexer::{\n    Multiplexer\n    as Mux,\n};\n"
        self.assertEqual(flagged("crates/a/src/x.rs", variant), [2])
        error = "use crate::app::multiplexer_command::{Server, MultiplexerCommandError as Failure};\n"
        self.assertEqual(flagged("crates/a/src/x.rs", error), [1])

    def test_other_uses_of_as_are_not_a_rename(self):
        python = "try:\n    pass\nexcept ValueError as error:\n    pass\n# run the program as shown\n"
        self.assertEqual(flagged("scripts/x.py", python), [])
        self.assertEqual(flagged("crates/a/src/x.rs", "use std::io::Result as IoResult;\nlet n = kind as u8;\n"), [])

    def test_a_printf_heredoc_marker_hides_nothing(self):
        source = f"printf '%s\\n' \"<<'END'\"\n{TMUX_NAME} ls\n"
        self.assertEqual(flagged("scripts/x.sh", source), [2])

    def test_a_powershell_start_process_in_a_workflow(self):
        source = ("jobs:\n  a:\n    steps:\n      - shell: pwsh\n        run: |\n"
                  "          Write-Output hi\n"
                  f"          Start-Process -FilePath {TMUX_NAME} -ArgumentList ls\n")
        self.assertEqual(flagged(".github/workflows/ci.yml", source), [7])
        self.assertEqual(flagged("scripts/x.ps1", f"& {RMUX_NAME} ls\n"), [1])


class RuleTests(unittest.TestCase):
    def test_every_whole_word_in_any_case_is_flagged(self):
        """A name fails in code, a literal, a path, `.exe`, a hyphenated word or a comment."""
        for line in (f"{TMUX_NAME} ls", f'x = "{RMUX_NAME.upper()}"', f"/usr/bin/{TMUX_NAME}", f"C:\\t\\{RMUX_NAME}.exe",
                     f"a {TMUX_NAME}-style id", f"# needs {TMUX_NAME}", f"echo install {RMUX_NAME}"):
            self.assertEqual(flagged("scripts/x.sh", line + "\n"), [1], line)

    def test_a_longer_word_or_a_variable_prefix_is_not_a_name(self):
        """Letters, digits or `_` touching the name make another word."""
        for line in (f"{TMUX_NAME}inator", f"my{RMUX_NAME}", f"${TMUX_NAME.upper()}_PANE", f"{RMUX_NAME}2"):
            self.assertEqual(flagged("scripts/x.sh", line + "\n"), [], line)

    def test_a_quoted_constant_is_the_word(self):
        self.assertEqual(flagged("scripts/x.py", f'environ["{TMUX_CONST}"]\n'), [1])
        self.assertEqual(flagged("scripts/x.sh", f'echo "${TMUX_CONST}"\n'), [1])

    def test_a_workflow_is_read_whole(self):
        """Every line of a workflow is read: step names, other keys and every `run` spelling (I2c)."""
        source = (f"name: {TMUX_NAME} checks\njobs:\n  a:\n    steps:\n      - name: install {RMUX_NAME}\n"
                  f"        run: {TMUX_NAME} -V\n      - run: |\n          echo ok\n          {RMUX_NAME} ls\n"
                  f"        env:\n          X: {TMUX_NAME}\n")
        self.assertEqual(flagged(".github/workflows/ci.yml", source), [1, 5, 6, 9, 11])
        quoted = (f"jobs:\n  a:\n    steps:\n      - 'run': {TMUX_NAME} -V\n      - \"run\": |\n"
                  f"          echo ok\n          {RMUX_NAME} ls\n      - run: >\n          echo\n          {TMUX_NAME} ls\n")
        self.assertEqual(flagged(".github/workflows/ci.yml", quoted), [4, 7, 10])
        self.assertFalse(scoped_multiplexer.in_scope(".github/dependabot.yml"))


# Spelled in parts, so the fixtures below hold no socket flag in a helper call of this file's own text.
SOCKET_FLAG, SOCKET_VARIANT = "-" + "S", "Soc" + "ket"


def socket_flagged(path: str, source: str) -> list[int]:
    """The line numbers the checker flags in `source`, read as `path`, for an `-S` socket."""
    return [finding.line for finding in scoped_multiplexer.scan_file(path, source, ())
            if finding.reason == scoped_multiplexer.SOCKET_REASON]


class SocketTests(unittest.TestCase):
    """`-S` is refused next to a multiplexer: the helpers accept only `-L <generated name>`."""

    def test_an_s_argument_in_a_python_helper_call(self):
        for source in (f'multiplexer.multiplexer_argv(Kind.{TMUX_CONST}, ("{SOCKET_FLAG}", path), "ls")\n',
                       f'multiplexer_argv(Kind.{TMUX_CONST}, server, "{SOCKET_FLAG}", path)\n',
                       f"multiplexer_argv(Kind.{RMUX_CONST}, server, '{SOCKET_FLAG}/tmp/private')\n",
                       f"multiplexer_version_argv(Kind.{TMUX_CONST}, '{SOCKET_FLAG}')\n"):
            self.assertEqual(socket_flagged("scripts/x.py", source), [1], source)
        spread = f'argv = multiplexer.multiplexer_argv(\n    Kind.{TMUX_CONST},\n    ("{SOCKET_FLAG}", path),\n)\n'
        self.assertEqual(socket_flagged("scripts/x.py", spread), [3])

    def test_an_s_argument_in_a_rust_helper_call(self):
        for source in (f"multiplexer_command(Multiplexer::{TMUX_KIND}, &Server::{SOCKET_VARIANT}(path), [\"ls\"])\n",
                       f'multiplexer_command(Multiplexer::{RMUX_KIND}, &server, ["{SOCKET_FLAG}", "/tmp/x"])\n',
                       f'multiplexer_command(Multiplexer::{RMUX_KIND}, &server, ["{SOCKET_FLAG}/tmp/x"])\n'):
            self.assertEqual(socket_flagged("crates/a/src/x.rs", source), [1], source)

    def test_an_s_after_the_word_on_a_shell_command_line(self):
        for path, line in (("scripts/x.sh", f"{TMUX_NAME} -S /tmp/x ls"),
                           ("scripts/x.bash", f'"$HOME/bin/{RMUX_NAME}" -S"$sock" kill-server'),
                           ("scripts/x.ps1", f"& {RMUX_NAME}.exe -uS C:\\s ls"),
                           (".github/workflows/ci.yml", f"        run: {TMUX_NAME} -S /tmp/x -V")):
            self.assertEqual(socket_flagged(path, line + "\n"), [1], line)
        continued = f"{TMUX_NAME} -f /dev/null \\\n  -S /tmp/x ls\n"
        self.assertEqual(socket_flagged("scripts/x.sh", continued), [1])
        block = f"      - 'run': |\n          {RMUX_NAME} \\\n            -S /tmp/x ls\n"
        self.assertEqual(socket_flagged(".github/workflows/ci.yml", block), [2])

    def test_an_s_with_no_multiplexer_is_not_a_socket(self):
        """The rule keys on the multiplexer word or a helper call, so other programs' `-S` pass."""
        self.assertEqual(flagged("scripts/x.py", f'subprocess.run(["python3", "-I", "{SOCKET_FLAG}", script])\n'), [])
        self.assertEqual(flagged("scripts/x.sh", "python -I -S x.py\nman -S 1 ls\n"), [])
        self.assertEqual(flagged(".github/workflows/ci.yml", "        run: python -I -S x.py\n"), [])
        self.assertEqual(socket_flagged("scripts/x.sh", f"man -S 1 {TMUX_NAME}\n"), [])
        self.assertEqual(socket_flagged("scripts/x.sh", f"{TMUX_NAME} ls; sort -S 1M x\n"), [])
        self.assertEqual(flagged("scripts/x.py", f'multiplexer_argv(Kind.{TMUX_CONST}, ("-L", name), "new", "-s", "x")\n'), [])
        self.assertEqual(flagged("crates/a/src/x.rs", f'multiplexer_command(Multiplexer::{TMUX_KIND}, &server, ["ls"])\n'), [])

    def test_the_allowlist_cannot_allow_an_s(self):
        """An exact-line entry still allows the name on its line, but never the `-S` beside it."""
        line = f"{TMUX_NAME} -S /tmp/x ls"
        entry = Allowed("scripts/x.sh", line, "prose")
        self.assertEqual(flagged("scripts/x.sh", line + "\n", (entry,)), [1])
        python = f'multiplexer_argv(Kind.{TMUX_CONST}, ("{SOCKET_FLAG}", path))'
        self.assertEqual(flagged("scripts/x.py", python + "\n", (Allowed("scripts/x.py", python, "prose"),)), [1])


class AllowlistTests(unittest.TestCase):
    def test_an_entry_is_the_exact_stripped_line(self):
        """An entry allows the lines of its path whose stripped text is exactly its text, and nothing else (I2d)."""
        source = f"    /// as {TMUX_NAME} draws a split  \n/// {TMUX_NAME} again\n"
        entry = Allowed("crates/a/src/x.rs", f"/// as {TMUX_NAME} draws a split", "prose")
        self.assertEqual(flagged("crates/a/src/x.rs", source, (entry,)), [2])
        self.assertEqual(flagged("crates/b/src/x.rs", source, (entry,)), [1, 2])

    def test_an_entry_is_not_a_substring(self):
        """The allowed line with a new literal added on it fails, and a part of a line allows nothing."""
        entry = Allowed("crates/a/src/x.rs", f"/// as {TMUX_NAME} draws a split", "prose")
        grown = f'/// as {TMUX_NAME} draws a split\nlet p = "{TMUX_NAME}"; /// as {TMUX_NAME} draws a split\n'
        self.assertEqual(flagged("crates/a/src/x.rs", grown, (entry,)), [2])
        part = Allowed("crates/a/src/x.rs", f"as {TMUX_NAME} draws", "prose")
        self.assertEqual(flagged("crates/a/src/x.rs", f"/// as {TMUX_NAME} draws a split\n", (part,)), [1])

    def test_an_unused_entry_is_a_finding(self):
        """An entry that allows no line of a scanned path is reported, so the list cannot go stale."""
        entry = Allowed("scripts/x.sh", "gone", "prose")
        findings = scoped_multiplexer.scan_tree(Path("."), [], (entry,))
        self.assertEqual(findings, [])
        with tempfile.TemporaryDirectory() as folder:
            (Path(folder) / "scripts").mkdir()
            (Path(folder) / "scripts/x.sh").write_text("echo ok\n", encoding="utf-8")
            findings = scoped_multiplexer.scan_tree(Path(folder), ["scripts/x.sh"], (entry,))
        self.assertEqual([(finding.path, finding.line) for finding in findings], [("scripts/x.sh", 0)])

    def test_every_entry_names_a_path_a_stripped_line_and_a_reason(self):
        for entry in scoped_multiplexer.ALLOWLIST:
            self.assertTrue(entry.path and entry.text and entry.reason, entry)
            self.assertEqual(entry.text, entry.text.strip(), entry)
            self.assertNotIn("\n", entry.text, entry)
            self.assertTrue(scoped_multiplexer.in_scope(entry.path), entry)

    def test_there_is_no_allow_comment(self):
        """A comment claiming an allowance hides nothing."""
        marker = "-".join(("scoped", "mux")) + ": allow"
        self.assertEqual(flagged("scripts/x.sh", f"{TMUX_NAME} ls  # {marker}\n"), [1])


class ScopeTests(unittest.TestCase):
    def test_the_helper_modules_are_exempt(self):
        for path in scoped_multiplexer.HELPER_MODULES:
            self.assertEqual(flagged(path, f'"{TMUX_NAME}" "{RMUX_NAME}"\n'), [], path)
            self.assertFalse(scoped_multiplexer.in_scope(path), path)

    def test_the_checker_and_its_tests_are_scanned(self):
        for path in ("scripts/check-scoped-multiplexer.py", "scripts/check-scoped-multiplexer_tests.py",
                     "scripts/check-scoped-multiplexer.sh"):
            self.assertTrue(scoped_multiplexer.in_scope(path), path)
            self.assertEqual(flagged(path, f"x = '{TMUX_NAME}'\n"), [1], path)

    def test_code_and_workflows_are_scanned_and_the_rest_is_not(self):
        scanned = ("scripts/a.py", "crates/a/src/b.rs", "tools/c.sh", "d.ps1", "e.bash",
                   ".github/workflows/ci.yml", ".github/workflows/x.yaml",
                   *sorted(scoped_multiplexer.AUTHORED_VENDOR_FILES))
        for path in scanned:
            self.assertTrue(scoped_multiplexer.in_scope(path), path)
        for path in ("wiki/Home.md", "README.md", "scripts/a.json", ".github/dependabot.yml",
                     ".github/ISSUE_TEMPLATE/bug.yml", "crates/sonicterm-winit/src/a.rs",
                     "crates/sonicterm-harfbuzz/harfbuzz/x.py"):
            self.assertFalse(scoped_multiplexer.in_scope(path), path)


# The calls that build an argv, the calls that run one, and the list methods that change one.
ARGV_HELPERS = frozenset({"multiplexer_argv", "multiplexer_version_argv"})
SINK_FUNCTIONS = frozenset({"run_bounded"})
SUBPROCESS_CALLS = frozenset({"run", "Popen", "call", "check_call", "check_output"})
MUTATORS = frozenset({"append", "extend", "insert", "remove", "pop", "clear", "sort", "reverse", "__setitem__",
                      "__iadd__"})
ARGV, ARGVS = "argv", "argvs"


def _called(call: ast.Call) -> str | None:
    """The last name of the callee of `call`."""
    if isinstance(call.func, ast.Name):
        return call.func.id
    if isinstance(call.func, ast.Attribute):
        return call.func.attr
    return None


def _is_helper_call(node: ast.AST) -> bool:
    return isinstance(node, ast.Call) and _called(node) in ARGV_HELPERS


class ArgvFlow:
    """Whether every argv the capture script runs is the direct result of one helper call.

    An argv is a helper call, a call to a local builder whose only statement returns one, or a
    name every binding of which is one. A list of argvs is a list display of argvs, grown only by
    `append` of an argv. A tuple returned by a function carries those kinds to its unpacking, and
    a `for` over a list of argvs binds an argv. Anything changed after the call, concatenated,
    or built some other way is not an argv, and passing it to `run_bounded` or `subprocess` is a
    violation, as is any `executable=`, `os.exec*`, `os.spawn*` or `os.system`."""

    def __init__(self, source: str) -> None:
        self.tree = ast.parse(source)
        self.functions = [node for node in ast.walk(self.tree) if isinstance(node, ast.FunctionDef)]
        self.builders = {function.name for function in self.functions if self._is_builder(function)}
        self.returns: dict[str, tuple[str | None, ...]] = {}
        self.violations: list[str] = []
        self.sinks = 0

    @staticmethod
    def _is_builder(function: ast.FunctionDef) -> bool:
        body = [statement for statement in function.body
                if not (isinstance(statement, ast.Expr) and isinstance(statement.value, ast.Constant))]
        return len(body) == 1 and isinstance(body[0], ast.Return) and _is_helper_call(body[0].value)

    def _own_nodes(self, function: ast.FunctionDef):
        """The nodes of `function`, without those of the functions nested in it."""
        pending = list(ast.iter_child_nodes(function))
        while pending:
            node = pending.pop()
            yield node
            if not isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.Lambda)):
                pending.extend(ast.iter_child_nodes(node))

    def _kind(self, node: ast.AST, names: dict[str, str | None]) -> str | None:
        if _is_helper_call(node):
            return ARGV
        if isinstance(node, ast.Call) and isinstance(node.func, ast.Name) and node.func.id in self.builders:
            return ARGV
        if isinstance(node, ast.Name):
            return names.get(node.id)
        if isinstance(node, ast.List) and all(self._kind(element, names) == ARGV for element in node.elts):
            return ARGVS
        return None

    def _bindings(self, function: ast.FunctionDef, names: dict[str, str | None]) -> dict[str, list[str | None]]:
        """Each name bound in `function`, with the kind of every value bound to it."""
        bound: dict[str, list[str | None]] = {argument.arg: [None] for argument in function.args.args}
        if function.name in SINK_FUNCTIONS and function.args.args:
            # Every call of a sink function is itself checked, so its first parameter is an argv.
            bound[function.args.args[0].arg] = [ARGV]
        for node in self._own_nodes(function):
            if isinstance(node, ast.Assign):
                for target in node.targets:
                    self._bind(target, node.value, names, bound)
            elif isinstance(node, (ast.AnnAssign, ast.NamedExpr)) and isinstance(node.target, ast.Name):
                bound.setdefault(node.target.id, []).append(self._kind(node.value, names) if node.value else None)
            elif isinstance(node, ast.AugAssign) and isinstance(node.target, ast.Name):
                bound.setdefault(node.target.id, []).append(None)
            elif isinstance(node, (ast.For, ast.comprehension)) and isinstance(node.target, ast.Name):
                kind = ARGV if self._kind(node.iter, names) == ARGVS else None
                bound.setdefault(node.target.id, []).append(kind)
            elif isinstance(node, (ast.For, ast.comprehension)):
                for name in ast.walk(node.target):
                    if isinstance(name, ast.Name):
                        bound.setdefault(name.id, []).append(None)
        return bound

    def _bind(self, target: ast.AST, value: ast.AST, names: dict[str, str | None],
              bound: dict[str, list[str | None]]) -> None:
        if isinstance(target, ast.Name):
            bound.setdefault(target.id, []).append(self._kind(value, names))
            return
        if isinstance(target, ast.Tuple):
            kinds: tuple[str | None, ...] = ()
            if isinstance(value, ast.Call) and isinstance(value.func, ast.Name):
                kinds = self.returns.get(value.func.id, ())
            elif isinstance(value, ast.Tuple):
                kinds = tuple(self._kind(element, names) for element in value.elts)
            for index, element in enumerate(target.elts):
                if isinstance(element, ast.Name):
                    kind = kinds[index] if index < len(kinds) and len(kinds) == len(target.elts) else None
                    bound.setdefault(element.id, []).append(kind)
            return
        for name in ast.walk(target):
            if isinstance(name, ast.Name):
                bound.setdefault(name.id, []).append(None)

    def _names(self, function: ast.FunctionDef) -> dict[str, str | None]:
        """The kind of each name in `function`, iterated until no binding changes it."""
        names: dict[str, str | None] = {}
        for _ in range(8):
            kinds = {name: (values[0] if len(set(values)) == 1 else None)
                     for name, values in self._bindings(function, names).items()}
            if kinds == names:
                break
            names = kinds
        return names

    def _signature(self, function: ast.FunctionDef, names: dict[str, str | None]) -> tuple[str | None, ...]:
        results = [node.value for node in self._own_nodes(function) if isinstance(node, ast.Return)]
        if not results or not all(isinstance(result, ast.Tuple) for result in results):
            return ()
        widths = {len(result.elts) for result in results}
        if len(widths) != 1:
            return ()
        columns = zip(*[[self._kind(element, names) for element in result.elts] for result in results])
        return tuple(column[0] if len(set(column)) == 1 else None for column in columns)

    def _argv_argument(self, call: ast.Call) -> ast.AST | None:
        if call.args:
            return call.args[0]
        return next((keyword.value for keyword in call.keywords if keyword.arg in ("args", "command")), None)

    def _check(self, function: ast.FunctionDef, names: dict[str, str | None]) -> None:
        for node in self._own_nodes(function):
            if not isinstance(node, ast.Call):
                continue
            callee = _called(node)
            owner = node.func.value if isinstance(node.func, ast.Attribute) else None
            if callee in MUTATORS and owner is not None:
                base = owner.value if isinstance(owner, ast.Subscript) else owner
                kind = self._kind(base, names)
                growing = kind == ARGVS and callee == "append" and isinstance(owner, ast.Name)
                if kind in (ARGV, ARGVS) and not (growing and all(self._kind(arg, names) == ARGV for arg in node.args)):
                    self.violations.append(f"{node.lineno}: an argv is changed after the helper built it")
            module = owner.id if isinstance(owner, ast.Name) else None
            if module == "os" and callee and callee.startswith(("exec", "spawn", "system", "posix_spawn")):
                self.violations.append(f"{node.lineno}: os.{callee} runs a command the helper did not build")
                continue
            if callee in SINK_FUNCTIONS or (module == "subprocess" and callee in SUBPROCESS_CALLS):
                self.sinks += 1
                if any(keyword.arg == "executable" for keyword in node.keywords):
                    self.violations.append(f"{node.lineno}: {callee} is given an executable")
                argument = self._argv_argument(node)
                if argument is None or self._kind(argument, names) != ARGV:
                    self.violations.append(f"{node.lineno}: {callee} runs an argv that is not one helper call")
        for node in self._own_nodes(function):
            for target in getattr(node, "targets", []):
                if isinstance(target, ast.Subscript) and self._kind(target.value, names) in (ARGV, ARGVS):
                    self.violations.append(f"{node.lineno}: an argv is changed after the helper built it")

    def run(self) -> "ArgvFlow":
        for _ in range(2):
            for function in self.functions:
                self.returns[function.name] = self._signature(function, self._names(function))
        for function in self.functions:
            self._check(function, self._names(function))
        return self


def argv_flow(source: str) -> ArgvFlow:
    return ArgvFlow(source).run()


class CaptureScriptPinTests(unittest.TestCase):
    """The capture script builds every argv it runs with one helper call (I3). The script is read
    with `ast` and never run or imported."""

    def source(self) -> str:
        return CAPTURE_SCRIPT.read_text(encoding="utf-8")

    def test_every_argv_the_capture_script_runs_is_one_helper_call(self):
        flow = argv_flow(self.source())
        self.assertEqual(flow.violations, [])
        # Three run_bounded calls, the subprocess.run inside it and the recorded client's Popen.
        self.assertGreaterEqual(flow.sinks, 5)

    def test_an_argv_built_or_changed_outside_the_helper_is_caught(self):
        """Each change, applied to a copy of the script's text, is a violation."""
        changes = {
            "the arguments outside the helper": (
                "return multiplexer.multiplexer_argv(kind, server, *args, no_config=True)",
                "return multiplexer.multiplexer_argv(kind, server, no_config=True) + list(args)"),
            "an argv extended after the call": (
                "setup, argv, columns = multiplexer_commands(kind, socket_name, case)\n",
                "setup, argv, columns = multiplexer_commands(kind, socket_name, case)\n"
                "    argv.extend(['-f', 'other.conf'])\n"),
            "an argv built by hand": (
                'run_bounded(multiplexer.multiplexer_argv(kind, ("-L", socket_name), "kill-server", no_config=True))',
                'run_bounded([multiplexer.program(kind), "kill-server"])'),
            "a setup entry built from a helper argv": (
                'argv("set", "-g", "status", "off"),',
                '[*argv("set"), "-g", "status", "off"],'),
            "a setup entry appended concatenated": ("setup.append(argv(", "setup.append(['x'] + argv("),
            "a client changed in place": ("return [], client, columns", "client[0] = 'other'\n        return [], client, columns"),
            "an executable": ("argv, stdin=terminal", "argv, executable='/bin/sh', stdin=terminal"),
            "an argv held across a branch": (
                "        return [], client, columns",
                "        if split:\n            client = ['other']\n        return [], client, columns"),
        }
        source = self.source()
        for label, (old, new) in changes.items():
            with self.subTest(label):
                self.assertIn(old, source, "the capture script changed; update this pin")
                self.assertNotEqual(argv_flow(source.replace(old, new, 1)).violations, [], label)


class ExitTests(unittest.TestCase):
    def scratch(self) -> Path:
        """A temporary folder removed after the test; `enterContext` needs Python 3.11."""
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        return Path(folder.name)

    def repository(self, files: dict[str, str]) -> Path:
        """A private git repository holding `files`, added but never run."""
        root = self.scratch()
        subprocess.run(["git", "init", "-q", str(root)], check=True, timeout=60)
        for name, text in files.items():
            (root / name).parent.mkdir(parents=True, exist_ok=True)
            (root / name).write_text(text, encoding="utf-8")
        subprocess.run(["git", "-C", str(root), "add", "-A"], check=True, timeout=60)
        return root

    def test_a_clean_tree_passes_and_a_finding_fails_with_its_line(self):
        """Exit 0 without a name, 1 with one printed as `path:line reason`."""
        clean = self.repository({"scripts/ok.sh": "echo hi\n", "wiki/Home.md": f"{TMUX_NAME}\n"})
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(scoped_multiplexer.main(["--root", str(clean)]), 0)
        dirty = self.repository({"scripts/bad.sh": f"echo hi\n# uses {TMUX_NAME}\n"})
        listing = io.StringIO()
        with contextlib.redirect_stdout(listing), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(scoped_multiplexer.main(["--root", str(dirty)]), 1)
        self.assertTrue(listing.getvalue().startswith("scripts/bad.sh:2 "), listing.getvalue())

    def test_an_unreadable_file_or_no_repository_is_an_error(self):
        """Exit 2 when a file is not UTF-8 or there is no repository."""
        broken = self.repository({"scripts/bad.py": "x = 1\n"})
        (broken / "scripts/bad.py").write_bytes(b"\xff\xfe")
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(scoped_multiplexer.main(["--root", str(broken)]), 2)
            self.assertEqual(scoped_multiplexer.main(["--root", str(self.scratch())]), 2)

    def test_this_repository_has_no_finding(self):
        """Every name in this repository's code is in a helper module or allowlisted."""
        root = Path(__file__).resolve().parent.parent
        listing = io.StringIO()
        with contextlib.redirect_stdout(listing), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(scoped_multiplexer.main(["--root", str(root)]), 0, listing.getvalue())


if __name__ == "__main__":
    unittest.main(verbosity=2)
