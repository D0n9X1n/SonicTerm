#!/usr/bin/env python3
"""Offline contracts of the terminal comparison. No window opens: a pseudo-terminal stands in for one."""

from __future__ import annotations

import argparse
import contextlib
import copy
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import time
import types
import unittest
from unittest import mock
import zipfile

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts/terminal-compare.py"
WORKFLOW = ROOT / ".github/workflows/terminal-comparison.yml"
RELEASE_WORKFLOW = ROOT / ".github/workflows/release.yml"
SPEC = importlib.util.spec_from_file_location("terminal_compare", SCRIPT)
compare = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = compare
SPEC.loader.exec_module(compare)
# The Windows half is loaded as the tool loads it. Everything but its system calls runs on any host.
WINDOWS_SPEC = importlib.util.spec_from_file_location("terminal_compare_windows",
                                                      ROOT / "scripts/terminal_compare_windows.py")
windows = importlib.util.module_from_spec(WINDOWS_SPEC)
WINDOWS_SPEC.loader.exec_module(windows)
windows.core = compare
# The other tests pin the macOS half, wherever they run.
compare.host = lambda: compare
windows_only = unittest.skipUnless(os.name == "nt", "it calls Windows")
posix_only = unittest.skipIf(os.name == "nt", "a pseudo-terminal needs a POSIX host")


def record(terminal="SonicTerm", block=0, speed_mib_s=100, version="1.6.4"):
    """A valid record of `terminal` that read every case at `speed_mib_s`."""
    cases = {}
    for case in compare.CASES:
        size, digest = compare.payload_facts(case, 1)
        cases[case] = {"bytes": size, "sha256": digest, "cpu_s": 0.01,
                       "elapsed_ns": int(size / 1048576 * 1e9 / speed_mib_s)}
    return {"schema": compare.SCHEMA, "terminal": terminal, "version": version, "block": block,
            "startup_ms": 200.0, "replies_ns": [100_000] * 100, "cases": cases, "idle_cpu_percent": 0.1,
            "end_footprint_bytes": 1 << 27, "peak_footprint_bytes": 1 << 28, "grid": [120, 32]}


def document(records, problems=(), terminals=("SonicTerm", "kitty"), blocks=1):
    return {"schema": compare.SCHEMA, "machine": "test", "system": "1", "terminals": list(terminals),
            "blocks": blocks, "records": records, "problems": list(problems),
            "setup": {"grid": [120, 32], "font": "Menlo 13", "history_rows": 8000, "mib": 1, "samples": 100}}


def fake_app(folder, executable="fake", version="v1.2.3"):
    """An inert bundle whose executable is an ordinary file."""
    app = Path(folder, "Fake.app")
    (app / "Contents/MacOS").mkdir(parents=True)
    (app / "Contents/MacOS/fake").write_text("not a program")
    (app / "Contents/Info.plist").write_bytes(plistlib.dumps(
        {"CFBundleExecutable": executable, "CFBundleShortVersionString": version}))
    return app


class WorkloadTests(unittest.TestCase):
    def test_every_case_sends_repeatable_valid_text_of_its_own(self):
        """Terminals are comparable only on the same bytes, and each case has to stress something else."""
        payloads = {case: compare.workload(case, 1 << 20) for case in compare.CASES}
        self.assertEqual(len(set(payloads.values())), len(compare.CASES))
        for case, payload in payloads.items():
            self.assertEqual(payload, compare.workload(case, 1 << 20), case)
            self.assertGreaterEqual(len(payload), 1 << 20, case)
            payload.decode("utf-8")
            self.assertNotIn(compare.QUERY, payload, "only the end of a case may ask for a reply")
        self.assertTrue(payloads["plain"].isascii())
        self.assertFalse(payloads["unicode"].isascii())

    def test_percentile_is_a_measured_value(self):
        self.assertEqual(compare.percentile(range(1, 101), 50), 50)
        self.assertEqual(compare.percentile(range(1, 101), 99), 99)
        self.assertEqual(compare.percentile([7], 99), 7)


@posix_only
class ProbeTests(unittest.TestCase):
    """The real probe in a pseudo-terminal whose other end answers as each case needs."""

    def drive(self, answer=lambda count, cell: cell, resizes=None, acknowledge=True, resize_before_memory=()):
        """Run one probe. `answer` maps the query count and its cell to the reported cell, or None;
        `resizes` maps a query count to the widths the window takes before that answer."""
        import fcntl
        import pty
        import termios

        def resize(columns):
            fcntl.ioctl(terminal, termios.TIOCSWINSZ, struct.pack("HHHH", 32, columns, 0, 0))

        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder, "probe.json")
            argv = [sys.executable, "-I", str(SCRIPT), "probe", "--out", str(out), "--block", "1",
                    "--samples", "100", "--mib", "1", "--idle-s", "0.01", "--settle-s", "0", "--linger-s", "0"]
            # A forked pseudo-terminal controls its session, so a resize signals the probe as a window does.
            child, terminal = pty.fork()
            if child == 0:
                os.execv(sys.executable, argv)
            resize(120)
            os.set_blocking(terminal, False)
            pending, count, status, deadline = b"", 0, None, time.monotonic() + 60
            query = re.compile(rb"\x1b\[(\d+);(\d+)H\x1b\[6n")
            try:
                while status is None and time.monotonic() < deadline:
                    ended, code = os.waitpid(child, os.WNOHANG)
                    status = code if ended else None
                    if acknowledge:
                        for marker in Path(folder).glob("probe.json.*-*"):
                            if marker.suffix != ".seen":
                                if marker.name.endswith("memory-end") and not Path(f"{marker}.seen").exists():
                                    for columns in resize_before_memory:
                                        resize(columns)
                                        time.sleep(0.05)
                                Path(f"{marker}.seen").touch()
                    with contextlib.suppress(BlockingIOError, OSError):
                        pending += os.read(terminal, 1 << 20)
                    asked = list(query.finditer(pending))
                    for match in asked:
                        count += 1
                        for columns in (resizes or {}).get(count, ()):
                            resize(columns)
                            time.sleep(0.05)
                        cell = answer(count, (int(match[1]), int(match[2])))
                        if cell:
                            os.write(terminal, f"\x1b[{cell[0]};{cell[1]}R".encode())
                    pending = pending[asked[-1].end():] if asked else pending[-64:]
                self.assertEqual(status, 0)
            finally:
                if status is None:
                    os.kill(child, signal.SIGKILL)
                    os.waitpid(child, 0)
                os.close(terminal)
            return json.loads(out.read_text())

    def test_a_terminal_that_answers_gives_a_whole_record(self):
        result = self.drive()
        self.assertNotIn("error", result)
        self.assertEqual(result["grid"], [120, 32])
        self.assertEqual(len(result["replies_ns"]), 100)
        for case, entry in result["cases"].items():
            self.assertEqual((entry["bytes"], entry["sha256"]), compare.payload_facts(case, 1), case)

    def test_a_window_resized_after_the_start_is_not_measured(self):
        """The record would claim a grid the run did not keep, even when the window was put back."""
        for resizes in ({5: [80]}, {5: [80, 120]}, {104: [80, 120]}):
            with self.subTest(resizes=resizes):
                self.assertIn("grid changed", self.drive(resizes=resizes)["error"])
        # Memory is read last, and a resize changes it as well.
        self.assertIn("grid changed", self.drive(resize_before_memory=(80, 120))["error"])

    def test_an_answer_for_another_cell_is_refused(self):
        """A late or invented report would otherwise make an unanswered query look instant."""
        previous = []

        def stale(count, cell):
            previous.append(cell)
            return previous[-2] if count == 10 else cell

        self.assertIn("asked about cell", self.drive(answer=stale)["error"])
        self.assertIn("asked about cell", self.drive(answer=lambda count, cell: (0, 9999))["error"])

    def test_a_stage_the_launcher_did_not_sample_ends_the_run(self):
        """Going on would charge the stage with CPU time read after it."""
        self.assertIn("idle-start", self.drive(acknowledge=False)["error"])


