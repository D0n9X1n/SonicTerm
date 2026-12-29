"""A Linux run's evidence, its rows and its host block, from recorded receipts; no X server or GPU is needed."""

from __future__ import annotations

import copy
import json
from pathlib import Path
import re
import tempfile
import unittest
from unittest import mock

import perf_comparison_rows
import perf_driver_tests
import perf_font_diagnostics
import perf_host_info
import perf_linux_validation
import perf_memory_tests
import perf_metrics
import perf_outcomes
import perf_outcomes_tests
import perf_processes
import perf_processes_tests
import perf_result_schema
import perf_result_tests
import perf_scenarios
import perf_settings
import perf_watcher
import perf_watcher_tests


ADAPTER_LINE = ("2026-10-02T11:24:16.123456Z  INFO sonicterm_gpu::core::recovery_context: wgpu adapter selected "
                "backend=Vulkan name=llvmpipe (LLVM 22.1.2, 256 bits) driver=llvmpipe device_type=Cpu "
                "software_rendering=true device_memory_policy=MemoryUsage")
RENDERER = perf_font_diagnostics.parse_adapter_line(ADAPTER_LINE)
MONITOR = {"name": "screen", "refresh_rate_millihertz": None, "scale_factor": 1.0}


def linux_result(scenario="S3", **overrides):
    """A valid run's result.json with the record probe_linux.rs adds; overrides replace top-level keys."""
    linux = dict(window=dict(pid=perf_watcher_tests.HARNESS_PID, xid=4194306, display=":71"), display_server="x11",
                 graphics_backend="Vulkan", go_ns=100, end_ns=500, native_focused_at_go=True, has_focus_at_go=True,
                 focus_lost=False, phase_start_seq={})
    return perf_result_tests.valid_result(**{
        "scenario": scenario, "variant": "default", "short": True, "harness_pid": perf_watcher_tests.HARNESS_PID,
        "synthetic_occlusion": False, "checkpoint_memory": "supported", "linux": linux, "monitor": dict(MONITOR), "grid": {"cols": 281, "rows": 60},
        "presenter": dict(perf_result_tests.MACOS_PRESENTER, software_rendering=True, software_render_degraded=True),
        **overrides})


def linux_outcome(plan=None, **overrides):
    """A Linux run that classifies as valid."""
    if plan is None:
        scenario = perf_scenarios.Scenario("S3", ("default",), "Flood", 120, 30)
        plan = perf_outcomes.RunPlan(scenario, "default", "head", Path("/b"), perf_memory_tests.HARNESS_HASH, short=True)
    return perf_outcomes_tests.make_outcome(**{"plan": plan, "platform": "linux", "result": linux_result(plan.scenario.id),
                                               "renderer": dict(RENDERER), **overrides})


def validate(result, code=0):
    return perf_result_schema.validate_result(result, perf_memory_tests.HARNESS_HASH, code, platform_name="linux")


class LinuxResultTests(unittest.TestCase):
    def test_the_driver_offers_only_scenarios_the_harness_admits(self):
        # The two lists are in two languages; one the harness refuses would fail only after both refs were built.
        source = (perf_settings.ROOT / perf_settings.HARNESS_DIRECTORY / "probe_linux.rs").read_text(encoding="utf-8")
        admitted = re.search(r"matches!\(request\.scenario, ([^)]*)\)", source)[1]
        self.assertLessEqual(set(perf_linux_validation.SCENARIOS), set(re.findall(r'"(S\d+)"', admitted)))

    def test_every_scenario_validates_and_only_s12_may_be_occluded_by_the_harness(self):
        # X11 can miss the cover's visibility change, so S12 may get a synthetic one; no other scenario has a cover.
        for scenario in perf_linux_validation.SCENARIOS:
            with self.subTest(scenario=scenario):
                self.assertEqual(validate(linux_result(scenario)), [])
                occluded = validate(linux_result(scenario, synthetic_occlusion=True))
                self.assertEqual(bool(occluded), scenario != "S12", occluded)

    def test_each_missing_or_contradicting_receipt_is_refused(self):
        # Every change below claims a valid run that was not measured in a focused, software-drawn X11 window.
        for path, wrong in (("linux", None), ("presenter", None), ("scenario", "S11"), ("variant", "sync"), ("short", False),
                            ("presenter.software_rendering", False), ("presenter.windows_gdi", True),
                            ("harness_pid", 4), ("linux.window", None), ("linux.window.xid", 0), ("linux.window.pid", True),
                            ("linux.display_server", "wayland"), ("linux.display_server", None),
                            ("linux.graphics_backend", "OpenGL"), ("linux.graphics_backend", ""),
                            ("linux.go_ns", None), ("linux.end_ns", 100), ("linux.native_focused_at_go", False),
                            ("linux.has_focus_at_go", None), ("linux.focus_lost", True)):
            with self.subTest(path=path, wrong=wrong):
                result = linux_result()
                *parents, field = path.split(".")
                owner = result
                for parent in parents:
                    owner = owner[parent]
                owner[field] = wrong
                self.assertTrue(validate(result))

    def test_a_run_that_failed_before_go_keeps_the_harness_reason(self):
        # Such a run has no interval or focus record; its own reason must decide the retry, not that gap.
        for status, code in (("invalid", 3), ("timeout", 4)):
            with self.subTest(status=status):
                partial = perf_result_tests.valid_result(status=status, exit_code=code, notes=["before GO"])
                self.assertEqual(validate(partial, code), [])
                kind, reasons = perf_outcomes.classify_outcome(linux_outcome(
                    result=partial, status="FAIL", exit_code=code, renderer=None,
                    focus=perf_linux_validation.focus_verdict(partial)))
                self.assertEqual(kind, status)
                self.assertIn("before GO", str(reasons))

    def test_only_software_vulkan_proves_the_adapter(self):
        # llvmpipe also draws OpenGL, so the name alone does not prove the backend the report names.
        self.assertEqual(perf_outcomes.classify_outcome(linux_outcome())[0], "valid")
        for renderer in (None, dict(RENDERER, backend="Gl"), dict(RENDERER, device_type="DiscreteGpu"),
                         dict(RENDERER, software_rendering=False)):
            with self.subTest(renderer=renderer):
                self.assertEqual(perf_outcomes.classify_outcome(linux_outcome(renderer=renderer))[0], "adapter")


