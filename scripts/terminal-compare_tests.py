#!/usr/bin/env python3
"""Offline contracts of the terminal comparison: its workload, its records, its table and its workflow."""

from __future__ import annotations

import contextlib
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import plistlib
import tempfile
import types
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github/workflows/terminal-comparison.yml"
SPEC = importlib.util.spec_from_file_location("terminal_compare", ROOT / "scripts/terminal-compare.py")
compare = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(compare)


def record(terminal, block, speed_mib_s=100):
    """A valid record of `terminal` that read every case at `speed_mib_s`."""
    cases = {case: {"bytes": 1048576, "elapsed_ns": int(1e9 / speed_mib_s), "cpu_s": 0.01}
             for case in compare.CASES}
    return {"terminal": terminal, "version": "1", "block": block, "startup_ms": 200.0,
            "replies_ns": [100_000] * 100, "cases": cases, "idle_cpu_percent": 0.1,
            "end_footprint_bytes": 1 << 27, "peak_footprint_bytes": 1 << 28}


def document(records, problems=()):
    return {"machine": "test", "system": "1", "records": records, "problems": list(problems),
            "setup": {"grid": [120, 32], "font": "Menlo 13", "history_rows": 10000, "mib": 1, "samples": 100}}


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


class LaunchTests(unittest.TestCase):
    def test_every_terminal_gets_the_common_setup_and_the_probe(self):
        """A terminal left at another font, grid or history would be compared on different work."""
        names = ["SonicTerm", *json.loads(compare.PINS.read_text())]
        for name in names:
            with self.subTest(name), tempfile.TemporaryDirectory() as folder:
                app, scratch = Path(folder, "Fake.app"), Path(folder, "scratch")
                (app / "Contents").mkdir(parents=True)
                scratch.mkdir()
                (app / "Contents/Info.plist").write_bytes(plistlib.dumps({"CFBundleExecutable": "fake"}))
                argv, extra, binary = compare.launch_plan(name, app, scratch, ["python3", "probe me"])
                files = "\n".join(path.read_text() for path in scratch.iterdir())
                given = " ".join(argv) + files
                self.assertIn("probe me", given)
                self.assertIn(compare.FONT, given)
                self.assertIn("20000000" if name == "Ghostty" else str(compare.HISTORY_ROWS), given)
                self.assertTrue(binary.is_relative_to(app))
                if name == "SonicTerm":
                    self.assertEqual(set(extra), {"SONICTERM_CONFIG_DIR", "SONICTERM_LOG_DIR"})

    def test_the_callers_terminal_and_color_settings_do_not_leak(self):
        outer = {"TERM_PROGRAM": "Other", "NO_COLOR": "1", "KITTY_WINDOW_ID": "1", "PATH": "/bin"}
        with mock.patch.dict(os.environ, outer, clear=True):
            self.assertEqual(compare.clean_environment(), {"PATH": "/bin"})


class RecordTests(unittest.TestCase):
    def test_cpu_time_needs_a_sample_at_both_ends(self):
        """A lost mark would otherwise count another stage's CPU time."""
        sample = record("SonicTerm", 0)
        keys = [f"{case}-{edge}" for case in (*compare.CASES, "idle") for edge in ("start", "end")]
        stages = {key: {"cpu_s": index * 0.5, "at_s": index * 2.0} for index, key in enumerate(keys)}
        compare.add_cpu(sample, stages)
        self.assertEqual({case["cpu_s"] for case in sample["cases"].values()}, {0.5})
        self.assertEqual(sample["idle_cpu_percent"], 25.0)
        del stages["color-end"]
        with self.assertRaisesRegex(compare.Failed, "color-end"):
            compare.add_cpu(sample, stages)

    def report(self, data):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder, "data.json")
            path.write_text(json.dumps(data))
            output = io.StringIO()
            with contextlib.redirect_stdout(output):
                compare.report(types.SimpleNamespace(file=path))
            return output.getvalue()

    def test_the_table_marks_the_better_direction_and_names_failed_runs(self):
        failed = {"terminal": "kitty", "block": 1, "error": "the grid is 80x24, not 120x32"}
        records = [record("SonicTerm", 0, 100), record("kitty", 0, 200), record("SonicTerm", 1, 100)]
        table = self.report(document(records, [failed]))
        row = next(line for line in table.splitlines() if line.startswith("| Output speed, plain"))
        self.assertIn("| 100 (100–100) | **200** (200–200) |", row)
        self.assertIn("Runs: SonicTerm 2, kitty 1. Failed runs: 1.", table)
        self.assertIn("kitty, block 1: the grid is 80x24", table)

    def test_a_terminal_without_a_valid_run_fails_the_report(self):
        failed = {"terminal": "kitty", "block": 0, "error": "the terminal did not answer"}
        with self.assertRaisesRegex(compare.Failed, "kitty"):
            self.report(document([record("SonicTerm", 0)], [failed]))