class LaunchTests(unittest.TestCase):
    def test_every_terminal_gets_the_common_setup_and_the_probe(self):
        """A terminal left at another font, grid or history would be compared on different work."""
        for name in ["SonicTerm", *json.loads(compare.PINS.read_text())]:
            with self.subTest(name), tempfile.TemporaryDirectory() as folder:
                app, scratch = fake_app(folder), Path(folder, "scratch")
                (app / "Contents/MacOS/wezterm-gui").write_text("not a program")
                scratch.mkdir()
                argv, extra, binary = compare.launch_plan(name, app, scratch, ["python3", "probe me"])
                given = " ".join(argv) + "\n".join(path.read_text() for path in scratch.iterdir())
                self.assertIn("probe me", given)
                self.assertIn(compare.FONT, given)
                rows = compare.GHOSTTY_HISTORY_BYTES if name == "Ghostty" else compare.HISTORY_ROWS
                self.assertIn(str(rows), given)
                self.assertTrue(binary.is_relative_to(app))
                if name == "SonicTerm":
                    self.assertEqual(set(extra), {"SONICTERM_CONFIG_DIR", "SONICTERM_LOG_DIR"})

    def test_wezterm_draws_with_the_front_end_asked_for(self):
        """Without the option its own default is measured, so the option must leave no trace there."""
        for front_end in (None, "WebGpu"):
            with self.subTest(front_end), tempfile.TemporaryDirectory() as folder:
                app, scratch = fake_app(folder), Path(folder, "scratch")
                (app / "Contents/MacOS/wezterm-gui").write_text("not a program")
                scratch.mkdir()
                compare.launch_plan("WezTerm", app, scratch, ["python3"], front_end)
                settings = (scratch / "wezterm.lua").read_text()
                self.assertEqual("front_end" in settings, front_end is not None)
                self.assertIn("check_for_updates = false }", settings)
                if front_end:
                    self.assertIn('front_end = "WebGpu", check', settings)

    def test_what_a_terminal_printed_is_quoted_briefly(self):
        """A failed run is only explained by the terminal's own words, often its last line."""
        with tempfile.TemporaryDirectory() as folder:
            log = Path(folder, "terminal.log")
            log.write_bytes(b"")
            self.assertEqual(compare.last_words(log), "")
            log.write_bytes(b"noise " * 10_000 + b"\xff no pixel\n format\n")
            said = compare.last_words(log)
            self.assertTrue(said.endswith("no pixel format"), said)
            self.assertLess(len(said), 330)

    def sonicterm_plan(self, version, name="SonicTerm"):
        """The argument list, settings file and script names that start SonicTerm `version`."""
        with tempfile.TemporaryDirectory() as folder:
            app, scratch = fake_app(folder, version=version), Path(folder, "scratch")
            scratch.mkdir()
            argv, _, _ = compare.launch_plan(name, app, scratch, ["python3", "probe me"])
            scripts = [path.name for path in scratch.glob("*.sh")]
            return argv, (scratch / "sonicterm.toml").read_text(), scripts

    def test_sonicterm_is_started_as_its_version_allows(self):
        """A build without `-e` still opens the common grid; a later one asks for it and gets a command."""
        for version in ("v1.6.3", "1.5.0"):
            argv, settings, scripts = self.sonicterm_plan(version)
            self.assertEqual((len(argv), scripts), (1, ["probe.sh"]), version)
            self.assertIn("cols = 107\nrows = 38\n", settings)
            self.assertIn("shell = ", settings)
            self.assertNotIn("line_height", settings)
        for version in ("v1.6.4", "1.7.0", "2.0.0", "1.6.10"):
            argv, settings, scripts = self.sonicterm_plan(version, "SonicTerm candidate")
            self.assertEqual((argv[1:], scripts), (["-e", "python3", "probe me"], []), version)
            self.assertIn("cols = 120\nrows = 32\n", settings)
            self.assertNotIn("shell = ", settings)
            self.assertTrue(settings.endswith("size = 13.0\nline_height = 1.0\n"), settings)
        with self.assertRaisesRegex(compare.Failed, "launch options"):
            self.sonicterm_plan("unknown")

    def test_an_executable_outside_the_bundle_is_refused(self):
        for executable in ("/bin/sleep", "../../../elsewhere", "absent"):
            with self.subTest(executable), tempfile.TemporaryDirectory() as folder:
                with self.assertRaises(compare.Failed):
                    compare.bundle(fake_app(folder, executable))
        with tempfile.TemporaryDirectory() as folder:
            app = fake_app(folder, "link")
            try:
                (app / "Contents/MacOS/link").symlink_to(sys.executable)
            except OSError:
                self.skipTest("this host does not allow symbolic links")
            with self.assertRaises(compare.Failed):
                compare.bundle(app)

    def test_wezterms_own_executables_must_be_inside_its_bundle_too(self):
        with tempfile.TemporaryDirectory() as folder:
            app = fake_app(folder)
            for use in (lambda: compare.launch_plan("WezTerm", app, Path(folder), []),
                        lambda: compare.app_version("WezTerm", app)):
                with self.assertRaisesRegex(compare.Failed, "wezterm"):
                    use()

    def test_the_version_is_the_measured_apps_own(self):
        with tempfile.TemporaryDirectory() as folder:
            self.assertEqual(compare.app_version("kitty", fake_app(folder)), "1.2.3")

    def test_the_callers_terminal_and_color_settings_do_not_leak(self):
        outer = {"TERM_PROGRAM": "Other", "NO_COLOR": "1", "KITTY_WINDOW_ID": "1", "PATH": "/bin"}
        with mock.patch.dict(os.environ, outer, clear=True):
            self.assertEqual(compare.clean_environment(), {"PATH": "/bin"})


