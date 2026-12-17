"""Perf execution tests."""

from __future__ import annotations
from perf_test_fixture import perf
import contextlib
import dataclasses
import inspect
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest import mock

import perf_attribution_report
import perf_counter_schema_tests
import perf_driver
import perf_execution
import perf_focus
import perf_focus_tests
import perf_foreground_tests
import perf_guard_schema
import perf_guard_tests
import perf_home
import perf_inventory
import perf_linux_focus
import perf_linux_validation_tests
import perf_memory_tests
import perf_outcomes
import perf_outcomes_tests
import perf_processes_tests
import perf_result_schema
import perf_result_tests
import perf_scenarios
import perf_signals
import perf_smoke
import perf_timeline_tests
import perf_watcher_tests
import perf_windows_tests


def wait_for(condition, timeout_s=10.0):
    """Poll a condition the watcher thread satisfies; fail the test if it never holds."""
    deadline = perf.time.monotonic() + timeout_s
    while not condition():
        if perf.time.monotonic() > deadline:
            raise AssertionError("condition never held")
        perf.time.sleep(0.01)


class ExecuteRunTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        root = Path(self.temporary.name)
        self.temp_root = root / "tmp"
        self.temp_root.mkdir()
        self.home = root / "home" / ".sonicterm"
        self.table = perf_processes_tests.FakeTable(perf_processes_tests.leader(), perf_processes_tests.anchor(), perf_watcher_tests.harness_process(), perf_processes_tests.FakeProcess(510, 510, 500, start="11"))
        self.home_write = False
        self.skip_ack = False
        self.font_error = False
        self.progress = False
        self.write_result = True
        # The result.json the harness writes when it passes; None writes valid_result().
        self.result_body = None
        self.deadline_answer = ("FAIL", -9, "killed\n")
        # When set, the harness never exits by itself, and run_step's deadline reports this.
        self.hang_answer = None
        self.front_pids = []
        self.source_root = Path(self.temporary.name) / "tree"
        self.source_root.mkdir()

    def tearDown(self):
        self.temporary.cleanup()

    def test_a_smoke_carries_the_guard_capability_and_its_cfg_decision(self):
        # Finding 1 (round 2): a smoke built from a listing that declares guard_correlation_schema plans each case
        # with it and with the smoke build's cfg decision, so a realistic finalized result of a cfg-off build,
        # every phase `unavailable`, passes the schema and reads n/a; the same output under a cfg-on decision is
        # an impossible availability.
        scenario = dataclasses.replace(perf_watcher_tests.IDLE_SCENARIO, guard_correlation_schema=1)
        body = perf_result_tests.valid_result()
        body["phases"] = [dict(body["phases"][0], guard_correlation={
            "status": "unavailable", "file": None, "take_seq": None, "bytes": None, "sha256": None,
            "window": {"label": perf_guard_schema.GUARD_WINDOW_LABEL, "start_ns": None, "end_ns": None}},
            guard_correlation_transport_ns=7)]
        self.result_body = body
        plans = []

        def run_case(plan, case_evidence):
            plans.append(plan)
            # Each run gets a fresh process table and host, as each smoke attempt meets a fresh harness process.
            self.table = perf_processes_tests.FakeTable(perf_processes_tests.leader(), perf_processes_tests.anchor(), perf_watcher_tests.harness_process(), perf_processes_tests.FakeProcess(510, 510, 500, start="11"))
            host = perf_outcomes.Host(perf_watcher_tests.FakeGate(lambda step: self.fake_harness(step, False)), self.table, self.front_run,
                             self.home, self.temp_root, set(), {"HOME": "/h"}, clock=lambda: perf_processes_tests.LAUNCH_UNIX_S)
            return perf_execution.execute_run(plan, host, case_evidence)
        for cfgs, expected in (((), "n/a"), ((perf_attribution_report.GUARD_SPANS_CFG,), "incomplete")):
            evidence = Path(self.temporary.name) / "smoke" / (cfgs[0] if cfgs else "off")
            with contextlib.redirect_stdout(io.StringIO()):
                perf_smoke.smoke_cases({"S1": scenario}, Path("/b/perf_scenarios"), perf_memory_tests.HARNESS_HASH, run_case, evidence,
                                 cases=[perf_smoke.SmokeCase("S1")], harness_cfgs=cfgs)
            plan = plans[-1]
            self.assertEqual((plan.guard_correlation_schema, plan.guard_api), (1, bool(cfgs)))
            joined = json.loads((evidence / "S1-1" / "guard-correlation-join.json").read_text(encoding="utf-8"))
            self.assertEqual([verdict["verdict"] for verdict in joined], [expected], cfgs)
        self.assertEqual(perf_result_schema.validate_result(body, perf_memory_tests.HARNESS_HASH, 0, guard_correlation_schema=plans[0]
                                              .guard_correlation_schema), [])

    def test_the_run_identity_records_the_guard_cfg_decision(self):
        # Finding 2 (round 2): run-identity.json records guard_api, the effective cfg decision perf-flags binds
        # each phase's availability to; null when nothing decided it.
        identity = perf_inventory.run_identity_document({"base": "1" * 40, "head": "2" * 40}, "ab" * 32,
                                              {"base": [], "head": []}, True, {}, False, {}, guard_api=True)
        self.assertIs(identity["guard_api"], True)
        self.assertIsNone(perf_inventory.run_identity_document({"base": "1" * 40, "head": "2" * 40}, "ab" * 32,
                                                     {"base": [], "head": []}, True, {}, False, {})["guard_api"])
        self.assertIn("GUARD_SPANS_CFG in harness_cfgs))", inspect.getsource(perf_driver._compare_steps))

    def test_a_malformed_middle_take_is_incomplete_through_execute_run(self):
        # Finding 3 through the production path: execute_run joins a run whose middle take is malformed into
        # named, incomplete verdicts kept as evidence, without raising.
        staging = Path(self.temporary.name) / "staging"
        sidecars = perf_guard_tests.guard_run(3)
        sidecars[1]["panes"][0].pop("pending")
        phases = perf_guard_tests.guard_phases(staging, sidecars)
        self.scratch_files = {phase["guard_correlation"]["file"]: (staging / phase["guard_correlation"]["file"]).read_bytes()
                              for phase in phases}
        body = perf_result_tests.valid_result()
        template = body["phases"][0]
        body["phases"] = [dict(template, name=phase["name"], guard_correlation=phase["guard_correlation"],
                               guard_correlation_transport_ns=10) for phase in phases]
        self.result_body = body
        gate = perf_watcher_tests.FakeGate(lambda step: self.fake_harness(step, False))
        host = perf_outcomes.Host(gate, self.table, self.front_run, self.home, self.temp_root, set(), {"HOME": "/h"},
                         clock=lambda: perf_processes_tests.LAUNCH_UNIX_S)
        plan = perf_outcomes.RunPlan(perf_watcher_tests.IDLE_SCENARIO, "default", "smoke", Path("/b/perf_scenarios"), perf_timeline_tests.GUARD_HASH, short=True,
                            smoke=True, source_root=self.source_root, guard_correlation_schema=1, guard_api=True)
        evidence = Path(self.temporary.name) / "evidence" / "guard"
        with contextlib.redirect_stdout(io.StringIO()) as printed:
            try:
                perf_execution.execute_run(plan, host, evidence)
            except Exception as error:  # noqa: BLE001 - any raise is the defect under test
                self.fail(f"execute_run raised on a malformed take: {type(error).__name__}: {error}")
        verdicts = json.loads((evidence / "guard-correlation-join.json").read_text(encoding="utf-8"))
        self.assertEqual([verdict["verdict"] for verdict in verdicts], ["incomplete"] * 3)
        self.assertTrue(any("lacks ['pending']" in reason for reason in verdicts[1]["reasons"]), verdicts[1])
        self.assertIn("guard correlation flood: incomplete", printed.getvalue())

    def test_only_valid_bound_contention_counters_write_typing_windows(self):
        # The diagnostic is separate from the original join. A later broken take or a
        # failed run invalidates this extra evidence, not the comparison's outcome rules.
        for case in ("valid", "other", "timed", "invalid", "broken", "unbound", "base", "smoke", "missing"):
            with self.subTest(case=case):
                staging = Path(self.temporary.name) / case
                takes = perf_guard_tests.typing_takes()
                if case in ("broken", "unbound"):
                    tail = perf_guard_tests.guard_run(3)[2]
                    tail["harness_hash"] = None if case == "unbound" else perf_timeline_tests.GUARD_HASH
                    if case == "broken":
                        tail["panes"][0].pop("pending")
                    takes.append(tail)
                phases = perf_guard_tests.guard_phases(staging, takes)
                self.scratch_files = {field["file"]: (staging / field["file"]).read_bytes()
                                      for phase in phases for field in [phase["guard_correlation"]]}
                if case == "valid":
                    # The App and harness log independently. Bind their single typing take to the
                    # digest of this very V1 file, not to a phase number alone.
                    common = dict(schema=1, pid=4242, take_seq=2, taken_at_ns=takes[1]["taken_at_ns"])
                    records = [dict(common, kind="binding", phase_index=1, phase_name="typing",
                                    run_nonce=perf_timeline_tests.GUARD_NONCE, harness_hash=perf_timeline_tests.GUARD_HASH,
                                    sha256=phases[1]["guard_correlation"]["sha256"]),
                               dict(common, kind="worker", pane_id=7, checked=1, dropped=0, records=[]),
                               dict(common, kind="ui", dropped=0, records=[])]
                    self.scratch_files["logs/release.log"] = "".join(
                        f" WARN sonic::perf_release: release_bounds {json.dumps(row)}\n" for row in records).encode()
                counted = case != "timed"
                body = perf_counter_schema_tests.counters_result() if counted else perf_result_tests.valid_result()
                body["latency"] = {"samples": [{"latency_ms": 1, "inject_phase_ms": 40}],
                                   "attributed": 1, "total": 1, "coverage": 1.0}
                if not counted:
                    for phase in phases:
                        phase["guard_correlation"] = perf_guard_tests.guard_status("gate_off")
                body["phases"] = [dict(body["phases"][0], **phase, guard_correlation_transport_ns=10) for phase in phases]
                self.result_body = body
                self.font_error = case == "invalid"
                self.table = perf_processes_tests.FakeTable(perf_processes_tests.leader(), perf_processes_tests.anchor(),
                                                            perf_watcher_tests.harness_process())
                gate = perf_watcher_tests.FakeGate(lambda step: self.fake_harness(step, False))
                host = perf_outcomes.Host(gate, self.table, self.front_run, self.home, self.temp_root, set(), {"HOME": "/h", "SonicTerm_Perf_Release_Bounds": "1"},
                                         clock=lambda: perf_processes_tests.LAUNCH_UNIX_S)
                scenario = dataclasses.replace(perf_watcher_tests.IDLE_SCENARIO, id="S2" if case == "other" else "S13")
                side = "base" if case == "base" else "head"
                plan = perf_outcomes.RunPlan(scenario, "default", side, Path("/b/perf_scenarios"), perf_timeline_tests.GUARD_HASH,
                                             source_root=self.source_root, smoke=case == "smoke", counters=counted, guard_correlation_schema=1, guard_api=True)
                evidence = staging / "evidence"
                with contextlib.redirect_stdout(io.StringIO()):
                    outcome = perf_execution.execute_run(plan, host, evidence)
                self.assertEqual(perf_outcomes.classify_outcome(outcome)[0], "font" if self.font_error else "valid")
                original = perf_guard_schema.guard_correlation_verdicts(phases, staging, plan.harness_hash,
                                                                        "take" if counted else "gate_off")
                self.assertEqual(json.loads((evidence / "guard-correlation-join.json").read_bytes()), original)
                extra = evidence / "guard-typing-windows.json"
                self.assertEqual(extra.exists(), case in ("valid", "missing", "base", "smoke"))
                if extra.exists():
                    self.assertEqual(json.loads(extra.read_bytes())["covered_ns"], 1_000_000_000)
                self.assertNotIn("SonicTerm_Perf_Release_Bounds", gate.environs[0])
                armed = case not in ("base", "other", "timed", "smoke")
                self.assertEqual(gate.environs[0].get("SONICTERM_PERF_RELEASE_BOUNDS"), "1" if armed else None)
                bounds = evidence / "guard-release-bounds.json"
                self.assertEqual(bounds.exists(), case in ("valid", "missing"))
                if bounds.exists():
                    result = json.loads(bounds.read_bytes())
                    self.assertEqual(result["status"], "observed" if case == "valid" else "unavailable")

    def test_shared_harness_environment_removes_inherited_release_diagnostics(self):
        # Smoke and delivery use this common path without the comparison driver's opt-in.
        for marker in ("SONICTERM_PERF_RELEASE_BOUNDS", "sonicterm_perf_release_bounds"):
            self.assertEqual(perf_scenarios.harness_environment({marker: "1", "HOME": "/h"}), {"HOME": "/h"})

    def front_run(self, argv, timeout_s):
        """Answer lsappinfo: no front application, or each sample's front pid in turn; None fails the lookup."""
        if not self.front_pids:
            self.assertEqual(tuple(argv), perf_focus.FRONT_ARGV)
            return perf_focus_tests.command(argv, "[ NULL ]\n")
        if tuple(argv) == perf_focus.FRONT_ARGV:
            return perf_focus_tests.command(argv, "ASN:0x0-0x1:\n")
        pid = self.front_pids.pop(0) if len(self.front_pids) > 1 else self.front_pids[0]
        if pid is None:
            return perf_focus_tests.command(argv, "", exit_code=1, stderr="lookup failed\n")
        return perf_focus_tests.command(argv, f'"pid"={pid}\n')

    def fake_harness(self, step, deadline):
        """Act as the harness: register a session, wait for its acknowledgement, then pass or be killed."""
        scratch = Path(step.argv[-1])
        self.assertFalse(scratch.exists())
        (scratch / "logs").mkdir(parents=True)
        log = perf_memory_tests.memory_line() + "\n"
        if getattr(self, "windows_run", False):
            # A Windows run's App logs the adapter it selected, which the comparison requires there.
            log += perf_outcomes_tests.WINDOWS_ADAPTER_LINE + "\n"
        (scratch / "logs" / "sonicterm.log.2026-10-02").write_text(log, encoding="utf-8")
        (scratch / "harness.pid").write_text(str(perf_watcher_tests.HARNESS_PID), encoding="utf-8")
        (scratch / "sessions").mkdir()
        (scratch / "sessions" / "0.json").write_text(getattr(self, "session_text", perf_processes_tests.RECORD_TEXT), encoding="utf-8")
        if not self.skip_ack:
            wait_for(lambda: (scratch / "acks" / "0").exists())
        if self.home_write:
            self.home.mkdir(parents=True)
            (self.home / "config.toml").write_text("x", encoding="utf-8")
        (scratch / "go").mkdir()
        (scratch / "go" / "0").write_bytes(b"")
        if self.progress:
            # Shaped like a valid result, so a test can show it is never read as one.
            (scratch / "progress.json").write_text(json.dumps(perf_result_tests.valid_result()), encoding="utf-8")
        if self.hang_answer is not None:
            return self.hang_answer
        if deadline:
            wait_for(lambda: self.table.group_kills)
            return self.deadline_answer
        if self.write_result:
            # A Windows run also records how it presented, which a valid Windows result must carry.
            default = perf_result_tests.valid_result(presenter=perf_foreground_tests.WGPU_PRESENTER) if getattr(self, "windows_run", False) else perf_result_tests.valid_result()
            body = self.result_body if self.result_body is not None else default
            (scratch / "result.json").write_text(json.dumps(body), encoding="utf-8")
            # Extra scratch files a test names, such as guard-correlation sidecars, written beside the result.
            for relative, raw in getattr(self, "scratch_files", {}).items():
                (scratch / relative).parent.mkdir(parents=True, exist_ok=True)
                (scratch / relative).write_bytes(raw)
        output = "harness finished\n"
        if self.font_error:
            output = ('E config: Unable to load the configured primary font "Menlo" (weight=Regular, '
                      'stretch=Normal, style=Normal). Using "Symbols Nerd Font Mono" instead\n') + output
        return "PASS", 0, output

    def run_plan(self, deadline=False, smoke=True, environ=None, name=None, short=None, counters=False, side="head"):
        gate = perf_watcher_tests.FakeGate(lambda step: self.fake_harness(step, deadline))
        host = perf_outcomes.Host(gate, self.table, self.front_run, self.home, self.temp_root, set(),
                         environ or {"HOME": "/h"}, clock=lambda: perf_processes_tests.LAUNCH_UNIX_S)
        # Only a counters run names the field, so every other plan is built exactly as before.
        plan = perf_outcomes.RunPlan(perf_watcher_tests.IDLE_SCENARIO, "default", "smoke" if smoke else side, Path("/b/perf_scenarios"),
                            perf_memory_tests.HARNESS_HASH, short=smoke if short is None else short, smoke=smoke,
                            kill_at_go=deadline, source_root=self.source_root,
                            **({"counters": True} if counters else {}))
        evidence = Path(self.temporary.name) / "evidence" / (name or ("deadline" if deadline else "run"))
        with contextlib.redirect_stdout(io.StringIO()):
            outcome = perf_execution.execute_run(plan, host, evidence)
        return outcome, evidence, gate

    def test_a_counters_run_passes_counters_and_reads_a_result_with_the_gate_on(self):
        # The harness gets --counters, and a result that reports the gate forced on passes the schema.
        self.result_body = perf_counter_schema_tests.counters_result()
        outcome, _evidence, gate = self.run_plan(smoke=False, counters=True)
        self.assertIn("--counters", gate.steps[0].argv)
        self.assertEqual(outcome.schema_problems, [])

    def test_a_base_counters_run_may_lack_a_field_its_tree_does_not_report(self):
        # The base's App is older, so a contract field it never had is not a schema failure on that side.
        result = perf_counter_schema_tests.counters_result()
        del result["phases"][0]["frame_counters"]["app"]["native_request_redraw_unregistered"]
        self.result_body = result
        outcome, _evidence, _gate = self.run_plan(smoke=False, counters=True, side="base")
        self.assertEqual(outcome.schema_problems, [])

    def test_a_head_counters_run_must_report_every_field(self):
        # The head's counters are the contract under test, so a field it leaves out is a schema failure.
        result = perf_counter_schema_tests.counters_result()
        del result["phases"][0]["frame_counters"]["app"]["native_request_redraw_unregistered"]
        self.result_body = result
        outcome, _evidence, _gate = self.run_plan(smoke=False, counters=True, side="head")
        self.assertTrue(any("native_request_redraw_unregistered" in problem for problem in outcome.schema_problems))

    def test_a_counters_run_whose_harness_ignored_the_flag_is_a_schema_failure(self):
        # A harness that ignored --counters measured nothing, so the run is a schema failure that ends its variant,
        # never a row of 0.
        outcome, _evidence, _gate = self.run_plan(smoke=False, counters=True)
        self.assertEqual(perf_outcomes.classify_outcome(outcome)[0], "schema")
        self.assertTrue(any("--counters" in problem for problem in outcome.schema_problems), outcome.schema_problems)

    def test_a_short_comparison_run_passes_short_to_the_harness_and_its_bound(self):
        # A comparison run planned short gets `--short` and the short deadline, not the full scenario's.
        _outcome, _evidence, gate = self.run_plan(smoke=False, short=True)
        self.assertIn("--short", gate.steps[0].argv)
        self.assertEqual(gate.steps[0].timeout_s, perf_scenarios.run_timeout_s(perf_watcher_tests.IDLE_SCENARIO, smoke=False, short=True))

    def test_managed_run_is_acknowledged_cleaned_and_recorded(self):
        # The whole run: acknowledgement before GO, cleanup after, and the evidence the brief lists.
        outcome, evidence, gate = self.run_plan()
        self.assertEqual(perf_outcomes.classify_outcome(outcome), ("valid", []))
        self.assertEqual(gate.steps[0].timeout_s, perf_scenarios.run_timeout_s(perf_watcher_tests.IDLE_SCENARIO, smoke=True))
        self.assertIn("--managed", gate.steps[0].argv)
        self.assertEqual(sorted(self.table.kills), [500, 501, 510])
        self.assertEqual(self.table.kills[-1], 501)
        self.assertEqual(len(outcome.memory), 1)
        for name in ("scratch/result.json", "scratch/logs/sonicterm.log.2026-10-02", "scratch/sessions/0.json",
                     "front-samples.log", "cleanup.json", "home-check.json", "outcome.json"):
            with self.subTest(name=name):
                self.assertTrue((evidence / name).is_file())
        self.assertEqual(list(self.temp_root.iterdir()), [])
        self.assertTrue(json.loads((evidence / "cleanup.json").read_text(encoding="utf-8"))["settled"])

    def linux_run(self, *, interrupt=False, malformed=False):
        # Keep the simulated gate and real session/ack protocol; only X11 and the harness are synthetic.
        pid = perf_watcher_tests.HARNESS_PID
        self.result_body = perf_linux_validation_tests.linux_result(pid=pid)
        window = self.result_body["linux"]["window"]
        self.scratch_files = {"linux-window.json": json.dumps(window).encode(),
                              "logs/sonicterm.log.2026-10-03": (b"wgpu adapter selected backend=Vulkan name=llvmpipe "
                                                               b"driver=llvmpipe device_type=Cpu software_rendering=true\n")}
        for name in ("go", "end"):
            mark = dict(pid=pid, xid=window["xid"], monotonic_ns=self.result_body["linux"][name + "_ns"])
            self.scratch_files[f"linux-{name}.json"] = json.dumps(mark).encode()
        if malformed:
            self.scratch_files["linux-go.json"] = b'{"pid":900,"xid":456,"monotonic_ns":100.0}'
        sampled = perf_execution.threading.Event()

        def sample(watcher, environ, run):
            self.assertEqual(environ["DISPLAY"], window["display"])
            self.assertEqual(watcher.harness_start, "9")
            sampled.set()
            return dict(start_ns=130, end_ns=190, xid=window["xid"], pid=pid, error=None)

        def handler(step):
            answer = self.fake_harness(step, False)
            if interrupt:
                raise KeyboardInterrupt
            self.assertTrue(sampled.wait(3))
            return answer

        gate = perf_watcher_tests.FakeGate(handler)
        icd = perf_linux_validation_tests.ICD
        env = dict(HOME="/home/test", DISPLAY=":91", SONICTERM_PERF_X11_DISPLAY=":91", SONICTERM_PERF_XVFB_PID="101",
                   VK_ICD_FILENAMES=icd, VK_DRIVER_FILES=icd)
        host = perf_outcomes.Host(gate, self.table, self.front_run, self.home, self.temp_root, set(), env,
                                  clock=lambda: perf_processes_tests.LAUNCH_UNIX_S, platform="linux")
        plan = dataclasses.replace(perf_linux_validation_tests.linux_plan("S3", "head"), phase_kinds=1,
                                   binary=Path("/b/perf_scenarios"), source_root=self.source_root)
        self.evidence = Path(self.temporary.name) / "linux"
        with mock.patch.object(perf_linux_focus, "sample_x11", side_effect=sample):
            return perf_execution.execute_run(plan, host, self.evidence)

    def test_linux_keeps_the_window_and_measurement_with_independent_focus_and_renderer(self):
        # No Mac baseline is allowed on Linux, and the retained evidence must support independent replay.
        outcome = self.linux_run()
        self.assertEqual(perf_outcomes.classify_outcome(outcome), ("valid", []))
        self.assertFalse((self.evidence / "front-samples.log").exists())
        self.assertTrue(json.loads((self.evidence / "linux-focus.json").read_text())["samples"])
        record = json.loads((self.evidence / "outcome.json").read_text())
        self.assertEqual(record["harness_pid"], perf_watcher_tests.HARNESS_PID)
        self.assertEqual(record["renderer"]["backend"], "Vulkan")
        for name in ("linux-window.json", "linux-go.json", "linux-end.json"):
            self.assertEqual((self.evidence / "scratch" / name).read_bytes(), self.scratch_files[name])

    def test_linux_rejects_a_malformed_scratch_timestamp_even_if_numerically_equal(self):
        # JSON numbers that compare equal in Python can still violate the monotonic integer contract.
        outcome = self.linux_run(malformed=True)
        self.assertIn("linux-go.json", str(outcome.focus.problems))

    def test_linux_companions_bind_every_field_to_the_measured_display_and_result(self):
        # Rejudge one valid run with one changed receipt at a time; Python's JSON reader normally drops duplicate keys.
        outcome = self.linux_run()
        self.assertEqual(perf_outcomes.classify_outcome(outcome), ("valid", []))
        scratch = self.evidence / "scratch"
        receipt = outcome.result["linux"]
        display = receipt["window"]["display"]

        def reject(expected, owned_display=display):
            problems = perf_linux_focus.companion_problems(scratch, receipt, owned_display)
            altered = dataclasses.replace(outcome, focus=dataclasses.replace(outcome.focus, problems=problems))
            self.assertIn(expected, str(problems))
            self.assertNotEqual(perf_outcomes.classify_outcome(altered)[0], "valid")

        reject("display", ":92")
        for name in ("linux-window.json", "linux-go.json", "linux-end.json"):
            file = scratch / name
            original = file.read_bytes()
            fields = json.loads(original)
            file.unlink()
            reject(name)
            for raw in (b"{", b"null", b"[]", json.dumps(dict(fields, extra=1)).encode(),
                        b'{"pid":1,' + original[1:]):
                with self.subTest(name=name, raw=raw):
                    file.write_bytes(raw)
                    reject(name)
            for key, value in fields.items():
                for wrong in (None, True, float(value) if type(value) is int else 91,
                              value + 1 if type(value) is int else ":92"):
                    with self.subTest(name=name, key=key, wrong=wrong):
                        changed = fields.copy()
                        if wrong is None:
                            del changed[key]
                        else:
                            changed[key] = wrong
                        file.write_text(json.dumps(changed), encoding="utf-8")
                        reject(name)
            file.write_bytes(original)
        self.assertEqual(perf_linux_focus.companion_problems(scratch, receipt, display), [])

    def test_gate_interruption_still_cleans_sessions_and_retains_the_attempt(self):
        # The gate retains harness custody. An exception must still unwind the acknowledged PTY sessions.
        with self.assertRaises(KeyboardInterrupt):
            self.linux_run(interrupt=True)
        self.assertEqual(sorted(self.table.kills), [500, 501, 510])
        self.assertFalse(self.table.group_kills)
        self.assertEqual(list(self.temp_root.iterdir()), [])
        for name in ("scratch/linux-go.json", "scratch/result.json", "cleanup.json", "linux-focus.json", "outcome.json"):
            self.assertTrue((self.evidence / name).is_file(), name)

    def test_linux_cancellation_during_cleanup_is_deferred_until_evidence_is_safe(self):
        # Invoke the registered callback, not a real signal. A first cancellation may arrive after run_step returns.
        import signal
        original = perf_execution.perf_sessions.cleanup_sessions

        def cancel_then_clean(*args, **kwargs):
            signal.getsignal(signal.SIGINT)(signal.SIGINT, None)
            return original(*args, **kwargs)

        with perf_signals.StopSignals() as outer, mock.patch.object(perf_execution.perf_sessions, "cleanup_sessions", cancel_then_clean), \
                self.assertRaises(perf_signals.Terminated) as raised:
            self.linux_run()
        self.assertEqual(sorted(self.table.kills), [500, 501, 510])
        self.assertTrue((self.evidence / "cleanup.json").is_file())
        self.assertTrue((self.evidence / "linux-focus.json").is_file())
        self.assertEqual(perf_driver.stop_reason(raised.exception, outer), "cancelled by SIGINT")
        with self.assertRaises(perf_signals.Terminated):
            outer.check()  # The driver's pre-run check must refuse the next run.

    def test_linux_two_cancellations_preserve_all_evidence_and_the_driver_signal_order(self):
        # Invoke only Python callbacks. The second cancellation arrives after session and scratch cleanup.
        import signal
        cleanup = perf_execution.perf_sessions.cleanup_sessions
        snapshot = perf_home.snapshot_home

        def interrupt_cleanup(*args, **kwargs):
            signal.getsignal(signal.SIGINT)(signal.SIGINT, None)
            return cleanup(*args, **kwargs)

        def interrupt_snapshot(home):
            if (self.evidence / "cleanup.json").exists():
                signal.getsignal(signal.SIGTERM)(signal.SIGTERM, None)
            return snapshot(home)

        with perf_signals.StopSignals() as outer, mock.patch.object(perf_home, "snapshot_home", interrupt_snapshot), \
                mock.patch.object(perf_execution.perf_sessions, "cleanup_sessions", interrupt_cleanup), \
                self.assertRaises(perf_signals.Terminated) as raised:
            self.linux_run()
        for name in ("home-check.json", "footprints.json", "outcome.json", "cleanup.json", "linux-focus.json"):
            with self.subTest(name=name):
                self.assertTrue((self.evidence / name).is_file())
        self.assertEqual(perf_driver.stop_reason(raised.exception, outer), "cancelled by SIGINT, then SIGTERM")
        with self.assertRaises(perf_signals.Terminated):
            outer.check()

    def test_deadline_case_kills_the_harness_group_and_cleanup_ends_the_sessions(self):
        # Killed at GO like a step deadline: no result, every PTY session still ended by cleanup.
        outcome, _evidence, _gate = self.run_plan(deadline=True)
        self.assertEqual(self.table.group_kills, [perf_watcher_tests.HARNESS_PID])
        self.assertEqual(sorted(self.table.kills), [500, 501, 510])
        self.assertIsNone(outcome.result)
        self.assertEqual(perf_outcomes.classify_outcome(outcome)[0], "valid")

    def test_a_session_without_a_valid_anchor_leaves_the_run_unresolved(self):
        # The run's cleanup lists the anchorless session's members in its evidence and signals none of them.
        self.table = perf_processes_tests.FakeTable(perf_watcher_tests.harness_process(), perf_processes_tests.FakeProcess(510, 500, 500, start="11"))
        self.skip_ack = True
        outcome, evidence, _gate = self.run_plan()
        self.assertEqual(perf_outcomes.classify_outcome(outcome)[0], "cleanup")
        self.assertEqual(self.table.kills, [])
        survivors = json.loads((evidence / "cleanup.json").read_text(encoding="utf-8"))["survivors"]
        self.assertEqual([member["pid"] for member in survivors], [510])

    def test_the_harness_runs_in_its_source_tree_and_logs_into_the_evidence(self):
        # asset_dir() finds development assets from the working directory, so a run's cwd is the tree that built it.
        _outcome, evidence, gate = self.run_plan()
        self.assertEqual(gate.roots, [self.source_root])
        self.assertTrue((evidence / "01-harness.log").is_file())

    def test_a_primary_font_that_failed_to_load_invalidates_the_run(self):
        # The App fell back to another font, so the run measured another renderer; the smoke fails at once.
        self.font_error = True
        outcome, _evidence, _gate = self.run_plan()
        kind, reasons = perf_outcomes.classify_outcome(outcome)
        self.assertEqual(kind, "font")
        self.assertIn("Menlo", reasons[0])
        self.assertEqual(perf_outcomes.smoke_verdict(kind), "fail")

    def test_an_unresolved_home_check_invalidates_the_run(self):
        # A home check that could not finish cannot clear the run of a write, so the run is invalid.
        unresolved = perf_home.HomeSnapshotUnresolved("more than 200000 entries under the home")
        with mock.patch.object(perf_home, "snapshot_home", side_effect=unresolved):
            outcome, evidence, _gate = self.run_plan()
        kind, reasons = perf_outcomes.classify_outcome(outcome)
        self.assertEqual(kind, "home")
        self.assertTrue(any("unresolved" in reason for reason in reasons))
        self.assertTrue(json.loads((evidence / "home-check.json").read_text(encoding="utf-8"))["unresolved"])

    def test_progress_from_a_killed_run_is_kept_as_evidence(self):
        # A run ended at its deadline keeps its earlier phases as evidence; they are never its result.
        self.progress = True
        outcome, evidence, _gate = self.run_plan(deadline=True)
        self.assertTrue((evidence / "scratch" / "progress.json").is_file())
        self.assertIsNone(outcome.result)
        self.assertEqual(perf_outcomes.classify_outcome(outcome)[0], "valid")

    def test_progress_never_stands_in_for_a_missing_result(self):
        # Without result.json a run classifies as if progress.json were absent, even when it looks like a valid
        # result: a schema failure whose teardown nothing proves, so unresolved cleanup.
        self.progress, self.write_result = True, False
        outcome, evidence, _gate = self.run_plan()
        self.assertTrue((evidence / "scratch" / "progress.json").is_file())
        self.assertIsNone(outcome.result)
        self.assertEqual(perf_outcomes.classify_outcome(outcome),
                         ("cleanup", [perf_outcomes.UNPROVEN_TEARDOWN, "exit 0 without result.json"]))

    def test_a_deadline_kill_run_step_never_collected_fails(self):
        # kill_group was accepted, but run_step's bounded reap never collected the harness: cleanup is unresolved.
        self.deadline_answer = ("TIMEOUT", None, "deadline reached; the leader was never reaped\n")
        outcome, _evidence, _gate = self.run_plan(deadline=True)
        self.assertTrue(outcome.deadline["sent"])
        kind, _reasons = perf_outcomes.classify_outcome(outcome)
        self.assertEqual(kind, "cleanup")
        self.assertEqual(perf_outcomes.smoke_verdict(kind), "fail")

    def test_a_run_step_deadline_after_settled_anchor_cleanup_stops_a_comparison(self):
        # The harness hangs until run_step's deadline kills and collects it. The anchor cleanup settles, but the
        # group was never counted, so the run is unresolved cleanup that stops a comparison, not a retried timeout.
        self.hang_answer = ("TIMEOUT", -9, "")
        outcome, evidence, _gate = self.run_plan(smoke=False)
        self.assertTrue(outcome.cleanup.passed)
        self.assertTrue(json.loads((evidence / "cleanup.json").read_text(encoding="utf-8"))["settled"])
        kind, reasons = perf_outcomes.classify_outcome(outcome)
        self.assertEqual(kind, "cleanup")
        self.assertTrue(any(perf_watcher_tests.UNCOUNTED_STOP in reason for reason in reasons), reasons)
        self.assertEqual(perf_outcomes.compare_verdict(kind), "stop")

    def test_focus_exception_covers_only_a_github_hosted_runner(self):
        # The harness becoming front after another app is theft, except on a GitHub-hosted runner, in the smoke and
        # in a comparison, where the evidence records the activation; a failed sample fails even there.
        hosted = {"HOME": "/h", "GITHUB_ACTIONS": "true", "RUNNER_ENVIRONMENT": "github-hosted"}
        self_hosted = dict(hosted, RUNNER_ENVIRONMENT="self-hosted")
        cases = {"github-hosted smoke": (hosted, True, [10, perf_watcher_tests.HARNESS_PID], "valid"),
                 "github-hosted comparison": (hosted, False, [10, perf_watcher_tests.HARNESS_PID], "valid"),
                 "self-hosted smoke": (self_hosted, True, [10, perf_watcher_tests.HARNESS_PID], "focus"),
                 "self-hosted comparison": (self_hosted, False, [10, perf_watcher_tests.HARNESS_PID], "focus"),
                 "github-hosted smoke with a failed sample": (hosted, True, [None], "focus"),
                 "github-hosted comparison with a failed sample": (hosted, False, [None], "focus")}
        for name, (environ, smoke, front_pids, expected) in cases.items():
            with self.subTest(name):
                self.table = perf_processes_tests.FakeTable(perf_processes_tests.leader(), perf_processes_tests.anchor(), perf_watcher_tests.harness_process(), perf_processes_tests.FakeProcess(510, 510, 500, start="11"))
                self.front_pids = list(front_pids)
                outcome, evidence, _gate = self.run_plan(smoke=smoke, environ=environ, name=name.replace(" ", "-"))
                self.assertEqual(perf_outcomes.classify_outcome(outcome)[0], expected)
                notes = json.loads((evidence / "outcome.json").read_text(encoding="utf-8"))["focus_notes"]
                self.assertEqual(bool(notes), name in ("github-hosted smoke", "github-hosted comparison"))

    def test_home_write_during_a_run_is_reported(self):
        # A write under the SonicTerm home invalidates the run and names the path.
        self.home_write = True
        outcome, evidence, _gate = self.run_plan()
        kind, reasons = perf_outcomes.classify_outcome(outcome)
        self.assertEqual(kind, "home")
        self.assertTrue(any("config.toml" in reason or "created" in reason for reason in reasons))
        self.assertTrue(json.loads((evidence / "home-check.json").read_text(encoding="utf-8"))["violations"])

    def test_windows_run_is_settled_by_job_custody(self):
        # On Windows the gate's job, not anchor cleanup, proves teardown; cleanup.json keeps its counts and members.
        self.windows_run = True
        self.table = perf_windows_tests.program_table()
        self.session_text = perf_windows_tests.PROGRAM_TEXT
        record = perf_windows_tests.custody(active=0, members=[perf_windows_tests.member(perf_watcher_tests.HARNESS_PID, "perf_scenarios.exe")])

        def run(name, custody_record):
            gate = perf_watcher_tests.FakeGate(lambda step: self.fake_harness(step, False))
            gate.custody = custody_record
            host = perf_outcomes.Host(gate, self.table, self.front_run, self.home, self.temp_root, set(), {"HOME": "/h"},
                             clock=lambda: perf_processes_tests.LAUNCH_UNIX_S, platform="win32")
            plan = perf_outcomes.RunPlan(perf_watcher_tests.IDLE_SCENARIO, "default", "smoke", Path("C:/b/perf_scenarios.exe"), perf_memory_tests.HARNESS_HASH,
                                short=True, smoke=True, source_root=self.source_root)
            evidence = Path(self.temporary.name) / "evidence" / name
            with contextlib.redirect_stdout(io.StringIO()):
                return perf_execution.execute_run(plan, host, evidence), evidence, gate
        outcome, evidence, gate = run("windows", record)
        self.assertEqual(perf_outcomes.classify_outcome(outcome), ("valid", []))
        self.assertEqual((self.table.kills, self.table.group_kills), ([], []))
        self.assertEqual(gate.steps[0].hosts, ("windows",))
        recorded = json.loads((evidence / "cleanup.json").read_text(encoding="utf-8"))
        self.assertEqual(recorded["cleanup"], "none")
        self.assertEqual(recorded["before_cleanup"]["active_processes"], 0)
        self.assertEqual(recorded["before_cleanup"]["members"]["processes"][0]["pid"], perf_watcher_tests.HARNESS_PID)
        self.assertEqual([program["role"] for program in recorded["programs"]], ["0"])
        # Without a custody record the teardown is unproven, so the run fails as cleanup.
        outcome, _evidence, _gate = run("windows-no-custody", None)
        self.assertEqual(perf_outcomes.classify_outcome(outcome)[0], "cleanup")

    def test_windows_foreground_changes_are_listed_and_invalidate_a_desk_run(self):
        # On Windows the foreground window replaces lsappinfo; a change at a desk invalidates the run and is listed.
        self.windows_run = True
        self.table = perf_windows_tests.program_table()
        self.session_text = perf_windows_tests.PROGRAM_TEXT
        readings = []

        def front_sample():
            reading = perf_foreground_tests.foreground(1, 100 if not readings else 200)
            readings.append(reading)
            return reading

        def handler(step):
            # The run lasts until the sampler has seen the change, so the test does not depend on its timing.
            wait_for(lambda: len(readings) >= 2)
            return self.fake_harness(step, False)
        gate = perf_watcher_tests.FakeGate(handler)
        gate.custody = perf_windows_tests.custody(active=0)
        host = perf_outcomes.Host(gate, self.table, self.front_run, self.home, self.temp_root, set(), {"HOME": "/h"},
                         clock=lambda: perf_processes_tests.LAUNCH_UNIX_S, platform="win32", front_sample=front_sample)
        plan = perf_outcomes.RunPlan(perf_watcher_tests.IDLE_SCENARIO, "default", "smoke", Path("C:/b/perf_scenarios.exe"), perf_memory_tests.HARNESS_HASH,
                            short=True, smoke=True, source_root=self.source_root)
        evidence = Path(self.temporary.name) / "evidence" / "foreground"
        with contextlib.redirect_stdout(io.StringIO()):
            outcome = perf_execution.execute_run(plan, host, evidence)
        self.assertEqual(perf_outcomes.classify_outcome(outcome)[0], "focus")
        recorded = json.loads((evidence / "outcome.json").read_text(encoding="utf-8"))
        self.assertEqual([(change["from_pid"], change["to_pid"]) for change in recorded["foreground_changes"]],
                         [(100, 200)])
        samples = (evidence / "front-samples.log").read_text(encoding="utf-8").splitlines()
        self.assertTrue(samples)
        self.assertTrue(all(json.loads(line)["argv"] == ["GetForegroundWindow"] for line in samples))
