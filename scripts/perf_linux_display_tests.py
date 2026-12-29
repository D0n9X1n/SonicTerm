"""The private Linux display's environment, readiness and guaranteed stop, without an X server."""

from __future__ import annotations

import contextlib
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from unittest import mock
import xml.etree.ElementTree

import perf_cli
import perf_linux_display
import perf_linux_validation
import perf_main
import perf_report
import perf_settings
import perf_signals


HOSTED = {"GITHUB_ACTIONS": "true", "RUNNER_ENVIRONMENT": "github-hosted"}
LINUX_ARGS = ["--base", "main", "--head", "HEAD", "--short", "--scenario", *perf_linux_validation.SCENARIOS]


class DisplayFixture(unittest.TestCase):
    """A hosted runner whose display processes and queries are fakes."""

    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="linux-display-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.out = self.root / "out"
        self.out.mkdir()
        self.environment = {"HOME": "/home/test", "DISPLAY": ":97", "WAYLAND_DISPLAY": "wayland-1", **HOSTED}
        self.icd = self.root / "lvp_icd.x86_64.json"
        self.icd.touch()
        patches = contextlib.ExitStack()
        self.addCleanup(patches.close)
        patches.enter_context(mock.patch.object(perf_linux_display, "ICD_DIR", self.root))
        self.machine = patches.enter_context(mock.patch("platform.machine", return_value="x86_64"))
        self.which = patches.enter_context(mock.patch("shutil.which", side_effect=lambda name, **kwargs: name))
        if os.name == "nt":
            # Windows select takes sockets only; the fixture has written the pipe before anything reads it.
            patches.enter_context(mock.patch("select.select", side_effect=lambda readers, *_rest: (readers, [], [])))
        self.launches = []
        self.processes = {}
        self.queries = []
        self.answer = b"71\n"
        self.owned = SimpleNamespace(launch=self.launch, cleanup=mock.Mock(return_value=[]))

    def launch(self, argv, **options):
        self.launches.append((argv, dict(options["env"])))
        if argv[0] == "Xvfb":
            self.assertEqual(options["pass_fds"], (int(argv[2]),))
            os.write(int(argv[2]), self.answer)
        process = SimpleNamespace(pid=100 + len(self.launches), returncode=None)
        process.poll = lambda: process.returncode
        self.processes[argv[0]] = process
        return SimpleNamespace(process=process)

    def command(self, argv, cwd, timeout_s, environ):
        self.assertGreater(timeout_s, 0)
        self.queries.append((argv, dict(environ)))
        output = b"xvfb\t1.2\nopenbox\t2\n" if argv[0] == "dpkg-query" else b"0\n"
        return subprocess.CompletedProcess(argv, 0, output, b"")

    def start(self, command=None):
        return perf_linux_display.owned_display(self.environment, self.out, command or self.command, self.owned)

    def record(self):
        return json.loads((self.out / perf_linux_display.DISPLAY_FILE).read_text(encoding="utf-8"))


