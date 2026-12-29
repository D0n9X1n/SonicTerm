#!/usr/bin/env python3
"""Offline contracts of the terminal comparison. No window opens: a pseudo-terminal stands in for one."""

from __future__ import annotations

import argparse
import contextlib
import copy
import hashlib
import importlib.util
import io
import itertools
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import signal
import struct
import subprocess
import sys
import tempfile
import time
import types
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts/terminal-compare.py"
# The tool finds itself by this name, so each test file needs its own.
SPEC = importlib.util.spec_from_file_location("terminal_compare_for_its_tests", SCRIPT)
compare = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = compare
SPEC.loader.exec_module(compare)
rules = compare.release_rules()
# The other tests pin the macOS half, wherever they run.
compare.host = lambda: compare
posix_only = unittest.skipIf(os.name == "nt", "a pseudo-terminal needs a POSIX host")


def record(terminal="SonicTerm", block=0, speed_mib_s=100, version="1.6.4"):
    """A valid record of `terminal` that read every case at `speed_mib_s`."""
    cases = {}
    for case in compare.workload.CASES:
        size, digest = compare.payload_facts(case, 1)
        elapsed_ns = int(size / 1048576 * 1e9 / speed_mib_s)
        cases[case] = {"bytes": size, "sha256": digest, "cpu_s": 0.01,
                       "writes_ns": [elapsed_ns] * compare.workload.WRITES}
    return {"schema": compare.SCHEMA, "terminal": terminal, "version": version, "block": block,
            "startup_ms": 200.0, "replies_ns": [100_000] * 100, "cases": cases, "idle_cpu_percent": 0.1, "rest_cpu_percent": 0.05,
            "end_footprint_bytes": 1 << 27, "peak_footprint_bytes": 1 << 28, "grid": [120, 32]}


def document(records, problems=(), terminals=("SonicTerm", "kitty"), blocks=1):
    return {"schema": compare.SCHEMA, "machine": "test", "system": "1", "terminals": list(terminals),
            "blocks": blocks, "records": records, "problems": list(problems),
            "setup": {"grid": [120, 32], "font": "Menlo 13", "history_rows": 8000, "mib": 1, "samples": 100, "idle_s": 4.0,
                      "rest_after_s": 16}}


def fake_app(folder, executable="fake", version="v1.2.3"):
    """An inert bundle whose executable is an ordinary file."""
    app = Path(folder, "Fake.app")
    (app / "Contents/MacOS").mkdir(parents=True)
    (app / "Contents/MacOS/fake").write_text("not a program")
    (app / "Contents/Info.plist").write_bytes(plistlib.dumps(
        {"CFBundleExecutable": executable, "CFBundleShortVersionString": version}))
    return app


class PercentileTests(unittest.TestCase):
    def test_percentile_is_a_measured_value(self):
        self.assertEqual(compare.percentile(range(1, 101), 50), 50)
        self.assertEqual(compare.percentile(range(1, 101), 99), 99)
        self.assertEqual(compare.percentile([7], 99), 7)


