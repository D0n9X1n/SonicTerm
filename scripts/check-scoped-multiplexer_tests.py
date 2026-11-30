#!/usr/bin/env python3
"""Contract tests for check-scoped-multiplexer.py: what it flags, what it accepts, and its exits.

The server kill is written `@KILL` in the data and put back before a scan, so no line here holds
one bare; the data lines with a multiplexer word sit in allow blocks, and none is run."""

from __future__ import annotations

import contextlib
import importlib.util
import io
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


def kills(source: str) -> str:
    """`source` with each `@KILL` made the server kill again."""
    return source.replace("@KILL", scoped_multiplexer.KILL)


def flagged(path: str, source: str) -> list[int]:
    """The line numbers the checker flags in `source` read as `path`, allowed lines left out."""
    return [result.line for result in scoped_multiplexer.scan_file(path, kills(source)) if not result.allowed]


def allowed(path: str, source: str) -> list[tuple[int, str]]:
    """The lines the checker allows in `source` read as `path`, with each reason."""
    return [(result.line, result.reason) for result in scoped_multiplexer.scan_file(path, kills(source))
            if result.allowed]


class WordTests(unittest.TestCase):
    def test_every_multiplexer_word_is_flagged_wherever_it_is(self):
        # scoped-mux-begin: unscoped call forms this test feeds scan_file as strings; none is run
        # Fail closed: no shell is read, so every form is a word without a scope right after it.
        for line in ("tmux new-session -d", "TMUX ls", "Rmux ls", "/opt/homebrew/bin/tmux attach",
                     r"C:\tools\rmux.exe ls", "xargs -L 1 tmux list-sessions", "( tmux ls )",
                     'env "FOO=1" tmux ls', "out=$(rmux list-sessions)", "echo `tmux ls`",
                     "# needs tmux installed", 'echo "tmux"', "TMUX_TMPDIR=/tmp/x tmux ls"):
            self.assertEqual(flagged("scripts/probe.sh", line), [1], line)
        self.assertEqual(flagged("scripts/probe.py", 'subprocess.run(["tmux", "ls"])'), [1])
        self.assertEqual(flagged("crates/app/tests/probe.rs", 'Command::new("rmux").arg("ls");'), [1])
        # scoped-mux-end

    def test_a_scope_counts_only_right_after_the_word(self):
        # scoped-mux-begin: scoped and misplaced-flag call forms fed to scan_file as strings; none is run
        # `-L`, `-S` or `-V` with nothing between: a flag after the command, after another option,
        # or owned by another program (`xargs -L`) does not scope the call.
        for line in ("tmux new -L x", "tmux -f /dev/null -L x ls", "xargs -L 1 tmux ls",
                     "tmux -Lx ls; tmux ls", "tmux -L", "tmux -X -L x"):
            self.assertEqual(flagged("scripts/probe.sh", line), [1], line)
        for line in ('tmux -L "$SOCKET" new-session -d', 'rmux -S "$W/socket" @KILL', "tmux -V",
                     "tmux -Lname ls", "rmux.exe -L x ls", "/usr/bin/tmux -L x @KILL",
                     "tmux -L x ls && tmux -L x @KILL"):
            self.assertEqual(flagged("scripts/probe.sh", line), [], line)
        self.assertEqual(flagged("scripts/probe.py", 'run(["tmux", "-L", name, "ls"])'), [])
        # Code between the word and its flag is not read: such a call needs an allow comment.
        self.assertEqual(flagged("crates/app/tests/probe.rs", 'Command::new("tmux").args(["-L", n]);'), [1])
        self.assertEqual(flagged("crates/app/tests/probe.rs", 'Command::new("tmux").arg("-L").arg(n);'), [1])
        # scoped-mux-end

    def test_a_name_inside_a_longer_word_is_no_multiplexer(self):
        for line in ("tmuxinator start", "my_tmux_helper", "rmux2 ls", "mytmux ls", "x_rmux ls"):
            self.assertEqual(flagged("scripts/probe.sh", line), [], line)

    def test_kill_server_needs_a_scoped_multiplexer_before_it(self):
        for line in ("something @KILL", "tmux -L x ls; @KILL", 'run(base + ["@KILL"])',
                     "tmux -L x ls | xargs @KILL"):
            self.assertEqual(flagged("scripts/probe.sh", line), [1], line)
        self.assertEqual(flagged("scripts/probe.sh", "tmux -S s @KILL"), [])

    def test_a_word_continued_across_lines_is_one_word(self):
        # A backslash (or, in PowerShell, a backtick) continuation is joined as the shell joins it.
        self.assertEqual(flagged("scripts/probe.sh", "tm\\\nux ls"), [1])
        self.assertEqual(flagged("scripts/probe.ps1", "rm`\nux ls"), [1])
        self.assertEqual(flagged("scripts/probe.sh", "tmux -L x \\\n  @KILL"), [])

    def test_every_scanned_kind_of_file_is_read(self):
        # scoped-mux-begin: one unscoped call fed to scan_file under each suffix; never run
        for path in ("scripts/a.sh", "scripts/a.bash", "scripts/a.ps1", ".github/workflows/ci.yml",
                     ".github/a.yaml", "scripts/a.py", "crates/app/src/a.rs"):
            self.assertEqual(flagged(path, "tmux ls"), [1], path)
            self.assertTrue(scoped_multiplexer.in_scope(path), path)
        # scoped-mux-end

    def test_a_scope_is_a_whole_argument(self):
        # scoped-mux-begin: partial and whole scope arguments fed to scan_file as strings; none is run
        # `-V` must end its argument and the call; `-L` and `-S` need a whole value after them, not
        # a comment, a splat or nothing. A list's `-V` or `-L` must be followed by a comma or the
        # list's end, so a conditional cannot pick an unscoped call.
        for line in ("tmux -V.extra", "tmux -Vx ls", "tmux -L # note", "tmux -L // note",
                     "tmux -S", 'echo "$(tmux -V)"x; tmux -L'):
            self.assertEqual(flagged("scripts/probe.sh", line), [1], line)
        for line in ('run(["tmux", "-V" if probe else "ls"])', 'run(["tmux", "-L" if x else "ls", n])',
                     'run(["tmux", "-L", *rest])', 'run(["tmux", "-V"] if probe else ["tmux", "ls"])'):
            self.assertEqual(flagged("scripts/probe.py", line), [1], line)
        for line in ("tmux -V", "tmux -V | head -1", "v=$(tmux -V)", "tmux -L x ls # a note"):
            self.assertEqual(flagged("scripts/probe.sh", line), [], line)
        for line in ('run(["tmux", "-V"])', 'run(["tmux", "-L", name, "ls"])', "run(['tmux', '-S', path])"):
            self.assertEqual(flagged("scripts/probe.py", line), [], line)
        # scoped-mux-end

    def test_each_physical_line_is_read_on_its_own_too(self):
        # Joining continuations can hide a word in a longer one; the physical line still shows it.
        self.assertEqual(flagged("scripts/probe.py", "x = foo\\\ntmux ls"), [2])

    def test_the_checker_files_are_scanned_like_any_other(self):
        # scoped-mux-begin: an unscoped call fed to scan_file under the checker's own paths; never run
        for path in ("scripts/check-scoped-multiplexer.py", "scripts/check-scoped-multiplexer_tests.py"):
            self.assertEqual(flagged(path, "tmux @KILL"), [1], path)
        # scoped-mux-end