class LinuxDisplayTests(DisplayFixture):
    def test_the_environment_carries_every_control_the_harness_requires_on_the_owned_display(self):
        # probe_linux.rs refuses a run without any of these; the inherited display and Wayland never reach it.
        with self.start() as env:
            self.assertNotIn("DISPLAY", self.launches[0][1])
            self.assertEqual(self.launches[0][0][3:], ["-screen", "0", "3200x2000x24", "-nolisten", "tcp"])
            self.assertEqual(self.launches[1][1]["DISPLAY"], ":71")
            expected = {"DISPLAY": ":71", "SONICTERM_PERF_X11_DISPLAY": ":71", "SONICTERM_PERF_XVFB_PID": "101",
                        "WINIT_X11_SCALE_FACTOR": "1", "WGPU_BACKEND": "vulkan", "VK_DRIVER_FILES": str(self.icd),
                        "VK_ICD_FILENAMES": str(self.icd), "HOME": "/home/test", **HOSTED}
            self.assertEqual({key: env.get(key) for key in expected}, expected)
            self.assertFalse({"WAYLAND_DISPLAY", "WAYLAND_SOCKET"} & set(env))
            probe = (perf_settings.ROOT / perf_settings.HARNESS_DIRECTORY / "probe_linux.rs").read_text(encoding="utf-8")
            for key in expected:
                if key != "HOME":
                    self.assertIn(f'"{key}"', probe)
        self.assertEqual(self.environment["DISPLAY"], ":97")
        self.owned.cleanup.assert_called_once_with()
        self.assertEqual(self.record(), dict(display=":71", xvfb_pid=101, wm_pid=102, icd=str(self.icd),
                                             versions={"xvfb": "1.2", "openbox": "2"}, settled=True, problems=[]))

    def test_the_cover_never_takes_focus_and_the_pointer_waits_outside_every_window(self):
        # S12 covers and uncovers the terminal. A focused cover, or a pointer entering the terminal again, voids it.
        with self.start():
            argv = self.launches[1][0]
            config = Path(argv[argv.index("--config-file") + 1])
            tree = xml.etree.ElementTree.parse(config)
            namespace = "{http://openbox.org/3.4/rc}"
            (rule,) = tree.iter(f"{namespace}application")
            self.assertEqual((rule.findtext(f"{namespace}focus"), rule.findtext(f"{namespace}layer")), ("no", "above"))
            source = (perf_settings.ROOT / perf_settings.HARNESS_DIRECTORY / "probe_occlusion.rs").read_text(encoding="utf-8")
            self.assertIn(f'.with_title("{rule.get("title")}")', source)
        self.assertIn(["xdotool", "mousemove", "3199", "1999"], [argv for argv, _env in self.queries])

    def test_the_native_driver_file_wins_and_a_foreign_one_never_serves(self):
        # A multiarch image can hold a driver for another architecture that sorts first.
        (self.root / "lvp_icd.i686.json").touch()
        generic = self.root / "lvp_icd.json"
        generic.touch()
        self.assertEqual(perf_linux_display._prerequisites(self.environment), self.icd)
        self.machine.return_value = "aarch64"
        self.assertEqual(perf_linux_display._prerequisites(self.environment), generic)
        generic.unlink()
        with self.assertRaises(perf_linux_display.Unavailable), self.start():
            self.fail("used a foreign driver")
        self.assertFalse(self.launches)

    def test_a_missing_prerequisite_starts_nothing_and_is_recorded(self):
        # A desk, a self-hosted runner or an incomplete image must not run on another server, driver or shell.
        for missing in ("/bin/zsh", "Xvfb", "openbox", "xdotool", "xdpyinfo", "dpkg-query", "RUNNER_ENVIRONMENT",
                        "GITHUB_ACTIONS"):
            with self.subTest(missing=missing), mock.patch.dict(self.environment):
                self.environment.pop(missing, None)
                self.which.side_effect = lambda name, **kwargs: None if name == missing else name
                with self.assertRaises(perf_linux_display.Unavailable), self.start():
                    self.fail("started")
                self.assertTrue(self.record()["problems"])
        self.assertFalse(self.launches)

    def test_a_failed_start_stops_what_it_started(self):
        # A malformed display number, a failed or timed-out query, or a manager that never answers unwinds the rest.
        for answer in (b"", b"1", b"+7\n", b"3\n4\n", b"xyz\n"):
            self.answer = answer
            self.owned.cleanup.reset_mock()
            with self.subTest(answer=answer), self.assertRaises(perf_linux_display.Unavailable), self.start():
                self.fail("started")
            self.owned.cleanup.assert_called_once_with()
        self.answer = b"71\n"
        for failing, code in (("xdpyinfo", 1), ("xdpyinfo", 124), ("mousemove", 1)):
            def command(argv, *rest):
                if failing in argv:
                    return subprocess.CompletedProcess(argv, code, b"", b"failed")
                return self.command(argv, *rest)
            self.owned.cleanup.reset_mock()
            with self.subTest(failing=failing, code=code), \
                    self.assertRaisesRegex(perf_linux_display.Unavailable, failing), self.start(command):
                self.fail("started")
            self.owned.cleanup.assert_called_once_with()
            self.assertIn(f"exit {code}", str(self.record()["problems"]))
        self.owned.cleanup.reset_mock()
        with mock.patch("time.monotonic", side_effect=[0, 0, 0, 100]), \
                self.assertRaisesRegex(perf_linux_display.Unavailable, "openbox"), self.start():
            self.fail("started past the deadline")
        self.owned.cleanup.assert_called_once_with()

    def test_a_display_that_died_while_measuring_fails_even_a_finished_comparison(self):
        # Runs on a dead server or without its window manager measured nothing the report describes.
        for program in ("Xvfb", "openbox"):
            self.owned.cleanup.reset_mock()
            with self.subTest(program=program), self.assertRaisesRegex(OSError, program), self.start():
                self.processes[program].returncode = 7
            self.owned.cleanup.assert_called_once_with()
            self.assertIn(program, str(self.record()["problems"]))

    def test_every_exit_stops_the_display_and_a_survivor_is_an_error(self):
        # An interrupt still unwinds, an unreadable process state does not skip the stop, and a survivor is named.
        with self.assertRaises(KeyboardInterrupt), self.start():
            raise KeyboardInterrupt
        self.owned.cleanup.assert_called_once_with()
        self.owned.cleanup.reset_mock()
        with self.assertRaisesRegex(OSError, "unreadable"), self.start():
            self.processes["Xvfb"].poll = mock.Mock(side_effect=OSError("unreadable"))
        self.owned.cleanup.assert_called_once_with()
        self.owned.cleanup.return_value = ["pid 101 survived"]
        with self.assertRaisesRegex(OSError, "survived"), self.start():
            pass
        self.assertFalse(self.record()["settled"])

    def test_a_stop_during_startup_waits_until_the_display_is_registered_and_then_stops_it(self):
        # The handler is called as Python would call it. A stop must not leave a server nothing knows about.
        import signal

        def command(argv, *rest):
            if argv[0] == "xdpyinfo":
                signal.getsignal(signal.SIGINT)(signal.SIGINT, None)
            return self.command(argv, *rest)
        with self.assertRaises(perf_signals.Terminated), self.start(command):
            self.fail("measured after a stop")
        self.assertEqual(set(self.processes), {"Xvfb", "openbox"})
        self.owned.cleanup.assert_called_once_with()


