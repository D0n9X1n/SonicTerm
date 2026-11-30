#!/usr/bin/env python3
"""Contract tests for check-scoped-multiplexer.py: what it flags, what is prose, and its exits.

Every fixture is a string handed to `scan_file`, or a file written into a private temporary
repository and scanned; none is run. `SCOPED_MULTIPLEXER_CHECKER` names another copy of the
checker to test, so the round-3 cases can be shown failing against an older one."""

from __future__ import annotations

import contextlib
import importlib.util
import io
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import multiplexer

# An old allow marker, built so no tracked line holds it.
ALLOW = "-".join(("scoped", "mux")) + ":"

_CHECKER = Path(os.environ.get("SCOPED_MULTIPLEXER_CHECKER", Path(__file__).with_name(
    "check-scoped-multiplexer.py")))
_SPEC = importlib.util.spec_from_file_location("scoped_multiplexer", _CHECKER)
scoped_multiplexer = importlib.util.module_from_spec(_SPEC)
# Registered before it runs, as an import would be: `dataclasses` resolves the module's annotations through it.
sys.modules[_SPEC.name] = scoped_multiplexer
_SPEC.loader.exec_module(scoped_multiplexer)


def flagged(path: str, source: str) -> list[int]:
    """The line numbers the checker flags in `source` read as `path`; a line an older checker
    reports as allowed is not flagged."""
    return sorted({result.line for result in scoped_multiplexer.scan_file(path, source)
                   if not getattr(result, "allowed", False)})


class RoundThreeTests(unittest.TestCase):
    def test_finding_1_a_redirection_or_backtick_after_the_flag_does_not_scope_it(self):
        """A raw tmux in command position is flagged whatever follows it, and the helper refuses
        `>log` as a server name."""
        for line in ("tmux -L >log kill-server", "v=`tmux -V`", "tmux -V`printf x`"):
            self.assertEqual(flagged("scripts/probe.sh", line), [1], line)
        with self.assertRaises(ValueError):
            multiplexer.multiplexer_argv(multiplexer.TMUX, ("-L", ">log"), "kill-server")

    def test_finding_2_a_fake_allow_in_a_triple_quoted_string_hides_nothing(self):
        """A string that looks like an allow comment does not cover the raw call after it."""
        source = (f'import subprocess\nNOTE = """\n# {ALLOW} a fake allow"""\n'
                  'subprocess.run(["tmux", "ls"])\n')
        self.assertEqual(flagged("scripts/probe.py", source), [4])

    def test_finding_3_a_comment_is_prose_and_the_command_below_it_is_not(self):
        """An install hint in a comment is not flagged; the raw call on the next line is."""
        self.assertEqual(flagged("scripts/probe.sh", "# install tmux first\ntmux ls\n"), [2])

    def test_finding_4_a_comment_ending_in_a_backslash_does_not_continue(self):
        """A backslash inside a comment joins nothing, so the next line is its own command."""
        self.assertEqual(flagged("scripts/probe.sh", "# stop tmux here \\\ntmux kill-server\n"), [2])
        self.assertEqual(flagged("scripts/probe.sh", "echo hi # note \\\ntmux kill-server\n"), [2])

    def test_finding_5_a_continued_mention_then_a_command_on_the_next_line(self):
        """A mention on a continued line is an argument; the command after `;` below it is flagged."""
        self.assertEqual(flagged("scripts/probe.sh", "echo tmux \\\n; tmux kill-server\n"), [2])