class ProcessTests(unittest.TestCase):
    def test_the_owner_is_the_probes_ancestor_not_another_process_of_the_same_app(self):
        """A person may open the same app during a run; its CPU, memory and life are not this run's."""
        binary = Path("/Apps/One.app/Contents/MacOS/one")
        table = {10: (1, str(binary)), 20: (1, str(binary)), 21: (20, "/usr/bin/login"), 22: (21, "/bin/python3")}
        self.assertEqual(compare.owner_of(22, binary, table, before={1, 10}), 20)
        for probe_pid, processes, before in ((22, {**table, 21: (1, "/usr/bin/login")}, {1}), (99, table, {1}),
                                             (22, table, {1, 20})):
            with self.assertRaises(compare.Failed):
                compare.owner_of(probe_pid, binary, processes, before)

    def test_a_sample_of_a_later_process_with_the_same_number_is_refused(self):
        with mock.patch.object(compare, "usage", return_value={"started": 2}):
            self.assertEqual(compare.sample(10, started=2), {"started": 2})
            with self.assertRaises(compare.Failed):
                compare.sample(10, started=1)

    @posix_only
    def test_only_the_identified_process_is_signalled(self):
        """A process id that now belongs to someone else must not be ended."""
        with mock.patch.object(compare, "usage", return_value={"started": 2}), \
                mock.patch.object(compare.os, "kill") as kill:
            compare.end_process(10, started=1)
        kill.assert_not_called()
        with mock.patch.object(compare, "usage", side_effect=[{"started": 1}, compare.Failed("gone")]), \
                mock.patch.object(compare.os, "kill") as kill:
            compare.end_process(10, started=1)
        kill.assert_called_once_with(10, signal.SIGTERM)


class RecordTests(unittest.TestCase):
    def test_cpu_time_needs_ordered_samples_at_both_ends(self):
        """A lost or late mark would otherwise count another stage's CPU time."""
        sample = record()
        keys = [f"{case}-{edge}" for case in (*compare.CASES, "idle") for edge in ("start", "end")]
        stages = {key: {"cpu_s": index * 0.5, "at_s": index * 2.0} for index, key in enumerate(keys)}
        compare.add_cpu(sample, stages)
        self.assertEqual({case["cpu_s"] for case in sample["cases"].values()}, {0.5})
        self.assertEqual(sample["idle_cpu_percent"], 25.0)
        swapped = {**stages, "color-start": stages["color-end"], "color-end": stages["color-start"]}
        lost = {key: value for key, value in stages.items() if key != "color-end"}
        for broken in (swapped, lost):
            with self.assertRaisesRegex(compare.Failed, "color"):
                compare.add_cpu(copy.deepcopy(sample), broken)

    def test_a_record_that_is_not_one_whole_run_is_refused(self):
        compare.check_record(record(), 100, 1)
        changes = {
            "grid": lambda entry: entry.update(grid=[80, 24]),
            "error": lambda entry: entry.update(error="stopped"),
            "replies": lambda entry: entry.update(replies_ns=[1] * 99),
            "hash": lambda entry: entry["cases"]["color"].update(sha256="0" * 64),
            "case": lambda entry: entry["cases"].pop("screen"),
            "time": lambda entry: entry["cases"]["plain"].update(elapsed_ns=0),
            "cpu": lambda entry: entry["cases"]["plain"].update(cpu_s=-0.2),
            "nan": lambda entry: entry.update(startup_ms=float("nan")),
            "peak below end": lambda entry: entry.update(peak_footprint_bytes=1),
            "missing": lambda entry: entry.pop("end_footprint_bytes"),
        }
        for name, change in changes.items():
            broken = record()
            change(broken)
            with self.subTest(name), self.assertRaises(compare.Failed):
                compare.check_record(broken, 100, 1)

    def test_a_broken_terminal_costs_neither_the_others_nor_the_evidence(self):
        """Whatever one terminal does, every requested run ends up in the file as a result or a failure."""
        def run_one(name, _app, block, _args):
            if name == "kitty":
                raise [IndexError("no version"), ProcessLookupError(3, "gone")][block]
            return record(name, block)

        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder, "out.json")
            out.write_text("an older comparison")
            args = argparse.Namespace(app=["SonicTerm=/one", "kitty=/two"], blocks=2, samples=100, mib=1,
                                      out=out, pause_s=0, wezterm_front_end=None,
                                      left_out=["Ghostty=not here"])
            with mock.patch.object(compare, "run_one", side_effect=run_one), \
                    mock.patch.object(compare, "machine", return_value="chip"), \
                    contextlib.redirect_stdout(io.StringIO()):
                compare.run(args)
                data = json.loads(out.read_text())
                self.assertEqual([len(data["records"]), len(data["problems"])], [2, 2])
                self.assertEqual(data["left_out"], {"Ghostty": "not here"})
                compare.check_document(data)
                args.app.append("kitty=/three")
                with self.assertRaises(compare.Failed):
                    compare.run(args)

    def test_empty_or_endless_settings_are_refused(self):
        for text in ("0", "-1", "nan", "inf"):
            with self.subTest(text), self.assertRaises(argparse.ArgumentTypeError):
                compare.positive(text)
        with self.assertRaises(argparse.ArgumentTypeError):
            compare.at_least(1)("0")


