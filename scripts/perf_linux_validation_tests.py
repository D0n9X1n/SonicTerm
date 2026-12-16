"""Synthetic Linux run receipts; these checks need neither an X server nor a GPU."""

from __future__ import annotations

from pathlib import Path
import unittest

import perf_focus
import perf_font_diagnostics
import perf_memory_tests
import perf_outcomes
import perf_outcomes_tests
import perf_result_schema
import perf_result_tests
import perf_scenarios
import perf_sessions


def linux_result(scenario="S3", pid=123, xid=456):
    """A measured phase presents twice. Idle is deliberately quiet, not evidence of delivery."""
    names = {"S2": ["typing"], "S3": ["flood"], "S7": ["print", "scroll"]}[scenario]
    baselines = {name: 10 + 2 * index for index, name in enumerate(names)}
    linux = dict(window=dict(pid=pid, xid=xid, display=":91"), go_ns=100, end_ns=500,
                 native_focused_at_go=True, has_focus_at_go=True, focus_lost=False, phase_start_seq=baselines)
    phases = []
    for name, start in baselines.items():
        phase = dict(name=name, kind="sustained", start_unix_s=start, end_unix_s=start + 1,
                     cpu_user_s=0.1, cpu_system_s=0, presented_frames=2, redraw_requested=2,
                     first_present_ms=10, last_present_ms=20, first_present_seq=start + 1,
                     last_present_seq=start + 2, nonpresenting_redraws=0)
        if name == "print":
            phase.update(kind="transition", endpoint="sentinel-parsed", completion_ms=20)
        phases.append(phase)
    phases.append(dict(name="idle", kind="hold", start_unix_s=15, end_unix_s=16, cpu_user_s=0, cpu_system_s=0,
                       presented_frames=0, redraw_requested=0, present_missing="no-presentation", nonpresenting_redraws=0))
    result = perf_result_tests.valid_result(
        linux=linux, scenario=scenario, variant="default", harness_pid=pid, window_path="production", short=True,
        laps=False, alloc_counting=False, frame_counters="off", grid=dict(cols=80, rows=25), phases=phases,
        monitor=dict(name="screen", scale_factor=1.0, refresh_rate_millihertz=None), throughput=None,
        presenter=dict(perf_result_tests.MACOS_PRESENTER, software_rendering=True, software_render_degraded=True))
    if scenario == "S3":
        linux["flood"] = dict(verified=True, ready_row=1, sentinel_row=281922)
        result["throughput"] = dict(bytes=5642880, seconds=1.5)
    elif scenario == "S7":
        linux["scroll"] = dict(history_seq=13, live_seq=14)
        result["scrollback_rows_retained"] = 200
    else:
        # One lost credit is allowed: the comparison, not schema validation, applies the coverage policy.
        samples = [dict(inject_unix_s=10 + index / 200, latency_ms=2, attributed=True, reason="credited",
                        split=None, split_reason="unsupported") for index in range(200)]
        samples[-1].update(latency_ms=None, attributed=False, reason="no-candidate", split_reason="not-credited")
        result["latency"] = dict(samples=samples, total=200, attributed=199, coverage=0.995, split_schema=1,
                                 split_reasons={"unsupported": 199}, split_count=0, split_coverage=0)
    return result


def validate(result, scope=None):
    return perf_result_schema.validate_result(result, perf_memory_tests.HARNESS_HASH, result["exit_code"],
                                              platform_name="linux", scope=scope, phase_kinds=1)


ICD = "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json"
RENDERER = perf_font_diagnostics.parse_adapter_line(
    "wgpu adapter selected backend=Vulkan name=llvmpipe (LLVM 18.1.3, 256 bits) driver=llvmpipe "
    "device_type=Cpu software_rendering=true device_memory_policy=Default")


def linux_plan(scenario, side):
    spec = perf_scenarios.Scenario(scenario, ("default",), "Linux", 120, 30)
    return perf_outcomes.RunPlan(spec, "default", side, Path("/binary"), perf_memory_tests.HARNESS_HASH, short=True)


def linux_outcome(plan, **changes):
    fields = dict(plan=plan, platform="linux", result=linux_result(plan.scenario.id), renderer=RENDERER.copy(),
                  harness_pid=123, linux_icd=ICD)
    return perf_outcomes_tests.make_outcome(**{**fields, **changes})