class AllowTests(unittest.TestCase):
    def test_an_allow_comment_lets_a_line_pass_and_is_listed(self):
        # scoped-mux-begin: allowed mentions fed to scan_file as strings; none is run
        self.assertEqual(flagged("scripts/probe.sh", "# needs tmux installed  # scoped-mux: prose"), [])
        self.assertEqual(allowed("scripts/probe.sh", "echo tmux  # scoped-mux: a mention"),
                         [(1, "a mention")])
        self.assertEqual(allowed("crates/a/src/a.rs", "// scoped-mux: test data\nlet n = \"tmux\";"),
                         [(2, "test data")])
        # scoped-mux-end

    def test_an_allow_comment_above_must_be_alone_on_its_line(self):
        # scoped-mux-begin: a misplaced allow fed to scan_file as a string; never run
        # A code line above with a trailing allow comment allows only itself.
        source = "echo tmux  # scoped-mux: this line\ntmux @KILL"
        self.assertEqual(flagged("scripts/probe.sh", source), [2])
        # scoped-mux-end

    def test_an_allow_marker_inside_a_string_is_no_allow(self):
        # scoped-mux-begin: allow markers hidden in strings, fed to scan_file; none is run
        # The marker is read only outside string literals, so a string cannot hide the line's end.
        for line in ('echo "# scoped-mux: x"; tmux @KILL', "echo '// scoped-mux: x' && rmux ls"):
            self.assertEqual(flagged("scripts/probe.sh", line), [1], line)
        self.assertEqual(flagged("scripts/probe.py", 'print("tmux")  # scoped-mux: a mention'), [])
        # scoped-mux-end

    def test_an_allow_covers_only_its_own_physical_line(self):
        # scoped-mux-begin: continued allows fed to scan_file as strings; none is run
        # A comment's trailing backslash, or a continuation, does not carry the allow to the next
        # line, and an allow on a continued line does not reach back to the word's line.
        self.assertEqual(flagged("scripts/probe.sh", "# scoped-mux: a note \\\ntmux @KILL"), [1, 2])
        self.assertEqual(flagged("scripts/probe.sh", "echo tmux \\\n  ok  # scoped-mux: x"), [1, 2])
        self.assertEqual(flagged("scripts/probe.sh", "echo \\\n  tmux  # scoped-mux: a mention"), [])
        # A comment does not continue, even after code: the server kill below stands alone.
        self.assertEqual(flagged("scripts/probe.sh", "tmux -L x ls  # scoped-mux: why \\\n@KILL"), [1, 2])
        # scoped-mux-end

    def test_an_allow_on_a_line_with_no_multiplexer_word_is_a_finding(self):
        # A server kill with no multiplexer word on its line names its program another way, which
        # no allow may cover.
        self.assertEqual(flagged("scripts/probe.py", 'run(base + ["@KILL"])  # scoped-mux: x'), [1])
        self.assertEqual(flagged("scripts/probe.py", '# scoped-mux: x\nrun(base + ["@KILL"])'), [2])
        self.assertEqual(flagged("scripts/probe.sh", "# scoped-mux-begin: x\n@KILL\n# scoped-mux-end"),
                         [2])

    def test_a_block_allows_the_lines_inside_it(self):
        source = "# scoped-mux-begin: recorded text\ntmux one\nrmux two\n# scoped-mux-end\ntmux three"
        self.assertEqual(allowed("scripts/probe.sh", source), [(2, "recorded text"), (3, "recorded text")])
        self.assertEqual(flagged("scripts/probe.sh", source), [5], "after the block it is flagged")

    def test_an_unused_or_unclosed_allow_is_a_finding(self):
        self.assertEqual(flagged("scripts/probe.sh", "echo hi  # scoped-mux: nothing here"), [1])
        self.assertEqual(flagged("scripts/probe.sh", "# scoped-mux-begin: x\necho hi\n# scoped-mux-end"), [1])
        self.assertEqual(flagged("scripts/probe.sh", "# scoped-mux-begin: x\ntmux ls"), [1])
        self.assertEqual(flagged("scripts/probe.sh", "# scoped-mux-end"), [1])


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
        # scoped-mux-begin: files written into a private temporary repository and scanned; never run
        clean = self.repository({"scripts/ok.sh": 'tmux -L "$N" ls\n'})
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(scoped_multiplexer.main(["--root", str(clean)]), 0)
        dirty = self.repository({"scripts/bad.sh": kills("tmux @KILL\n")})
        self.assertEqual(scoped_multiplexer.main(["--root", str(dirty)]), 1)
        # scoped-mux-end

    def test_a_flagged_line_needs_its_allow_comment(self):
        # scoped-mux-begin: an install hint written into a private temporary repository and scanned; never run
        # The same mention fails the scan without its allow comment and passes, listed, with it.
        bare = self.repository({"scripts/note.sh": "echo 'install tmux first'\n"})
        self.assertEqual(scoped_multiplexer.main(["--root", str(bare)]), 1)
        allowed_tree = self.repository(
            {"scripts/note.sh": "echo 'install tmux first'  # scoped-mux: an install hint\n"})
        listing = io.StringIO()
        with contextlib.redirect_stdout(listing):
            self.assertEqual(scoped_multiplexer.main(["--root", str(allowed_tree)]), 0)
        self.assertIn("scripts/note.sh:1 allowed: an install hint", listing.getvalue())
        # scoped-mux-end

    def test_an_unreadable_file_or_no_repository_is_an_error(self):
        # scoped-mux-begin: a file written into a private temporary repository and scanned; never run
        broken = self.repository({"scripts/bad.py": "tmux"})
        (broken / "scripts/bad.py").write_bytes(b"\xff\xfe")
        self.assertEqual(scoped_multiplexer.main(["--root", str(broken)]), 2)
        outside = self.scratch()
        self.assertEqual(scoped_multiplexer.main(["--root", str(outside)]), 2)
        # scoped-mux-end

    def test_vendored_and_unrelated_paths_are_not_scanned(self):
        self.assertFalse(scoped_multiplexer.in_scope("crates/sonicterm-freetype/freetype2/src/tools/x.py"))
        self.assertFalse(scoped_multiplexer.in_scope("wiki/Home.md"))
        for path in ("scripts/a.sh", ".github/workflows/ci.yml", "crates/sonicterm-app/tests/a.rs",
                     "crates/sonicterm-io/src/pty.rs", "crates/sonicterm-app/examples/a/b.rs"):
            self.assertTrue(scoped_multiplexer.in_scope(path), path)

    def test_this_repository_has_no_unscoped_call(self):
        root = Path(__file__).resolve().parent.parent
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(scoped_multiplexer.main(["--root", str(root)]), 0)


if __name__ == "__main__":
    unittest.main(verbosity=2)