class ShellTests(unittest.TestCase):
    def test_every_command_position_is_read(self):
        """A tmux or rmux word is flagged as the first word, after each separator, keyword,
        assignment or wrapper, and inside a substitution."""
        for line in ("tmux ls", "a; tmux ls", "a && rmux ls", "a || tmux ls", "a | rmux ls", "a & tmux",
                     "(rmux ls)", "x=$(tmux ls)", 'x="$(tmux ls)"', "if true; then tmux ls; fi",
                     "for n in a; do rmux ls; done", "! tmux ls", "{ tmux ls; }", "A=1 B=2 tmux ls",
                     "env -i A=1 tmux ls", "exec rmux", "xargs -0 tmux", "sudo -n tmux", "nohup rmux &",
                     "command tmux", "time rmux ls", ">log tmux ls", "2>&1 rmux ls",
                     "/usr/bin/tmux -V", "TMUX.exe ls"):
            self.assertEqual(flagged("scripts/probe.sh", line), [1], line)
        # A word split by a continuation is joined, and reported on the line where it ends.
        self.assertEqual(flagged("scripts/probe.sh", "tm\\\nux ls"), [2])

    def test_an_argument_or_a_comment_is_prose(self):
        """A word in argument position, a longer word, a quoted mention and a comment are not flagged."""
        for line in ("echo install tmux first", "grep -q tmux file", "brew install tmux rmux",
                     "echo 'tmux ls'", "tmuxinator start", "my_tmux ls", "rmux-helper ls",
                     "# tmux ls", "echo hi  # then tmux ls", "for n in tmux rmux; do echo $n; done"):
            self.assertEqual(flagged("scripts/probe.sh", line), [], line)

    def test_a_heredoc_body_is_read_as_commands(self):
        """A heredoc body is read as commands, a stated limit that only ever flags more."""
        self.assertEqual(flagged("scripts/probe.sh", "cat <<EOF\ntmux ls\nEOF\nrmux ls\n"), [2, 4])

    def test_a_workflow_reads_only_its_run_values(self):
        """In YAML only `run:` values are commands: a name or env value is data."""
        source = ("name: install tmux\nsteps:\n  - run: tmux ls\n  - name: x\n    run: |\n"
                  "      echo tmux\n      rmux ls\n    env:\n      A: tmux\n")
        self.assertEqual(flagged(".github/workflows/ci.yml", source), [3, 7])

    def test_powershell_reads_the_call_operator_and_start_process(self):
        """PowerShell adds `&` and Start-Process, uses a backtick escape and drops block comments."""
        source = ('& tmux ls\n& "C:/x/rmux.exe" -V\nStart-Process -FilePath tmux\n'
                  'Start-Process rmux -ArgumentList x\nWrite-Host "install tmux"\n<# tmux ls #>\n'
                  "# tmux ls\necho `\n; tmux\n")
        self.assertEqual(flagged("scripts/probe.ps1", source), [1, 2, 3, 4, 9])


class PythonTests(unittest.TestCase):
    def test_a_process_call_with_a_multiplexer_program_is_flagged(self):
        """A process call by any alias is flagged when a list's first item or a string command's
        first word names tmux or rmux."""
        source = ("import os, subprocess as sp\nfrom subprocess import Popen as P\n"
                  'sp.check_output("tmux ls", shell=True)\nos.system("rmux kill-server")\n'
                  'P(["/usr/bin/tmux", "-V"])\nos.execvp("rmux", ["rmux"])\n')
        self.assertEqual(flagged("scripts/probe.py", source), [3, 4, 5, 6])

    def test_a_name_only_in_program_position_is_flagged(self):
        """A name is flagged as a process call's program, not as data: a constant alone or a
        later argument is prose, and the constant used as the program is flagged where used."""
        for line in ('name = "tmux"', "name = b'RMUX.exe'", 'import subprocess\nsubprocess.run(["echo", "tmux"])'):
            self.assertEqual(flagged("scripts/probe.py", line), [], line)
        self.assertEqual(flagged("scripts/probe.py", 'import subprocess\nname = "tmux"\nsubprocess.run([name, "ls"])\n'),
                         [3])

    def test_docstrings_comments_and_longer_strings_are_prose(self):
        """A docstring, a comment and a longer string that holds the word are not flagged."""
        source = ('"""Run tmux ls."""\n# tmux ls\nhint = "install tmux first"\n'
                  'def probe():\n    """tmux"""\n')
        self.assertEqual(flagged("scripts/probe.py", source), [])

    def test_the_helper_is_the_one_place_a_name_is_written(self):
        """scripts/multiplexer.py may write the names; any other file is read."""
        self.assertEqual(flagged("scripts/multiplexer.py", 'import os\nTMUX = "tmux"\nos.system(TMUX)\n'), [])
        self.assertEqual(flagged("scripts/other.py", 'import os\nTMUX = "tmux"\nos.system(TMUX)\n'), [3])


