"""Owned Linux comparison display and teardown contracts, without an X server."""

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

import perf_cli
import perf_host_tests
import perf_main
import perf_settings


class LinuxDisplayTests(unittest.TestCase):
    def setUp(self):
        import perf_linux_display
        self.display = perf_linux_display
        temporary = tempfile.TemporaryDirectory(prefix="linux-display-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.out = self.root / "out"
        self.out.mkdir()
        self.environment = {"HOME": "/home/test", "DISPLAY": ":97", "WAYLAND_DISPLAY": "wayland-1",
                            "GITHUB_ACTIONS": "true", "RUNNER_ENVIRONMENT": "github-hosted"}
        self.icd = self.root / "lvp_icd.x86_64.json"
        self.icd.touch()
        self.patches = contextlib.ExitStack()
        self.addCleanup(self.patches.close)
        self.patches.enter_context(mock.patch.object(self.display, "ICD_DIR", self.root))
        self.machine = self.patches.enter_context(mock.patch("platform.machine", return_value="x86_64"))
        self.which = self.patches.enter_context(mock.patch("shutil.which", side_effect=lambda name, **kwargs: name))
        self.launches = []
        self.processes = {}
        self.queries = []
        self.answer = b"71\n"
        self.owned = SimpleNamespace(launch=self.launch, cleanup=mock.Mock(return_value=[]))
        if os.name == "nt":
            # Windows select supports sockets only; the fixture writes synchronously to a pipe.
            self.patches.enter_context(mock.patch("select.select", side_effect=lambda readers, *_args: (readers, [], [])))

    def launch(self, argv, **options):
        self.launches.append((argv, dict(options["env"])))
        if argv[0] == "Xvfb":
            descriptor = int(argv[2])
            self.assertEqual(options["pass_fds"], (descriptor,))
            os.write(descriptor, self.answer)
        process = SimpleNamespace(pid=100 + len(self.launches), returncode=None)
        process.poll = lambda: process.returncode
        self.processes[argv[0]] = process
        return SimpleNamespace(process=process)

    def command(self, argv, cwd, timeout_s, environ):
        self.assertGreater(timeout_s, 0)
        self.queries.append((argv, dict(environ)))
        output = b"xvfb\t1.2\nopenbox\t2\n" if argv[0] == "dpkg-query" else b"0\n"
        return subprocess.CompletedProcess(argv, 0, output, b"")

    def start(self):
        return self.display.owned_display(self.environment, self.out, self.command, self.owned)

    def record(self):
        return json.loads((self.out / "linux-display.json").read_text(encoding="utf-8"))

    def test_owned_environment_never_selects_the_inherited_display(self):
        # The server chooses the display; clients, Vulkan and evidence all agree on that isolated session.
        with self.start() as env:
            self.assertEqual(self.environment["DISPLAY"], ":97")
            self.assertNotIn("DISPLAY", self.launches[0][1])
            self.assertEqual(list(self.launches[0][0][3:]), ["-screen", "0", "3200x2000x24", "-nolisten", "tcp"])
            self.assertEqual(list(self.launches[1][0]), ["openbox", "--sm-disable"])
            self.assertEqual(self.launches[1][1]["DISPLAY"], ":71")
            self.assertNotIn("WAYLAND_DISPLAY", env)
            self.assertEqual(env["HOME"], "/home/test")
            for key in ("SONICTERM_CONFIG_DIR", "SONICTERM_LOG_DIR"):
                self.assertTrue(Path(env[key]).is_relative_to(self.out))
            for key in ("DISPLAY", "SONICTERM_PERF_X11_DISPLAY"):
                self.assertEqual(env[key], ":71")
            for key in ("VK_ICD_FILENAMES", "VK_DRIVER_FILES"):
                self.assertEqual(env[key], str(self.icd))
            self.assertEqual(env["SONICTERM_PERF_XVFB_PID"], "101")
            self.assertEqual(env["WINIT_X11_SCALE_FACTOR"], "1")
            self.assertEqual(env["WGPU_BACKEND"], "vulkan")
            self.assertTrue({"xdpyinfo", "xdotool", "dpkg-query"} <= {argv[0] for argv, _env in self.queries})
        self.owned.cleanup.assert_called_once_with()
        self.assertEqual(self.record(), dict(display=":71", xvfb_pid=101, wm_pid=102, icd=str(self.icd),
                                             versions={"xvfb": "1.2", "openbox": "2"}, settled=True, problems=[]))

    def test_mixed_icds_prefer_the_native_architecture_over_generic(self):
        # Multiarch images can install an incompatible driver that sorts before the native one.
        (self.root / "lvp_icd.i686.json").touch()
        with self.subTest(selection="mixed"):
            self.assertEqual(self.display._prerequisites(self.environment), self.icd)
        (self.root / "lvp_icd.json").touch()
        for architecture in ("x86_64", "aarch64"):
            with self.subTest(architecture=architecture):
                self.machine.return_value = architecture
                native = self.root / f"lvp_icd.{architecture}.json"
                native.touch()
                self.assertEqual(self.display._prerequisites(self.environment), native)

    def test_only_a_readable_generic_icd_can_replace_the_native_one(self):
        # Permission checks are injected because chmod does not deny reads on every test host.
        generic = self.root / "lvp_icd.json"
        generic.touch()
        (self.root / "lvp_icd.i686.json").touch()
        with mock.patch("os.access", side_effect=lambda candidate, mode: candidate != self.icd and mode == os.R_OK):
            self.assertEqual(self.display._prerequisites(self.environment), generic)
            generic.unlink()
            with self.assertRaises(self.display.Unavailable):
                self.display._prerequisites(self.environment)

    def test_mismatched_only_icd_blocks_before_launch(self):
        # An x86_64 driver alone cannot serve a native ARM runner.
        self.machine.return_value = "aarch64"
        with self.assertRaises(self.display.Unavailable), self.start():
            self.fail("accepted a foreign driver")
        self.assertFalse(self.launches)

    def test_unavailable_prerequisites_never_launch(self):
        # A desk, a self-hosted runner or an incomplete image cannot substitute another server or driver.
        for missing in ("/bin/zsh", "Xvfb", "openbox", "xdotool", "xdpyinfo", "dpkg-query", "icd",
                        "RUNNER_ENVIRONMENT", "GITHUB_ACTIONS"):
            with self.subTest(missing=missing), mock.patch.dict(self.environment):
                self.environment.pop(missing, None)
                self.which.side_effect = lambda name, **kwargs: None if name == missing else name
                if missing == "icd":
                    self.icd.unlink()
                with self.assertRaises(self.display.Unavailable), self.start():
                    self.fail("launched")
                self.icd.touch()
                self.assertTrue(self.record()["problems"])
                self.assertEqual(self.record()["xvfb_pid"], 0)
        self.assertFalse(self.launches)

    def test_partial_startup_and_malformed_display_numbers_are_reaped(self):
        # EOF without a newline, extra data and invalid display numbers never reach the WM.
        for answer in (b"", b"1", b"+7\n", b"3\n4\n", b"xyz\n"):
            self.answer = answer
            with self.subTest(answer=answer), self.assertRaises(self.display.Unavailable), self.start():
                self.fail("launched")
            self.assertTrue(self.record()["problems"])
            self.owned.cleanup.assert_called_once_with()
            self.owned.cleanup.reset_mock()
        self.assertTrue(all(argv[0] == "Xvfb" for argv, _env in self.launches))

    def test_both_readiness_waits_are_bounded(self):
        # No readable pipe or no WM acknowledgement must unwind the owned children.
        with mock.patch("select.select", return_value=([], [], [])), self.assertRaises(self.display.Unavailable), self.start():
            self.fail("no display number")
        with mock.patch("time.monotonic", side_effect=[0, 0, 0, 100]), self.assertRaises(self.display.Unavailable), self.start():
            self.fail("past deadline")
        self.assertEqual(self.launches[-1][0][0], "openbox")
        self.assertEqual(self.owned.cleanup.call_count, 2)

    def test_exited_display_is_not_queried_for_readiness(self):
        # If the server exits while xdpyinfo completes, a new client cannot prove that server is still ready.
        def command(argv, *args):
            if argv[0] == "xdpyinfo":
                self.processes["Xvfb"].returncode = 1
            return self.command(argv, *args)

        with self.assertRaisesRegex(self.display.Unavailable, "Xvfb"), \
                self.display.owned_display(self.environment, self.out, command, self.owned):
            self.fail("accepted a dead server")
        self.assertNotIn("xdotool", [argv[0] for argv, _env in self.queries])
        self.assertNotIn("openbox", self.processes)
        self.owned.cleanup.assert_called_once_with()

    def test_process_exit_during_the_ready_query_blocks_measurement(self):
        # A final desktop reply can outlive the server or WM that produced it.
        for program in ("Xvfb", "openbox"):
            def command(argv, *args):
                if argv[0] == "xdotool":
                    self.processes[program].returncode = 1
                return self.command(argv, *args)

            with self.subTest(program=program):
                self.owned.cleanup.reset_mock()
                with self.assertRaisesRegex(self.display.Unavailable, program), \
                        self.display.owned_display(self.environment, self.out, command, self.owned):
                    self.fail("accepted a dead display")
                self.owned.cleanup.assert_called_once_with()
                self.assertIn(program, str(self.record()["problems"]))

    def test_process_exit_during_measurement_is_fatal_even_if_cleanup_settles(self):
        # Reaping both registered processes does not redeem a measurement on a dead display.
        for program in ("Xvfb", "openbox"):
            with self.subTest(program=program):
                self.owned.cleanup.reset_mock()
                with self.assertRaisesRegex(OSError, program), self.start():
                    self.processes[program].returncode = 7
                self.owned.cleanup.assert_called_once_with()
                self.assertTrue(self.record()["settled"])
                self.assertIn(program, str(self.record()["problems"]))

    def test_failed_and_timed_out_display_probes_block_and_reap_partial_startup(self):
        # The bounded runner returns 124 on timeout. Keep the diagnostic even for a partial startup.
        for probe in ("dpkg-query", "xdpyinfo"):
            for code in (1, 124):
                def command(argv, *args):
                    if argv[0] == probe:
                        return subprocess.CompletedProcess(argv, code, b"", b"timed out" if code == 124 else b"failed")
                    return self.command(argv, *args)

                with self.subTest(probe=probe, code=code):
                    self.launches.clear()
                    self.owned.cleanup.reset_mock()
                    with self.assertRaisesRegex(self.display.Unavailable, probe), \
                            self.display.owned_display(self.environment, self.out, command, self.owned):
                        self.fail("accepted a failed probe")
                    self.assertEqual(len(self.launches), int(probe == "xdpyinfo"))
                    self.owned.cleanup.assert_called_once_with()
                    self.assertIn(f"exit {code}", str(self.record()["problems"]))

    def test_interrupt_and_unsettled_cleanup_leave_evidence(self):
        # A cancelled comparison unwinds; a successful one cannot mask failed display teardown.
        with self.assertRaises(KeyboardInterrupt), self.start():
            raise KeyboardInterrupt
        self.owned.cleanup.assert_called_once_with()
        self.owned.cleanup.return_value = ["wm survived"]
        with self.assertRaisesRegex(OSError, "wm survived"), self.start():
            pass
        self.assertFalse(self.record()["settled"])
        self.assertIn("wm survived", self.record()["problems"])

    def test_display_liveness_error_cannot_bypass_registry_cleanup(self):
        # A failed status read is not proof the registered processes have stopped.
        with self.assertRaisesRegex(OSError, "poll failed"), self.start():
            self.processes["Xvfb"].poll = mock.Mock(side_effect=OSError("poll failed"))
        self.owned.cleanup.assert_called_once_with()
        self.assertIn("poll failed", str(self.record()["problems"]))

    def test_gate_without_child_custody_is_unavailable(self):
        # Missing prerequisites block a correctly formed request rather than attempting a build.
        gate = SimpleNamespace(sigchld_problem=lambda: "no custody")
        with mock.patch.object(perf_cli.sys, "platform", "linux"), \
                mock.patch.object(perf_cli, "os", environ=self.environment), \
                mock.patch.object(perf_settings, "load_gate", return_value=gate), contextlib.redirect_stderr(io.StringIO()) as output:
            self.assertEqual(perf_main.main(perf_host_tests.CliTests.linux_args), perf_settings.EXIT_BLOCKED)
        self.assertIn("unavailable", output.getvalue())

    def test_cli_blocks_missing_display_tools_before_creating_worktrees(self):
        # Unsupported flags are usage errors; unavailable tools must explicitly block even a valid request.
        gate = SimpleNamespace(sigchld_problem=lambda: None, leader_watches=lambda: (1,),
                               SMOKE_RUNNER=SimpleNamespace(run_command=self.command))
        for missing in ("Xvfb", "openbox", "xdotool", "xdpyinfo", "dpkg-query", "/bin/zsh"):
            self.which.side_effect = lambda name, **kwargs: None if name == missing else name
            out = self.out / Path(missing).name
            argv = perf_host_tests.CliTests.linux_args + ["--out", str(out)]
            with self.subTest(missing=missing), mock.patch.object(perf_cli.sys, "platform", "linux"), \
                    mock.patch.object(perf_cli, "os", wraps=os, path=os.path, environ=self.environment), \
                    mock.patch.object(perf_settings, "load_gate", return_value=gate), \
                    mock.patch.object(self.display.mcp_smoke_process, "Owned", return_value=self.owned), \
                    mock.patch.object(perf_cli.perf_driver, "_compare", side_effect=AssertionError("measured")), \
                    contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()) as errors:
                self.assertEqual(perf_main.main(argv), perf_settings.EXIT_BLOCKED)
                self.assertIn("unavailable", errors.getvalue())
                self.assertIn(missing, errors.getvalue())
                self.assertFalse(self.launches)
                self.assertTrue(json.loads((out / "linux-display.json").read_text())["problems"])

    def test_cli_passes_only_the_owned_environment_and_fails_worktree_cleanup(self):
        # Exercise real routing and cleanup with injected process boundaries, never a real desktop or build.
        gate = SimpleNamespace(sigchld_problem=lambda: None, leader_watches=lambda: (1,),
                               SMOKE_RUNNER=SimpleNamespace(run_command=self.command))
        argv = perf_host_tests.CliTests.linux_args + ["--out", str(self.out)]
        with mock.patch.object(perf_cli.sys, "platform", "linux"), mock.patch.object(perf_cli, "os", wraps=os, path=os.path, environ=self.environment), \
                mock.patch.object(perf_settings, "load_gate", return_value=gate), \
                mock.patch.object(self.display.mcp_smoke_process, "Owned", return_value=self.owned), \
                mock.patch.object(perf_cli.perf_driver, "_compare", return_value=0) as compare, \
                mock.patch.object(perf_cli.perf_worktrees.Worktrees, "remove", return_value=["busy"]), \
                contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(perf_main.main(argv), 1)
        self.assertEqual(compare.call_args.kwargs["linux_environ"]["DISPLAY"], ":71")
        self.owned.cleanup.assert_called_once_with()
