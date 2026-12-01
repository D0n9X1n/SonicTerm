#!/usr/bin/env python3
"""Contract tests for check-scoped-multiplexer.py: the deny-by-default rule, its allowlist, its
exempt helper modules and its exits.

Every fixture is a string handed to `scan_file`, or a file written into a private temporary
repository and scanned; none is run. Program names come from the helper's constants, so this
file writes none."""

from __future__ import annotations

import contextlib
import importlib.util
import io
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import multiplexer

TMUX_NAME, RMUX_NAME = multiplexer.TMUX, multiplexer.RMUX

_CHECKER = Path(__file__).with_name("check-scoped-multiplexer.py")
_SPEC = importlib.util.spec_from_file_location("scoped_multiplexer", _CHECKER)
scoped_multiplexer = importlib.util.module_from_spec(_SPEC)
# Registered before it runs, as an import would be: `dataclasses` resolves the module's annotations through it.
sys.modules[_SPEC.name] = scoped_multiplexer
_SPEC.loader.exec_module(scoped_multiplexer)
Allowed = scoped_multiplexer.Allowed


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
        source = (f"use sonicterm_types::multiplexer::{TMUX_NAME.upper()} as MUX;\n"
                  "fn f() { std::process::Command::new(MUX); }\n")
        self.assertEqual(flagged("crates/a/src/x.rs", source), [1])
        python = f"from multiplexer import {TMUX_NAME.upper()} as MUX\nsubprocess.run([MUX, 'ls'])\n"
        self.assertEqual(flagged("scripts/x.py", python), [1])
        self.assertEqual(flagged("crates/a/src/x.rs", f"use sonicterm_types::multiplexer::{TMUX_NAME.upper()};\n"), [])
        literal = f'const MUX: &str = "{TMUX_NAME}";\nfn f() {{ std::process::Command::new(MUX); }}\n'
        self.assertEqual(flagged("crates/a/src/x.rs", literal), [1])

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

    def test_the_constant_is_not_a_name_but_its_quoted_text_is(self):
        """In Python and Rust the bare capitalised constant is an identifier, not the word; quoted
        it is a literal, and in shell it is the word."""
        constant = TMUX_NAME.upper()
        self.assertEqual(flagged("scripts/x.py", f"argv(multiplexer.{constant}, server)\n"), [])
        self.assertEqual(flagged("crates/a/src/x.rs", f"[{constant}, {RMUX_NAME.upper()}]\n"), [])
        self.assertEqual(flagged("scripts/x.py", f'environ["{constant}"]\n'), [1])
        self.assertEqual(flagged("scripts/x.sh", f'echo "${constant}"\n'), [1])

    def test_a_workflow_reads_only_its_run_values(self):
        """Step names and other keys are data; a one-line or block `run:` value is read."""
        source = (f"name: {TMUX_NAME} checks\njobs:\n  a:\n    steps:\n      - name: install {RMUX_NAME}\n"
                  f"        run: {TMUX_NAME} -V\n      - run: |\n          echo ok\n          {RMUX_NAME} ls\n"
                  f"        env:\n          X: {TMUX_NAME}\n")
        self.assertEqual(flagged(".github/workflows/ci.yml", source), [6, 9])
        self.assertFalse(scoped_multiplexer.in_scope(".github/dependabot.yml"))


class AllowlistTests(unittest.TestCase):
    def test_allowlisted_prose_is_not_flagged(self):
        """An entry allows the lines of its path holding its substring, and nothing else."""
        source = f"/// as {TMUX_NAME} draws a split\n/// {TMUX_NAME} again\n"
        entry = Allowed("crates/a/src/x.rs", f"as {TMUX_NAME} draws", "prose")
        self.assertEqual(flagged("crates/a/src/x.rs", source, (entry,)), [2])
        self.assertEqual(flagged("crates/b/src/x.rs", source, (entry,)), [1, 2])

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

    def test_every_entry_names_a_path_a_substring_and_a_reason(self):
        for entry in scoped_multiplexer.ALLOWLIST:
            self.assertTrue(entry.path and entry.text and entry.reason, entry)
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