class LinuxMemoryTests(unittest.TestCase):
    def test_proc_status_gives_the_resident_set_or_nothing(self):
        # A process that is gone, or a kernel thread without the field, has no reading; it is never zero.
        with tempfile.TemporaryDirectory() as temporary:
            proc = Path(temporary)
            (proc / "stat").write_text("cpu 1\nbtime 1000\n", encoding="utf-8")
            for pid, text in ((7, "Name:\tperf\nVmPeak:\t   900 kB\nVmRSS:\t   512 kB\n"), (8, "Name:\tkthread\n")):
                (proc / str(pid)).mkdir()
                (proc / str(pid) / "status").write_text(text, encoding="utf-8")
            with mock.patch.object(perf_processes.os, "sysconf", return_value=100, create=True):
                table = perf_processes.LinuxProcessTable(proc)
            self.assertEqual([table.resident_bytes(pid) for pid in (7, 8, 9)], [512 * 1024, None, None])

    def test_a_checkpoint_reads_the_accepted_harness_and_is_then_answered(self):
        # The harness waits for `.done`, so the reading must come first; Linux starts no footprint process.
        with tempfile.TemporaryDirectory() as temporary:
            scratch = Path(temporary)
            (scratch / "checkpoints").mkdir()
            (scratch / "checkpoints" / "1-end.request").touch()
            (scratch / "harness.pid").write_text(str(perf_watcher_tests.HARNESS_PID), encoding="utf-8")
            table = perf_processes_tests.FakeTable(perf_watcher_tests.harness_process())
            done = scratch / "checkpoints" / "1-end.done"
            read = []
            table.resident_bytes = lambda pid: read.append((pid, done.exists())) or 4096
            watcher = perf_watcher.RunWatcher(perf_watcher.RunContext(
                scratch, scratch, perf_processes_tests.LAUNCH_UNIX_S, table, None, platform="linux"))
            watcher.poll()
            self.assertEqual(read, [(perf_watcher_tests.HARNESS_PID, False)])
            self.assertTrue(done.exists())
            self.assertEqual(watcher.footprints["1-end"]["resident_bytes"], 4096)