class RustTests(unittest.TestCase):
    def test_command_new_and_a_whole_name_literal_are_flagged(self):
        """`Command::new` with a name, and any literal that is only a name, are flagged."""
        source = ('let a = Command::new("tmux");\nlet b = "rmux";\nlet d = r#"tmux"#;\n'
                  'let e = std::process::Command::new(\n    "RMUX.exe",\n);\n')
        self.assertEqual(flagged("crates/app/tests/probe.rs", source), [1, 2, 3, 5])

    def test_comments_and_longer_strings_are_prose(self):
        """Comments, doc comments, a block comment and a longer string are not flagged; a char
        literal or a lifetime does not open a string."""
        source = ("// tmux ls\n/// rmux\n//! tmux\n/* \"tmux\" */\nlet c = \"tmux ls\";\n"
                  "let f = '\"'; let g = \"x\";\nfn h<'a>(x: &'a str) {}\n")
        self.assertEqual(flagged("crates/app/src/probe.rs", source), [])

    def test_the_names_module_is_the_one_place_a_name_is_written(self):
        """sonicterm-types' multiplexer.rs may write the names; any other file is read."""
        self.assertEqual(flagged("crates/sonicterm-types/src/multiplexer.rs", 'const T: &str = "tmux";'), [])
        self.assertEqual(flagged("crates/sonicterm-app/src/x.rs", 'const T: &str = "tmux";'), [1])


class ScopeTests(unittest.TestCase):
    def test_the_checker_files_are_scanned_like_any_other(self):
        """The checker and its tests are read like any other script."""
        for path in ("scripts/check-scoped-multiplexer.py", "scripts/check-scoped-multiplexer_tests.py"):
            self.assertEqual(flagged(path, 'import subprocess\nsubprocess.run(["tmux"])\n'), [2], path)
            self.assertTrue(scoped_multiplexer.in_scope(path), path)

    def test_there_is_no_allow_comment(self):
        """An allow comment, on the line or above it, hides nothing."""
        self.assertEqual(flagged("scripts/probe.sh", f"tmux ls  # {ALLOW} why\n"), [1])
        self.assertEqual(flagged("crates/app/src/a.rs", f'// {ALLOW} why\nlet n = "tmux";\n'), [2])

    def test_vendored_and_unrelated_paths_are_not_scanned(self):
        """Only first-party tooling and tests are read."""
        self.assertFalse(scoped_multiplexer.in_scope("crates/sonicterm-freetype/freetype2/src/tools/x.py"))
        self.assertFalse(scoped_multiplexer.in_scope("wiki/Home.md"))
        for path in ("scripts/a.sh", "scripts/a.bash", "scripts/a.ps1", ".github/workflows/ci.yml",
                     ".github/a.yaml", "crates/sonicterm-app/tests/a.rs", "crates/sonicterm-io/src/pty.rs",
                     "crates/sonicterm-app/examples/a/b.rs", "crates/sonicterm-app/benches/a.rs"):
            self.assertTrue(scoped_multiplexer.in_scope(path), path)
        for path in ("crates/sonicterm-harfbuzz/harfbuzz/src/rust/lib.rs", "crates/sonicterm-winit/src/a.rs",
                     "crates/sonicterm-freetype/libpng/a.py", "crates/sonicterm-freetype/zlib/a.sh"):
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
        """Exit 0 with only prose, 1 with a finding printed as `path:line reason`."""
        clean = self.repository({"scripts/ok.sh": "# needs tmux\necho install tmux\n"})
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(scoped_multiplexer.main(["--root", str(clean)]), 0)
        dirty = self.repository({"scripts/bad.sh": "echo hi\ntmux ls\n"})
        listing = io.StringIO()
        with contextlib.redirect_stdout(listing), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(scoped_multiplexer.main(["--root", str(dirty)]), 1)
        self.assertTrue(listing.getvalue().startswith("scripts/bad.sh:2 "), listing.getvalue())

    def test_an_unreadable_file_or_no_repository_is_an_error(self):
        """Exit 2 when a file is not UTF-8, cannot be parsed, or there is no repository."""
        broken = self.repository({"scripts/bad.py": "x = 1\n"})
        (broken / "scripts/bad.py").write_bytes(b"\xff\xfe")
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(scoped_multiplexer.main(["--root", str(broken)]), 2)
            unparsable = self.repository({"scripts/bad.py": "def (:\n"})
            self.assertEqual(scoped_multiplexer.main(["--root", str(unparsable)]), 2)
            self.assertEqual(scoped_multiplexer.main(["--root", str(self.scratch())]), 2)

    def test_this_repository_has_no_finding(self):
        """Every tmux or rmux in this repository's tooling and tests goes through its helper."""
        root = Path(__file__).resolve().parent.parent
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(scoped_multiplexer.main(["--root", str(root)]), 0)


