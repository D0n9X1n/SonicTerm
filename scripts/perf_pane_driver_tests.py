"""Offline pane-driver checks; the fixtures never build or launch a native program."""

from __future__ import annotations

import contextlib
import dataclasses
import io
import itertools
import json
import os
from pathlib import Path, PureWindowsPath
import re
import shutil
import tempfile
import threading
import time
import unittest
from unittest import mock

import gate_model
import perf_arguments
import perf_atlas_tests
import perf_build_policy
import perf_counter_schema_tests
import perf_fallback_tests
import perf_cli
import perf_execution
import perf_execution_tests
import perf_focus
import perf_focus_tests
import perf_harness_sources
import perf_linux_display
import perf_linux_focus
import perf_linux_validation_tests as linux_fixture
import perf_main
import perf_outcomes
import perf_outcomes_tests
import perf_pane_driver as driver
import perf_pane_matrix as matrix
import perf_pane_matrix_tests as receipts
import perf_processes_tests as processes
import perf_scenarios
import perf_settings
import perf_smoke
import perf_watcher_tests
import perf_windows_tests
import perf_worktrees


HEAD = "b" * 40
PAIR = ["--base", matrix.BASE_SHA, "--head", HEAD, "--require-base", "--runs", "3"]
HOSTED = dict(GITHUB_ACTIONS="true", RUNNER_ENVIRONMENT="github-hosted", GITHUB_RUN_ID="123", GITHUB_RUN_ATTEMPT="1")


class LoggedGate(perf_watcher_tests.FakeGate):
    """Write the real gate envelope around synthetic child output, including the target-only build."""

    Step = gate_model.Step

    def run_step(self, step, index, root, log_dir, environ, output_limit_bytes=None):
        result = super().run_step(step, index, root, log_dir, environ, output_limit_bytes)
        body = result.log_path.read_bytes()
        gate = perf_settings.load_gate()
        build = step.id.startswith("build-")
        if build:
            target, = gate.target_compile_steps(step)
            target = dataclasses.replace(target, timeout_s=target.timeout_s - 0.125)
        else:
            target = step
        windows = perf_main.sys.platform == "win32"
        with result.log_path.open("wb") as stream:
            gate._write_header(stream, target, target.argv, root)
            if windows:
                command = (r"C:\tools\cargo.exe", *target.argv[1:]) if build else target.argv
                stream.write((f"[local-gate] phase=execution policy={target.windows_policy.value} "
                              f"argv={json.dumps(command)} env_overrides=[]\n").encode())
            stream.write(body + b"\n")
            detail = ""
            if windows:
                custody = result.custody if step.id == "harness" else perf_windows_tests.custody()
                stream.write((f"[local-gate] phase=execution result=PASS exit=0 custody={json.dumps(custody)}\n").encode())
                detail = "execution=PASS"
            gate._finish(stream, target, result.log_path, time.monotonic(), result.status, result.exit_code, detail)
            if build:
                gate._finish(stream, step, result.log_path, time.monotonic(), result.status, result.exit_code, "")
        if self.damage == step.id:
            result.log_path.write_bytes(result.log_path.read_bytes() * 2)
        return result


