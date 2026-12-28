#!/usr/bin/env python3
"""Offline contracts of the upstream benchmark runner and its workflow. A pseudo-terminal stands in for a
terminal and small scripts for the two benchmarks."""

from __future__ import annotations

import contextlib
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
import types
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github/workflows/upstream-benchmarks.yml"
SPEC = importlib.util.spec_from_file_location("upstream_bench", ROOT / "scripts/upstream-bench.py")
bench = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = bench
SPEC.loader.exec_module(bench)
core = bench.core
posix_only = unittest.skipIf(os.name == "nt", "a pseudo-terminal needs a POSIX host")

KITTEN_TABLE = """Results:
  Only ASCII chars                     : 7.8s       @ \x1b[32m128.3  \x1b[m MB/s
  Unicode chars                        : 9.42s      @ \x1b[32m106.2  \x1b[m MB/s
  Unique multi-codepoint Unicode cells : 4.58s      @ \x1b[32m54.6   \x1b[m MB/s
  CSI codes with few chars             : 19.2s      @ \x1b[32m26     \x1b[m MB/s
  Long escape codes                    : 47.6s      @ \x1b[32m84.3   \x1b[m MB/s
  Images                               : 18.3s      @ \x1b[32m146.2  \x1b[m MB/s
"""
CASES = [f"case_{number:02}" for number in range(bench.VTEBENCH_CASES)]
# A terminal in one line: it runs its arguments in a pseudo-terminal of the common grid and reads their output.
TERMINAL = """
import fcntl, os, pty, struct, sys, termios
child, screen = pty.fork()
if child == 0:
    fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", int(sys.argv[1]), 120, 0, 0))
    os.execv(sys.argv[2], sys.argv[2:])
try:
    while os.read(screen, 65536): pass
except OSError: pass
"""


def result(name="SonicTerm", tool="kitten", number=0, value=100.0):
    """A valid record of `name` whose every case has `value`."""
    entry = {"terminal": name, "tool": tool, "round": number, "wall_s": 1.0, "cpu_s": 1.0, "peak_bytes": 1 << 20}
    if tool == "kitten":
        return {**entry, "rates": {"Images": value, "Long escape codes": value}}
    return {**entry, "samples_ms": {"scrolling": [value, value + 1, value + 900]}}


def document(records, problems=(), number=0, terminals=("SonicTerm", "Ghostty")):
    return {"schema": bench.SCHEMA, "machine": f"machine {number}", "system": "macos", "round": number,
            "repetitions": 500, "terminals": list(terminals), "versions": dict.fromkeys(terminals, "1.0"),
            "records": list(records), "problems": list(problems)}


class ParsingTests(unittest.TestCase):
    def test_kittens_own_table_is_read(self):
        """Its colors are part of the text, and a case that is not read would silently leave the table."""
        rates = bench.kitten_rates(KITTEN_TABLE)
        self.assertEqual(len(rates), bench.KITTEN_CASES)
        self.assertEqual((rates["Only ASCII chars"], rates["CSI codes with few chars"]), (128.3, 26.0))

    def test_vtebenchs_own_data_file_is_read(self):
        """Its columns end at different rows, which it fills with an underscore."""
        self.assertEqual(bench.vtebench_samples("one two\n3 40\n4 _\n"), {"one": [3, 4], "two": [40]})

    def test_a_data_file_without_every_sample_is_refused(self):
        """A case that is named but was never measured would leave the table without a word."""
        for text, reason in (("one two\n3 _\n4 _\n", "no sample of two"), ("one two\n", "no sample of one, two"),
                             ("one two\n3 4\n5\n", "row 2 has 1 of 2 columns"), ("one two\n3 4 5\n", "row 1 has 3 of 2"),
                             ("one one\n3 4\n", "a case twice")):
            with self.subTest(text), self.assertRaisesRegex(core.Failed, reason):
                bench.vtebench_samples(text)