class RoundFiveTests(unittest.TestCase):
    """The side-branch review's findings 1 and 3 to 7, each a fixture string that is only scanned."""

    scratch = ExitTests.scratch
    repository = ExitTests.repository

    def test_finding_1_a_variable_multiplexer_program_reaches_no_raw_call(self):
        """A program held in a variable from the helper's names, a loop over them, or a parameter
        named for one is flagged in a raw argv, through a wrapper the file defines too."""
        wrapper = ("import subprocess\nimport multiplexer\n"
                   "def run_bounded(command):\n    subprocess.run(command, check=False)\n"
                   "def stop(binary, name):\n"
                   "    run_bounded(multiplexer.multiplexer_argv(binary, ('-L', name), 'kill-server'))\n"
                   "    run_bounded([binary, 'kill-server'])\n"
                   "    run_bounded([binary] + ['kill-server'])\n"
                   "    cmd = [binary, 'ls']\n    run_bounded(cmd)\n")
        self.assertEqual(flagged("scripts/probe.py", wrapper), [7, 8, 10])
        constants = ("import os, subprocess\nimport multiplexer\nfrom multiplexer import RMUX\n"
                     "subprocess.run([multiplexer.TMUX, 'kill-server'])\n"
                     "for program in multiplexer.PROGRAMS:\n    subprocess.Popen((program, 'ls'))\n"
                     "os.execvp(RMUX, [RMUX])\nos.system(multiplexer.TMUX)\n"
                     "subprocess.run(['git', 'status'])\nsubprocess.run(multiplexer.multiplexer_version_argv(RMUX))\n")
        self.assertEqual(flagged("scripts/probe.py", constants), [4, 6, 7, 8])

    def test_finding_1_rust_command_new_of_a_name_constant_is_flagged(self):
        """`Command::new` of the TMUX or RMUX constant, or of `program_name(..)`, is flagged
        outside the command helper."""
        source = ("use sonicterm_types::multiplexer::{TMUX, program_name};\nlet a = Command::new(TMUX);\n"
                  "let b = std::process::Command::new(\n    sonicterm_types::multiplexer::RMUX);\n"
                  "let c = Command::new(program_name(x).unwrap());\nlet d = Command::new(\"git\");\n"
                  "// Command::new(TMUX)\nlet e = \"Command::new(TMUX)\";\n")
        self.assertEqual(flagged("crates/sonicterm-app/src/x.rs", source), [2, 4, 5])
        self.assertEqual(flagged("crates/sonicterm-app/src/app/multiplexer_command.rs",
                                 "let a = Command::new(TMUX);\n"), [])

    def test_finding_3_a_python_shell_string_is_read_whole(self):
        """A shell command string is read as shell, every command position in it."""
        source = ('import os, subprocess\nos.system("true && tmux list-sessions")\n'
                  'os.popen("echo hi; rmux ls")\nsubprocess.run("a | tmux ls", shell=True)\n'
                  'os.system("echo install tmux")\n')
        self.assertEqual(flagged("scripts/probe.py", source), [2, 3, 4])

    def test_finding_4_a_case_arm_and_sudo_with_option_values(self):
        """A `case` arm's pattern ends in command position, and sudo's option values are skipped."""
        self.assertEqual(flagged("scripts/probe.sh", 'case "$1" in\n  list) tmux list-sessions ;;\nesac\n'), [2])
        for line in ('sudo -u "$USER" tmux list-sessions', "sudo -g staff -E -H -n -- rmux ls",
                     "sudo -u root -g wheel tmux"):
            self.assertEqual(flagged("scripts/probe.sh", line), [1], line)
        self.assertEqual(flagged("scripts/probe.sh", "echo $(date) tmux\n"), [])

    def test_finding_5_a_quoted_yaml_run_and_powershell_markers_in_strings(self):
        """A quoted `run:` scalar is unquoted as YAML and read as shell; `<#` and `#>` inside a
        PowerShell string are data, so the command between them is read."""
        source = ('steps:\n  - run: "tmux list-sessions"\n  - run: \'rmux ls\'  # note\n'
                  '  - run: "echo \\"tmux\\""\n')
        self.assertEqual(flagged(".github/workflows/ci.yml", source), [2, 3])
        source = 'Write-Host "<#"\ntmux ls\nWrite-Host \'#>\'\n<# rmux ls #>\n'
        self.assertEqual(flagged("scripts/probe.ps1", source), [2])

    def test_finding_6_every_first_party_rust_file_under_crates_is_scanned(self):
        """A build script and a crate-root test module are first-party and scanned."""
        for path in ("crates/sonicterm-freetype/build_config_tests.rs", "crates/sonicterm-app/build.rs",
                     "crates/sonicterm-freetype/build_config.rs",
                     "crates/sonicterm-winit/src/platform_impl/windows/keyboard_tests.rs"):
            self.assertTrue(scoped_multiplexer.in_scope(path), path)
        root = self.repository({
            "crates/sonicterm-freetype/build_config_tests.rs": 'fn f() { Command::new("tmux"); }\n'})
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(scoped_multiplexer.main(["--root", str(root)]), 1)

    def test_finding_7_prose_is_never_a_finding(self):
        """A single-quoted substitution, a quoted heredoc body and a later Python argument are data."""
        for line in ("printf '%s' '$(tmux list-sessions)'", "echo '`rmux ls`'"):
            self.assertEqual(flagged("scripts/probe.sh", line), [], line)
        for opener in ("<<'EOF'", '<<"EOF"', "<<-'EOF'"):
            source = f"cat {opener}\ntmux ls\nrun rmux\nEOF\nrmux ls\n"
            self.assertEqual(flagged("scripts/probe.sh", source), [5], opener)
        self.assertEqual(flagged("scripts/probe.sh", "cat <<EOF\ntmux ls\nEOF\n"), [2])
        self.assertEqual(flagged("scripts/probe.py", 'import subprocess\nsubprocess.run(["echo", "tmux"])\n'), [])