class ReportTests(unittest.TestCase):
    def report(self, data, require_lead=False):
        """What `report` prints and its error, by default without the terminals and blocks of a release."""
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder, "data.json")
            path.write_text(json.dumps(data))
            output = io.StringIO()
            try:
                with contextlib.redirect_stdout(output):
                    compare.report(types.SimpleNamespace(file=path, require_lead=require_lead))
            except compare.Failed as error:
                return output.getvalue(), str(error)
            return output.getvalue(), None

    def test_the_table_marks_the_better_direction_and_names_failed_runs(self):
        failed = {"terminal": "kitty", "block": 1, "error": "the grid is 80x24, not 120x32"}
        records = [record("SonicTerm", 0, 100), record("kitty", 0, 200), record("SonicTerm", 1, 100)]
        table, error = self.report(document(records, [failed], blocks=2))
        self.assertIsNone(error)
        row = next(line for line in table.splitlines() if line.startswith("| Output speed, plain"))
        self.assertIn("| 100 (100–100) | **200** (200–200) |", row)
        self.assertIn("Valid runs out of 2: SonicTerm 2, kitty 1. Failed runs: 1.", table)
        self.assertIn("kitty, block 1: the grid is 80x24", table)

    def plain_row(self, table):
        return next(line for line in table.splitlines() if line.startswith("| Output speed, plain"))

    def test_a_round_one_terminal_missed_does_not_decide_the_best(self):
        """A slow round must not count against a terminal when the other one failed that round."""
        failed = {"terminal": "kitty", "block": 1, "error": "timeout"}
        records = [record("SonicTerm", 0, 100), record("kitty", 0, 90), record("SonicTerm", 1, 10)]
        table, error = self.report(document(records, [failed], blocks=2))
        self.assertIsNone(error)
        self.assertIn("| **100** (100–100) | 90 (90–90) |", self.plain_row(table))
        self.assertIn("Median of the 1 of 2 blocks in which every terminal finished", table)
        self.assertIn("kitty, block 1: timeout", table)

    def test_runs_no_round_shares_are_not_compared(self):
        """Figures from different rounds met different conditions, so side by side they would mislead."""
        problems = [{"terminal": "kitty", "block": 1, "error": "timeout"},
                    {"terminal": "SonicTerm", "block": 0, "error": "timeout"}]
        records = [record("SonicTerm", 1, 100), record("kitty", 0, 90)]
        table, error = self.report(document(records, problems, blocks=2))
        self.assertIn("no block has a valid run of every terminal", error)
        self.assertNotIn("|", table)
        self.assertIn("SonicTerm 1, kitty 1. Failed runs: 2.", table)
        self.assertIn("kitty, block 1: timeout", table)

    def test_a_terminal_left_out_is_named_with_its_reason(self):
        """A reader of the table must learn that a terminal is missing and why."""
        data = document([record("SonicTerm", 0)], terminals=("SonicTerm",))
        table, error = self.report({**data, "left_out": {"kitty": "it needs OpenGL"}})
        self.assertIsNone(error)
        self.assertIn("- kitty was left out: it needs OpenGL", table)
        self.assertEqual(compare.left_out(["kitty=a=b"], ["SonicTerm"]), {"kitty": "a=b"})
        for entries in (["kitty"], ["kitty="], ["=why"], ["SonicTerm=why"], ["kitty=x", "kitty=y"]):
            with self.subTest(entries), self.assertRaises(compare.Failed):
                compare.left_out(entries, ["SonicTerm"])

    def test_two_builds_of_one_terminal_have_their_own_columns(self):
        """A release and a candidate are compared in the same rounds, and the older launch is named."""
        names = ("SonicTerm", "SonicTerm candidate")
        records = [record(names[0], 0, 100, "1.6.3"), record(names[1], 0, 200)]
        table, error = self.report(document(records, terminals=names))
        self.assertIsNone(error)
        self.assertIn("| | SonicTerm 1.6.3 | SonicTerm candidate 1.6.4 |", table)
        self.assertIn("| 100 (100–100) | **200** (200–200) |", self.plain_row(table))
        self.assertIn("\nSonicTerm 1.6.3 takes no command", table)

    def test_a_terminal_without_a_valid_run_is_shown_and_fails_the_report(self):
        failed = {"terminal": "kitty", "block": 0, "error": "the terminal did not answer"}
        table, error = self.report(document([record()], [failed]))
        self.assertIn("kitty 0", table)
        self.assertIn("kitty, block 0: the terminal did not answer", table)
        self.assertIn("kitty", error)

    def lead(self, *others, **changes):
        """The report that requires a lead of SonicTerm, whose record gets `changes`, over `others`."""
        records = [{**record(), **changes}, *others]
        return self.small_lead(document(records, terminals=[entry["terminal"] for entry in records]))

    def small_lead(self, data):
        """The same check on fewer terminals and blocks than a release needs, which keeps the fixtures short."""
        small = {"LEAD_TERMINALS": {"macOS": ("SonicTerm", "kitty")}, "LEAD_BLOCKS": 1}
        with mock.patch.multiple(compare, **small):
            return self.report(data, require_lead=True)

    def test_a_lead_needs_every_terminal_and_block_of_a_release(self):
        """A rival that is not in the file at all looks beaten: here the missing one is best in every row."""
        for system, names in compare.LEAD_TERMINALS.items():
            def comparison(taking_part, blocks=10):
                records = [record(name, block, {"SonicTerm": 100, names[-1]: 200}.get(name, 50))
                           for name in taking_part for block in range(blocks)]
                data = {**document(records, terminals=taking_part, blocks=blocks), "os": system}
                return {**data, "setup": compare.setup_of(100, 1, system)}

            with self.subTest(system):
                self.assertIn("does not lead", self.report(comparison(names), require_lead=True)[1])
                self.assertIn(f"needs {names[-1]} in", self.report(comparison(names[:-1]), require_lead=True)[1])
                with mock.patch.dict(compare.LEAD_TERMINALS, {system: names[:-1]}):
                    self.assertIsNone(self.report(comparison(names[:-1]), require_lead=True)[1])
                    table, error = self.report(comparison(names[:-1], blocks=9), require_lead=True)
                self.assertIn("too few", error)
                # Someone who tries a short comparison still sees the counts.
                self.assertIn("Best rows out of 12: SonicTerm 12", table)

    def test_a_lead_in_most_rows_passes_and_still_names_the_lost_ones(self):
        """The two reply rows are lost, five output rows are won and the other five are shared."""
        table, error = self.lead(record("kitty", speed_mib_s=50), replies_ns=[200_000] * 100)
        self.assertIsNone(error)
        self.assertIn("\nBest rows out of 12: SonicTerm 10, kitty 7.\n", table)
        self.assertIn("- Idle query reply, p50 (ms): SonicTerm 0.2, kitty 0.1\n", table)
        self.assertEqual(table.count("\n- "), 2, table)
        self.assertIn("**SonicTerm leads.**", table)

    def test_a_tie_or_a_deficit_in_best_rows_fails_with_the_numbers_shown(self):
        """A release may not go out level with another terminal, and the reason must be readable."""
        slower_start = {"startup_ms": 300.0}
        faster_idle = {"idle_cpu_percent": 0.05}
        for name, other, changes, counts in (
            ("every row shared", record("kitty"), {}, "SonicTerm 12, kitty 12"),
            ("one row each", {**record("kitty"), **faster_idle}, {"startup_ms": 100.0}, "SonicTerm 11, kitty 11"),
            ("behind", record("kitty"), slower_start, "SonicTerm 11, kitty 12"),
        ):
            with self.subTest(name):
                table, error = self.lead(other, **changes)
                self.assertIn("does not lead", error)
                self.assertIn(f"Best rows out of 12: {counts}.", table)
                self.assertIn("| Output speed, plain (MiB/s) |", table)
                self.assertIn("**SonicTerm does not lead:** it must be best in more rows than kitty.", table)

    def test_the_lead_is_over_every_other_terminal(self):
        """Being ahead of one terminal is not enough when another one is ahead of SonicTerm."""
        table, error = self.lead(record("kitty", speed_mib_s=50), record("Ghostty", speed_mib_s=200))
        self.assertIn("does not lead", error)
        self.assertIn("Best rows out of 12: SonicTerm 7, kitty 7, Ghostty 12.", table)
        self.assertIn("**SonicTerm does not lead:** it must be best in more rows than kitty and Ghostty.", table)
        self.assertIn("- Output speed, plain (MiB/s): SonicTerm 100, Ghostty 200\n", table)

    def test_a_lead_needs_a_rival_and_a_complete_comparison(self):
        """Nothing measured against anything must never count as a lead."""
        self.assertIn("needs kitty", self.lead()[1])
        for names in (("kitty", "Ghostty"), ("SonicTerm candidate", "kitty")):
            data = document([record(name) for name in names], terminals=names)
            self.assertIn("needs SonicTerm", self.small_lead(data)[1])
        failed = {"terminal": "kitty", "block": 0, "error": "the terminal did not answer"}
        self.assertIn("no valid run of kitty", self.small_lead(document([record()], [failed]))[1])
        # A lead over half the rounds or fewer would rest on what the failed ones left.
        ahead = [record("kitty", block, speed_mib_s=50) for block in range(4)]
        for whole, too_few in (2, True), (3, False):
            finished = [record("SonicTerm", block) for block in range(whole)]
            lost = [{"terminal": "SonicTerm", "block": block, "error": "no answer"} for block in range(whole, 4)]
            error = self.small_lead(document(finished + ahead, lost, blocks=4))[1]
            self.assertEqual("too few" in (error or ""), too_few, error)

    def test_only_a_required_lead_decides_the_exit_status(self):
        """A workflow step reads the exit status, and a report made for tuning must not fail on a deficit."""
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder, "data.json")
            names = compare.LEAD_TERMINALS["macOS"]
            records = [record(name, block) for name in names for block in range(compare.LEAD_BLOCKS)]
            path.write_text(json.dumps(document(records, terminals=names, blocks=compare.LEAD_BLOCKS)))
            for options, status in ((), 0), (("--require-lead",), 1):
                finished = subprocess.run([sys.executable, "-I", "-X", "utf8", str(SCRIPT), "report", *options, str(path)],
                                          capture_output=True, encoding="utf-8", timeout=60)
                self.assertEqual((finished.returncode, "does not lead" in finished.stderr), (status, bool(status)))
                self.assertIn("| Output speed, plain (MiB/s) |", finished.stdout)

    def test_a_file_that_lost_or_repeats_a_run_is_refused(self):
        whole = document([record(), record("kitty")])
        self.assertIsNone(self.report(whole)[1])
        other_version = {**record("kitty", 1), "version": "2"}
        for name, data in {
            "lost": document([record()]),
            "repeated": document([record(), record("kitty"), record("kitty")]),
            "extra": document([record(), record("kitty"), record("Other")]),
            "two versions": document([record("SonicTerm", 0), record("SonicTerm", 1), record("kitty"), other_version],
                                     blocks=2),
            "no blocks": document([], blocks=0),
            "terminal twice": document([record()], terminals=["SonicTerm", "SonicTerm"]),
            "other grid": {**whole, "setup": {**whole["setup"], "grid": [80, 24]}},
            "other history": {**whole, "setup": {**whole["setup"], "history_rows": 1}},
            "few samples": {**whole, "setup": {**whole["setup"], "samples": 0}},
        }.items():
            with self.subTest(name):
                table, error = self.report(data)
                self.assertEqual(table, "")
                self.assertIsNotNone(error)