@posix_only
class ProbeTests(unittest.TestCase):
    """The real probe in a pseudo-terminal whose other end answers as each case needs."""

    def drive(self, answer=lambda count, cell: cell, resizes=None, acknowledge=True, resize_before_memory=(),
              pixels_after_s=0.0):
        """Run one probe. `answer` maps the query count and its cell to the reported cell, or None;
        `resizes` maps a query count to the widths the window takes before that answer. The terminal knows
        the size of a cell in pixels `pixels_after_s` seconds after it starts the probe."""
        import fcntl
        import pty
        import termios

        def resize(columns, cell_px=8):
            fcntl.ioctl(terminal, termios.TIOCSWINSZ, struct.pack("HHHH", 32, columns, columns * cell_px, 32 * cell_px))

        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder, "probe.json")
            argv = [sys.executable, "-I", str(SCRIPT), "probe", "--out", str(out), "--block", "1",
                    "--samples", "100", "--mib", "1", "--idle-s", "0.01", "--rest-after-s", "0.02", "--settle-s", "0", "--linger-s", "0"]
            # A forked pseudo-terminal controls its session, so a resize signals the probe as a window does.
            child, terminal = pty.fork()
            if child == 0:
                os.execv(sys.executable, argv)
            pixels_at = time.monotonic() + pixels_after_s if pixels_after_s else None
            resize(120, 0 if pixels_at else 8)
            os.set_blocking(terminal, False)
            pending, count, status, deadline = b"", 0, None, time.monotonic() + 60
            query = re.compile(rb"\x1b\[(\d+);(\d+)H\x1b\[6n")
            try:
                while status is None and time.monotonic() < deadline:
                    ended, code = os.waitpid(child, os.WNOHANG)
                    status = code if ended else None
                    if pixels_at and time.monotonic() >= pixels_at:
                        pixels_at = resize(120)
                    if acknowledge:
                        for marker in Path(folder).glob("probe.json.*-*"):
                            if marker.suffix != ".seen":
                                if marker.name.endswith("memory-end") and not Path(f"{marker}.seen").exists():
                                    for columns in resize_before_memory:
                                        resize(columns)
                                        time.sleep(0.05)
                                Path(f"{marker}.seen").touch()
                    with contextlib.suppress(BlockingIOError, OSError):
                        # A read returns little at a time, and looking for markers after each would take most of the test.
                        for _ in range(256):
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
            self.assertEqual(len(entry["writes_ns"]), compare.workload.WRITES, case)

    def test_a_window_resized_after_the_start_is_not_measured(self):
        """The record would claim a grid the run did not keep, even when the window was put back."""
        for resizes in ({5: [80]}, {5: [80, 120]}, {104: [80, 120]}):
            with self.subTest(resizes=resizes):
                self.assertIn("grid changed", self.drive(resizes=resizes)["error"])
        # Memory is read last, and a resize changes it as well.
        self.assertIn("grid changed", self.drive(resize_before_memory=(80, 120))["error"])

    def test_a_pixel_size_that_arrives_late_does_not_spoil_the_run(self):
        """A terminal may start the program before its window knows the size of a cell. The system reports that
        size as a resize, so the probe waits for it before it watches."""
        self.assertNotIn("error", self.drive(pixels_after_s=1))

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


