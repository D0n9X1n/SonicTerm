#!/usr/bin/env python3
"""Contract tests for check-scoped-multiplexer.py: what it flags, what it accepts, and its exits."""

from __future__ import annotations

import importlib.util
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

_SPEC = importlib.util.spec_from_file_location("scoped_multiplexer", Path(__file__).with_name(
    "check-scoped-multiplexer.py"))
scoped_multiplexer = importlib.util.module_from_spec(_SPEC)
# Registered before it runs, as an import would be: `dataclasses` resolves the module's annotations through it.
sys.modules[_SPEC.name] = scoped_multiplexer
_SPEC.loader.exec_module(scoped_multiplexer)


def flagged(path: str, source: str) -> list[int]:
    """The line numbers the checker flags in `source` read as `path`."""
    return [finding.line for finding in scoped_multiplexer.scan_file(path, source)]


class ShellTests(unittest.TestCase):
    def test_an_unscoped_call_or_kill_server_is_flagged(self):
        source = "\n".join([
            "tmux new-session -d",
            'env -i HOME="$W/home" RMUX_TMPDIR="$W/b" tmux kill-server',
            "TMUX_TMPDIR=/tmp/x tmux ls",
            "out=$(rmux list-sessions)",
            "/opt/homebrew/bin/tmux attach",
            "something kill-server",
        ])
        # Line 3: an environment variable alone does not scope a call.
        self.assertEqual(flagged("scripts/probe.sh", source), [1, 2, 3, 4, 5, 6])

    def test_a_scoped_call_comment_or_mention_is_accepted(self):
        source = "\n".join([
            'tmux -L "$SOCKET" new-session -d',
            'rmux -S "$W/socket" kill-server',
            "# tmux kill-server would end the user's sessions",
            'echo "needs tmux installed"',
            "command -v tmux >/dev/null",
        ])
        self.assertEqual(flagged("scripts/probe.sh", source), [], "a `command -v` lookup is no call")

    def test_each_chained_command_needs_its_own_scope(self):
        # A scoped command earlier on the line does not scope a later one; every separator counts.
        for line in ('tmux -L "$N" ls && tmux kill-server', 'tmux -L x ls; tmux new -d',
                     'tmux -S "$W/s" ls || rmux kill-server', 'echo | tmux attach',
                     'out=$(tmux -L x ls) && tmux ls'):
            self.assertEqual(flagged("scripts/probe.sh", line), [1], line)
        self.assertEqual(flagged("scripts/probe.sh", 'tmux -L x ls && tmux -L x kill-server'), [])

    def test_command_substitution_is_its_own_command(self):
        # A scoped outer command does not scope an unscoped one inside $(...) or backticks.
        self.assertEqual(flagged("scripts/probe.sh", 'echo -L "$(tmux kill-server)"'), [1])
        self.assertEqual(flagged("scripts/probe.sh", 'echo -S `rmux kill-server`'), [1])

    def test_a_continued_line_is_one_command(self):
        # A command continued with a trailing backslash is checked whole, so `-L` on the next line
        # scopes it and a `kill-server` there without one is caught.
        self.assertEqual(flagged("scripts/probe.sh", "tmux \\\n  kill-server"), [1])
        self.assertEqual(flagged("scripts/probe.sh", "tmux -L x \\\n  kill-server"), [])

    def test_a_here_doc_body_is_read_command_by_command(self):
        # Commands fed to a shell or a remote host through a here-doc run too, each on its own.
        source = "bash <<EOF\ntmux -L x ls; tmux kill-server\nEOF"
        self.assertEqual(flagged("scripts/probe.sh", source), [2])
        source = "ssh host <<'EOF'\n  rmux -S s ls && rmux kill-server\nEOF"
        self.assertEqual(flagged("scripts/probe.sh", source), [2])

    def test_wrappers_do_not_hide_a_call(self):
        # env with assignments, xargs, nohup, timeout and sudo run their command unchanged.
        for line in ("env FOO=1 tmux kill-server", "env -i HOME=/x RMUX_TMPDIR=/y tmux kill-server",
                     "echo s | xargs tmux kill-session -t", "nohup tmux new -d", "timeout 5 rmux ls",
                     "sudo -E tmux ls"):
            self.assertEqual(flagged("scripts/probe.sh", line), [1], line)
        self.assertEqual(flagged("scripts/probe.sh", "env FOO=1 tmux -L x ls"), [])

    def test_an_absolute_path_is_a_call(self):
        # A path names the same program; a scoped call by one path does not scope the next.
        for line in ("/usr/bin/tmux kill-server", '"$HOME/bin/tmux" ls',
                     "/usr/bin/tmux -L x ls && /usr/bin/tmux kill-server"):
            self.assertEqual(flagged("scripts/probe.sh", line), [1], line)
        self.assertEqual(flagged("scripts/probe.sh", "/usr/bin/tmux -L x kill-server"), [])

    def test_powershell_tooling_is_read(self):
        # PowerShell scripts call multiplexers too; `&` and `;` separate commands there.
        self.assertEqual(flagged("scripts/probe.ps1", "& tmux kill-server"), [1])
        self.assertEqual(flagged("scripts/probe.ps1", "rmux -L $name ls; rmux new -d"), [1])
        self.assertEqual(flagged("scripts/probe.ps1", "# tmux kill-server, never unscoped"), [])
        self.assertEqual(flagged("scripts/probe.ps1", "rmux -L $name kill-server"), [])
        self.assertTrue(scoped_multiplexer.in_scope("scripts/probe.ps1"))

    def test_a_workflow_run_line_is_read(self):
        self.assertEqual(flagged(".github/workflows/ci.yml", "        run: tmux kill-server"), [1])