class DownloadTests(unittest.TestCase):
    def test_pins_name_an_https_archive_and_a_hash(self):
        for name, pin in json.loads(compare.PINS.read_text()).items():
            self.assertRegex(pin["url"], r"^https://.*\.(dmg|zip)$", name)
            self.assertRegex(pin["sha256"], r"^[0-9a-f]{64}$", name)
            self.assertIn(pin["version"], pin["url"], name)

    def fetch(self, payload, prepare=lambda into: None):
        """Fetch one pinned build that serves `payload`; what was unpacked, what is left, and the error."""
        with tempfile.TemporaryDirectory() as folder:
            pins, into = Path(folder, "pins.json"), Path(folder, "apps")
            pins.write_text(json.dumps({"One": {
                "version": "1", "url": "https://example.invalid/1.dmg", "app": "One.app",
                "sha256": hashlib.sha256(b"the pinned bytes").hexdigest()}}))
            prepare(into)
            with mock.patch.object(compare, "PINS", pins), \
                    mock.patch.object(compare, "download", side_effect=lambda _url, path: path.write_bytes(payload)), \
                    mock.patch.object(compare, "unpack") as unpack, contextlib.redirect_stdout(io.StringIO()):
                try:
                    compare.fetch(types.SimpleNamespace(into=into, release=None, package=None))
                    error = None
                except compare.Failed as failure:
                    error = str(failure)
            return unpack.called, sorted(path.name for path in into.iterdir()), error

    def test_changed_bytes_are_refused_before_anything_is_unpacked(self):
        self.assertEqual(self.fetch(b"the pinned bytes"), (True, [], None))
        unpacked, left, error = self.fetch(b"other bytes")
        self.assertEqual((unpacked, left), (False, []))
        self.assertIn("SHA-256", error)

    def test_a_folder_with_older_builds_is_left_alone(self):
        """Unpacking beside or over an old app could measure the old one."""
        def prepare(into):
            into.mkdir()
            (into / "One.app").write_text("old")

        unpacked, left, error = self.fetch(b"the pinned bytes", prepare)
        self.assertEqual((unpacked, left), (False, ["One.app"]))
        self.assertIn("not empty", error)

    def test_a_release_is_fetched_only_with_the_hash_it_must_have(self):
        pin = compare.release_pin("v1.6.3", "a" * 64)
        self.assertTrue(pin["url"].endswith("/v1.6.3/SonicTerm-v1.6.3-mac-aarch64.dmg"))
        self.assertEqual(pin["sha256"], "a" * 64)
        for tag, digest in (("v1.6.3", None), ("v1.6.3", "abc"), ("main", "a" * 64), ("v1.6.3/../x", "a" * 64)):
            with self.subTest(tag=tag, digest=digest), self.assertRaises(compare.Failed):
                compare.release_pin(tag, digest)

    def fetch_built(self, name="SonicTerm-v1.6.6-mac-aarch64.dmg", tag="v1.6.6", release="v1.6.6", records=1,
                    digest=hashlib.sha256(b"built").hexdigest()):
        """Fetch a package from the folder a build left, and return what was unpacked and the error. The
        folder holds the package `name` and `records` build records of `tag` with the hash `digest`."""
        with tempfile.TemporaryDirectory() as folder:
            pins, package = Path(folder, "pins.json"), Path(folder, "package")
            pins.write_text("{}")
            package.mkdir()
            (package / name).write_bytes(b"built")
            for number in range(records):
                (package / f"{number}.asset.json").write_text(
                    json.dumps({"tag": tag, "asset": {"name": name, "sha256": digest}}))
            unpacked = []
            with mock.patch.object(compare, "PINS", pins), \
                    mock.patch.object(compare, "download", side_effect=AssertionError("it must not download")), \
                    mock.patch.object(compare, "unpack", side_effect=lambda archive, _app, target: unpacked.append(
                        (archive.name, archive.read_bytes(), target.name))), \
                    contextlib.redirect_stdout(io.StringIO()):
                try:
                    compare.fetch(types.SimpleNamespace(into=Path(folder, "apps"), release=release, package=package,
                                                        release_sha256=None))
                except compare.Failed as failure:
                    return unpacked, str(failure)
            return unpacked, None

    def test_a_built_package_is_measured_without_a_download(self):
        """A release compares the files it is about to publish, which no address serves yet."""
        self.assertEqual(self.fetch_built(),
                         ([("SonicTerm-v1.6.6-mac-aarch64.dmg", b"built", "SonicTerm.app")], None))
        name = "SonicTerm-v1.7.0-rc.1-mac-aarch64.dmg"
        self.assertIsNone(self.fetch_built(name, "v1.7.0-rc.1", "v1.7.0-rc.1")[1], "a prerelease is compared too")

    def test_a_built_package_must_be_the_one_its_build_recorded(self):
        """Other bytes, another version or a missing record would compare something that is not published."""
        for reason, changes in {
            "expected SHA-256": {"digest": "a" * 64},
            "needs a tag": {"digest": None},
            "a record of v1.6.5": {"tag": "v1.6.5"},
            "has no SonicTerm-v1.6.6": {"name": "SonicTerm-v1.6.6-mac-x86_64.dmg"},
            "holds 0 build records": {"records": 0},
            "holds 2 build records": {"records": 2},
            "needs --release": {"release": None},
        }.items():
            with self.subTest(reason):
                unpacked, error = self.fetch_built(**changes)
                self.assertEqual(unpacked, [])
                self.assertIn(reason, error)

    def test_the_build_record_is_the_one_the_release_writes(self):
        """The two scripts agree on the record only as long as this reads what the other one wrote."""
        with tempfile.TemporaryDirectory() as folder:
            asset = Path(folder, "SonicTerm-v1.6.6-mac-aarch64.dmg")
            asset.write_bytes(b"built")
            subprocess.run([sys.executable, str(ROOT / "scripts/prepare-release-assets.py"), "fragment",
                            "--tag", "v1.6.6", "--asset", str(asset), "--platform", "macos", "--arch", "aarch64",
                            "--kind", "dmg", "--output", str(Path(folder, "macos-aarch64-dmg.asset.json"))],
                           check=True, timeout=60)
            self.assertEqual(compare.recorded_sha256(Path(folder), "v1.6.6"), hashlib.sha256(b"built").hexdigest())

    def test_a_helper_that_hangs_or_fails_is_reported(self):
        for program in ("import time; time.sleep(30)", "raise SystemExit(3)"):
            with self.assertRaises(compare.Failed):
                compare.helper([sys.executable, "-c", program], timeout_s=1)


