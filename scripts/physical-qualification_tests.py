#!/usr/bin/env python3
"""Offline controls for macOS physical qualification. No GUI, login, or external host required."""

import importlib.util
import json
import os
from pathlib import Path
import socket
import sys
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location("physical", Path(__file__).with_name("physical-qualification.py"))
physical = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(physical)


class IsolationTests(unittest.TestCase):
    def test_only_private_directories_and_no_inherited_control_or_color_override(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            base = dict(os.environ, NO_COLOR="1", SONICTERM_CONTROL="wrong", SONICTERM_PANE_ID="7",
                        SONICTERM_SHELL_TOKEN="unrelated", TMUX="other", WGPU_BACKEND="vulkan",
                        SONICTERM_CONFIG_DIR="external", SONICTERM_LOG_DIR="external")
            env = physical.environment(base, root)
            self.assertEqual(env["HOME"], os.environ["HOME"])
            self.assertEqual(base["NO_COLOR"], "1")
            for key in ("NO_COLOR", "SONICTERM_CONTROL", "SONICTERM_PANE_ID", "SONICTERM_SHELL_TOKEN", "TMUX"):
                self.assertNotIn(key, env)
            self.assertEqual(env["WGPU_BACKEND"], "metal")
            paths = {Path(env[key]) for key in ("SONICTERM_CONFIG_DIR", "SONICTERM_LOG_DIR", "XDG_RUNTIME_DIR")}
            self.assertEqual(len(paths), 3)
            self.assertTrue(all(path.is_relative_to(root) and path.is_dir() for path in paths))
            self.assertEqual(Path(env["XDG_RUNTIME_DIR"]).stat().st_mode & 0o777, 0o700)
            config = (Path(env["SONICTERM_CONFIG_DIR"]) / "sonicterm.toml").read_text()
            self.assertIn('control = "agent"', config)
            self.assertIn('isolation = "session"', config)

    def test_home_override_refused_before_creating_files(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            with self.assertRaisesRegex(ValueError, "HOME"):
                physical.environment(dict(os.environ, HOME=directory), root)
            self.assertEqual(list(root.iterdir()), [])

    def test_wrong_instance_or_unowned_pane_cannot_receive_input(self):
        listing = {"instance_pid": 91, "control": "agent", "read": "any", "partial": False,
                   "panes": [{"pane_id": "8", "owner": "you", "agent_owned": True}]}
        self.assertEqual(physical.pane_map(listing, 91)["8"]["owner"], "you")
        for change in ({"instance_pid": 92}, {"partial": True}, {"control": "any"}):
            with self.assertRaises(physical.Failure):
                physical.pane_map({**listing, **change}, 91)
        for owner in ("orphaned", "other_agent", "user"):
            with self.assertRaises(physical.Failure):
                physical.require_owned({"owner": owner, "agent_owned": True})

    def test_no_focus_or_nonmetal_adapter_cannot_qualify(self):
        adapter = {"backend": "Metal", "name": "Apple M3 Pro", "software_rendering": False,
                   "device_type": "IntegratedGpu"}
        physical.require_hardware(adapter, 12, 12, [(12, 45)])
        for change, front, windows in [({}, None, [(12, 45)]), ({}, 13, [(12, 45)]), ({}, 12, []),
                                       ({"backend": "Vulkan"}, 12, [(12, 45)]),
                                       ({"software_rendering": True}, 12, [(12, 45)]),
                                       ({"name": "Virtual GPU"}, 12, [(12, 45)])]:
            with self.assertRaises(physical.Failure):
                physical.require_hardware({**adapter, **change}, 12, front, windows)

    def test_control_socket_matches_request_ids_and_rejects_oversized_replies(self):
        for line in (b'{"jsonrpc":"2.0","id":2,"result":{}}\n', b'x' * 1025 + b'\n'):
            client, server = socket.socketpair()
            with client, server:
                server.sendall(line)
                with self.assertRaises(physical.Failure):
                    physical.request(client, 1, "ping", {}, limit=1024)
                self.assertEqual(json.loads(server.recv(4096))["method"], "ping")


class LaunchTests(unittest.TestCase):
    def test_fresh_foreground_bundle_with_private_environment_for_each_instance(self):
        import plistlib
        with tempfile.TemporaryDirectory() as directory:
            scratch = Path(directory)
            binary = scratch / 'release binary'
            binary.write_bytes(b'fixture binary')
            binary.chmod(0o755)
            identifiers = set()
            for name in ('main', 'window 1'):
                root = scratch / name
                root.mkdir()
                env = physical.environment(dict(os.environ, NO_COLOR='1', SONICTERM_CONTROL='foreign'), root)
                bundle, argv = physical.launch_plan(binary, root, env)
                self.assertEqual(bundle.parent, root)
                self.assertEqual(bundle.suffix, '.app')
                contents = bundle / 'Contents'
                info = plistlib.loads((contents / 'Info.plist').read_bytes())
                self.assertEqual(info['CFBundlePackageType'], 'APPL')
                self.assertFalse(info.get('LSUIElement'))
                self.assertTrue(info['CFBundleIdentifier'].startswith('org.sonicterm.qualification.'))
                identifiers.add(info['CFBundleIdentifier'])
                executable = contents / 'MacOS' / info['CFBundleExecutable']
                self.assertEqual(executable.read_bytes(), binary.read_bytes())
                self.assertFalse(executable.samefile(binary))
                self.assertTrue(os.access(executable, os.X_OK))
                self.assertEqual({path for path in bundle.rglob('*') if path.is_file()},
                                 {contents / 'Info.plist', executable})
                # Expand the fixed exec wrapper with a printf in place of open. No UI is launched.
                self.assertEqual(argv[:2], ['/bin/sh', '-c'])
                self.assertTrue(argv[2].startswith('exec /usr/bin/open '))
                expanded = [*argv[:2], argv[2].replace('exec /usr/bin/open ', 'printf \'%s\\n\' '), *argv[3:]]
                result = physical.command(expanded, root, dict(env, SONICTERM_SMOKE_RUN='private-token'))
                self.assertEqual(result.returncode, 0, result.stderr)
                args = result.stdout.decode().splitlines()
                self.assertEqual(args[:3], ['-n', '-F', '-W'])
                self.assertEqual(args[-1], str(bundle))
                self.assertTrue(all(item == '--env' for item in args[3:-1:2]))
                values = dict(item.split('=', 1) for item in args[4:-1:2])
                for key in ('SONICTERM_CONFIG_DIR', 'SONICTERM_LOG_DIR', 'XDG_RUNTIME_DIR', 'ZDOTDIR', 'WGPU_BACKEND'):
                    self.assertEqual(values[key], env[key])
                self.assertEqual(values['SONICTERM_SMOKE_RUN'], 'private-token')
                self.assertFalse({'HOME', 'NO_COLOR', 'SONICTERM_CONTROL', 'SONICTERM_PANE_ID'} & values.keys())
            self.assertEqual(len(identifiers), 2)

    def test_launch_identity_refuses_another_app_or_a_mismatched_environment(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            env = physical.environment(os.environ, root)
            expected = root / 'Probe.app/Contents/MacOS/sonicterm-mac'
            entries = [os.fsencode(f'{key}={value}') for key, value in env.items()] + [b'SONICTERM_SMOKE_RUN=mine']
            physical.verify_launch(expected, expected, entries, env, 'mine')
            for actual, values, token in [(Path('/Applications/SonicTerm.app/Contents/MacOS/sonicterm-mac'), entries, 'mine'),
                                          (expected, entries, 'foreign'), (expected, [], 'mine'),
                                          (expected, entries + [b'NO_COLOR=1'], 'mine'),
                                          (expected, entries + [b'SONICTERM_CONTROL=other'], 'mine'),
                                          (expected, entries + [b'HOME=/tmp/other'], 'mine')]:
                with self.assertRaises(physical.Failure):
                    physical.verify_launch(expected, actual, values, env, token)

    @unittest.skipUnless(sys.platform == 'darwin', 'macOS foreground process API')
    def test_native_front_query_only_returns_a_pid_or_no_desktop(self):
        # Read-only: a headless test host may have no foreground application at all.
        observed = physical.front_pid()
        self.assertTrue(observed is None or (type(observed) is int and observed > 1))

    def test_foreground_wait_rejects_a_late_positive_observation(self):
        ticks = iter([0.0, 0.1, 1.1, 1.2, 1.3])
        with self.assertRaisesRegex(physical.Failure, 'timed out'):
            physical.wait_foreground(42, lambda: (42, [(42, 7)]), seconds=1,
                                     clock=lambda: next(ticks), pause=lambda _: None)

    def test_foreground_wait_requires_both_conditions_in_the_same_sample(self):
        states = iter([(42, [(7, 3)]), (7, [(42, 5)]), (42, [(7, 4), (42, 9)])])
        self.assertEqual(physical.wait_foreground(42, lambda: next(states), pause=lambda _: None), [9])

    def test_foreground_timeout_identifies_missing_focus_and_visibility(self):
        for front, windows, detail in [(7, [(42, 1)], 'frontmost=False visible=True'),
                                       (42, [(7, 1)], 'frontmost=True visible=False'),
                                       (None, [], 'frontmost=False visible=False')]:
            ticks = iter([0.0, 0.25, 0.5, 1.0, 1.25])
            with self.assertRaisesRegex(physical.Failure, 'timed out.*pid=42.*' + detail):
                physical.wait_foreground(42, lambda: (front, windows), seconds=1,
                                         clock=lambda: next(ticks), pause=lambda _: None)

    def test_launch_method_is_in_both_ledgers_even_on_startup_failure(self):
        ledger = physical.Ledger('a' * 40, {})
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            ledger.write(root)
            report = json.loads((root / 'coverage.json').read_text())
            method = report['versions']['launch_method']
            self.assertIn('open -n -F -W', method)
            self.assertIn(method, (root / 'coverage.md').read_text())


@unittest.skipUnless(sys.platform == 'darwin', 'macOS bundle identity and kernel process table')
class BundleIdentityTests(unittest.TestCase):
    def setUp(self):
        import subprocess
        scratch = tempfile.TemporaryDirectory(dir='/tmp')
        self.addCleanup(scratch.cleanup)
        root = Path(scratch.name).resolve()
        self.env = physical.environment(os.environ, root)
        self.directory = physical.smoke.endpoint_dir(self.env, 'macos')
        self.directory.mkdir(mode=0o700)
        self.table = physical.perf_processes.MacProcessTable()
        # Copy the actual interpreter image, not a launcher that re-execs a different path.
        binary = self.table.executable_path(os.getpid())
        self.bundle, _ = physical.launch_plan(binary, root, self.env)
        self.executable = self.bundle / 'Contents' / 'MacOS' / physical.BUNDLE_BINARY
        # Like LaunchServices, the fixture starts outside the waiting launcher's session.
        self.owned = physical.smoke.Owned()
        self.addCleanup(self.reap)
        self.launcher = self.owned.launch([sys.executable, '-I', '-c', 'import time; time.sleep(45)'], env=self.env)
        program = ('import os, socket, sys, time; listener = socket.socket(socket.AF_UNIX); '
                   'listener.bind(os.path.join(sys.argv[1], str(os.getpid()) + ".sock")); time.sleep(45)')
        self.target = subprocess.Popen([str(self.executable), '-S', '-c', program, str(self.directory)],
                                       env=dict(self.env, PYTHONHOME=sys.base_prefix,
                                                SONICTERM_SMOKE_RUN=self.launcher.token), start_new_session=True)
        self.addCleanup(self.stop_target)
        endpoint = self.directory / f'{self.target.pid}.sock'
        physical.smoke.wait_until('fixture', endpoint.is_socket, 5, physical.smoke.Deadline(5),
                                  self.target, 'private PID socket')

    def reap(self):
        self.assertEqual(self.owned.cleanup(), [])

    def stop_target(self):
        self.target.kill()
        self.target.wait(timeout=5)

    def bind(self, stem):
        listener = socket.socket(socket.AF_UNIX)
        self.addCleanup(listener.close)
        listener.bind(str(self.directory / (stem + '.sock')))

    def identify(self):
        return physical.bundle_identity(self.bundle, self.env, self.launcher, self.table)

    def test_verified_bundle_joins_custody_and_returns_its_kernel_identity(self):
        self.assertNotIn(self.target.pid, self.launcher.known_pids())
        self.assertEqual(self.identify(), self.table.read(self.target.pid))
        self.assertIn(self.target.pid, self.launcher.known_pids())
        self.assertNotEqual(self.target.pid, self.launcher.process.pid)

    def test_public_marker_walk_finds_the_independent_session_only_when_requested(self):
        self.assertTrue(self.launcher.walk())
        self.assertNotIn(self.target.pid, self.launcher.known_pids())
        self.assertTrue(self.launcher.walk(include_marker=True))
        self.assertIn(self.target.pid, self.launcher.known_pids())

    def test_wrong_executable_is_rejected_before_attribution(self):
        self.bundle = self.bundle.with_name('Other.app')
        with self.assertRaisesRegex(physical.Failure, 'private bundle executable'):
            self.identify()
        self.assertNotIn(self.target.pid, self.launcher.known_pids())

    def test_wrong_environment_is_rejected_before_attribution(self):
        self.env['SONICTERM_LOG_DIR'] += '-foreign'
        with self.assertRaisesRegex(physical.Failure, 'environment mismatch: SONICTERM_LOG_DIR'):
            self.identify()
        self.assertNotIn(self.target.pid, self.launcher.known_pids())

    def test_two_numeric_sockets_are_ambiguous(self):
        self.bind(str(self.launcher.process.pid))
        with self.assertRaisesRegex(physical.Failure, 'ambiguous private MCP endpoint'):
            self.identify()

    def test_single_nonnumeric_socket_is_rejected(self):
        (self.directory / f'{self.target.pid}.sock').unlink()
        self.bind('foreign')
        with self.assertRaisesRegex(physical.Failure, 'ambiguous private MCP endpoint'):
            self.identify()

    def test_numeric_regular_file_is_not_a_socket(self):
        endpoint = self.directory / f'{self.target.pid}.sock'
        endpoint.unlink()
        endpoint.touch()
        with self.assertRaisesRegex(physical.Failure, 'private MCP endpoint'):
            self.identify()
        self.assertNotIn(self.target.pid, self.launcher.known_pids())


class EvidenceTests(unittest.TestCase):
    def test_sample_arithmetic_distinguishes_missing_zero_and_growth(self):
        self.assertEqual(physical.summary([100, 325, 75]),
                         {"count": 3, "first": 100, "peak": 325, "last": 75, "delta": -25, "peak_to_last": 250})
        self.assertEqual(physical.summary([0, 17])["delta"], 17)
        self.assertIsNone(physical.summary([]))
        for invalid in (None, True, -1, 1.5):
            with self.assertRaises(ValueError):
                physical.summary([100, invalid])

    def test_missing_metal_never_becomes_an_allocator_or_os_measurement(self):
        line = ("2026-01-01T00:00:00Z INFO memory: memory snapshot allocator_allocated_bytes=78 "
                "graphics_os_source=task_vm_info graphics_os_footprint_bytes=89 "
                "graphics_os_nofootprint_bytes=0 graphics_requested_live_bytes=123")
        entry = physical.memory_event(line)
        self.assertEqual(entry["graphics_os_footprint_bytes"], 89)
        self.assertEqual(entry["graphics_os_nofootprint_bytes"], 0)
        self.assertEqual(entry["graphics_requested_live_bytes"], 123)
        self.assertIsNone(entry["metal_current_allocated_bytes"])
        self.assertIsNone(physical.memory_event(line.replace("memory snapshot", "other event")))
        self.assertIsNone(physical.memory_event(line.replace("=89", "=unsupported"))["graphics_os_footprint_bytes"])

    def test_ledger_requires_evidence_and_defaults_unattempted_cases_to_missing(self):
        ledger = physical.Ledger("a" * 40, {"python": "3.12"})
        with self.assertRaises(ValueError):
            ledger.record("nvim", "tested", "", {})
        with self.assertRaises(ValueError):
            ledger.record("nvim", "tested", "editor returned", {})
        with self.assertRaises(ValueError):
            ledger.record("nvim", "success", "editor returned", {"pid": 9})
        ledger.record("nvim", "tested", "saved edit", {"pane": "4"})
        ledger.record("ssh", "impossible", "no controlled SSH fixture", {"exit": 1})
        with tempfile.TemporaryDirectory() as directory:
            ledger.write(Path(directory))
            report = json.loads((Path(directory) / "coverage.json").read_text())
            markdown = (Path(directory) / "coverage.md").read_text()
        self.assertEqual(report["tree"], "a" * 40)
        self.assertEqual(report["versions"]["python"], "3.12")
        for name, state in (("nvim", "tested"), ("ssh", "impossible"), ("tmux", "missing"),
                            ("metal_current_allocated_bytes", "missing")):
            self.assertEqual(report["coverage"][name]["status"], state)
            self.assertTrue(report["coverage"][name]["reason"])
            self.assertIn(f"| {name} | {state} |", markdown)
        self.assertIn("saved edit", markdown)
        self.assertIn("no controlled SSH fixture", markdown)

    def test_upload_evidence_is_bound_to_the_phase_and_actual_glyph_writes(self):
        line = ('2026-01-01T00:00:00Z DEBUG memory: renderer atlas upload synchronized '
                'software_presenter=false atlas="glyph" dirty_rects=3 upload_calls=2 uploaded_bytes=64')
        stamp = physical.perf_memory.parse_utc_stamp(line)
        self.assertEqual(physical.upload_totals([line, line], stamp, stamp + 1), {"bytes": 128, "calls": 4})
        for other in [line.replace('"glyph"', '"image"'), line.replace("false", "true"),
                      line.replace("00:00:00", "00:00:02")]:
            self.assertEqual(physical.upload_totals([other], stamp, stamp + 1), {"bytes": 0, "calls": 0})

    def test_stream_fixture_emits_real_color_and_final_markers(self):
        import contextlib
        import io
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            physical.stream("worker", 3, 0)
        self.assertIn("\x1b[", output.getvalue())
        self.assertIn("worker-000002", output.getvalue())
        self.assertIn("worker-DONE", output.getvalue())

    def test_ssh_is_loopback_only_and_never_uses_an_agent_or_the_users_files(self):
        argv = physical.ssh_client(Path("/tmp/private-fixture"), 12345)
        self.assertIn("127.0.0.1", argv)
        for option in ("BatchMode=yes", "IdentityAgent=none", "IdentitiesOnly=yes", "StrictHostKeyChecking=yes",
                       "GlobalKnownHostsFile=/dev/null", "ForwardAgent=no"):
            self.assertIn(option, argv)
        self.assertIn("/tmp/private-fixture/client", argv)
        self.assertIn("UserKnownHostsFile=/tmp/private-fixture/known_hosts", argv)
        self.assertEqual(argv[argv.index("-F") + 1], "/dev/null")


class RunnerTests(unittest.TestCase):
    def test_metal_samples_bind_to_the_launched_pid_and_preserve_missing(self):
        field = 'metal_current_allocated_bytes'
        listing = {'instance_pid': 51, 'control': 'agent', 'read': 'any', 'partial': False, 'panes': []}
        self.assertIsNone(physical.metal_reading(listing, 51))
        for value in (None, 0, 8456):
            self.assertEqual(physical.metal_reading({**listing, field: value}, 51), value)
        for invalid in (False, -1, 1.5, '89', 2**64):
            with self.assertRaises(physical.Failure):
                physical.metal_reading({**listing, field: invalid}, 51)
        with self.assertRaises(physical.Failure):
            physical.metal_reading({**listing, field: 123}, 52)

    def test_metal_coverage_needs_complete_samples_in_each_verified_phase(self):
        field = 'metal_current_allocated_bytes'
        frame = ('2026-01-01T00:00:02Z DEBUG frame_counters: [frame_counters] window=main '
                 'span_ms=500 gpu_frames=2')
        upload = ('2026-01-01T00:00:02Z DEBUG memory: renderer atlas upload synchronized '
                  'software_presenter=false atlas="glyph" upload_calls=1 uploaded_bytes=64')
        stamp = physical.perf_memory.parse_utc_stamp(frame)
        intervals = {phase: (stamp + index * 2 - 1, stamp + index * 2 + 1)
                     for index, phase in enumerate(physical.PHASES)}
        for final in (None, 0, 321):
            ledger = physical.Ledger('a' * 40, {})
            ledger.record('tab_churn', 'tested', 'tabs closed', {'count': 12})
            ledger.samples = [{'phase': phase, 'pid': 9, 'phys_footprint': 100, field: value}
                              for phase in physical.PHASES for value in (970, 1100, 410)]
            ledger.samples[-1][field] = final
            ledger.samples.append({'phase': 'churn', 'pid': 99, 'phys_footprint': 9999, field: 9999})
            physical.finish_phases(ledger, 9, intervals, [frame, upload, frame.replace('00:00:02', '00:00:06')])
            self.assertEqual(ledger.coverage[field]['status'], 'missing' if final is None else 'tested')
            self.assertEqual(ledger.coverage['upload']['evidence'][field]['peak'], 1100)
            self.assertEqual(ledger.coverage['idle']['evidence'][field]['peak_to_last'], 690)
            if final is not None:
                self.assertEqual(ledger.coverage['churn']['evidence'][field]['last'], final)

    def test_sampler_uses_the_locked_control_transport_for_each_memory_request(self):
        import subprocess
        import threading
        client, server = socket.socketpair()
        session = physical.Session.__new__(physical.Session)
        session.connection = client
        session.sequence = 0
        session.control_lock = threading.Lock()
        session.process = subprocess.Popen([sys.executable, '-c', 'import time;time.sleep(10)'])
        session.pid = session.process.pid
        try:
            with client, server:
                content = {'instance_pid': session.pid, 'control': 'agent', 'read': 'any', 'partial': False,
                           'panes': [], 'metal_current_allocated_bytes': 1234}
                reply = {'jsonrpc': '2.0', 'id': 1, 'result': {'isError': False, 'structuredContent': content}}
                server.sendall((json.dumps(reply) + '\n').encode())
                self.assertEqual(session.metal_bytes(), 1234)
                sent = json.loads(server.recv(4096))
                self.assertEqual(sent['params'], {'name': 'list_panes', 'arguments': {'include_memory': True}})
        finally:
            session.process.kill()
            session.process.wait(timeout=5)

    def test_stream_child_is_real_bounded_and_reaped(self):
        with tempfile.TemporaryDirectory() as directory:
            completed = physical.command(physical.worker("worker", 4, 0), Path(directory), dict(os.environ))
            self.assertEqual(completed.returncode, 0, completed.stderr)
            self.assertIn(b"worker-000003", completed.stdout)
            self.assertIn(b"worker-DONE", completed.stdout)

    def test_coverage_cannot_promote_an_unobserved_phase(self):
        ledger = physical.Ledger("b" * 40, {})
        ledger.samples = [{"phase": "upload", "pid": 5, "phys_footprint": 11},
                          {"phase": "upload", "pid": 5, "phys_footprint": 25},
                          {"phase": "churn", "pid": 5, "phys_footprint": 17},
                          {"phase": "churn", "pid": 6, "phys_footprint": 999}]
        physical.finish_phases(ledger, 5, {"upload": (1, 2), "churn": (3, 4)}, [])
        self.assertEqual(ledger.coverage["upload"]["status"], "missing")
        self.assertEqual(ledger.coverage["idle"]["status"], "missing")
        self.assertEqual(ledger.coverage["churn"]["status"], "missing")
        self.assertEqual(ledger.coverage["churn"]["evidence"]["phys_footprint"]["peak"], 17)
        self.assertEqual(ledger.coverage["metal_current_allocated_bytes"]["status"], "missing")

    def test_phase_totals_exclude_other_windows_and_counter_spans_crossing_the_boundary(self):
        line = ('2026-01-01T00:00:02Z DEBUG frame_counters: [frame_counters] window=main span_ms=1000 '
                'gpu_frames=4 buffer_write_calls=6 upload_slot_uses=3 vertex_bytes=1200')
        stamp = physical.perf_memory.parse_utc_stamp(line)
        ledger = physical.Ledger('b' * 40, {})
        ledger.samples = [{'phase': 'churn', 'pid': 5, 'phys_footprint': value} for value in (11, 19)]
        ledger.record('tab_churn', 'tested', 'tabs closed', {'count': 12})
        physical.finish_phases(ledger, 5, {'churn': (stamp - 1, stamp + 1)}, [
            line, line.replace('window=main', 'window=app'), line.replace('span_ms=1000', 'span_ms=1100')])
        row = ledger.coverage['churn']
        self.assertEqual(row['status'], 'tested')
        counters = row['evidence']['renderer']
        self.assertEqual((counters['gpu_frames'], counters['buffer_write_calls'], counters['vertex_bytes']), (4, 6, 1200))
        self.assertEqual(counters['upload_slot_uses'], 3)
        self.assertEqual(counters['upload_slot_fallbacks'], 0)

    def test_ssh_unavailable_is_distinct_from_an_unverified_success(self):
        with self.assertRaisesRegex(physical.Impossible, 'rejected'):
            physical.ssh_exit({'reason': 'exited', 'exit_code': 255})
        with self.assertRaises(physical.Failure) as caught:
            physical.ssh_exit({'reason': 'timeout'})
        self.assertNotIsInstance(caught.exception, physical.Impossible)
        physical.ssh_exit({'reason': 'exited', 'exit_code': 0})

    def test_history_search_requires_exact_marker_and_cursor_progress(self):
        pages = [{"busy": True}, {"matches": [], "next_before_row": "p900"},
                 {"matches": [{"line": "build-000001 Compiling module src/unit_1.rs", "row": "p3"}]}]
        cursors = []
        def page(cursor):
            cursors.append(cursor)
            return pages.pop(0)
        self.assertEqual(physical.find_history(page, "build-000001"), 2)
        self.assertEqual(cursors, [None, None, "p900"])
        with self.assertRaises(physical.Failure):
            physical.find_history(lambda cursor: {"matches": [], "next_before_row": "p900"}, "needle")
        with self.assertRaises(physical.Failure):
            physical.find_history(lambda cursor: {"matches": [{"line": "not-a-needle"}], "scan_complete": True}, "needle")

    def test_cli_rejects_unpinned_trees_and_never_reuses_an_output_directory(self):
        with tempfile.TemporaryDirectory() as directory:
            command = [sys.executable, "-B", str(Path(physical.__file__)), "--app", sys.executable, "--out", directory]
            for tree in ("main", "a" * 40):
                result = physical.command(command + ["--tree", tree], Path(directory), dict(os.environ))
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(b"error:", result.stderr)
            self.assertEqual(list(Path(directory).iterdir()), [])


if __name__ == "__main__":
    unittest.main(verbosity=2)