class PythonTests(unittest.TestCase):
    def test_an_unscoped_argument_list_is_flagged(self):
        source = "\n".join([
            "import subprocess",
            'subprocess.run(["tmux", "new-session", "-d"])',
            'subprocess.run(["rmux", "kill-server"])',
            'base = ["tmux"]',
            'subprocess.run(base + ["kill-server"])',
        ])
        self.assertEqual(flagged("scripts/probe.py", source), [2, 3, 4, 5])

    def test_a_scoped_list_through_a_name_is_accepted(self):
        source = "\n".join([
            "def record(binary, socket_name):",
            '    base = [binary, "-L", socket_name]',
            '    run(base + ["kill-server"])',
            '    run(["tmux", "-S", path, "ls"])',
            'MULTIPLEXERS = ("tmux", "rmux")',
        ])
        self.assertEqual(flagged("scripts/probe.py", source), [])

    def test_a_name_bound_in_another_function_does_not_scope_this_one(self):
        source = "\n".join([
            "def one():",
            '    base = ["tmux", "-L", "x"]',
            "def two(base):",
            '    run(base + ["kill-server"])',
        ])
        self.assertEqual(flagged("scripts/probe.py", source), [4])


class RustTests(unittest.TestCase):
    def test_an_unscoped_command_is_flagged(self):
        source = "\n".join([
            "fn probe() {",
            '    let status = Command::new("tmux").args(["kill-server"]).status();',
            '    Command::new("rmux")',
            '        .arg("ls")',
            "        .status();",
            "}",
        ])
        self.assertEqual(flagged("crates/app/tests/probe.rs", source), [2, 2, 3])

    def test_a_scoped_command_or_comment_is_accepted(self):
        source = "\n".join([
            "fn probe(name: &str) {",
            '    // Command::new("tmux") without -L would reach the user\'s server.',
            '    let status = Command::new("tmux").args(["-L", name, "kill-server"]).status();',
            '    let multiplexer = ["rmux", "tmux", "screen"];',
            "}",
        ])
        self.assertEqual(flagged("crates/app/tests/probe.rs", source), [])


class ExitTests(unittest.TestCase):
    def scratch(self) -> Path:
        """A temporary folder removed after the test; `enterContext` needs Python 3.11."""
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        return Path(folder.name)

    def repository(self, files: dict[str, str]) -> Path:
        root = self.scratch()
        subprocess.run(["git", "init", "-q", str(root)], check=True, timeout=60)
        for name, text in files.items():
            (root / name).parent.mkdir(parents=True, exist_ok=True)
            (root / name).write_text(text, encoding="utf-8")
        subprocess.run(["git", "-C", str(root), "add", "-A"], check=True, timeout=60)
        return root

    def test_a_clean_tree_passes_and_a_finding_fails(self):
        clean = self.repository({"scripts/ok.sh": 'tmux -L "$N" ls\n'})
        self.assertEqual(scoped_multiplexer.main(["--root", str(clean)]), 0)
        dirty = self.repository({"scripts/bad.sh": "tmux kill-server\n"})
        self.assertEqual(scoped_multiplexer.main(["--root", str(dirty)]), 1)

    def test_an_unreadable_file_or_no_repository_is_an_error(self):
        broken = self.repository({"scripts/bad.py": "def (:\n"})
        self.assertEqual(scoped_multiplexer.main(["--root", str(broken)]), 2)
        outside = self.scratch()
        self.assertEqual(scoped_multiplexer.main(["--root", str(outside)]), 2)

    def test_vendored_and_unrelated_paths_are_not_scanned(self):
        self.assertFalse(scoped_multiplexer.in_scope("crates/sonicterm-freetype/freetype2/src/tools/x.py"))
        self.assertFalse(scoped_multiplexer.in_scope("wiki/Home.md"))
        for path in ("scripts/a.sh", ".github/workflows/ci.yml", "crates/sonicterm-app/tests/a.rs",
                     "crates/sonicterm-io/src/pty.rs", "crates/sonicterm-app/examples/a/b.rs"):
            self.assertTrue(scoped_multiplexer.in_scope(path), path)

    def test_this_repository_has_no_unscoped_call(self):
        root = Path(__file__).resolve().parent.parent
        self.assertEqual(scoped_multiplexer.main(["--root", str(root)]), 0)


if __name__ == "__main__":
    unittest.main(verbosity=2)