class MeasureTests(unittest.TestCase):
    def test_each_case_starts_in_its_modes_and_leaves_none_behind(self):
        """The next case, and the memory read at the end, would otherwise meet margins or another screen."""
        writes, asked = [], []

        class Answering:
            """A console whose terminal answers each cursor query with the cell it asks about."""
            def write(self, data):
                writes.append(bytes(data))
                asked[:] = re.findall(rb"\x1b\[(\d+);(\d+)H\x1b\[6n\Z", data[-32:])

            def read(self, _left_s):
                return b"\x1b[%s;%sR" % asked[0]

            def size(self):
                return compare.COLS, compare.ROWS

            def resized(self):
                return False

            def settled(self):
                return True

            drop_input = watch_resizes = request_grid = lambda self: None

        args = types.SimpleNamespace(out="unused", settle_s=0, samples=0, idle_s=0, rest_after_s=0, block=7, mib=1)
        with mock.patch.object(compare, "mark"), mock.patch.object(compare.time, "sleep"):
            cases = compare.measure(args, Answering())["cases"]
        self.assertEqual(list(cases), [*compare.workload.CASES[7:], *compare.workload.CASES[:7]])
        stage = 3 + 2 * compare.workload.WRITES
        rest = writes[-stage * len(cases):]
        for number, case in enumerate(cases):
            enter, warm_up, *turns, leave = rest[stage * number:stage * (number + 1)]
            homes, outputs = turns[::2], turns[1::2]
            self.assertEqual((enter, leave), (compare.workload.enter(case), compare.workload.leave(case)))
            self.assertEqual(homes, [b"\x1b[H"] * compare.workload.WRITES)
            output = compare.workload.payload(case, compare.workload.size_bytes(case, 1))
            self.assertTrue(all(sent.startswith(output) and sent.endswith(compare.QUERY) for sent in outputs), case)
            self.assertLessEqual(len(warm_up), len(outputs[0]))


    def test_idle_is_measured_again_after_the_cursor_rests(self):
        """The wait counts from the last output, and each of the two spans lasts `idle_s`."""
        for idle_s, rest_after_s, wanted in ((4, 16, [4, 12, 4]), (20, 16, [20, 0, 20])):
            steps = []
            with mock.patch.object(compare, "mark", lambda _out, name: steps.append(name)), \
                    mock.patch.object(compare.time, "sleep", steps.append):
                compare.measure_idle(types.SimpleNamespace(out="unused", idle_s=idle_s, rest_after_s=rest_after_s))
            self.assertEqual(steps, ["idle-start", wanted[0], "idle-end", wanted[1], "rest-start", wanted[2], "rest-end"])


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
        keys = [f"{case}-{edge}" for case in (*compare.workload.CASES, "idle", "rest") for edge in ("start", "end")]
        stages = {key: {"cpu_s": index * 0.5, "at_s": index * 2.0} for index, key in enumerate(keys)}
        compare.add_cpu(sample, stages)
        self.assertEqual({case["cpu_s"] for case in sample["cases"].values()}, {0.5})
        self.assertEqual((sample["idle_cpu_percent"], sample["rest_cpu_percent"]), (25.0, 25.0))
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
            "time": lambda entry: entry["cases"]["plain"].update(writes_ns=[0] * compare.workload.WRITES),
            "a write missing": lambda entry: entry["cases"]["plain"]["writes_ns"].pop(),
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
            args = argparse.Namespace(app=["SonicTerm=/one", "kitty=/two"], blocks=2, samples=100, mib=1, idle_s=4.0, rest_after_s=16,
                                      out=out, pause_s=0, wezterm_front_end=None,
                                      left_out=["Ghostty=not here"])
            with mock.patch.object(compare, "run_one", side_effect=run_one), \
                    mock.patch.object(compare, "machine", return_value="chip"), \
                    contextlib.redirect_stdout(io.StringIO()):
                compare.run(args)
                data = json.loads(out.read_text())
                self.assertEqual([len(data["records"]), len(data["problems"])], [2, 2])
                self.assertEqual(data["left_out"], {"Ghostty": "not here"})
                compare.table().check_document(data)
                args.app.append("kitty=/three")
                with self.assertRaises(compare.Failed):
                    compare.run(args)

    def measured(self, slower, blocks=5, terminals=("SonicTerm", compare.PREVIOUS, "kitty")):
        """The file of a run in which SonicTerm's output takes twice as long in the blocks `slower`."""
        def run_one(name, _app, block, _args):
            return record(name, block, 50 if name == "SonicTerm" and block in slower else 100)

        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder, "out.json")
            args = argparse.Namespace(app=[f"{name}=/one" for name in terminals], blocks=blocks, samples=100, mib=1, idle_s=4.0, rest_after_s=16, out=out,
                                      pause_s=0, wezterm_front_end=None, left_out=[])
            with mock.patch.object(compare, "run_one", side_effect=run_one), \
                    mock.patch.object(compare, "machine", return_value="chip"), \
                    contextlib.redirect_stdout(io.StringIO()):
                compare.run(args)
            return json.loads(out.read_text())

    def test_only_a_suspected_loss_adds_five_rounds_of_both_builds(self):
        """An ordinary comparison stays at five, and the other terminals have no part in this question."""
        data = self.measured(slower=range(5))
        added = [(entry["terminal"], entry["block"]) for entry in data["records"][15:]]
        self.assertEqual(sorted(added), sorted((name, block) for name in ("SonicTerm", compare.PREVIOUS) for block in range(5, 10)))
        self.assertEqual(data["added_blocks"], 5)
        self.assertIn("Output speed, plain (MiB/s)", data["suspected"])
        compare.table().check_document(data)
        with self.assertRaises(compare.Failed):
            compare.table().check_document({**data, "records": data["records"][:-1]})
        for ordinary in (self.measured(slower=range(3)), self.measured(slower=range(4), blocks=4),
                         self.measured(slower=range(10), blocks=10), self.measured(range(5), terminals=("SonicTerm", "kitty"))):
            self.assertEqual((ordinary["added_blocks"], ordinary["suspected"]), (0, []))
            self.assertEqual(len(ordinary["records"]), len(ordinary["terminals"]) * ordinary["blocks"])

    def test_empty_or_endless_settings_are_refused(self):
        for text in ("0", "-1", "nan", "inf"):
            with self.subTest(text), self.assertRaises(argparse.ArgumentTypeError):
                compare.positive(text)
        with self.assertRaises(argparse.ArgumentTypeError):
            compare.at_least(1)("0")


