#!/usr/bin/env python3
"""Offline contracts of the Windows half of the terminal comparison. All but its system calls run on any host."""

from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import platform
import shutil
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
# The tool finds itself by this name, so each test file needs its own.
SPEC = importlib.util.spec_from_file_location("terminal_compare_for_windows_tests", SCRIPT)
compare = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = compare
SPEC.loader.exec_module(compare)
# The Windows half is loaded as the tool loads it.
windows = compare.sibling("terminal_compare_windows")
# The tests that need the macOS half name it, wherever they run.
compare.host = lambda: compare
windows_only = unittest.skipUnless(os.name == "nt", "it calls Windows")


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
            self.assertIn(compare.kind_of(name), windows.EXECUTABLES)
            self.assertRegex(pin["url"], r"^https://.*\.(zip|msi)$")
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
            compare.table().report(types.SimpleNamespace(file=path, require_lead=False))
            self.assertIn("test, Windows 1, 120x32 cells, Consolas 14 px", printed.getvalue())
            self.assertNotIn("Ghostty", printed.getvalue())
            path.write_text(json.dumps({**data, "os": "macOS"}))
            with self.assertRaisesRegex(compare.Failed, "another setup"):
                compare.table().report(types.SimpleNamespace(file=path, require_lead=False))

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


if __name__ == "__main__":
    unittest.main(verbosity=2)