@posix_only
class RunTests(unittest.TestCase):
    """The real runner around a stand-in terminal."""

    def run_round(self, kitten, vtebench="", rows=32, limit_s=20.0, terminals=("SonicTerm", "Ghostty"), binary=None,
                  after_listing=()):
        """One round in which both tools are the given shell scripts; the file it leaves. Each function in
        `after_listing` runs once, right after the runner listed the processes."""
        listed = bench.host().processes
        # The stand-in terminal and this test are the same program, which some systems name by another path.
        binary = Path(binary or listed()[os.getpid()][1])

        def launch_plan(_name, _app, _scratch, command, _front_end=None):
            return [sys.executable, "-c", TERMINAL, str(rows), *command], {}, binary

        def processes():
            table = listed()
            if after_listing:
                after_listing.pop()()
            return table

        samples = "\n".join(" ".join(line) for line in (CASES, ["7"] * len(CASES), ["9"] * len(CASES)))
        with tempfile.TemporaryDirectory() as folder:
            tools, out = Path(folder, "tools"), Path(folder, "out.json")
            tools.mkdir()
            Path(folder, "samples").write_text(samples + "\n")
            Path(folder, "table").write_text(KITTEN_TABLE)
            for name, script in {"kitten": kitten, "vtebench": vtebench or 'cp "${0%/*}/../samples" "$4"'}.items():
                (tools / name).write_text("#!/bin/bash\n" + script + "\n")
                (tools / name).chmod(0o755)
            args = types.SimpleNamespace(out=out, app=[f"{name}=/{name}" for name in terminals], tools=str(tools), round=1,
                                         system="macos", repetitions=5, time_limit_s=limit_s, wezterm_front_end=None)
            with mock.patch.object(bench.host(), "launch_plan", side_effect=launch_plan), \
                    mock.patch.object(bench.host(), "app_version", return_value="1.0"), \
                    mock.patch.object(bench.host(), "machine", return_value="chip"), \
                    mock.patch.object(bench.host(), "processes", side_effect=processes), \
                    mock.patch.object(bench.host(), "end_process", side_effect=lambda pid, _started: os.kill(pid, 9)), \
                    mock.patch.object(bench, "INSIDE", bench.INSIDE.replace("sleep 2\n", "")), \
                    mock.patch.object(bench, "PAUSE_S", 0), contextlib.redirect_stdout(io.StringIO()):
                bench.run(args)
            return json.loads(out.read_text())

    def test_both_tools_run_in_every_terminal_and_keep_their_own_numbers(self):
        data = self.run_round('[ "$*" = "__benchmark__ --repetitions 5" ] && cat "${0%/*}/../table"')
        self.assertEqual(data["problems"], [])
        self.assertEqual([(entry["terminal"], entry["tool"]) for entry in data["records"]],
                         [("Ghostty", "kitten"), ("Ghostty", "vtebench"), ("SonicTerm", "kitten"), ("SonicTerm", "vtebench")])
        self.assertEqual(data["records"][0]["rates"]["Images"], 146.2)
        self.assertEqual(data["records"][1]["samples_ms"], {case: [7, 9] for case in CASES})
        self.assertGreater(data["records"][0]["peak_bytes"], 0)
        self.assertEqual(data["versions"], {"SonicTerm": "1.0", "Ghostty": "1.0"})

    def test_a_tool_that_hangs_costs_only_its_own_result(self):
        """The slowest terminal can need longer than a hosted job may last, and the others already have theirs."""
        started = bench.time.monotonic()
        data = self.run_round("sleep 60", limit_s=3.0)
        self.assertLess(bench.time.monotonic() - started, 40)
        self.assertEqual({(entry["terminal"], entry["tool"]) for entry in data["records"]},
                         {("SonicTerm", "vtebench"), ("Ghostty", "vtebench")})
        self.assertEqual([entry["error"] for entry in data["problems"]], ["kitten did not finish in 3 s"] * 2)

    def test_a_tool_that_fails_or_skips_cases_has_no_result(self):
        """vtebench leaves out a case whose script printed nothing and still ends well."""
        data = self.run_round('cat "${0%/*}/../table"; exit 3', 'printf "one two\\n1 2\\n" > "$4"', terminals=("SonicTerm",))
        self.assertEqual(data["records"], [])
        self.assertEqual(sorted(entry["error"] for entry in data["problems"]),
                         ["kitten ended with 3", "vtebench reported 2 of 12 cases"])

    def test_another_window_of_the_same_program_is_neither_measured_nor_ended(self):
        """A person may open the same terminal during a run. Taking it for the run's own would end their work."""
        others = []

        def open_another():
            others.append(subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"]))
            # Until it runs its own program, the list would not show it as one of these.
            time.sleep(0.5)

        try:
            data = self.run_round('cat "${0%/*}/../table"', terminals=("SonicTerm",), after_listing=[open_another])
            self.assertEqual((len(others), others[0].poll()), (1, None))
            self.assertEqual(data["problems"], [])
        finally:
            for other in others:
                other.kill()
                other.wait()

    def test_a_shell_outside_the_expected_program_has_no_result(self):
        """Without its terminal nothing can be measured, and a guess could end another program."""
        data = self.run_round('cat "${0%/*}/../table"', terminals=("SonicTerm",), binary="/another/program")
        self.assertEqual({entry["error"] for entry in data["problems"]}, {"the probe does not run inside /another/program"})

    def test_another_grid_is_no_result(self):
        """vtebench sizes its output by the window, so another grid is other work."""
        data = self.run_round('cat "${0%/*}/../table"', rows=24, terminals=("SonicTerm",))
        self.assertEqual({entry["error"] for entry in data["problems"]}, {"the grid was 24 120 and then 24 120, not 32 120"})

    def test_vtebenchs_scripts_can_open_their_terminal(self):
        """They append what `ps` answers to /dev/, so a space at its end names a device that is not there."""
        opens = 'tty="/dev/$(ps -o tty= -p $$)"; test -c "$tty" && [ "$TERM" = xterm-256color ] && cp "${0%/*}/../samples" "$4"'
        data = self.run_round('cat "${0%/*}/../table"', opens, terminals=("SonicTerm",))
        self.assertEqual(data["problems"], [])


class WindowsTests(unittest.TestCase):
    """The way into WSL, whose processes Windows does not list. The commands can be read anywhere."""

    def test_the_program_that_starts_wsl_is_the_one_windows_knows(self):
        """The shell's own process id is one of Linux and could name any process of Windows."""
        with tempfile.TemporaryDirectory() as folder, mock.patch.dict(os.environ, {"SystemRoot": "C:/Windows"}), \
                mock.patch.object(bench, "WINDOWS", True), \
                mock.patch.object(bench, "inside_path", side_effect=lambda path: f"/mnt/{path.name}"):
            command = bench.shell_command(Path(folder), ["kitten", "/opt/tools", "5"])
            self.assertEqual(command[:4], [sys.executable, "-I", str(Path(folder, "enter.py")), str(Path(folder, "pid"))])
            self.assertEqual(command[5:], ["-d", "bench", "-u", "root", "--", "/bin/bash", "/mnt/inside.sh",
                                           f"/mnt/{Path(folder).name}", "kitten", "/opt/tools", "5"])
            started = subprocess.Popen([*command[:4], sys.executable, "-c", "raise SystemExit(3)"])
            self.assertEqual(started.wait(timeout=30), 3)
            self.assertEqual(Path(folder, "pid").read_text(), str(started.pid))
        self.assertIn('[ -e "$out/pid" ] ||', bench.INSIDE, "the shell must not replace that id by its own")


class LinuxTests(unittest.TestCase):
    """The Linux half, whose files and calls run only there; the launch plans can be read anywhere."""

    def test_every_terminal_gets_the_common_setup_and_the_command(self):
        for name in ("SonicTerm", "kitty", "Alacritty", "WezTerm"):
            with self.subTest(name), tempfile.TemporaryDirectory() as folder:
                argv, extra, binary = bench.launch_plan(name, Path("/usr/bin/one"), Path(folder), ["/bin/bash", "probe me"])
                given = " ".join(argv) + "\n".join(path.read_text() for path in Path(folder).iterdir())
                self.assertEqual(argv[-2:], ["/bin/bash", "probe me"])
                for part in (bench.LINUX_FONT, "120", "32", "8000", "13"):
                    self.assertIn(part, given)
                self.assertEqual((argv[0], binary), (str(binary), Path("/usr/bin/one")))
                self.assertEqual(set(extra), {"SONICTERM_CONFIG_DIR", "SONICTERM_LOG_DIR"} if name == "SonicTerm" else set())
        with self.assertRaisesRegex(core.Failed, "no launch plan"):
            bench.launch_plan("Ghostty", Path("/usr/bin/one"), Path("."), [])

    @unittest.skipUnless(bench.LINUX, "it reads /proc")
    def test_a_process_is_measured_and_named(self):
        values = bench.usage(os.getpid())
        self.assertGreater(values["cpu_s"], 0)
        self.assertGreater(values["peak_bytes"], 1 << 20)
        self.assertEqual(bench.processes()[os.getpid()], (os.getppid(), os.path.realpath(sys.executable)))
        self.assertIn("logical processors", bench.machine())


class FetchTests(unittest.TestCase):
    def test_every_pin_is_an_https_file_with_a_hash_and_its_version(self):
        pins = json.loads(bench.PINS.read_text())
        self.assertEqual(set(pins), {"tools", "terminals"})
        for what, systems in pins.items():
            self.assertLessEqual(set(systems), set(bench.SYSTEMS), what)
            for name, pin in (item for files in systems.values() for item in files.items()):
                self.assertRegex(pin["url"], r"^https://", name)
                self.assertNotIn("/current/", pin["url"], "that address serves other bytes later")
                self.assertRegex(pin["sha256"], r"^[0-9a-f]{64}$", name)
                self.assertIn(pin["version"], pin["url"], name)

    def fetch(self, system, what, payloads, **changes):
        """Fetch with `payloads`, which maps the end of an address to the bytes it serves."""
        def download(url, path):
            path.write_bytes(next(data for end, data in payloads.items() if url.endswith(end)))

        with tempfile.TemporaryDirectory() as folder:
            pins, into = Path(folder, "pins.json"), Path(folder, "into")
            pins.write_text(json.dumps({"tools": {"linux": {"kitten": {
                "version": "1", "url": "https://example.invalid/1/kitten", "sha256": hashlib.sha256(b"cat").hexdigest()}}},
                "terminals": {}}))
            args = types.SimpleNamespace(system=system, what=what, into=into, release="v1.6.6",
                                         release_sha256=hashlib.sha256(b"deb").hexdigest(), package=None)
            for key, value in changes.items():
                setattr(args, key, value)
            with mock.patch.object(bench, "PINS", pins), mock.patch.object(core.host(), "download", side_effect=download), \
                    contextlib.redirect_stdout(io.StringIO()):
                bench.fetch(args)
            return {path.name: path.read_bytes() for path in into.iterdir()}, os.access(into / "kitten", os.X_OK)

    def test_a_download_is_kept_only_with_its_pinned_bytes(self):
        self.assertEqual(self.fetch("linux", "tools", {"/kitten": b"cat"})[0], {"kitten": b"cat"})
        with self.assertRaisesRegex(core.Failed, "kitten: expected SHA-256"):
            self.fetch("linux", "tools", {"/kitten": b"dog"})

    @posix_only
    def test_the_benchmark_can_be_run(self):
        self.assertTrue(self.fetch("linux", "tools", {"/kitten": b"cat"})[1])

    def test_the_linux_package_is_the_release_with_the_given_hash(self):
        """On the other systems `terminal-compare.py` fetches it by the same rule."""
        served = {"/v1.6.6/SonicTerm-v1.6.6-linux-x86_64.deb": b"deb"}
        self.assertEqual(self.fetch("linux", "terminals", served)[0], {"sonicterm.deb": b"deb"})
        for changes, reason in (({"release_sha256": "a" * 64}, "expected SHA-256"), ({"release_sha256": None}, "needs a tag"),
                                ({"release": "main"}, "needs a tag")):
            with self.subTest(reason), self.assertRaisesRegex(core.Failed, reason):
                self.fetch("linux", "terminals", served, **changes)


class ReportTests(unittest.TestCase):
    def report(self, *documents):
        """What `report` prints of these files, and its error."""
        with tempfile.TemporaryDirectory() as folder, contextlib.redirect_stdout(io.StringIO()) as printed:
            files = []
            for number, data in enumerate(documents):
                files.append(Path(folder, f"{number}.json"))
                files[-1].write_text(json.dumps(data))
            try:
                bench.report(types.SimpleNamespace(files=files))
            except core.Failed as error:
                return printed.getvalue(), str(error)
            return printed.getvalue(), None

    def both(self, number=0, own=100.0, other=50.0):
        return document([result(name, tool, number, value) for name, value in (("SonicTerm", own), ("Ghostty", other))
                         for tool in ("kitten", "vtebench")], number=number)

    def test_each_benchmark_has_a_table_that_marks_the_better_direction(self):
        """kitten counts speed and vtebench time, and a round's figure is the middle of its samples."""
        table, error = self.report(self.both(0), self.both(1, own=300.0), self.both(2, own=200.0))
        self.assertIsNone(error)
        self.assertIn("| | SonicTerm 1.0 | Ghostty 1.0 |", table)
        self.assertIn("| Images | **200** (100–300) | 50 (50–50) |", table)
        self.assertIn("| scrolling | 201 (101–301) | **51** (51–51) |", table)
        self.assertEqual(table.count("|---|---|---|"), 2)
        self.assertIn("machine 0; machine 1; machine 2", table)

    def test_a_missing_result_leaves_a_gap_and_is_explained(self):
        """The others keep their rows, and only a terminal that never finished a tool fails the report."""
        failed = {"terminal": "Ghostty", "tool": "vtebench", "round": 1, "error": "vtebench did not finish in 900 s"}
        whole, partial = self.both(0), self.both(1)
        partial["records"] = [entry for entry in partial["records"]
                              if (entry["terminal"], entry["tool"]) != ("Ghostty", "vtebench")]
        partial["problems"] = [failed]
        table, error = self.report(whole, partial)
        self.assertIsNone(error)
        self.assertIn("- Ghostty, vtebench, round 1: vtebench did not finish in 900 s", table)
        table, error = self.report(partial)
        self.assertIn("| scrolling | **101** (101–101) | – |", table)
        self.assertIn("| Images | **100** (100–100) | 50 (50–50) |", table)
        self.assertEqual(error, "no result of Ghostty in vtebench")

    def test_a_repeated_round_replaces_the_earlier_one(self):
        """A job that ran again leaves a second file of its round, which must not count twice."""
        table, _ = self.report(self.both(0, own=10.0), self.both(0, own=400.0))
        self.assertIn("| Images | **400** (400–400) |", table)

    def test_files_that_do_not_belong_together_are_refused(self):
        other = {**self.both(1), "versions": {"SonicTerm": "2.0", "Ghostty": "1.0"}}
        self.assertIn("other builds", self.report(self.both(0), other)[1])
        self.assertIn("not a result", self.report({**self.both(0), "schema": "other"})[1])


class WorkflowTests(unittest.TestCase):
    def setUp(self):
        self.text = WORKFLOW.read_text(encoding="utf-8")

    def test_only_a_person_starts_it(self):
        """It holds several runners for a long time, and no check or release needs its numbers."""
        triggers = self.text.split("\non:\n", 1)[1].split("\npermissions:", 1)[0]
        names = [line.strip() for line in triggers.splitlines() if line.startswith("  ") and line[2] != " "]
        self.assertEqual(names, ["workflow_dispatch:"])
        self.assertEqual(re.findall(r"(?m)^      ([a-z0-9]+):$", triggers), ["release", "sha256", "system"])
        self.assertEqual(re.findall(r"(?m)^          - ([a-z]+)$", triggers), list(bench.SYSTEMS))
        self.assertIn("permissions:\n  contents: read\n", self.text)
        self.assertNotIn("timeout-minutes", self.text)

    def test_a_failed_round_costs_the_others_nothing(self):
        self.assertIn("      fail-fast: false\n", self.text)
        self.assertIn("        round: [0, 1, 2]\n", self.text)
        self.assertRegex(self.text, r"      - name: Keep the raw results\n        if: always\(\)\n")
        self.assertIn("    needs: [round]\n    if: ${{ !cancelled() }}\n", self.text)
        self.assertIn('| tee -a "$GITHUB_STEP_SUMMARY"', self.text)
        self.assertIn("defaults:\n  run:\n    shell: bash\n", self.text, "this shell fails a pipe whose first command fails")

    def test_the_slowest_round_ends_within_a_hosted_jobs_limit(self):
        """GitHub cancels a job after six hours, and with it every result that was not kept yet."""
        runs = len(bench.TOOLS) * max(len(names.split()) for names in re.findall(r"for name in ([^;]+);", self.text))
        for system in bench.SYSTEMS:
            self.assertLess(runs * bench.TIME_LIMITS_S[system], 5.5 * 3600, system)

    def test_the_source_it_builds_is_pinned_and_locked(self):
        self.assertRegex(self.text, r"(?m)^  VTEBENCH_COMMIT: [0-9a-f]{40}$")
        self.assertEqual(self.text.count("cargo build"), self.text.count("cargo build --release --locked"))
        self.assertNotRegex(self.text, r"curl|wget|cargo install")


if __name__ == "__main__":
    unittest.main(verbosity=2)