class LinuxCliTests(DisplayFixture):
    """compare_main's routing on Linux, with the display's processes and the comparison itself injected."""

    def main(self, argv, compare=None):
        gate = SimpleNamespace(sigchld_problem=lambda: None, leader_watches=lambda: (1,),
                               SMOKE_RUNNER=SimpleNamespace(run_command=self.command))
        errors = io.StringIO()
        with mock.patch.object(perf_cli.sys, "platform", "linux"), mock.patch.dict(os.environ, self.environment), \
                mock.patch.object(perf_settings, "load_gate", return_value=gate), \
                mock.patch.object(perf_linux_display.mcp_smoke_process, "Owned", return_value=self.owned), \
                mock.patch.object(perf_cli.perf_driver, "_compare",
                                  side_effect=compare or AssertionError("measured")) as self.compared, \
                contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(errors):
            return perf_main.main(argv), errors.getvalue()

    def test_the_comparison_measures_on_the_owned_display_and_stops_it(self):
        # The runs inherit the private display; this process keeps its own environment.
        seen = []

        def compare(*arguments):
            seen.append((arguments[-1]["DISPLAY"], os.environ["DISPLAY"], self.owned.cleanup.called))
            return 0
        code, _errors = self.main([*LINUX_ARGS, "--out", str(self.out)], compare)
        self.assertEqual((code, seen), (0, [(":71", ":97", False)]))
        self.owned.cleanup.assert_called_once_with()

    def test_an_unavailable_display_blocks_before_any_build(self):
        # Exit 3 says this host cannot measure; the reason names what is missing.
        self.which.side_effect = lambda name, **kwargs: None if name == "openbox" else name
        code, errors = self.main([*LINUX_ARGS, "--out", str(self.out)])
        self.assertEqual(code, perf_settings.EXIT_BLOCKED)
        self.assertIn("missing openbox", errors)
        self.compared.assert_not_called()

    def test_a_request_the_harness_would_refuse_is_a_usage_error(self):
        # Refused before the gate loads, so no ref is built for runs that would all exit 2.
        short = LINUX_ARGS[:5]
        for argv in (short, LINUX_ARGS[:4] + LINUX_ARGS[5:], [*short, "--scenario", "S11"],
                     [*short, "--scenario", "S10/sync"], [*LINUX_ARGS, "--laps"], [*LINUX_ARGS, "--counters"],
                     [*LINUX_ARGS, "--alloc"], [*LINUX_ARGS, "--counters-scenario", "S2"]):
            with self.subTest(argv=argv):
                code, errors = self.main(argv)
                self.assertEqual(code, perf_report.EXIT_USAGE)
                self.assertIn("Linux", errors)
        self.assertFalse(self.launches)


if __name__ == "__main__":
    unittest.main(verbosity=2)