def key_record(unit, pressed=True):
    """One `INPUT_RECORD` of a key that types the UTF-16 unit `unit`."""
    return struct.pack("<HxxiHHHHI", windows.KEY_EVENT, pressed, 1, 0, 0, unit, 0)


def size_record(columns, rows):
    return struct.pack("<Hxxhh12x", windows.SIZE_EVENT, columns, rows)


class WindowsTests(unittest.TestCase):
    """The Windows half. What calls Windows itself runs only there."""

    def folder_of(self, folder, *programs):
        app = Path(folder, "app")
        app.mkdir()
        for program in programs:
            (app / program).write_text("not a program")
        return app

    def test_only_pressed_keys_are_an_answer(self):
        """Every key arrives twice, down and up, and a focus event or a resize arrives between them."""
        focus = struct.pack("<Hxxi12x", 0x10, 1)
        records = b"".join([key_record(0x1b), key_record(0x1b, False), focus, size_record(80, 25),
                            key_record(0), key_record(ord("R")), size_record(120, 32)])
        self.assertEqual(windows.parse_input(records), (b"\x1bR", [(80, 25), (120, 32)]))
        # A character beyond the first plane is two units.
        self.assertEqual(windows.parse_input(key_record(0xd83d) + key_record(0xde80))[0], "🚀".encode())
        self.assertEqual(windows.parse_input(b""), (b"", []))

    def test_a_window_put_back_after_a_resize_is_noticed(self):
        """Windows sends no signal, so a resize is found among the input, also when a query dropped it."""
        console, waiting = windows.Console(), []

        def read(_left_s):
            console.sizes += waiting
            waiting.clear()
            return b""

        console.read = read
        waiting += [(80, 25)]
        console.watch_resizes()
        self.assertFalse(console.resized(), "a window may settle before the measurement")
        waiting += [(120, 32)]
        self.assertFalse(console.resized())
        waiting += [(80, 25), (120, 32)]
        console.drop_input()
        self.assertTrue(console.resized())

    def test_every_terminal_gets_the_common_setup_and_the_probe(self):
        """Another font, size, grid or history would be other work. Sizes count different inches."""
        with tempfile.TemporaryDirectory() as folder:
            app = self.folder_of(folder, *windows.EXECUTABLES.values())
            command = ["python", "probe me"]
            argv, extra, binary = windows.launch_plan("SonicTerm candidate", app, Path(folder), command)
            self.assertEqual(argv[1:], ["-e", *command])
            self.assertEqual(set(extra), {"SONICTERM_CONFIG_DIR", "SONICTERM_LOG_DIR"})
            settings = Path(folder, "sonicterm.toml").read_text()
            for line in ("cols = 120", "rows = 32", "scrollback = 8000", 'family = "Consolas"', "size = 14.0"):
                self.assertIn(line, settings)
            (app / "settings").mkdir()
            (app / "settings/state.json").write_text("an earlier window")
            argv, extra, binary = windows.launch_plan("WindowsTerminal", app, Path(folder), command)
            self.assertEqual((argv[1:], extra), (["new-tab", "--", *command], {}))
            self.assertEqual(binary, app / "WindowsTerminal.exe")
            self.assertTrue((app / ".portable").exists(), "its settings must not be the user's")
            self.assertEqual([path.name for path in (app / "settings").iterdir()], ["settings.json"])
            settings = json.loads((app / "settings/settings.json").read_text())
            self.assertEqual((settings["initialCols"], settings["initialRows"]), (120, 32))
            self.assertEqual(settings["profiles"]["defaults"]["historySize"], 8000)
            self.assertEqual(settings["profiles"]["defaults"]["font"], {"face": "Consolas", "size": 10.5})
            self.assertEqual(compare.FONT_LABELS["Windows"], f"{windows.FONT} {windows.FONT_PX} px")
            argv, extra, binary = windows.launch_plan("Rio", app, Path(folder), command)
            self.assertEqual((argv[1:], extra), (["-e", *command], {"RIO_CONFIG_HOME": folder}))
            settings = Path(folder, "config.toml").read_text()
            # Rio opens one column more than it is asked for.
            for line in ("columns = 119", "rows = 32", "scrollback-history-limit = 8000", "size = 14.0",
                         'family = "Consolas"'):
                self.assertIn(line, settings)
            for front_end in (None, "WebGpu"):
                argv, extra, binary = windows.launch_plan("WezTerm", app, Path(folder), command, front_end)
                self.assertEqual(argv[-3:], ["--", *command])
                settings = Path(folder, "wezterm.lua").read_text()
                for part in ("initial_cols = 120", "initial_rows = 32", "scrollback_lines = 8000",
                             'font("Consolas")', "font_size = 10.5"):
                    self.assertIn(part, settings)
                # Only a run that asks for WebGpu may take the software adapter: the default is WezTerm's own.
                self.assertEqual("webgpu_force_fallback_adapter = true" in settings, front_end is not None)
                self.assertEqual('front_end = "WebGpu"' in settings, front_end is not None)
            with self.assertRaisesRegex(compare.Failed, "no launch plan"):
                windows.launch_plan("kitty", app, Path(folder), command)
        with tempfile.TemporaryDirectory() as folder, self.assertRaisesRegex(compare.Failed, "sonicterm-windows"):
            windows.launch_plan("SonicTerm", self.folder_of(folder), Path(folder), [])

    def test_a_release_and_a_pin_name_their_archive_and_hash(self):
        pin = windows.release_pin("v1.6.4", "a" * 64)
        self.assertTrue(pin["url"].endswith("/v1.6.4/SonicTerm-v1.6.4-windows-x86_64.msi"))
        with self.assertRaisesRegex(compare.Failed, "MSI"):
            windows.release_pin("v1.6.4", None)
        for name, pin in json.loads(windows.PINS.read_text()).items():
            self.assertIn(name, windows.EXECUTABLES)
            self.assertRegex(pin["url"], r"^https://.*\.zip$")
            self.assertRegex(pin["sha256"], r"^[0-9a-f]{64}$")
            self.assertIn(pin["version"], pin["url"])

    def test_a_program_that_misstates_its_version_gets_the_pinned_one(self):
        """WezTerm's executable says 1.0.0.0 in every release, which would name no build at all."""
        with tempfile.TemporaryDirectory() as folder:
            app = self.folder_of(folder, *windows.EXECUTABLES.values())
            for name, version in (("WezTerm", "20240203"), ("Rio", "0.6.0")):
                self.assertEqual(windows.app_version(name, app), version)

    def test_an_archive_is_unpacked_to_the_terminals_own_folder(self):
        """An MSI puts the program somewhere below the target; more or less than one is not guessed at."""
        def install(copies):
            def helper(argv, timeout_s):
                self.assertEqual((argv[1], argv[3]), ("/a", "/qn"))
                root = Path(argv[-1].removeprefix("TARGETDIR="))
                for number in range(copies):
                    (root / f"{number}/SonicTerm").mkdir(parents=True)
                    (root / f"{number}/SonicTerm/sonicterm-windows.exe").write_text("not a program")
            return helper

        for copies in (0, 1, 2):
            with self.subTest(copies=copies), tempfile.TemporaryDirectory() as folder, \
                    mock.patch.dict(os.environ, {"SystemRoot": folder}), \
                    mock.patch.object(compare, "helper", side_effect=install(copies)):
                target = Path(folder, "SonicTerm")
                unpack = lambda: windows.unpack(Path(folder, "one.msi"), "sonicterm-windows.exe", target)
                if copies == 1:
                    unpack()
                    self.assertTrue((target / "sonicterm-windows.exe").is_file())
                else:
                    with self.assertRaisesRegex(compare.Failed, f"holds {copies} copies"):
                        unpack()
        with tempfile.TemporaryDirectory() as folder:
            archive = Path(folder, "one.zip")
            with zipfile.ZipFile(archive, "w") as bundle:
                bundle.writestr("terminal-1/WindowsTerminal.exe", "not a program")
            windows.unpack(archive, "terminal-1", Path(folder, "WindowsTerminal"))
            self.assertTrue(Path(folder, "WindowsTerminal/WindowsTerminal.exe").is_file())

    def test_a_file_from_windows_is_reported_on_any_system(self):
        """Its font is Windows', so the file must not be read as one of another setup."""
        data = document([record(), record("WindowsTerminal")], terminals=("SonicTerm", "WindowsTerminal"))
        data["os"], data["setup"]["font"] = "Windows", compare.FONT_LABELS["Windows"]
        with tempfile.TemporaryDirectory() as folder, contextlib.redirect_stdout(io.StringIO()) as printed:
            path = Path(folder, "out.json")
            path.write_text(json.dumps(data))
            compare.report(types.SimpleNamespace(file=path, require_lead=False))
            self.assertIn("test, Windows 1, 120x32 cells, Consolas 14 px", printed.getvalue())
            self.assertNotIn("Ghostty", printed.getvalue())
            path.write_text(json.dumps({**data, "os": "macOS"}))
            with self.assertRaisesRegex(compare.Failed, "another setup"):
                compare.report(types.SimpleNamespace(file=path, require_lead=False))

    @windows_only
    def test_a_programs_version_is_the_text_it_states(self):
        """Its numbers drop a prerelease's suffix. Python's own text differs from its numbers too."""
        self.assertEqual(windows.stated_version(sys.base_prefix + r"\python.exe"), platform.python_version())

    @windows_only
    def test_a_process_is_measured_named_and_ended_by_its_identity(self):
        """The structures and calls match this Windows; an ended child counts as gone although its handle is open."""
        child = subprocess.Popen([sys.executable, "-I", "-c", "import time\nwhile time.process_time() < 0.5: pass\n"
                                                              "time.sleep(60)"])
        try:
            deadline = time.monotonic() + 30
            while (values := windows.usage(child.pid))["cpu_s"] < 0.4 and time.monotonic() < deadline:
                time.sleep(0.05)
            self.assertTrue(0.4 <= values["cpu_s"] < 5, values)
            self.assertTrue(1 << 20 < values["footprint_bytes"] <= values["peak_bytes"] < 1 << 30, values)
            self.assertEqual(values["memory_detail"]["private"], values["footprint_bytes"])
            parent, image = windows.processes()[child.pid]
            self.assertEqual((parent, Path(image).suffix), (os.getpid(), ".exe"))
            windows.end_process(child.pid, values["started"] + 1)
            self.assertIsNone(child.poll(), "another process with that number must live")
            windows.end_process(child.pid, values["started"])
            child.wait(timeout=10)
            with self.assertRaisesRegex(compare.Failed, "gone"):
                windows.usage(child.pid)
        finally:
            child.kill()
            child.wait(timeout=10)

    @windows_only
    def test_the_host_names_its_machine_and_an_executables_version(self):
        self.assertIn("logical processors", windows.machine())
        self.assertRegex(windows.system_version(), r"^\d+\.\d+\.\d+$")
        with tempfile.TemporaryDirectory() as folder:
            app = self.folder_of(folder)
            shutil.copy(sys.executable, app / "WindowsTerminal.exe")
            self.assertTrue(windows.app_version("WindowsTerminal", app).startswith(
                ".".join(map(str, sys.version_info[:2]))))