class PaneDriverTests(unittest.TestCase):
    def test_only_full_same_count_cells_enter_the_dedicated_mode(self):
        # The matrix is not a normal scenario selection or an extension of the Linux short profile.
        with contextlib.redirect_stderr(io.StringIO()):
            for cell in matrix.CELLS:
                args = perf_arguments.parse_args([*PAIR, "--pane-matrix", cell])
                self.assertEqual(args.pane_matrix, [cell])
            repeated = [*PAIR, "--pane-matrix", "1:quiet", "--pane-matrix", "1:control-S2"]
            self.assertEqual(perf_arguments.parse_args(repeated).pane_matrix, ["1:quiet", "1:control-S2"])
            bad = [[*PAIR, "--pane-matrix", cell] for cell in ("2:multiple", "1:one", "4:control-S3", "S3", "2:../all")]
            bad += [repeated + ["--pane-matrix", cell] for cell in ("2:all", "1:quiet")]
            bad += [repeated + [flag] for flag in ("--smoke", "--short", "--alloc", "--keep", "--laps", "--counters",
                                                    "--check-previous-release")]
            bad += [repeated + [flag, "S2"] for flag in ("--scenario", "--laps-scenario", "--counters-scenario")]
            bad += [repeated[:4] + repeated[5:], repeated[:5] + repeated[7:], repeated[:6] + ["2"] + repeated[7:],
                    ["--base", "a" * 40, *repeated[2:]], [*PAIR[:3], "HEAD", *repeated[4:]]]
            for argv in bad:
                with self.subTest(argv=argv), self.assertRaises(SystemExit) as error:
                    perf_arguments.parse_args(argv)
                self.assertEqual(error.exception.code, 2)

    def test_hosted_identity_is_required_before_the_gate_or_output(self):
        # A local process, a self-hosted runner or a stale run identity cannot start a shard.
        with tempfile.TemporaryDirectory() as temporary, mock.patch.object(
                perf_settings, "load_gate", side_effect=AssertionError("loaded gate")), \
                contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            out = Path(temporary) / "never-created"
            for platform in ("darwin", "linux", "win32"):
                for environ in ({}, dict(HOSTED, RUNNER_ENVIRONMENT="self-hosted"), dict(HOSTED, GITHUB_RUN_ID=""),
                                dict(HOSTED, GITHUB_RUN_ATTEMPT="0")):
                    with self.subTest(platform=platform, environ=environ), mock.patch.object(perf_main.sys, "platform", platform), \
                            mock.patch.object(os, "environ", environ):
                        code = perf_main.main([*PAIR, "--pane-matrix", "1:quiet", "--out", str(out)])
                        self.assertNotEqual(code, 0)
                        self.assertFalse(out.exists())

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        # The CLI resolves --out, so all archive paths need the same spelling of the temp root.
        self.root = Path(temporary.name).resolve()
        self.work = self.root / "work"
        self.out = self.root / "out"
        self.cells = []
        self.shas = {matrix.BASE_SHA: matrix.BASE_SHA, HEAD: HEAD}
        self.raw_change = json.dumps
        self.display_settled = True
        self.remove_fails = False
        self.render_line = None
        self.sampled = threading.Event()
        self.scratch = None
        self.hide = None
        self.split_actor = True
        self.repeat_actor = False
        self.bad_focus = False
        self.gate = LoggedGate(self.step)
        self.gate.damage = None
        self.feature_sides = {"head"}
        self.methods = ["arm_pane_matrix_echo", "pane_matrix_presented"]
        self.gate.PERF_CFG_BUILDS = dict(self.gate.PERF_CFG_BUILDS)

    def bounded(self, _runner, argv, timeout_s):
        # Exercise the real worktree, overlay and build policy without invoking git or Cargo.
        self.assertGreater(timeout_s, 0)
        if argv[:2] == ("git", "rev-parse"):
            return perf_focus_tests.command(argv, self.shas[argv[-1].partition("^")[0]] + "\n")
        if argv[:3] == ("git", "worktree", "add"):
            tree = Path(argv[-2])
            (tree / perf_settings.HARNESS_DIRECTORY).mkdir(parents=True)
            # Use all ordinary features and cfgs so the real single reviewed head entry is selected.
            manifest = perf_atlas_tests.FIVE_FEATURES_MANIFEST
            logging = tree / perf_counter_schema_tests.LOGGING_LIB
            logging.parent.mkdir(parents=True)
            logging.write_text(perf_counter_schema_tests.LOGGING_WITH_FILTER, encoding="utf-8")
            for entry in self.gate.HARNESS_API_CFGS:
                for crate, owner, method in entry.methods:
                    source = tree / crate / "fixture.rs"
                    source.parent.mkdir(parents=True, exist_ok=True)
                    with source.open("a", encoding="utf-8") as stream:
                        stream.write(f"impl {owner} {{\n    pub fn {method}(&self) {{}}\n}}\n")
            app = tree / perf_harness_sources.APP_SOURCE_DIRECTORY / "hooks.rs"
            methods = perf_atlas_tests.TRIM_SOURCE + perf_fallback_tests.HOOK_SOURCE
            if tree.name in self.feature_sides:
                manifest += "perf-presented-echo = []\n"
                for method in self.methods:
                    methods += f"impl App {{\n    pub fn {method}(&self) {{}}\n}}\n"
            app.write_text(methods, encoding="utf-8")
            (tree / perf_settings.APP_MANIFEST).write_text(manifest, encoding="utf-8")
            (tree / perf_settings.HARNESS_DIRECTORY / "main.rs").write_text(tree.name, encoding="utf-8")
            fonts = tree / "assets" / "fonts"
            fonts.mkdir(parents=True)
            (fonts / "fixture.ttf").write_bytes(b"font")
        elif argv[:3] == ("git", "worktree", "remove"):
            if self.remove_fails:
                return perf_focus_tests.command(argv, "", exit_code=1, stderr="busy")
            tree = Path(argv[-1])
            self.assertEqual(tree.parent, self.work)
            shutil.rmtree(tree)
        else:
            self.fail(argv)
        return perf_focus_tests.command(argv, "")

    @contextlib.contextmanager
    def display(self, environ, out, _runner):
        # The final display receipt only exists after teardown, never during a run.
        try:
            yield dict(environ, DISPLAY=":91", SONICTERM_PERF_X11_DISPLAY=":91", SONICTERM_PERF_XVFB_PID="21",
                       VK_DRIVER_FILES=linux_fixture.ICD, VK_ICD_FILENAMES=linux_fixture.ICD)
        finally:
            self.assertFalse((out / "pane-matrix.json").exists())
            perf_outcomes._write_json(out / "linux-display.json", dict(display=":91", xvfb_pid=21, wm_pid=22,
                                      icd=linux_fixture.ICD, problems=[], settled=self.display_settled))

    def sample(self, watcher, environ, _run):
        self.assertEqual(environ["DISPLAY"], ":91")
        self.sampled.set()
        return dict(start_ns=self.start + 1, end_ns=self.start + 2, xid=99 if self.bad_focus else 32,
                    pid=watcher.harness_pid, error=None)

    def step(self, step):
        self.assertGreater(step.timeout_s, 0)
        if step.id.startswith("build-"):
            side, example = step.id.split("-", 2)[1:]
            self.assertEqual("perf-presented-echo" in step.argv[-1].split(","), side == "head")
            executable = example + (".exe" if self.platform == "win32" else "")
            binary = self.work / f"target-{side}" / "release" / "examples" / executable
            binary.parent.mkdir(parents=True)
            binary.write_bytes(side.encode())
            artifact = dict(reason="compiler-artifact", target=dict(name=example, kind=["example"]),
                            features=["default", *step.argv[-1].split(",")], executable=str(binary))
            return "PASS", 0, json.dumps(artifact) + '\n{"reason":"build-finished","success":true}\n'
        if step.id == "list-scenarios":
            return "PASS", 0, json.dumps(dict(schema_version=1, scenarios=[
                dict(id=name, variants=["default"], title=name, timeout_s=480 if name == "S3" else 300,
                     short_timeout_s=30) for name in ("S2", "S3", "S13")]))
        self.assertEqual(step.id, "harness")
        binary, flag, cell, managed, hash_flag, digest, scratch = step.argv
        self.assertEqual((flag, managed, hash_flag), ("--pane-matrix", "--managed", "--harness-hash"))
        self.assertRegex(digest, r"^[0-9a-f]{64}$")
        slot = len(self.cells) % 6 + 1
        side = Path(binary).read_text(encoding="utf-8")
        self.assertEqual(self.gate.roots[-1], self.work / side)
        self.cells.append((cell, side))
        self.scratch = Path(scratch)
        raw = receipts.trial(cell, slot)
        for key in ("identity", "side", "sha", "slot", "settings", "cleanup"):
            del raw[key]
        pid = perf_watcher_tests.HARNESS_PID
        raw.update(harness_pid=pid, managed=True, harness_hash=digest, finish_session_settled=True,
                   monitor=dict(name="screen", refresh_rate_millihertz=60000, scale_factor=1.0))
        self.sampled.clear()
        self.start = raw["go_ns"]
        actor = processes.RECORD_TEXT
        self.host.table.processes = processes.FakeTable(processes.leader(), processes.anchor(), perf_watcher_tests.harness_process()).processes
        adapter = "wgpu adapter selected backend=Metal name=Apple driver= device_type=IntegratedGpu software_rendering=false"
        if self.platform == "win32":
            self.host.table.processes = perf_windows_tests.program_table().processes
            self.gate.custody = perf_windows_tests.custody()
            actor = perf_windows_tests.PROGRAM_TEXT
            adapter = perf_outcomes_tests.WINDOWS_ADAPTER_LINE
        elif self.platform == "linux":
            adapter = "wgpu adapter selected backend=Vulkan name=llvmpipe driver=Mesa device_type=Cpu software_rendering=true"
            raw["linux"] = dict(window=dict(pid=pid, xid=32, display=":91"), native_focused_at_go=True,
                                has_focus_at_go=True, focus_lost=False, go_ns=self.start, end_ns=raw["end_ns"])
        self.scratch.mkdir()
        (self.scratch / "logs").mkdir()
        (self.scratch / "logs" / "app.log").write_text(self.render_line or adapter, encoding="utf-8")
        (self.scratch / "sessions").mkdir()
        (self.scratch / "harness.pid").write_text(str(pid), encoding="utf-8")
        (self.scratch / "sessions" / "0.json").write_text(actor, encoding="utf-8")
        roles = int(cell.partition(":")[0]) if self.split_actor else 1
        for role in range(1, roles):
            if self.platform == "win32":
                program = perf_windows_tests.PROGRAM_PID + (0 if self.repeat_actor else role)
                self.host.table.processes[program] = processes.FakeProcess(
                    program, 0, 0, command="perf_scenarios.exe", start=str(program), ppid=pid)
                perf_outcomes._write_json(self.scratch / "sessions" / f"{role}.json",
                                          dict(role=role, program_pid=program, tty="none"))
                continue
            leader = 500 if self.repeat_actor else 500 + role * 2
            self.host.table.processes[leader] = processes.leader(pid=leader, pgid=leader, sid=leader)
            self.host.table.processes[leader + 1] = processes.anchor(pid=leader + 1, pgid=leader, sid=leader)
            perf_outcomes._write_json(self.scratch / "sessions" / f"{role}.json",
                                      dict(role=role, leader_pid=leader, anchor_pid=leader + 1, tty="fixture"))
        perf_execution_tests.wait_for(lambda: (self.scratch / "acks" / str(roles - 1)).exists())
        if self.platform == "linux":
            self.assertTrue(self.sampled.wait(3))
            perf_outcomes._write_json(self.scratch / "linux-window.json", raw["linux"]["window"])
            for mark in ("go", "end"):
                perf_outcomes._write_json(self.scratch / f"linux-{mark}.json",
                                          dict(pid=pid, xid=32, monotonic_ns=raw[mark + "_ns"]))
        (self.scratch / "result.json").write_text(self.raw_change(raw), encoding="utf-8")
        if self.hide:
            (self.scratch / self.hide).unlink()
        return "PASS", 0, "finished\n"

    def compare(self, *cells, platform="darwin"):
        self.platform = platform
        sample_times = itertools.count(1)

        def front(argv, _bound):
            return perf_focus_tests.command(argv, "[ NULL ]\n", unix_s=next(sample_times))

        self.host = perf_outcomes.Host(self.gate, processes.FakeTable(), front,
                                       self.root / "home", self.root, set(), HOSTED, clock=lambda: processes.LAUNCH_UNIX_S,
                                       platform=platform)
        if platform == "win32":
            self.host.front_sample = lambda: perf_focus.classify_foreground(123, 123, None, unix_s=next(sample_times))
        argv = [*PAIR, "--out", str(self.out)]
        for cell in cells:
            argv.extend(["--pane-matrix", cell])
        with contextlib.ExitStack() as stack:
            for owner, name, value in [(perf_main.sys, "platform", platform), (os, "environ", HOSTED),
                                       (perf_settings, "load_gate", lambda: self.gate),
                                       (perf_build_policy, "gate_problem", lambda _gate: None),
                                       (perf_worktrees, "work_directory", lambda _stamp: self.work),
                                       (perf_scenarios, "LINUX_SHARED_ASSETS", self.root / "uninstalled"),
                                       (perf_focus, "bounded_command", self.bounded),
                                       (perf_smoke, "production_host", lambda _gate: self.host),
                                       (perf_linux_display, "owned_display", self.display),
                                       (perf_linux_focus, "sample_x11", self.sample),
                                       (perf_execution.perf_watcher, "WATCH_INTERVAL_S", 0.005)]:
                stack.enter_context(mock.patch.object(owner, name, value))
            stack.enter_context(mock.patch.object(perf_cli.perf_driver, "_compare", side_effect=AssertionError("ordinary mode")))
            self.output = io.StringIO()
            stack.enter_context(contextlib.redirect_stdout(self.output))
            stack.enter_context(contextlib.redirect_stderr(self.output))
            return perf_main.main(argv)

    def test_efficiency_shard_writes_a_comparison_from_replayable_bound_samples(self):
        # A replay may only use the process creation stamp the live observer actually saw.
        original = perf_watcher_tests.harness_process
        def encode(raw):
            raw["efficiency"] = dict(pid=raw["harness_pid"], start_us=1_000_500_000, phase="typing",
                                     panes=[role["pane"] for role in raw["roles"]], end_bytes=123456)
            return json.dumps(raw)
        self.raw_change = encode
        with mock.patch.object(perf_watcher_tests, "harness_process", lambda: original(start="1000.500000")):
            self.assertEqual(self.compare("2:quiet", "2:one"), 0, self.output.getvalue())
        report = self.out / "comparison.md"
        self.assertTrue(report.is_file())
        table = report.read_text(encoding="utf-8")
        for metric in ("isolation_p95_ratio", "isolation_p99_ratio", "cpu_s_per_mb", "phys_footprint_end_bytes"):
            self.assertIn(f"| {metric} |", table)
        document = driver.read_object(self.out / driver.SHARD)
        entries = driver.load_shard(self.out, document["identity"], ["2:quiet", "2:one"])
        trial = entries[0]["trials"][0]
        self.assertEqual(trial["harness_start"], "1000.500000")
        self.assertEqual(trial["efficiency"]["end_bytes"], 123456)
        sample = self.out / "2-quiet/01-base/scratch/result.json"
        raw = driver.read_object(sample)
        raw["efficiency"]["end_bytes"] += 1
        sample.write_text(json.dumps(raw), encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "inventory differs"):
            driver.load_shard(self.out, document["identity"], ["2:quiet", "2:one"])

    def test_driver_reuses_one_clean_pair_and_publishes_six_ordered_trials_per_cell(self):
        # Real CLI, overlay, scheduler, session acknowledgements, classification, cleanup and export.
        cells = ("1:quiet", "1:all", "1:control-S2", "1:control-S3")
        self.assertEqual(self.compare(*cells), 0, self.output.getvalue())
        self.assertEqual(self.cells, [(cell, side) for cell in cells for side in matrix.ORDER])
        self.assertEqual(sum(step.id.startswith("build-") for step in self.gate.steps), 2)
        self.assertFalse(self.work.exists())
        document = json.loads((self.out / "pane-matrix.json").read_text(encoding="utf-8"))
        self.assertEqual(set(document), {"schema_version", "identity", "entries"})
        self.assertEqual(document["schema_version"], 1)
        self.assertEqual(document["identity"], dict(receipts.expected(), harness_hash=self.gate.steps[-1].argv[-2]))
        self.assertEqual([entry["cell"] for entry in document["entries"]], list(cells))
        for entry in document["entries"]:
            matrix.compare_cell(entry["trials"], document["identity"], entry["cell"], quiet=document["entries"][0]["trials"])
        self.assertEqual(driver.load_shard(self.out, document["identity"], cells), document["entries"])
        self.assertEqual(len(list(self.out.rglob("cleanup.json"))), 24)
        self.assertEqual(len(list(self.out.rglob("front-samples.log"))), 24)
        self.assertEqual(len(list(self.out.rglob("result.json"))), 24)
        self.assertFalse(self.scratch.exists())
        self.assertNotEqual(self.compare("1:quiet"), 0, "a second invocation must not reuse an output")
        self.assertEqual(len(self.cells), 24)

    def test_windows_job_and_linux_owned_display_are_not_synthetic_receipts(self):
        # The native payload contains neither custody nor X11 samples; only the live observer supplies them.
        for platform in ("win32", "linux"):
            with self.subTest(platform=platform):
                self.out = self.root / platform
                self.assertEqual(self.compare("1:control-S3", platform=platform), 0, self.output.getvalue())
                document = json.loads((self.out / "pane-matrix.json").read_text(encoding="utf-8"))
                records = document["entries"][0]["trials"]
                matrix.compare_cell(records, document["identity"], "1:control-S3")
                self.assertEqual(driver.load_shard(self.out, document["identity"], ["1:control-S3"]), document["entries"])
                if platform == "linux":
                    self.assertEqual(records[0]["linux"]["wm_pid"], 22)
                    self.assertTrue(records[0]["linux"]["samples"])
                    self.assertEqual(len(list(self.out.rglob("linux-focus.json"))), 6)
                else:
                    self.assertEqual(records[0]["cleanup"]["before_cleanup"]["active_processes"], 0)

    def test_bad_result_or_unsettled_teardown_stops_without_an_accepted_shard(self):
        # Missing, duplicate, stale or self-attested facts may not be repaired by driver metadata.
        for name, change in [
                ("duplicate", lambda raw: json.dumps(raw).replace('"schema_version": 1', '"schema_version": 1, "schema_version": 1')),
                ("hash", lambda raw: json.dumps(dict(raw, harness_hash="a" * 64))),
                ("identity", lambda raw: json.dumps(dict(raw, identity=receipts.expected()))),
                ("slot", lambda raw: json.dumps(dict(raw, slot=6))),
                ("side", lambda raw: json.dumps(dict(raw, side="head"))),
                ("pid", lambda raw: json.dumps(dict(raw, harness_pid=901))),
                ("cell", lambda raw: json.dumps(dict(raw, cell="1:quiet"))),
                ("managed", lambda raw: json.dumps(dict(raw, managed=False))),
                ("cleanup", lambda raw: json.dumps(dict(raw, cleanup={}))),
                ("settled", lambda raw: json.dumps(dict(raw, finish_session_settled=False))),
                ("bytes", lambda raw: json.dumps(dict(raw, roles=[]))),
                ("missing", json.dumps), ("ack", json.dumps), ("wrong-adapter", json.dumps)]:
            with self.subTest(name=name):
                self.out = self.root / name
                self.cells.clear()
                self.raw_change = change
                self.hide = {"missing": "result.json", "ack": "acks/0"}.get(name)
                self.render_line = perf_outcomes_tests.WINDOWS_ADAPTER_LINE if name == "wrong-adapter" else None
                self.assertNotEqual(self.compare("1:control-S3"), 0, self.output.getvalue())
                self.assertEqual(len(self.cells), 1)
                self.assertFalse((self.out / "pane-matrix.json").exists())
                self.assertFalse(self.work.exists())
                self.assertFalse(self.scratch.exists())
                self.assertTrue(list(self.out.rglob("cleanup.json")))

    def test_linux_cannot_publish_after_failed_focus_or_display_teardown(self):
        for name in ("focus", "display", "companion"):
            with self.subTest(name=name):
                self.out = self.root / name
                self.cells.clear()
                self.bad_focus = name == "focus"
                self.display_settled = name != "display"
                self.hide = "linux-end.json" if name == "companion" else None
                self.assertNotEqual(self.compare("1:control-S3", platform="linux"), 0)
                self.assertFalse((self.out / "pane-matrix.json").exists())
                self.assertFalse(self.work.exists())

    def test_resolved_sha_and_worktree_cleanup_are_mandatory(self):
        self.shas[HEAD] = "d" * 40
        self.assertNotEqual(self.compare("1:quiet"), 0)
        self.assertFalse(self.cells)
        self.assertFalse(self.work.exists())
        self.shas[HEAD] = HEAD
        self.out = self.root / "second"
        self.remove_fails = True
        self.assertNotEqual(self.compare("1:control-S3"), 0)
        self.assertFalse((self.out / "pane-matrix.json").exists())

    def test_only_the_head_may_declare_the_presented_echo_feature(self):
        for sides in (set(), {"base", "head"}):
            with self.subTest(sides=sides):
                self.feature_sides = sides
                self.out = self.root / f"feature-{len(sides)}"
                self.assertNotEqual(self.compare("1:quiet"), 0)
                self.assertFalse(self.gate.steps)
                self.assertFalse((self.out / "pane-matrix.json").exists())

    def test_shard_reader_rejects_missing_artifacts_changed_observations_and_duplicate_keys(self):
        # An upload containing only a self-consistent summary must not stand in for the observations.
        cell = "1:control-S3"
        self.assertEqual(self.compare(cell, platform="linux"), 0, self.output.getvalue())
        identity = dict(receipts.expected("linux"), harness_hash=self.gate.steps[-1].argv[-2])
        entries = driver.load_shard(self.out, identity, [cell])
        self.assertEqual(len(entries[0]["trials"]), 6)
        with self.assertRaises(ValueError):
            driver.load_shard(self.out, dict(identity, run_attempt=2), [cell])
        with self.assertRaises(ValueError):
            driver.load_shard(self.out, identity, ["1:quiet"])
        site = self.out / "1-control-S3" / "02-head"
        for file in [self.out / "build-pair.json", self.out / "linux-display.json", site / "linux-focus.json",
                     self.out / "01-build-head-perf_scenarios.log", self.out / "02-build-base-perf_scenarios.log",
                     self.out / "03-list-scenarios.log", self.out / "04-list-scenarios.log",
                     site / "cleanup.json", site / "home-check.json", site / "outcome.json", site / "01-harness.log",
                     site / "scratch/harness.pid", site / "scratch/acks/0", site / "scratch/sessions/0.json",
                     site / "scratch/linux-window.json", site / "scratch/linux-go.json", site / "scratch/linux-end.json",
                     site / "scratch/result.json", site / "scratch/logs/app.log"]:
            content = file.read_bytes()
            file.unlink()
            with self.subTest(missing=file), self.assertRaises((OSError, ValueError)):
                driver.load_shard(self.out, identity, [cell])
            file.write_bytes(content)
        for file, key, change in [(site / "scratch/result.json", "cpu_s", 20), (site / "outcome.json", "side", "base"),
                                  (site / "outcome.json", "exit_code", False), (site / "home-check.json", "unresolved", True),
                                  (site / "cleanup.json", "settled", False), (site / "linux-focus.json", "samples", []),
                                  (self.out / "build-pair.json", "features", {"base": [], "head": []})]:
            content = file.read_bytes()
            perf_outcomes._write_json(file, dict(json.loads(content), **{key: change}))
            with self.subTest(file=file, key=key), self.assertRaises(ValueError):
                driver.load_shard(self.out, identity, [cell])
            file.write_bytes(content)
        # The collector must not silently discard an extra attempt or an unlisted cell.
        for extra in [site.parent / "07-head", self.out / "4-quiet"]:
            extra.mkdir()
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                driver.load_shard(self.out, identity, [cell])
            extra.rmdir()
        file = self.out / driver.SHARD
        file.write_text('{"schema_version":1,' + file.read_text(encoding="utf-8")[1:], encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "duplicate"):
            driver.load_shard(self.out, identity, [cell])

    def test_raw_source_mismatch_rejects_the_first_head_and_cleans_the_pair(self):
        # A matching hash cannot make a legacy proof valid on a committed-echo build.
        self.raw_change = lambda raw: json.dumps(dict(raw, proof_source="legacy-guarded"))
        self.assertNotEqual(self.compare("1:quiet"), 0)
        self.assertEqual(self.cells, [("1:quiet", "base"), ("1:quiet", "head")])
        self.assertFalse(self.work.exists())
        self.assertFalse((self.out / driver.SHARD).exists())

    def test_split_run_needs_a_distinct_acknowledged_actor_for_each_role(self):
        # The workload has two panes but this gate fixture acknowledges only one role.
        self.split_actor = False
        self.assertNotEqual(self.compare("2:one"), 0)
        self.assertEqual(self.cells, [("2:one", "base")])
        self.assertFalse((self.out / driver.SHARD).exists())

    def test_multi_pane_receipts_need_one_live_session_per_role(self):
        # A split must run its own workload, not the ordinary S13 catalog variant used for its bound.
        self.assertEqual(self.compare("2:one"), 0, self.output.getvalue())
        expected = dict(receipts.expected(), harness_hash=self.gate.steps[-1].argv[-2])
        entries = driver.load_shard(self.out, expected, ["2:one"])
        self.assertEqual(len(entries[0]["trials"][0]["cleanup"]["sessions"]), 2)
        self.assertEqual(self.cells, [("2:one", side) for side in matrix.ORDER])

    def test_gate_build_key_cannot_substitute_an_unfeatured_head_command(self):
        # A copied catalog key alone cannot attest that the compiler was asked for committed proof.
        cfgs = self.gate.HARNESS_API_CFG_NAMES
        ordinary = self.gate.PERF_FEATURES
        self.gate.PERF_CFG_BUILDS[cfgs, (*ordinary, driver.FEATURE)] = self.gate.PERF_CFG_BUILDS[cfgs, ordinary]
        self.assertNotEqual(self.compare("1:quiet"), 0)
        self.assertFalse(self.gate.steps)

    def test_two_roles_cannot_reuse_a_session_even_with_distinct_pane_ids(self):
        self.repeat_actor = True
        self.assertNotEqual(self.compare("2:one"), 0)
        self.assertEqual(len(self.cells), 1)
        self.assertFalse((self.out / driver.SHARD).exists())

    def test_driver_rejects_native_side_metadata_and_missing_proof_on_either_build(self):
        # The producer cannot override the pinned base, backend, settings or selected proof route.
        for key, value in [("base_sha", HEAD), ("head_sha", matrix.BASE_SHA), ("platform", "windows"),
                           ("run_id", "124"), ("backend", "software"), ("alloc", True), ("proof_source", None)]:
            with self.subTest(key=key):
                self.out = self.root / key
                self.cells.clear()
                self.raw_change = lambda raw: json.dumps(dict(raw, **{key: value}))
                self.assertNotEqual(self.compare("1:control-S3"), 0)
                self.assertEqual(len(self.cells), 1)
                self.assertFalse((self.out / driver.SHARD).exists())

    def test_head_must_implement_both_echo_methods_before_building(self):
        # A manifest feature alone does not establish either producer hook.
        for method in self.methods:
            with self.subTest(only=method):
                self.out = self.root / method
                self.methods = [method]
                self.assertNotEqual(self.compare("1:control-S3"), 0)
                self.assertFalse(self.gate.steps)
                self.assertFalse(self.work.exists())

    def test_live_driver_stops_at_ambiguous_gate_evidence(self):
        # Last-match parsers must not schedule a trial from a repeated build, list or launch.
        for step in ("build-base-perf_scenarios", "list-scenarios", "harness"):
            with self.subTest(step=step):
                self.gate.damage = step
                self.out = self.root / step
                self.cells.clear()
                self.assertNotEqual(self.compare("1:control-S3"), 0)
                self.assertEqual(len(self.cells), int(step == "harness"))
                self.assertFalse(self.work.exists())
                self.assertFalse((self.out / driver.SHARD).exists())

    def archive(self, platform="darwin", cell="1:control-S3"):
        self.out = self.root / platform
        self.assertEqual(self.compare(cell, platform=platform), 0, self.output.getvalue())
        self.identity = dict(receipts.expected({"darwin": "macos", "win32": "windows", "linux": "linux"}[platform]),
                             harness_hash=self.gate.steps[-1].argv[-2])
        self.selection = [cell]
        document = driver.read_object(self.out / driver.SHARD)
        self.assertEqual(driver.load_shard(self.out, self.identity, self.selection), document["entries"])
        return self.out / cell.replace(":", "-") / "01-base"

    def reject_changes(self, name, changes):
        # Mutate only the named evidence, restoring it even when a negative assertion fails.
        original = {file: file.read_bytes() for file in changes}
        with self.subTest(case=name):
            try:
                for file, changed in changes.items():
                    if changed is None:
                        file.unlink()
                    else:
                        if not isinstance(changed, str):
                            changed = json.dumps(changed)
                        self.assertNotEqual(changed, original[file].decode())
                        file.write_text(changed, encoding="utf-8")
                with self.assertRaises((ValueError, OSError)):
                    driver.load_shard(self.out, self.identity, self.selection)
            finally:
                for file, content in original.items():
                    file.write_bytes(content)

    def test_gate_replay_binds_reviewed_builds_and_matching_lists(self):
        # Check both the gate envelope and Cargo/list output, not just a successful footer.
        site = self.archive()
        head = self.out / "01-build-head-perf_scenarios.log"
        base = self.out / "02-build-base-perf_scenarios.log"
        first, second = (self.out / f"0{index}-list-scenarios.log" for index in (3, 4))
        for file in (head, base, first, second, site / "01-harness.log"):
            text = file.read_text(encoding="utf-8")
            for bad in ("", "build failed\n", text * 2, text.replace("result=PASS", "result=FAIL")):
                self.reject_changes(file.name, {file: bad})
        # An extra numbered launch is ambiguous even if its contents match an accepted log.
        for file in (head, first, site / "01-harness.log"):
            extra = file.with_name("07" + file.name[2:])
            with self.subTest(duplicate=file.name):
                try:
                    extra.write_bytes(file.read_bytes())
                    with self.assertRaises(ValueError):
                        driver.load_shard(self.out, self.identity, self.selection)
                finally:
                    extra.unlink()
        for left, right in ((head, base), (first, second)):
            self.reject_changes("swapped " + left.name, {left: right.read_text(), right: left.read_text()})
        build = head.read_text()
        artifact = next(line for line in build.splitlines() if line.startswith('{"reason": "compiler-artifact"'))
        message = json.loads(artifact)
        for name, change in [
                ("no artifact", ""), ("repeated artifact", artifact + "\n" + artifact),
                ("malformed target", json.dumps(dict(message, target=["example"]))),
                ("wrong target", json.dumps(dict(message, target=dict(name="other", kind=["example"])))),
                ("wrong features", json.dumps(dict(message, features=list(self.gate.PERF_FEATURES)))),
                ("duplicate key", '{"executable":"bad",' + artifact[1:]),
                ("same binary", artifact.replace("target-head", "target-base"))]:
            self.reject_changes(name, {head: build.replace(artifact, change)})
        for source, change in [("rustc", "build"), (",perf-presented-echo", ""), ("--cfg", "--foo"),
                               ('"success":true', '"success":false')]:
            self.reject_changes(source, {head: build.replace(source, change)})
        listing = first.read_text()
        payload = next(line for line in listing.splitlines() if line.startswith("{"))
        for change in ("", "{", payload + "\n" + payload, '{"scenarios":[],' + payload[1:],
                       payload.replace('"S3"', '"S4"'), payload.replace("480", "481")):
            self.reject_changes("catalog", {first: listing.replace(payload, change)})
        self.reject_changes("unlisted workload", {file: file.read_text().replace('"S3"', '"S4"') for file in (first, second)})
        # Data following the inner verdict cannot be compiler output from the reviewed target.
        body = build.index(artifact)
        footer = build.index("[local-gate] result=")
        outer = build.rindex("[local-gate] result=")
        misplaced = build[:body] + build[footer:outer] + build[body:footer] + build[outer:]
        self.reject_changes("artifact outside gate", {head: misplaced})
        pair = self.out / "build-pair.json"
        data = driver.read_object(pair)
        self.reject_changes("nested feature", {pair: dict(data, features=dict(data["features"], base=[[]]))})
        self.reject_changes("nested cfg", {pair: dict(data, cfgs=[{}])})
        self.reject_changes("missing cfg", {pair: dict(data, cfgs=data["cfgs"][1:])})
        self.reject_changes("missing ordinary features", {pair: dict(data, features=dict(data["features"], base=[]))})

    def test_trial_matches_gate_argv_and_side_even_in_a_windows_archive(self):
        # Paths printed by the Windows runner must not be resolved on the aggregation host.
        for platform in ("darwin", "win32"):
            site = self.archive(platform)
            if platform == "win32" and os.name != "nt":
                # Render both plain command lines and JSON strings with a drive and backslashes.
                def archived(match):
                    remote = str(PureWindowsPath(r"D:\agent") / Path(match[0]).relative_to(self.root))
                    return json.dumps(remote)[1:-1] if match.string[match.start() - 1] == '"' else remote

                for file in [*self.out.glob("*.log"), *self.out.rglob("01-harness.log"), *self.out.rglob("outcome.json")]:
                    text = re.sub(re.escape(str(self.root)) + r'[^"\s]+', archived, file.read_text(encoding="utf-8"))
                    file.write_text(text, encoding="utf-8")
                driver.load_shard(self.out, self.identity, self.selection)
            file = site / "outcome.json"
            outcome = driver.read_object(file)
            other = driver.read_object(site.parent / "02-head" / "outcome.json")
            log = site / "01-harness.log"
            text = log.read_text()
            for index in (0, -1):
                for value in (None, "", "bad", other["argv"][index]):
                    argv = outcome["argv"].copy()
                    argv[index] = value
                    self.reject_changes((platform, index, value), {file: dict(outcome, argv=argv)})
            for before, after in (("target-base", "target-head"), ("S3-default", "S2-default")):
                self.reject_changes((platform, before), {file: file.read_text().replace(before, after),
                                                         log: text.replace(before, after)})
            nonce, reused = outcome["argv"][-1][-12:], other["argv"][-1][-12:]
            self.reject_changes("reused scratch", {file: file.read_text().replace(nonce, reused), log: text.replace(nonce, reused)})
            self.reject_changes("unrelated log", {log: (site.parent / "02-head" / log.name).read_text()})
            self.reject_changes("wrong log path", {file: dict(outcome, log=other["log"])})

    def test_foreground_replay_requires_complete_classifiable_commands(self):
        # Both platforms use hosted judgment, but malformed commands never mean no foreground.
        for platform in ("darwin", "win32"):
            site = self.archive(platform)
            file = site / "front-samples.log"
            line = file.read_text().splitlines()[0]
            sample = json.loads(line)
            for bad in (None, "", "{", line + "\n" + line, '{"argv":[],' + line[1:]):
                self.reject_changes((platform, bad), {file: bad})
            for key in sample:
                self.reject_changes((platform, key), {file: {field: value for field, value in sample.items() if field != key}})
            for key, value in [("stdout", ""), ("stdout", "malformed"), ("argv", ["other"]), ("timed_out", True),
                               ("exit_code", False), ("unix_s", False), ("stderr", None)]:
                self.reject_changes((platform, key, value), {file: dict(sample, **{key: value})})
            if platform == "win32":
                for stdout in ("hwnd=0x1 pid=0\n", "hwnd=0x0 pid=123\n", "hwnd=0x1 pid=1 junk"):
                    self.reject_changes(stdout, {file: dict(sample, stdout=stdout)})
                changed = json.dumps(dict(sample, stdout="hwnd=0x1 pid=4\n", unix_s=sample["unix_s"] + 1))
                self.reject_changes("hidden foreground change", {file: line + "\n" + changed})
            else:
                front = json.dumps(dict(sample, stdout="ASN:0x0-c00c:\n"))
                lookup = dict(sample, argv=list(perf_focus.front_pid_argv("ASN:0x0-0xc00c:")), stdout='"pid"=42\n')
                pair = front + "\n" + json.dumps(lookup)
                file.write_text(pair)
                driver.load_shard(self.out, self.identity, self.selection)
                for bad in (front, pair.replace("0xc00c", "0xdead"), pair.replace("=42", "=0"), pair + "\n" + json.dumps(lookup)):
                    self.reject_changes(bad, {file: bad})

    def test_windows_original_job_custody_outweighs_settled_cleanup(self):
        # Alter both copies: comparison with the shard alone cannot detect a hidden forced teardown.
        site = self.archive("win32")
        cleanup = site / "cleanup.json"
        shard = self.out / driver.SHARD
        log = site / "01-harness.log"
        text = log.read_text()
        original = perf_windows_tests.custody()
        record = driver.read_object(cleanup)
        self.assertEqual(record["before_cleanup"], original["before_cleanup"])
        self.assertEqual(record["cleanup"], "none")
        for name, before in [("missing", None), ("absent count", {}), ("nonzero", {"active_processes": 3}),
                             ("bool", {"active_processes": False}), ("float", {"active_processes": 0.0}),
                             ("wrong snapshot", {"active_processes": 0, "total_processes": 99})]:
            changed = dict(record, before_cleanup=before)
            if before is None:
                del changed["before_cleanup"]
            document = driver.read_object(shard)
            document["entries"][0]["trials"][0]["cleanup"] = changed
            files = {cleanup: changed, shard: document}
            self.reject_changes(name, files)
            if name != "wrong snapshot":
                forged = dict(original, before_cleanup=before)
                files[log] = text.replace(json.dumps(original), json.dumps(forged))
                self.reject_changes("matching " + name, files)
        for custody in [None, {}, dict(original, capture_complete=False), dict(original, errors=["not verified"]),
                        dict(original, cleanup="terminated"), perf_windows_tests.custody(3, "terminated")]:
            self.reject_changes(custody, {log: text.replace(json.dumps(original), json.dumps(custody))})
        for change in ("", "policy=compile-only", "result=FAIL", "custody=null"):
            bad = re.sub(r"\[local-gate\] phase=execution result=.*", change, text)
            self.reject_changes("phase " + change, {log: bad})
        for before, after in (("policy=strict", "policy=compile-only"), ("env_overrides=[]", "env_overrides=[1]")):
            self.reject_changes(before, {log: text.replace(before, after)})
        # Only a reviewed compile may succeed after removing a helper; never a measured invocation.
        build = self.out / "01-build-head-perf_scenarios.log"
        cleaned = build.read_text().replace(json.dumps(original), json.dumps(perf_windows_tests.custody(1, "terminated")))
        cleaned = cleaned.replace("PASS", "CLEANED_NOT_NATURAL").replace(
            " detail=execution=CLEANED_NOT_NATURAL", " leftover_processes=1 detail=execution=CLEANED_NOT_NATURAL "
            "(; owned job required forced cleanup)")
        build.write_text(cleaned)
        driver.load_shard(self.out, self.identity, self.selection)
        self.reject_changes("unverified build", {build: cleaned.replace('"empty": true', '"empty": false')})

    def test_windows_split_requires_two_distinct_programs(self):
        # A valid two-role archive must not replay when one process is credited to both roles.
        site = self.archive("win32", "2:one")
        cleanup = driver.read_object(site / "cleanup.json")
        programs = cleanup["programs"]
        self.assertEqual(len({actor["program_pid"] for actor in programs}), 2)
        programs[1]["program_pid"] = programs[0]["program_pid"]
        session = site / "scratch/sessions" / (programs[1]["role"] + ".json")
        shard = driver.read_object(self.out / driver.SHARD)
        shard["entries"][0]["trials"][0]["cleanup"] = cleanup
        self.reject_changes("same actor", {self.out / driver.SHARD: shard, site / "cleanup.json": cleanup,
                                           session: dict(driver.read_object(session), program_pid=programs[0]["program_pid"])})
        self.out = self.root / "duplicate-program"
        self.cells.clear()
        self.repeat_actor = True
        self.assertNotEqual(self.compare("2:one", platform="win32"), 0)
        self.assertEqual(len(self.cells), 1)

    def test_replay_rejects_symlink_drift_and_display_tampering(self):
        # The watcher, native receipts and each slot must all describe the same display and adapter.
        site = self.archive("linux")
        display = self.out / "linux-display.json"
        for key, value in (("display", ":92"), ("xvfb_pid", 22), ("icd", "unknown"), ("settled", False)):
            self.reject_changes(key, {display: dict(driver.read_object(display), **{key: value})})
        raw = site / "scratch/result.json"
        data = driver.read_object(raw)
        self.reject_changes("monitor drift", {raw: dict(data, monitor=dict(data["monitor"], name="other"))})
        self.reject_changes("presenter drift", {raw: dict(data, presenter="other")})
        adapter = site / "scratch/logs/app.log"
        outcome = site / "outcome.json"
        self.reject_changes("adapter drift", {file: file.read_text().replace("llvmpipe", "llvmpipe other")
                                               for file in (adapter, outcome)})
        if os.name != "nt":  # A Windows checkout need not have symlink creation privileges.
            saved = self.root / "saved.log"
            adapter.rename(saved)
            adapter.symlink_to(saved)
            with self.assertRaisesRegex(ValueError, "symlink"):
                driver.load_shard(self.out, self.identity, self.selection)