class LinuxReportTests(unittest.TestCase):
    def rows(self, label, *outcomes):
        sides = [perf_metrics.SideRuns(outcomes=list(outcomes)) for _ in perf_settings.SIDES]
        return {row[1]: row[2:] for row in perf_comparison_rows.comparison_rows(label, *sides)}

    def test_a_figure_linux_cannot_supply_reads_n_a_with_its_reason(self):
        # A missing row would read as an oversight; each one says why, and a measured one keeps its figure.
        rows = self.rows("S3/default", linux_outcome(footprints={"0-end": {"resident_bytes": 3 << 20}}))
        self.assertEqual(rows["end resident set from /proc (MiB)"][0], "3.00 (3.00–3.00), 1/1 runs")
        for metric in ("end footprint (MiB)", "end process_resident_bytes (MiB)"):
            self.assertEqual(rows[metric][:2], ["n/a", "n/a"])
            self.assertIn("Linux", rows[metric][2])
        unread = self.rows("S3/default", linux_outcome(footprints={"0-end": {"resident_bytes": None}}))
        self.assertIn("VmRSS", unread["end resident set from /proc (MiB)"][2])
        self.assertIn("shell loop", self.rows("S10/default", linux_outcome())["stream sent updates (fps)"][2])
        self.assertEqual(self.rows("S12/default", linux_outcome())["uncover (ms)"][2], perf_metrics.LINUX_UNCOVER_NOTE)
        measured = linux_outcome(result=linux_result("S12", uncover_ms=12.0))
        self.assertEqual(self.rows("S12/default", measured)["uncover (ms)"][0], "12.00 (12.00–12.00)")

    def test_other_hosts_get_no_linux_row(self):
        # The same rows on macOS and Windows would report gaps those hosts do not have.
        for platform_name in ("darwin", "win32"):
            rows = self.rows("S10/default", perf_outcomes_tests.make_outcome(platform=platform_name))
            self.assertFalse([metric for metric in rows if "/proc" in metric or metric.startswith("stream ")])

    def test_the_presenter_row_names_the_display_system_and_the_backend(self):
        # Each scenario's own runs prove both, so the row does not repeat what the driver meant to start.
        text = self.rows("S3/default", linux_outcome())["presenter"][0]
        for fact in ("wgpu, degraded", "Vulkan Cpu", "llvmpipe", "display system x11"):
            self.assertIn(fact, text)

    def test_the_host_block_reads_machine_facts_only(self):
        # The report is public: it names the machine and the display, never the host name or another variable.
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for name, text in (("etc/os-release", 'NAME="Ubuntu"\nPRETTY_NAME="Ubuntu 26.04.1 LTS"\n'),
                               ("proc/cpuinfo", "processor\t: 0\nmodel name\t: Test CPU\nmodel name\t: Test CPU\n"),
                               ("proc/meminfo", "MemTotal:       16777216 kB\nMemFree: 1 kB\n")):
                (root / name).parent.mkdir(parents=True, exist_ok=True)
                (root / name).write_text(text, encoding="utf-8")
            outputs = perf_host_info.linux_host_outputs({"DISPLAY": ":71", "HOSTNAME": "private-name"}, root)
            text = "\n".join(perf_host_info.host_block_linux(outputs, MONITOR, RENDERER))
            for fact in ("Test CPU, 16 GiB", "Ubuntu 26.04.1 LTS", "Display system: X11, a private Xvfb with Openbox on :71",
                         "Graphics backend: llvmpipe (LLVM 22.1.2, 256 bits) (Vulkan Cpu", "screen, unknown Hz, scale 1",
                         "no ranking", "Not measured on Linux: frame counters"):
                self.assertIn(fact, text)
            self.assertNotIn("private-name", text)
            empty = "\n".join(perf_host_info.host_block_linux(perf_host_info.linux_host_outputs({}, root / "absent"), None, None))
            self.assertEqual(empty.count("unavailable"), 5)


class LinuxComparisonTests(perf_driver_tests.CompareHarness, unittest.TestCase):
    LISTING = {"schema_version": 1, "scenarios": [dict(id=name, variants=["default"], title=name, timeout_s=120,
                                                       short_timeout_s=30) for name in perf_linux_validation.SCENARIOS]}

    def test_the_six_scenarios_run_as_pairs_and_the_report_names_x11_vulkan_and_every_gap(self):
        # The whole driver runs with fake builds and Linux receipts; no macOS host command may be asked.
        environ = {"DISPLAY": ":71", "SONICTERM_PERF_X11_DISPLAY": ":71", "PRIVATE_VALUE": "not-for-report"}
        with mock.patch.object(perf_scenarios.sys, "platform", "linux"):
            code, _gate, calls, plans, _work, out = self.compare(
                options=("--short", "--require-base"), scenarios=perf_linux_validation.SCENARIOS,
                listing=copy.deepcopy(self.LISTING), run_environ=environ, base_run=linux_outcome, head_run=linux_outcome)
        self.assertEqual(code, perf_settings.EXIT_PASS)
        self.assertEqual(self.host_environ, environ)
        self.assertEqual({argv[0] for argv in calls}, {"git"})
        self.assertEqual([(plan.scenario.id, plan.side) for plan in plans],
                         [(name, side) for name in perf_linux_validation.SCENARIOS for side in ("base", "head")])
        document = (out / "comparison.md").read_text(encoding="utf-8")
        for fact in ("Display system: X11", "Graphics backend: llvmpipe", "(Vulkan Cpu", "display system x11", "no ranking",
                     "Linux has no `footprint`"):
            self.assertIn(fact, document)
        for private in ("not-for-report", "Low Power Mode"):
            self.assertNotIn(private, document)
        identity = json.loads((out / "run-identity.json").read_text(encoding="utf-8"))
        self.assertEqual([entry["label"] for entry in identity["sets"]],
                         [f"{name}/default" for name in perf_linux_validation.SCENARIOS])


if __name__ == "__main__":
    unittest.main(verbosity=2)