class WorkflowTests(unittest.TestCase):
    """The comparison workflow, which a release calls and a person can start."""

    def setUp(self):
        self.text = WORKFLOW.read_text(encoding="utf-8")
        self.release = RELEASE_WORKFLOW.read_text(encoding="utf-8")

    def job(self, name):
        """One job of the release workflow."""
        return re.split(r"\n  (?=[a-z][a-z0-9_-]*:\n)", self.release.split(f"\n  {name}:\n", 1)[1], maxsplit=1)[0]

    def test_only_a_release_or_a_person_starts_it(self):
        """The runs hold a Mac that CI needs, so no push, label or schedule starts one by itself."""
        triggers = self.text.split("\non:\n", 1)[1].split("\npermissions:", 1)[0]
        names = [line.strip() for line in triggers.splitlines() if line.startswith("  ") and line[2] != " "]
        self.assertEqual(names, ["workflow_call:", "workflow_dispatch:"])
        self.assertIn("permissions:\n  contents: read\n", self.text)
        for text in (self.text, self.release):
            self.assertNotIn("timeout-minutes", text)

    def test_every_run_measures_the_same_and_must_lead(self):
        """Both systems share one job, which has no condition that could skip it or let it pass."""
        self.assertEqual(self.text.count("runs-on:"), 1)
        self.assertIn("runs-on: ${{ inputs.system == 'windows' && 'windows-latest' || 'macos-15' }}\n", self.text)
        self.assertEqual(re.findall(r"(?m)^ +if: (.+)$", self.text), ["inputs.package != ''", "always()"])
        self.assertNotIn("continue-on-error", self.text)
        self.assertIn("BLOCKS: ${{ inputs.blocks || '10' }}\n", self.text)
        self.assertEqual(self.text.count("report --require-lead"), 1)
        self.assertIn("defaults:\n  run:\n    shell: bash\n", self.text, "this shell fails a pipe whose first command fails")
        # The numbers reach the summary before the exit status decides, and the raw file is kept either way.
        self.assertIn('| tee -a "$GITHUB_STEP_SUMMARY"', self.text)
        self.assertLess(self.text.index("--require-lead"), self.text.index("if: always()"))
        # A comparison started by hand must not cancel the waiting one of a release, which would stop the release.
        self.assertIn("group: terminal-comparison-${{ inputs.package != '' && github.run_id || 'by-hand' }}-", self.text)
        self.assertIn("${{ github.run_attempt }}", self.text, "a repeated job must not replace the first result")

    def test_every_pinned_terminal_runs_or_is_named_as_left_out(self):
        """The summary must account for each terminal, and a release needs those its lead is judged against."""
        branch = self.text.split('if [ "$SYSTEM" = windows ]; then\n            #', 1)[1]
        on_windows, on_a_mac = branch.split("          fi\n", 1)[0].split("          else\n")
        for lines, pins, others in ((on_windows, windows.PINS, ["Alacritty"]), (on_a_mac, compare.PINS, [])):
            loop = lines.split("for name in ", 1)[1].split(";", 1)[0].split()
            self.assertEqual(tuple(loop), compare.LEAD_TERMINALS["Windows" if pins == windows.PINS else "macOS"])
            for name in (*json.loads(pins.read_text()), *others):
                self.assertNotEqual(name in loop, f'--left-out "{name}=' in lines, name)

    def test_a_release_is_published_only_after_it_leads_on_both_systems(self):
        """Each comparison takes the package its build uploaded, and publishing waits for both."""
        for name, build, system, package in (("compare-macos", "build-mac-aarch64", "macos", "macos-packaged-aarch64"),
                                             ("compare-windows", "build-windows", "windows", "release-assets-windows")):
            job = self.job(name)
            self.assertIn(f"    needs: [{build}]\n    uses: ./.github/workflows/terminal-comparison.yml\n", job)
            given = dict(re.findall(r"(?m)^      ([a-z]+): (.+)$", job.split("    with:\n", 1)[1]))
            self.assertEqual(given, {"release": "${{ github.ref_name }}", "system": system, "package": package})
            self.assertIn(f"          name: {package}\n", self.job(build))
            self.assertIn(".asset.json\n", self.job(build).split(f"          name: {package}\n", 1)[1])
            self.assertNotRegex(job, r"(?m)^    (?:if|permissions|continue-on-error):")
        publish = self.job("publish")
        self.assertIn("    needs: [package-mac, build-windows, package-linux, compare-macos, compare-windows]\n", publish)
        # A condition such as always() would publish after a failed comparison.
        self.assertNotRegex(publish, r"(?m)^    if:")


if __name__ == "__main__":
    unittest.main(verbosity=2)
