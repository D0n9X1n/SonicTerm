"""Linux focus proof against a synthetic process table and bounded X11 replies."""

import subprocess
import unittest
from unittest import mock

import perf_processes_tests
import perf_watcher
import perf_watcher_tests


class LinuxFocusTests(unittest.TestCase):
    def setUp(self):
        import perf_linux_focus
        self.focus = perf_linux_focus
        self.window = dict(xid=23, pid=perf_watcher_tests.HARNESS_PID, display=":95")
        self.good = dict(start_ns=120, end_ns=160, xid=23, pid=self.window["pid"], error=None)
        self.env = dict(DISPLAY=":95", SONICTERM_PERF_X11_DISPLAY=":95", SONICTERM_PERF_XVFB_PID="411")
        self.table = perf_processes_tests.FakeTable(perf_watcher_tests.harness_process())
        self.watcher = perf_watcher.RunWatcher(perf_watcher.RunContext(
            None, None, perf_processes_tests.LAUNCH_UNIX_S, self.table, None, platform="linux"))
        self.watcher.harness_pid = self.window["pid"]
        self.watcher.harness_start = "9"
        self.commands = []

    def command(self, argv, cwd, timeout_s, environ):
        self.assertEqual(environ, self.env)
        self.assertGreater(timeout_s, 0)
        self.commands.append(list(argv))
        output = b"23\n" if len(self.commands) == 1 else b"900\n"
        return subprocess.CompletedProcess(argv, 0, output, b"")

    def test_sampler_brackets_the_exact_xid_and_pid_with_leader_checks(self):
        # A reused PID after the focus lookup is not proof, even if xdotool returns the expected number.
        with mock.patch("time.monotonic_ns", side_effect=[120, 160]):
            self.assertEqual(self.focus.sample_x11(self.watcher, self.env, self.command), self.good)
        self.assertEqual(self.commands, [["xdotool", "getwindowfocus", "-f"], ["xdotool", "getwindowpid", "23"]])
        self.commands.clear()
        self.table.replace_on_read[900] = (self.table.read_counts[900] + 2, perf_watcher_tests.harness_process(start="10"))
        self.assertIn("identity changed", self.focus.sample_x11(self.watcher, self.env, self.command)["error"])

    def test_no_owned_display_or_no_accepted_start_never_queries_x11(self):
        # Neither an inherited display nor a late pid read is a live leader proof.
        for env in ({}, dict(self.env, DISPLAY=":96"), dict(self.env, SONICTERM_PERF_XVFB_PID="")):
            self.assertTrue(self.focus.sample_x11(self.watcher, env, self.command)["error"])
        self.watcher.harness_start = None
        self.assertTrue(self.focus.sample_x11(self.watcher, self.env, self.command)["error"])
        self.assertFalse(self.commands)

    def test_xdotool_failure_or_malformed_reply_is_evidence(self):
        # Invalid numeric output is never fed to the next query as an XID.
        for code, output in ((124, b""), (1, b"123"), (0, b"0"), (0, b"1\n2"), (0, b"-1"), (0, b"\xff")):
            with self.subTest(code=code, output=output):
                run = mock.Mock(return_value=subprocess.CompletedProcess([], code, output, b"failure"))
                sample = self.focus.sample_x11(self.watcher, self.env, run)
                self.assertTrue(sample["error"])
                self.assertIsNone(sample["pid"])
                self.assertEqual(run.call_count, 1)

    def test_only_complete_measured_samples_count_and_overlapping_failures_veto(self):
        # A stale warm window has the right PID but the wrong XID. Queries wholly outside GO/end don't count.
        def judge(*samples):
            return self.focus.judge_x11(list(samples), self.window, 100, 200)
        warm = dict(self.good, xid=99, start_ns=10, end_ns=90)
        late = dict(self.good, start_ns=210, end_ns=250, error="gone", pid=None)
        self.assertTrue(judge(warm, self.good, late).passed)
        self.assertFalse(judge(warm, late).passed)
        self.assertFalse(judge(dict(self.good, start_ns=90)).passed)
        for bad in (dict(self.good, xid=99), dict(self.good, pid=901), dict(self.good, error="failed"),
                    dict(late, start_ns=180), dict(late, start_ns=90, end_ns=110)):
            self.assertFalse(judge(self.good, bad).passed)

    def test_malformed_downloaded_records_fail_closed(self):
        # Even a second good sample cannot salvage malformed evidence, including bool masquerading as int.
        for bad in (None, {}, [], dict(self.good, pid=True), dict(self.good, start_ns=161),
                    dict(self.good, end_ns="160"), dict(self.good, error=0), dict(self.good, xid=None),
                    {key: value for key, value in self.good.items() if key != "error"}):
            self.assertFalse(self.focus.judge_x11([self.good, bad], self.window, 100, 200).passed)
        for samples, window, go_ns, end_ns in ((None, self.window, 100, 200), ([self.good], None, 100, 200),
                ([self.good], self.window, False, 200), ([self.good], self.window, 100, None),
                ([self.good], self.window, 200, 100), ([self.good], dict(self.window, display=""), 100, 200)):
            self.assertFalse(self.focus.judge_x11(samples, window, go_ns, end_ns).passed)