class LinuxValidationTests(unittest.TestCase):
    def test_live_acceptance_binds_focus_pid_cleanup_and_forced_vulkan_cpu_adapter(self):
        # llvmpipe is also an OpenGL renderer. Its name alone is not proof of a forced lavapipe run.
        plan = linux_plan("S3", "base")
        classify = lambda **changes: perf_outcomes.classify_outcome(linux_outcome(plan, **changes))[0]
        self.assertEqual(classify(), "valid")
        self.assertEqual(classify(renderer=dict(RENDERER, name="lavapipe", driver="Mesa 24", event="reused")), "valid")
        for field, invalid in (("backend", "Gl"), ("driver", "NVIDIA"), ("device_type", "DiscreteGpu"),
                               ("software_rendering", 1), ("name", "softpipe"), ("name", "not-llvmpipe"),
                               ("event", "missing")):
            with self.subTest(field=field):
                self.assertEqual(classify(renderer=dict(RENDERER, **{field: invalid})), "adapter")
        for key in RENDERER:
            with self.subTest(missing=key):
                self.assertEqual(classify(renderer={field: value for field, value in RENDERER.items() if field != key}),
                                 "adapter")
        for icd in (None, "", "/tmp/nvidia_icd.json", ICD + ":/vendor.json"):
            with self.subTest(icd=icd):
                self.assertEqual(classify(linux_icd=icd), "adapter")
        for changes in (dict(renderer=None), dict(harness_pid=124), dict(harness_pid=True),
                        dict(focus=perf_focus.FocusVerdict(True, (), [], True)),
                        dict(cleanup=perf_sessions.CleanupResult(survivors=[object()]))):
            with self.subTest(changes=changes):
                self.assertNotEqual(classify(**changes), "valid")

    def test_live_attempt_needs_the_actual_measured_window_even_when_schema_problems_is_empty(self):
        # An incomplete outcome or a result from a different plan cannot set the comparison reference.
        for changes in (dict(linux=None), dict(scenario="S7"), dict(linux=dict(window=dict(pid=999)))):
            with self.subTest(changes=changes):
                outcome = linux_outcome(linux_plan("S3", "head"), result=dict(linux_result(), **changes))
                self.assertNotEqual(perf_outcomes.classify_outcome(outcome)[0], "valid")

    def test_linux_phase_kinds_reject_unrepresentable_cpu_readings_without_raising(self):
        # JSON can represent integers too large for a binary64 CPU reading.
        result = linux_result()
        result["phases"][0]["cpu_system_s"] = 10 ** 400
        self.assertTrue(validate(result))

    def test_linux_partial_exit_keeps_the_harness_reason_without_focus_or_adapter(self):
        # A harness that failed before GO has no focus window; this must not mask invalid or timeout evidence.
        for state, code in (("invalid", 3), ("timeout", 4)):
            with self.subTest(state=state):
                partial = perf_result_tests.valid_result(status=state, exit_code=code, notes=["before GO"])
                outcome = linux_outcome(linux_plan("S3", "head"), result=partial, status="FAIL", exit_code=code,
                                        renderer=None, focus=perf_focus.FocusVerdict(False, (), ["no GO"], False))
                kind, reasons = perf_outcomes.classify_outcome(outcome)
                self.assertEqual(kind, state)
                self.assertIn("before GO", str(reasons))

    def test_linux_checks_phase_cpu_and_presentation_even_without_capabilities(self):
        # A legacy capability setting cannot silently make a stale or malformed measurement valid.
        for key, value in (("presented_frames", 0), ("first_present_seq", 11.0), ("cpu_user_s", 10 ** 400),
                           ("cpu_system_s", True), ("end_unix_s", float("nan")), ("name", "idle")):
            with self.subTest(key=key):
                result = linux_result()
                result["phases"][0][key] = value
                self.assertTrue(perf_result_schema.validate_result(result, perf_memory_tests.HARNESS_HASH, 0,
                                                                   platform_name="linux"))

    def test_linux_receipts_cannot_be_relabelled_or_filled_in_from_defaults(self):
        # Check the requested scope as well as the recorded one. No optional legacy defaults on Linux.
        self.assertTrue(validate(linux_result(), ("S2", "default")))
        for key in ("frame_counters", "short", "laps", "alloc_counting", "monitor", "presenter", "window_path"):
            result = linux_result()
            del result[key]
            self.assertTrue(validate(result), key)
        result = linux_result()
        del result["phases"][0]["cpu_user_s"]
        self.assertTrue(validate(result))
        result = linux_result("S7")
        result["phases"].append(result["phases"][0])
        self.assertTrue(validate(result))

    def test_s2_must_account_for_all_injections_and_credit_at_least_one(self):
        # A low but nonzero credit count remains available to the existing comparison policy.
        result = linux_result("S2")
        latency = result["latency"]
        latency["samples"][1:] = [latency["samples"][-1]] * 199
        latency.update(attributed=1, coverage=0.005)
        self.assertEqual(validate(result), [])
        latency["samples"][0] = latency["samples"][-1]
        latency.update(attributed=0, coverage=0)
        self.assertTrue(validate(result))

    def test_valid_runs_require_complete_measured_window_and_delivery_evidence(self):
        # Each mutation removes or contradicts evidence of the measured workload, not startup or idle.
        for scenario in ("S2", "S3", "S7"):
            self.assertEqual(validate(linux_result(scenario)), [])
        for scenario, path, invalid in (
                ("S3", "linux", None), ("S3", "variant", "resize"), ("S3", "scenario", "S1"),
                ("S3", "grid.cols", True), ("S3", "grid.rows", 0), ("S3", "grid", dict(columns=80, rows=25)),
                ("S3", "monitor.name", " "), ("S3", "monitor.scale_factor", float("inf")),
                ("S3", "monitor.scale_factor", 1.5), ("S3", "presenter.software_rendering", False),
                ("S3", "presenter.windows_gdi", True), ("S3", "window_path", "prototype"),
                ("S3", "short", 1), ("S3", "laps", True), ("S3", "alloc_counting", 0),
                ("S3", "finish_session_settled", False), ("S3", "harness_pid", 124),
                ("S3", "phases.0.cpu_user_s", None), ("S3", "phases.0.cpu_system_s", -1),
                ("S3", "phases.0.cpu_system_s", float("nan")), ("S3", "linux.window.xid", False),
                ("S3", "linux.window.display", ""), ("S3", "linux.window.pid", 0),
                ("S3", "linux.go_ns", True), ("S3", "linux.end_ns", 100), ("S3", "linux.go_ns", -1),
                ("S3", "linux.native_focused_at_go", 1), ("S3", "linux.has_focus_at_go", False),
                ("S3", "linux.focus_lost", 0), ("S3", "linux.phase_start_seq.flood", 11),
                ("S3", "linux.phase_start_seq.flood", False), ("S3", "phases.0.name", "startup"),
                ("S3", "phases.0.presented_frames", 0), ("S3", "phases.0.last_present_seq", 10),
                ("S3", "linux.flood.ready_row", -1), ("S3", "linux.flood.ready_row", True),
                ("S3", "linux.flood.sentinel_row", 281921), ("S3", "linux.flood.verified", 1),
                ("S3", "throughput.bytes", 5642880.0), ("S3", "throughput.seconds", 0),
                ("S3", "throughput.seconds", float("inf")), ("S3", "grid.cols", 127),
                ("S2", "latency.samples.1", 2), ("S2", "latency.samples.0.attributed", False),
                ("S2", "latency.samples.0.latency_ms", float("nan")), ("S2", "latency.total", 199),
                ("S2", "latency.attributed", 200), ("S2", "latency.coverage", 1),
                ("S2", "linux.phase_start_seq", {"idle": 0}), ("S7", "phases.0.name", "idle"),
                ("S7", "phases.1.name", "settle"), ("S7", "linux.scroll.history_seq", 12),
                ("S7", "linux.scroll.live_seq", 13), ("S7", "linux.scroll.live_seq", 15),
                ("S7", "linux.scroll.history_seq", 13.0), ("S7", "scrollback_rows_retained", 0)):
            with self.subTest(scenario=scenario, path=path):
                result = linux_result(scenario)
                owner = result
                *parents, field = path.split(".")
                for part in parents:
                    owner = owner[int(part) if part.isdigit() else part]
                owner[int(field) if field.isdigit() else field] = invalid
                self.assertTrue(validate(result))