class DownloadTests(unittest.TestCase):
    def test_pins_name_an_https_archive_and_a_hash(self):
        for name, pin in json.loads(compare.PINS.read_text()).items():
            self.assertRegex(pin["url"], r"^https://.*\.(dmg|zip)$", name)
            self.assertRegex(pin["sha256"], r"^[0-9a-f]{64}$", name)
            self.assertIn(pin["version"], pin["url"], name)

    def test_changed_bytes_are_refused_before_anything_is_unpacked(self):
        for payload, accepted in ((b"the pinned bytes", True), (b"other bytes", False)):
            with self.subTest(accepted=accepted), tempfile.TemporaryDirectory() as folder:
                pins = Path(folder, "pins.json")
                digest = hashlib.sha256(b"the pinned bytes").hexdigest()
                pins.write_text(json.dumps({"One": {"version": "1", "url": "https://example.invalid/1.dmg",
                                                    "sha256": digest, "app": "One.app"}}))
                target = Path(folder, "apps")
                with mock.patch.object(compare, "PINS", pins), \
                        mock.patch.object(compare, "download",
                                          side_effect=lambda url, archive: archive.write_bytes(payload)), \
                        mock.patch.object(compare, "unpack") as unpack, \
                        contextlib.redirect_stdout(io.StringIO()):
                    if accepted:
                        compare.fetch(types.SimpleNamespace(into=target, release=None))
                    else:
                        with self.assertRaisesRegex(compare.Failed, "SHA-256"):
                            compare.fetch(types.SimpleNamespace(into=target, release=None))
                self.assertEqual(unpack.called, accepted)
                self.assertEqual(list(target.iterdir()), [], "no archive is left behind")


    def test_a_release_is_fetched_only_with_the_hash_it_must_have(self):
        pin = compare.release_pin("v1.6.3", "a" * 64)
        self.assertTrue(pin["url"].endswith("/v1.6.3/SonicTerm-v1.6.3-mac-aarch64.dmg"))
        self.assertEqual(pin["sha256"], "a" * 64)
        for tag, digest in (("v1.6.3", None), ("v1.6.3", "abc"), ("main", "a" * 64), ("v1.6.3/../x", "a" * 64)):
            with self.subTest(tag=tag, digest=digest), self.assertRaises(compare.Failed):
                compare.release_pin(tag, digest)


class WorkflowTests(unittest.TestCase):
    def test_only_a_person_starts_it(self):
        """The runs hold a Mac that CI and releases need, so no push, label, tag or schedule starts one."""
        text = WORKFLOW.read_text(encoding="utf-8")
        triggers = text.split("\non:\n", 1)[1].split("\npermissions:", 1)[0]
        names = [line.strip() for line in triggers.splitlines() if line.startswith("  ") and line[2] != " "]
        self.assertEqual(names, ["workflow_dispatch:"])
        self.assertIn("permissions:\n  contents: read\n", text)
        self.assertNotIn("timeout-minutes", text)
        self.assertEqual(text.count("runs-on:"), 1)
        self.assertIn('--release-sha256 "$RELEASE_SHA256"', text)


if __name__ == "__main__":
    unittest.main()