class TokenizerContractTests(unittest.TestCase):
    """The checker learns where a shell word ends by counting what `shlex` reads from a stream
    it supplies, through public calls only. These pin the `shlex` behaviour that relies on, so a
    Python whose `shlex` reads differently fails here, loudly, before any line is misreported."""

    def test_shlex_reads_one_character_at_a_time(self):
        # The count is exact only while `shlex` asks for one character per read.
        sizes = []

        class Spy:
            def __init__(self, text):
                self.text, self.at = text, 0

            def read(self, size=-1):
                sizes.append(size)
                chunk = self.text[self.at:self.at + max(size, 0)]
                self.at += len(chunk)
                return chunk

            def readline(self):
                return ""

        import shlex
        lexer = shlex.shlex(Spy("ab; cd"), posix=True, punctuation_chars=True)
        lexer.whitespace_split = True
        lexer.commenters = ""
        list(lexer)
        self.assertTrue(sizes and set(sizes) == {1}, f"shlex read sizes {sorted(set(sizes))}")

    def test_each_word_ends_where_its_line_number_is_read(self):
        # A word's reported end falls inside the word or on the one delimiter after it, which is
        # what maps it to the right physical line.
        text = "printf '%s' \"a b\"; tmux -L x ls"
        words = scoped_multiplexer.tokens(text, False)
        self.assertEqual([word for word, _ in words],
                         ["printf", "%s", "a b", ";", multiplexer.TMUX, "-L", "x", "ls"])
        # Each end is the word's last character or the single delimiter right after it.
        self.assertEqual([end for _, end in words], [6, 11, 17, 18, 23, 26, 28, 30])

    def test_a_word_after_a_continuation_reports_its_own_line(self):
        # The case the offset exists for: the word on the second physical line is reported there.
        source = "echo a; \\\n  tmux ls\n"
        self.assertEqual(flagged("scripts/probe.sh", source), [2])


if __name__ == "__main__":
    unittest.main(verbosity=2)