class ReportTests(unittest.TestCase):
    def report(self, data, require_lead=None):
        """What `report` prints and its error, by default without the terminals and blocks of a release."""
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder, "data.json")
            path.write_text(json.dumps(data))
            output = io.StringIO()
            try:
                with contextlib.redirect_stdout(output):
                    compare.table().report(types.SimpleNamespace(file=path, require_lead=require_lead))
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
        # A second idle row would change who leads a release, so the later figure stands below the table.
        self.assertIn("Idle CPU covers 4 s right after output", table)
        self.assertIn("from 16 s after output, which is not ranked: SonicTerm 0.05% (0.05–0.05), kitty 0.05%", table)
        self.assertIn("Valid runs out of 2: SonicTerm 2, kitty 1. Failed runs: 1.", table)
        self.assertIn("1 MiB per output case and half of that for fullscreen, region, controls, combining, strings, "
                      "images, each sent 3 times in a row.", table)
        self.assertIn("kitty, block 1: the grid is 80x24", table)

    def test_speed_is_the_median_write_and_the_processor_time_covers_every_write(self):
        """The first write of a case is often the slowest, and `cpu_s` spans all of them."""
        entry = record()
        plain = entry["cases"]["plain"]
        plain["writes_ns"] = [900_000_000, 100_000_000, 200_000_000]
        figures = compare.table().figures(entry)
        self.assertAlmostEqual(figures["Output speed, plain (MiB/s)"][0], plain["bytes"] / 1048576 / 0.2)
        sent_mib = sum(case["bytes"] for case in entry["cases"].values()) * 3 / 1048576
        self.assertAlmostEqual(figures["CPU per MiB of output (ms)"][0], 10 * len(entry["cases"]) / sent_mib)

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
        """The same check on fewer terminals and blocks than a release needs, which keeps the fixtures short.
        The previous release measures the same as this one unless the comparison says otherwise."""
        small = {"LEAD_TERMINALS": {"macOS": ("SonicTerm", compare.PREVIOUS, "kitty")}, "LEAD_BLOCKS": 1,
                 "pinned_previous": lambda system: "v1.6.4"}
        if compare.PREVIOUS not in data["terminals"]:
            own = {entry["block"]: entry for entry in data["records"] if entry["terminal"] == "SonicTerm"}
            before = [{**own.get(block, record(block=block)), "terminal": compare.PREVIOUS}
                      for block in range(data["blocks"])]
            data = {**data, "records": data["records"] + before, "terminals": [*data["terminals"], compare.PREVIOUS]}
        with mock.patch.multiple(rules, **small):
            return self.report(data, require_lead="v1.6.4")

    def against_previous(self, worse_blocks=5, worse_later=5, **changes):
        """A comparison SonicTerm leads, in whose first `worse_blocks` rounds its record gets `changes`. Five more
        rounds of both builds follow, `worse_later` of them with the changes too, or none if that is None."""
        speeds = {"SonicTerm": 100, compare.PREVIOUS: 100, "kitty": 10}
        later = 0 if worse_later is None else 5
        records = [record(name, block, speed) for block in range(5 + later)
                   for name, speed in speeds.items() if block < 5 or name != "kitty"]
        for entry in records:
            entry["startup_ms"] = 900.0 if entry["terminal"] == "kitty" else entry["startup_ms"]
            if entry["terminal"] == "SonicTerm" and (
                    entry["block"] < worse_blocks if entry["block"] < 5 else entry["block"] < 5 + worse_later):
                entry |= {key: change(entry[key]) for key, change in changes.items()}
        names = ("SonicTerm", compare.PREVIOUS, "kitty")
        return self.small_lead({**document(records, terminals=names, blocks=5), "added_blocks": later,
                                "suspected": ["a row"] if later else []})

    def test_a_row_that_got_clearly_worse_stops_a_release_that_still_leads(self):
        """Each change costs at most the row it is in, so counting best rows alone would publish all of them."""
        def slower_output(cases):
            return {case: {**entry, "writes_ns": [value * 2 for value in entry["writes_ns"]]} for case, entry in cases.items()}

        for row, changes in (
            ("Start to program running (ms)", {"startup_ms": lambda value: value * 1.5}),
            ("Idle query reply, p99 (ms)", {"replies_ns": lambda values: values[:-5] + [value * 10 for value in values[-5:]]}),
            ("Lifetime peak memory (MiB)", {"peak_footprint_bytes": lambda value: value * 2}),
            ("Output speed, color (MiB/s)", {"cases": slower_output}),
        ):
            with self.subTest(row):
                table, error = self.against_previous(**changes)
                self.assertIn("which **stops the release**", table)
                self.assertRegex(error, r"^clearly worse than the previous release: .*" + re.escape(row))
                # A slow machine can explain some rounds, so they are reported and decide nothing.
                for later, counted in (None, "3 of 5"), (4, "7 of 10"):
                    table, error = self.against_previous(3, later, **changes)
                    self.assertIsNone(error)
                    self.assertIn(f"- {row}: ", table)
                    self.assertIn(f"so in {counted} blocks, which can be chance", table)
                    self.assertIn(f"| {row} | ", table)

    def slower(self, factor):
        """A change that makes every output take `factor` times as long."""
        return {"cases": lambda cases: {case: {**entry, "writes_ns": [value * factor for value in entry["writes_ns"]]}
                                        for case, entry in cases.items()}}

    def test_ten_rounds_decide_and_spare_a_round_or_two(self):
        """Five rounds alone would refuse builds that did not change: chance fills five rounds far more often than ten."""
        for factor, worse_later, stopped in ((2, 5, True), (2, 3, True), (2, 2, False), (1.15, 4, True), (1.15, 3, False)):
            with self.subTest(factor=factor, worse_later=worse_later):
                table, error = self.against_previous(5, worse_later, **self.slower(factor))
                self.assertEqual("clearly worse" in (error or ""), stopped, table)
                self.assertIn(f"| {5 + worse_later} of 10 blocks |", table)

    def test_a_loss_that_five_rounds_suspect_stays_open_until_five_more_ran(self):
        """A file without them must neither pass nor be called a loss."""
        for factor, worse_blocks, suspected in ((2, 5, True), (2, 4, True), (2, 3, False), (1.15, 5, True), (1.15, 4, False)):
            with self.subTest(factor=factor, worse_blocks=worse_blocks):
                table, error = self.against_previous(worse_blocks, None, **self.slower(factor))
                self.assertEqual("needs 5 more rounds of both builds" in (error or ""), suspected, table)
                self.assertNotIn("clearly worse", error or "")
                self.assertEqual("which five more rounds must decide" in table, suspected, table)

    def test_the_added_rounds_are_reported_and_change_nothing_else(self):
        """The other terminals did not run in them, so the table and the lead rest on the first five alone."""
        table, error = self.against_previous(5, 0, **self.slower(2))
        self.assertIsNone(error)
        self.assertIn("\nFive rounds suspected a loss since the previous release in a row, so 5 more rounds of only SonicTerm "
                      "and SonicTerm previous followed. All 10 decide about losses; the table above has the first 5.\n", table)
        self.assertIn("| **50** (50–50) | 100 (100–100) | 10 (10–10) |", self.plain_row(table))
        self.assertIn("Valid runs out of 5: SonicTerm 5, SonicTerm previous 5, kitty 5. Failed runs: 0.", table)
        self.assertNotIn("more rounds", self.against_previous(0, None)[0])

    def test_a_small_loss_or_any_gain_does_not_stop_a_release(self):
        """Two builds of the same code differ by a few percent, and an idle one by a share of nearly nothing."""
        for changes in ({}, {"startup_ms": lambda value: value * 1.2}, {"startup_ms": lambda value: value / 9},
                        {"idle_cpu_percent": lambda value: value + 0.2}):
            table, error = self.against_previous(worse_later=None, **changes)
            self.assertIsNone(error)
            self.assertIn("by more than the limit: no row.", table)

    def test_the_previous_release_is_no_rival(self):
        """It would share or take most of SonicTerm's best rows, and no version could ever lead."""
        records = [record("SonicTerm", 0, 100), record(compare.PREVIOUS, 0, 105), record("kitty", 0, 50)]
        data = document(records, terminals=("SonicTerm", compare.PREVIOUS, "kitty"))
        table, error = self.small_lead(data)
        self.assertIsNone(error)
        self.assertIn("| **100** (100–100) | 105 (105–105) | 50 (50–50) |", self.plain_row(table))
        self.assertIn("Best rows out of 18: SonicTerm 18, kitty 7.", table)

    def test_the_newest_published_release_must_be_the_pinned_one(self):
        """An older pin would hide a loss made in between, and both systems need the same one."""
        version = json.loads(compare.PINS.read_text())[compare.PREVIOUS]["version"]
        compare.previous(types.SimpleNamespace(tag=version))
        with self.assertRaisesRegex(compare.Failed, f"pins SonicTerm previous {version}; .* is v9.9.9"):
            compare.previous(types.SimpleNamespace(tag="v9.9.9"))
        # A version changed without its download would compare with an older build under a new name.
        with tempfile.TemporaryDirectory() as folder:
            for pins in compare.PINS, compare.PINS.with_name("terminal_compare_windows.json"):
                changed = json.loads(pins.read_text())
                changed[compare.PREVIOUS]["version"] = "v9.9.9"
                Path(folder, pins.name).write_text(json.dumps(changed))
            with mock.patch.object(compare, "PINS", Path(folder, compare.PINS.name)), \
                    self.assertRaisesRegex(compare.Failed, "calls SonicTerm previous v9.9.9 but downloads .*/" + version):
                compare.previous(types.SimpleNamespace(tag="v9.9.9"))

    def test_a_comparison_of_other_builds_is_refused(self):
        """An app that is not the version its column claims proves nothing about the release."""
        for own, before in ("1.6.3", "1.6.4"), ("1.6.4", "1.6.3"):
            records = [record("SonicTerm", version=own), record(compare.PREVIOUS, version=before),
                       record("kitty", speed_mib_s=50)]
            error = self.small_lead(document(records, terminals=[entry["terminal"] for entry in records]))[1]
            self.assertIn("is 1.6.3, but this comparison is about v1.6.4", error)

    def test_another_terminals_failure_hides_no_loss(self):
        """A round that a rival failed still has both builds of SonicTerm, and only their own runs may be missing."""
        def changed(data, failed, name):
            lost = [entry for entry in data["records"] if entry["terminal"] == name and entry["block"] in failed]
            problems = [{"terminal": name, "block": entry["block"], "error": "timeout"} for entry in lost]
            return {**data, "records": [entry for entry in data["records"] if entry not in lost], "problems": problems}

        with mock.patch.object(self, "small_lead", side_effect=lambda data: data):
            worse = self.against_previous(peak_footprint_bytes=lambda value: value * 2)
            same = self.against_previous(worse_later=None)
        self.assertIn("clearly worse", self.small_lead(changed(worse, {0, 3}, "kitty"))[1])
        self.assertIsNone(self.small_lead(changed(same, {0, 3}, "kitty"))[1])
        self.assertIsNone(self.small_lead(changed(same, {0}, compare.PREVIOUS))[1])
        self.assertIn("too few blocks have both builds", self.small_lead(changed(same, {0, 1}, compare.PREVIOUS))[1])
        self.assertIn("clearly worse", self.small_lead(changed(worse, {7}, compare.PREVIOUS))[1])
        self.assertIn("too few blocks have both builds", self.small_lead(changed(worse, {7, 8}, compare.PREVIOUS))[1])

    def test_a_row_may_be_worse_by_exactly_its_limit(self):
        """Rounding must not turn the largest loss that is allowed into a refusal, in either direction."""
        for label, limit in rules.LIMITS.items():
            for smaller in (True,) if label == "Idle CPU" else (True, False):
                for old in (0.1, 3.0, 115.0):
                    if label == "Idle CPU":
                        old += 1.0  # Below that, its own limit in points decides.
                    sign = 1 if smaller else -1
                    self.assertFalse(rules.beyond(label, smaller, old * (1 + sign * limit), old), (label, old))
                    self.assertTrue(rules.beyond(label, smaller, old * (1 + sign * (limit + 1e-6)), old), (label, old))
        self.assertFalse(rules.beyond("Idle CPU (%)", True, 0.25, 0.0))
        self.assertTrue(rules.beyond("Idle CPU (%)", True, 0.26, 0.0))

    def test_every_two_terminals_are_neighbours_equally_often(self):
        """What one app leaves behind, such as a warm machine, must not always meet the same one. A release has
        as many rounds as terminals, so this holds after that many."""
        for count in (2, 3, 4, 5):
            names = list("abcde"[:count])
            orders = [compare.order_of(names, block) for block in range(2 * count)]
            self.assertEqual([order[0] for order in orders[:count]], names)
            for place in range(count):
                self.assertEqual(sorted(order[place] for order in orders[:count]), names, "each has each place once")
            follows = [[pair for order in part for pair in zip(order, order[1:])] for part in (orders[:count], orders)]
            for first, second in itertools.combinations(names, 2):
                self.assertEqual(sum(set(pair) == {first, second} for pair in follows[0]), 2, (first, second))
                self.assertEqual(follows[1].count((first, second)), follows[1].count((second, first)))

    def test_a_lead_needs_every_terminal_and_block_of_a_release(self):
        """A rival that is not in the file at all looks beaten: here the missing one is best in every row."""
        builds = {compare.PREVIOUS: rules.pinned_previous("macOS").removeprefix("v")}
        for system, names in rules.LEAD_TERMINALS.items():
            def comparison(taking_part, blocks=5):
                records = [record(name, block, {"SonicTerm": 100, compare.PREVIOUS: 100, names[-1]: 200}.get(name, 50),
                                  builds.get(name, "1.6.4"))
                           for name in taking_part for block in range(blocks)]
                data = {**document(records, terminals=taking_part, blocks=blocks), "os": system}
                return {**data, "setup": compare.setup_of(100, 1, system, 4.0, 16)}

            with self.subTest(system):
                self.assertIn("does not lead", self.report(comparison(names), require_lead="v1.6.4")[1])
                self.assertIn(f"needs {names[-1]} in", self.report(comparison(names[:-1]), require_lead="v1.6.4")[1])
                with mock.patch.dict(rules.LEAD_TERMINALS, {system: names[:-1]}):
                    self.assertIsNone(self.report(comparison(names[:-1]), require_lead="v1.6.4")[1])
                    table, error = self.report(comparison(names[:-1], blocks=4), require_lead="v1.6.4")
                self.assertIn("too few", error)
                # Someone who tries a short comparison still sees the counts.
                self.assertIn("Best rows out of 18: SonicTerm 18", table)

    def test_a_lead_in_most_rows_passes_and_still_names_the_lost_ones(self):
        """The two reply rows are lost, eleven output rows are won and the other five are shared."""
        table, error = self.lead(record("kitty", speed_mib_s=50), replies_ns=[200_000] * 100)
        self.assertIsNone(error)
        self.assertIn("\nBest rows out of 18: SonicTerm 16, kitty 7.\n", table)
        self.assertIn("- Idle query reply, p50 (ms): SonicTerm 0.2, kitty 0.1\n", table)
        self.assertEqual(table.count("\n- "), 2, table)
        self.assertIn("**SonicTerm leads, and no row is clearly worse", table)

    def test_a_tie_or_a_deficit_in_best_rows_fails_with_the_numbers_shown(self):
        """A release may not go out level with another terminal, and the reason must be readable."""
        slower_start = {"startup_ms": 300.0}
        faster_idle = {"idle_cpu_percent": 0.05}
        for name, other, changes, counts in (
            ("every row shared", record("kitty"), {}, "SonicTerm 18, kitty 18"),
            ("one row each", {**record("kitty"), **faster_idle}, {"startup_ms": 100.0}, "SonicTerm 17, kitty 17"),
            ("behind", record("kitty"), slower_start, "SonicTerm 17, kitty 18"),
        ):
            with self.subTest(name):
                table, error = self.lead(other, **changes)
                self.assertIn("does not lead", error)
                self.assertIn(f"Best rows out of 18: {counts}.", table)
                self.assertIn("| Output speed, plain (MiB/s) |", table)
                self.assertIn("**SonicTerm does not lead:** it must be best in more rows than kitty.", table)

    def test_the_lead_is_over_every_other_terminal(self):
        """Being ahead of one terminal is not enough when another one is ahead of SonicTerm."""
        table, error = self.lead(record("kitty", speed_mib_s=50), record("Ghostty", speed_mib_s=200))
        self.assertIn("does not lead", error)
        self.assertIn("Best rows out of 18: SonicTerm 7, kitty 7, Ghostty 18.", table)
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
            names = rules.LEAD_TERMINALS["macOS"]
            before = rules.pinned_previous("macOS").removeprefix("v")
            records = [record(name, block, version=before if name == compare.PREVIOUS else "1.6.4")
                       for name in names for block in range(rules.LEAD_BLOCKS)]
            path.write_text(json.dumps(document(records, terminals=names, blocks=rules.LEAD_BLOCKS)))
            for options, status in ((), 0), (("--require-lead", "v1.6.4"), 1):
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


if __name__ == "__main__":
    unittest.main(verbosity=2)
