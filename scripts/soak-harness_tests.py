#!/usr/bin/env python3
"""Unit tests for scripts/soak-harness.py.

Flat sibling test module per the repository convention. The harness filename
contains a hyphen, so it cannot be imported by name; it is loaded from its path
with importlib and exercised through its public helpers (produce, main) and the
deterministic building blocks (analysis, rendering).

Run directly:  python3 scripts/soak-harness_tests.py
Or discovered:  python3 -m unittest soak-harness_tests   (from scripts/)
"""

import ctypes
import hashlib
import importlib.util
import io
import json
import os
import struct
import subprocess
import sys
import tempfile
import unittest
from fractions import Fraction
from unittest import mock

_HERE = os.path.dirname(os.path.abspath(__file__))
_HARNESS_PATH = os.path.join(_HERE, "soak-harness.py")
_GOLDEN_PATH = os.path.join(_HERE, "soak-harness.golden.json")

_spec = importlib.util.spec_from_file_location("soak_harness", _HARNESS_PATH)
soak = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(soak)


def _config(argv):
    """Build a harness config from an argv list via the real parser."""
    args = soak._parser().parse_args(argv)
    return soak._Config(args)


class SchemaContractTests(unittest.TestCase):
    def test_schema_version_is_pinned(self):
        self.assertEqual(soak.SCHEMA_VERSION, "soak-harness/1")
        self.assertEqual(soak.schema()["schema_version"], "soak-harness/1")

    def test_schema_renders_deterministically(self):
        self.assertEqual(soak._render_bytes(soak.schema()),
                         soak._render_bytes(soak.schema()))

    def test_metric_fields_present_in_sample_keys(self):
        keys = soak.schema()["sample_keys"]
        for field in soak.METRIC_FIELDS:
            self.assertIn(field, keys)


class RenderDeterminismTests(unittest.TestCase):
    def test_render_is_lf_only_and_ascii(self):
        data = soak._render_bytes({"b": 1, "a": "x", "z": [3, 2, 1]})
        self.assertNotIn(b"\r", data)
        self.assertTrue(data.endswith(b"\n"))
        data.decode("ascii")  # Raises if any non-ASCII byte slipped through.

    def test_render_escapes_non_ascii(self):
        data = soak._render_bytes({"k": "é中"})
        data.decode("ascii")
        self.assertIn(b"\\u00e9", data)

    def test_render_sorts_keys(self):
        data = soak._render_bytes({"z": 1, "a": 2})
        self.assertLess(data.index(b'"a"'), data.index(b'"z"'))


class FixedPointTests(unittest.TestCase):
    def test_half_rounds_to_even(self):
        # round-half-to-even: 0.0000005 -> 0.000000, 0.0000015 -> 0.000002.
        self.assertEqual(soak._fixed_point(Fraction(5, 10_000_000)), "0.000000")
        self.assertEqual(soak._fixed_point(Fraction(15, 10_000_000)), "0.000002")

    def test_third_truncates_at_six_places(self):
        self.assertEqual(soak._fixed_point(Fraction(1, 3)), "0.333333")

    def test_negative_value(self):
        self.assertEqual(soak._fixed_point(Fraction(-3, 2)), "-1.500000")

    def test_integer_value(self):
        self.assertEqual(soak._fixed_point(Fraction(42)), "42.000000")


class SlopeTests(unittest.TestCase):
    def test_exact_linear_slope(self):
        # y = 2x + 1 -> slope exactly 2.
        points = [(tick, 2 * tick + 1) for tick in range(10)]
        self.assertEqual(soak._linreg_slope(points), Fraction(2))

    def test_flat_slope_is_zero(self):
        points = [(tick, 100) for tick in range(10)]
        self.assertEqual(soak._linreg_slope(points), Fraction(0))

    def test_single_point_slope_is_zero(self):
        self.assertEqual(soak._linreg_slope([(3, 9)]), Fraction(0))


class PlateauTests(unittest.TestCase):
    def test_flat_series_plateaus_at_start(self):
        points = [(tick, 500) for tick in range(10)]
        reached, start = soak._plateau(points)
        self.assertTrue(reached)
        self.assertEqual(start, 0)

    def test_monotonic_growth_does_not_plateau(self):
        # Large steps keep every pair outside the 1% band.
        points = [(tick, 100 * (tick + 1)) for tick in range(10)]
        reached, start = soak._plateau(points)
        self.assertFalse(reached)
        self.assertIsNone(start)

    def test_saturating_series_plateaus_late(self):
        values = [10, 20, 40, 80, 160, 300, 590, 599, 600, 600]
        points = list(enumerate(values))
        reached, start = soak._plateau(points)
        self.assertTrue(reached)
        self.assertGreater(start, 0)


class DeterminismTests(unittest.TestCase):
    def test_same_seed_same_bytes(self):
        argv = ["--scenario", "control", "--seed", "7", "--duration", "40"]
        first_digest = soak.canonical_sha256(soak.produce(_config(argv)))
        second_digest = soak.canonical_sha256(soak.produce(_config(argv)))
        self.assertEqual(first_digest, second_digest)

    def test_different_seed_different_bytes(self):
        first_digest = soak.canonical_sha256(soak.produce(_config(["--seed", "1"])))
        second_digest = soak.canonical_sha256(soak.produce(_config(["--seed", "2"])))
        self.assertNotEqual(first_digest, second_digest)

    def test_default_control_matches_pinned_golden_hash(self):
        # The shared cross-platform reference: every OS must reproduce these
        # exact bytes, so matching the pinned constant here on any host proves
        # cross-OS byte-identity by construction, not just self-consistency.
        result = soak.produce(_config(["--scenario", "control"]))
        self.assertEqual(soak.canonical_sha256(result),
                         soak.GOLDEN_CONTROL_SHA256)

    def test_default_control_matches_committed_golden_file(self):
        result = soak.produce(_config(["--scenario", "control"]))
        rendered = soak._render_bytes(soak._canonical_subset(result))
        with open(_GOLDEN_PATH, "rb") as handle:
            golden = handle.read()
        self.assertEqual(rendered, golden)
        self.assertEqual(hashlib.sha256(golden).hexdigest(),
                         soak.GOLDEN_CONTROL_SHA256)

    def test_canonical_subset_excludes_host_specific_keys(self):
        result = soak.produce(_config(["--scenario", "noop"]))
        subset = soak._canonical_subset(result)
        self.assertNotIn("environment", subset)
        self.assertNotIn("capabilities", subset)
        self.assertIn("capabilities", result)  # Present in the full result.

    def test_canonical_subset_has_no_float_values(self):
        # Floats format differently across platforms; the deterministic subset
        # must contain only ints, strings, bools, None, and containers.
        result = soak.produce(_config(["--scenario", "control"]))
        subset = soak._canonical_subset(result)

        def assert_no_float(node):
            if isinstance(node, float):
                self.fail("float found in canonical subset: {!r}".format(node))
            if isinstance(node, dict):
                for value in node.values():
                    assert_no_float(value)
            elif isinstance(node, (list, tuple)):
                for value in node:
                    assert_no_float(value)

        assert_no_float(subset)


class ScenarioShapeTests(unittest.TestCase):
    def test_noop_is_flat_with_zero_slope(self):
        result = soak.produce(_config(["--scenario", "noop", "--duration", "32"]))
        rss = result["analysis"]["fields"]["rss_bytes"]
        self.assertEqual(rss["delta"], 0)
        self.assertEqual(rss["slope_per_tick_fixed6"], "0.000000")
        self.assertTrue(rss["plateau_reached"])

    def test_control_rss_grows(self):
        result = soak.produce(_config(["--scenario", "control", "--duration", "64"]))
        rss = result["analysis"]["fields"]["rss_bytes"]
        self.assertGreater(rss["delta"], 0)
        self.assertGreater(Fraction(rss["slope_per_tick_fixed6"]), 0)


class AlwaysEmitTests(unittest.TestCase):
    def test_hard_stop_on_max_samples_still_produces_artifact(self):
        result = soak.produce(_config(
            ["--scenario", "control", "--duration", "64", "--max-samples", "4"]))
        self.assertEqual(result["status"], "hard_stop")
        self.assertEqual(result["stop_reason"], "max_samples")
        self.assertEqual(result["sample_count"], 4)
        self.assertEqual(result["schema_version"], soak.SCHEMA_VERSION)

    def test_hard_stop_on_max_rss_still_produces_artifact(self):
        result = soak.produce(_config(
            ["--scenario", "control", "--max-rss-bytes", "1"]))
        self.assertEqual(result["status"], "hard_stop")
        self.assertEqual(result["stop_reason"], "max_rss_bytes")
        self.assertGreaterEqual(result["sample_count"], 1)

    def test_internal_error_still_produces_artifact(self):
        original = soak._collect
        try:
            def boom(_config, _samples):
                raise RuntimeError("synthetic failure")
            soak._collect = boom
            result = soak.produce(_config(["--scenario", "control"]))
        finally:
            soak._collect = original
        self.assertEqual(result["status"], "error")
        self.assertIn("RuntimeError", result["error"])
        self.assertEqual(result["schema_version"], soak.SCHEMA_VERSION)

    def test_analysis_error_still_returns_partial_artifact(self):
        original = soak._analyze
        try:
            def boom(_config, _samples):
                raise RuntimeError("analysis failure")
            soak._analyze = boom
            result = soak.produce(_config([
                "--scenario", "control", "--duration", "4", "--warmup", "0",
            ]))
        finally:
            soak._analyze = original
        self.assertEqual(result["status"], "error")
        self.assertIn("assembly: RuntimeError: analysis failure", result["error"])
        self.assertEqual(result["sample_count"], 4)
        self.assertEqual(len(result["samples"]), 4)
        self.assertIsNone(result["analysis"])

    def test_capability_error_still_returns_partial_artifact(self):
        original = soak._capabilities
        try:
            def boom():
                raise RuntimeError("capability failure")
            soak._capabilities = boom
            result = soak.produce(_config([
                "--scenario", "control", "--duration", "4", "--warmup", "0",
            ]))
        finally:
            soak._capabilities = original
        self.assertEqual(result["status"], "error")
        self.assertIn("assembly: RuntimeError: capability failure", result["error"])
        self.assertEqual(result["sample_count"], 4)
        self.assertEqual(len(result["samples"]), 4)
        self.assertIsNone(result["capabilities"])

    def test_partial_samples_survive_hard_stop(self):
        # The always-emit guarantee promises partial progress, not just a
        # status: a mid-run stop must still carry the samples collected so far.
        result = soak.produce(_config(
            ["--scenario", "control", "--duration", "64", "--max-samples", "5"]))
        self.assertEqual(result["status"], "hard_stop")
        self.assertEqual(len(result["samples"]), 5)


class _FakeFunction:
    def __init__(self, callback):
        self.callback = callback
        self.argtypes = None
        self.restype = None

    def __call__(self, *args):
        return self.callback(*args)


class _FakeKernel32:
    def __init__(self, *, memory_ok=True, handles_ok=True):
        self.handle = ctypes.c_void_p(-1).value
        self.seen_memory_handle = None
        self.seen_handle_handle = None
        self.GetCurrentProcess = _FakeFunction(lambda: self.handle)
        self.K32GetProcessMemoryInfo = _FakeFunction(
            lambda handle, counters, size: self._memory(
                handle, counters, size, memory_ok
            )
        )
        self.GetProcessHandleCount = _FakeFunction(
            lambda handle, count: self._handles(handle, count, handles_ok)
        )

    def _memory(self, handle, counters, size, ok):
        self.seen_memory_handle = handle
        if not ok:
            return 0
        struct = counters._obj
        self.assert_equal(size, ctypes.sizeof(type(struct)))
        struct.WorkingSetSize = 123_456
        struct.PrivateUsage = 98_765
        return 1

    def _handles(self, handle, count, ok):
        self.seen_handle_handle = handle
        if not ok:
            return 0
        count._obj.value = 42
        return 1

    @staticmethod
    def assert_equal(actual, expected):
        if actual != expected:
            raise AssertionError("{} != {}".format(actual, expected))


class LiveCaptureTests(unittest.TestCase):
    def test_rss_probe_error_degrades_to_unavailable(self):
        class _FailingResource:
            RUSAGE_SELF = 0

            @staticmethod
            def getrusage(_who):
                raise OSError("probe failed")

        original = soak.sys.modules.get("resource")
        try:
            soak.sys.modules["resource"] = _FailingResource
            self.assertIsNone(soak._live_rss_bytes())
        finally:
            if original is None:
                del soak.sys.modules["resource"]
            else:
                soak.sys.modules["resource"] = original

    def test_windows_typed_process_and_handle_probes(self):
        kernel32 = _FakeKernel32()
        with mock.patch.object(ctypes, "WinDLL", return_value=kernel32, create=True):
            memory = soak._windows_process_memory()
            handles = soak._windows_handle_count()

        self.assertEqual(
            memory,
            {"rss_bytes": 123_456, "private_bytes": 98_765},
        )
        self.assertEqual(handles, 42)
        self.assertEqual(kernel32.seen_memory_handle, kernel32.handle)
        self.assertEqual(kernel32.seen_handle_handle, kernel32.handle)
        self.assertEqual(kernel32.GetCurrentProcess.argtypes, [])
        self.assertIsNotNone(kernel32.GetCurrentProcess.restype)
        self.assertEqual(len(kernel32.K32GetProcessMemoryInfo.argtypes), 3)
        self.assertEqual(len(kernel32.GetProcessHandleCount.argtypes), 2)

    def test_windows_probe_failures_degrade_to_unavailable(self):
        kernel32 = _FakeKernel32(memory_ok=False, handles_ok=False)
        with mock.patch.object(ctypes, "WinDLL", return_value=kernel32, create=True):
            self.assertIsNone(soak._windows_process_memory())
            self.assertIsNone(soak._windows_handle_count())


_FOOTPRINT = "physical_footprint_bytes"
_TARGET = ["--live", "--target-pid", "4321", "--target-start", "1700000000.000042"]


class _DarwinTable:
    """Inject libproc records, including the identity returned on each side of rusage."""

    def __init__(self, footprints, identities=None):
        from types import SimpleNamespace

        self.calls = []
        self.footprints = iter(footprints)
        self.identities = iter(identities) if identities is not None else None
        self._libproc = SimpleNamespace(proc_pidinfo=_FakeFunction(self._info),
                                        proc_pid_rusage=_FakeFunction(self._usage))

    def _identity(self, pid):
        import perf_processes

        self.calls.append(("identity", pid))
        target, micros = next(self.identities) if self.identities is not None else (4321, 42)
        # PID 91 represents a separate listener, never the requested process.
        return struct.pack(perf_processes.BSDINFO_FORMAT, 0, 2, 0, target, 91, 501, 20, 501, 20,
                           501, 20, 0, b"target", b"", 3, 4000, 0, 0, 0, 0, 1700000000, micros)

    def read(self, pid):
        import perf_processes

        return perf_processes.decode_bsdinfo(self._identity(pid), 0)

    def _info(self, pid, flavor, argument, buffer, size):
        import perf_processes

        record = self._identity(pid)
        if flavor == 2:  # PROC_PIDTASKALLINFO: task RSS and thread count, not footprint.
            record += struct.pack("=6Q12i", 999_999, 123_456, *([0] * 13), 4, 0, 0)
        elif flavor != perf_processes.PROC_PIDTBSDINFO:
            raise AssertionError(f"unexpected proc_pidinfo flavor {flavor}")
        if argument != 0 or size != len(record):
            raise AssertionError("invalid process-info request")
        buffer.raw = record
        return size

    def _usage(self, pid, flavor, buffer):
        self.calls.append(("footprint", pid, flavor))
        value = next(self.footprints)
        if value is None:
            return -1
        if value == "interrupt":
            soak._request_stop(2, None)
            value = 16384
        # sys/resource.h rusage_info_v0: UUID then ten uint64s. Byte 72 is the current
        # footprint, not the adjacent resident size or a later flavor's lifetime peak.
        record = struct.pack("=16s10Q", b"uuid", 1, 2, 3, 4, 5, 6, 654_321, value, 8, 0)
        destination = memoryview(getattr(buffer, "_obj", buffer)).cast("B")
        destination[:len(record)] = record
        return 0


class TargetFootprintTests(unittest.TestCase):
    def _collect(self, table, duration=2, extra=(), platform="darwin"):
        """Run the real target loop with an injected table and virtual interval clock."""
        import perf_processes

        target = _TARGET if platform == "darwin" else [*_TARGET[:-1], "123"]
        config = _config([*target, "--duration", str(duration), "--warmup", "0", *extra])
        now = 0

        def wait(seconds):
            nonlocal now
            now += round(seconds * 1_000_000_000)

        with mock.patch.dict(soak._STOP, requested=False, reason=""), \
             mock.patch.object(soak.sys, "platform", platform), \
             mock.patch.object(soak.os, "getpid", return_value=9000), \
             mock.patch.object(soak, "_result_environment", return_value={"platform": platform}), \
             mock.patch.object(perf_processes, "make_process_table", return_value=table), \
             mock.patch.object(ctypes, "CDLL", side_effect=AssertionError("unexpected native lookup")), \
             mock.patch.object(soak.time, "monotonic_ns", lambda: now), \
             mock.patch.object(soak.time, "time_ns", lambda: now), \
             mock.patch.object(soak.time, "sleep", wait), \
             mock.patch.object(soak, "_live_metrics", side_effect=AssertionError("harness probe")), \
             mock.patch.object(soak, "_live_rss_bytes", side_effect=AssertionError("self peak")):
            return soak.produce(config)

    def test_darwin_current_footprint_is_bracketed_and_analyzed_separately(self):
        # A falling value above 32 bits rules out truncation, RSS substitution and a peak.
        values = [2**33 + 8192, 2**33 + 4096]
        table = _DarwinTable(values)
        result = self._collect(table, extra=["--max-rss-bytes", "200000"])
        self.assertEqual(result["status"], "ok", result["error"])
        self.assertEqual(table.calls, [("identity", 4321), ("footprint", 4321, 0),
                                       ("identity", 4321)] * 2)
        self.assertEqual(result["schema_version"], "soak-harness/3")
        self.assertTrue(result["capabilities"][_FOOTPRINT])
        self.assertFalse(result["capabilities"]["private_bytes"])
        for sample, expected in zip(result["samples"], values):
            self.assertEqual((sample["pid"], sample["start"]), (4321, "1700000000.000042"))
            self.assertEqual((sample["rss_bytes"], sample["thread_count"]), (123_456, 4))
            self.assertIsNone(sample["private_bytes"])
            self.assertEqual(sample[_FOOTPRINT], expected)
        field = result["analysis"]["fields"][_FOOTPRINT]
        self.assertTrue(field["available"])
        self.assertEqual((field["count"], field["first"], field["last"]), (2, *values))
        self.assertEqual((field["delta"], field["slope_per_tick_fixed6"]), (-4096, "-4096.000000"))

    def test_darwin_mismatched_pid_or_creation_token_cannot_supply_footprint(self):
        # The second reading changes one identity component either before or after the
        # footprint call. The first complete interval survives; the mixed one never does.
        valid = (4321, 42)
        for wrong in [(91, 42), (4321, 43)]:
            for before in [True, False]:
                with self.subTest(wrong=wrong, before=before):
                    identities = [valid, valid] + ([wrong] if before else [valid, wrong])
                    table = _DarwinTable([4096, 8192], identities)
                    result = self._collect(table)
                    self.assertEqual((result["status"], result["sample_count"]), ("error", 1))
                    self.assertEqual(result["samples"][0][_FOOTPRINT], 4096)
                    self.assertTrue(result["capabilities"][_FOOTPRINT])
                    self.assertEqual(table.calls.count(("footprint", 4321, 0)), 1 if before else 2)

    def test_darwin_unavailable_footprint_stays_null_and_identity_is_still_checked(self):
        for missing_symbol in [False, True]:
            with self.subTest(missing_symbol=missing_symbol):
                table = _DarwinTable([None, None])
                if missing_symbol:
                    del table._libproc.proc_pid_rusage
                result = self._collect(table)
                self.assertEqual(result["status"], "ok", result["error"])
                self.assertIn(_FOOTPRINT, result["capabilities"])
                self.assertFalse(result["capabilities"][_FOOTPRINT])
                self.assertEqual([sample[_FOOTPRINT] for sample in result["samples"]], [None, None])
                field = result["analysis"]["fields"][_FOOTPRINT]
                self.assertEqual((field["available"], field["count"]), (False, 0))
                self.assertTrue(result["analysis"]["fields"]["rss_bytes"]["available"])
        # A failed optional read must not conceal a PID replacement during the call.
        table = _DarwinTable([None], [(4321, 42), (4321, 43)])
        result = self._collect(table)
        self.assertEqual((result["status"], result["sample_count"]), ("error", 0))
        self.assertFalse(result["capabilities"][_FOOTPRINT])
        self.assertEqual(result["schema_version"], "soak-harness/3")

    def test_darwin_footprint_availability_cannot_change_mid_series(self):
        for first, second in [(4096, None), (None, 4096)]:
            with self.subTest(first=first):
                result = self._collect(_DarwinTable([first, second]))
                self.assertEqual((result["status"], result["sample_count"]), ("error", 1))
                self.assertEqual(result["samples"][0][_FOOTPRINT], first)
                self.assertEqual(result["capabilities"][_FOOTPRINT], first is not None)
                field = result["analysis"]["fields"][_FOOTPRINT]
                self.assertFalse(field["available"])
                self.assertEqual(field["count"], int(first is not None))
                self.assertEqual(result["schema_version"], "soak-harness/3")

    def test_interrupted_target_keeps_only_the_verified_footprint_prefix(self):
        # Stop inside the third native call, after two complete samples. Even if the call
        # returns a number, that interrupted interval must not contribute to the report.
        table = _DarwinTable([8192, 4096, "interrupt"])
        result = self._collect(table, duration=3)
        self.assertEqual((result["status"], result["stop_reason"]), ("hard_stop", "signal:2"))
        self.assertEqual([sample[_FOOTPRINT] for sample in result["samples"]], [8192, 4096])
        self.assertTrue(result["capabilities"][_FOOTPRINT])
        self.assertEqual(result["analysis"]["fields"][_FOOTPRINT]["count"], 2)
        self.assertEqual(result["schema_version"], "soak-harness/3")

    def test_target_assembly_error_keeps_the_extended_schema_and_partial_samples(self):
        # The fallback artifact must identify its retained samples even without analysis.
        with mock.patch.object(soak, "_analyze", side_effect=RuntimeError("analysis unavailable")):
            result = self._collect(_DarwinTable([4096, None]))
        self.assertEqual((result["status"], result["sample_count"]), ("error", 1))
        self.assertIsNone(result["analysis"])
        self.assertEqual(result["samples"][0][_FOOTPRINT], 4096)
        self.assertEqual(result["schema_version"], "soak-harness/3")

    def test_non_darwin_target_never_substitutes_rss_or_private_usage(self):
        # Use the actual target collector and result assembly without any native PID reads.
        for platform, private in [("win32", 98_765), ("linux", None)]:
            with self.subTest(platform=platform):
                metrics = dict(pid=4321, start="123", rss_bytes=123_456, private_bytes=private)
                with mock.patch.object(soak, "_target_metrics", return_value=metrics):
                    result = self._collect(None, platform=platform)
                self.assertEqual(result["status"], "ok", result["error"])
                self.assertIn(_FOOTPRINT, result["capabilities"])
                self.assertFalse(result["capabilities"][_FOOTPRINT])
                self.assertFalse(result["analysis"]["fields"][_FOOTPRINT]["available"])
                for sample in result["samples"]:
                    self.assertIsNone(sample[_FOOTPRINT])
                    self.assertEqual((sample["rss_bytes"], sample["private_bytes"]), (123_456, private))
                self.assertEqual(result["schema_version"], "soak-harness/3")

    def test_only_external_target_schema_advertises_footprint(self):
        # Print both schemas through the public CLI, without opening any process handle.
        for args in [[], ["--live"], _TARGET]:
            with self.subTest(args=args):
                # argparse probes the terminal; the CLI writes JSON to the binary buffer.
                with io.TextIOWrapper(io.BytesIO(), encoding="utf-8") as stream:
                    with mock.patch.object(soak.sys, "stdout", stream):
                        self.assertEqual(soak.main([*args, "--print-schema"]), 0)
                    stream.flush()
                    schema = json.loads(stream.buffer.getvalue())
                target = args == _TARGET
                self.assertEqual(schema["schema_version"], "soak-harness/3" if target else "soak-harness/1")
                for key in ("metric_fields", "sample_keys"):
                    self.assertEqual(schema[key].count(_FOOTPRINT), int(target))

    def test_legacy_self_and_synthetic_reports_never_include_target_footprint(self):
        # Inject the observer's readings: a harness or listener is not the external target.
        observer = dict.fromkeys(soak.METRIC_FIELDS, 1234)
        for args in [[], ["--live"]]:
            with self.subTest(args=args), mock.patch.object(soak, "_live_metrics", return_value=observer), \
                 mock.patch.object(soak.time, "monotonic_ns", return_value=0), \
                 mock.patch.object(soak, "_result_environment", return_value={}):
                result = soak.produce(_config([*args, "--duration", "2", "--warmup", "0", "--cadence", "0"]))
                self.assertEqual(result["status"], "ok", result["error"])
                self.assertEqual(result["schema_version"], "soak-harness/1")
                self.assertNotIn(_FOOTPRINT, result["capabilities"])
                self.assertNotIn(_FOOTPRINT, result["analysis"]["fields"])
                for sample in result["samples"]:
                    self.assertNotIn(_FOOTPRINT, sample)
        self.assertNotIn(_FOOTPRINT, soak.METRIC_FIELDS)


class TargetCaptureTests(unittest.TestCase):
    def test_live_capture_never_substitutes_the_harness_for_a_dead_target(self):
        # Reap our own child before collection. The harness is still alive, but the
        # requested process cannot supply even the first interval.
        child = subprocess.Popen([sys.executable, "-I", "-S", "-c", "pass"])
        try:
            self.assertEqual(child.wait(timeout=10), 0)
        finally:
            if child.poll() is None:
                child.kill()
                child.wait(timeout=5)
        config = _config(["--live", "--duration", "2", "--warmup", "0",
                          "--target-pid", str(child.pid), "--target-start", "100"])
        result = soak.produce(config)
        self.assertEqual((result["status"], result["sample_count"]), ("error", 0))
        self.assertFalse(result["capabilities"]["rss_bytes"])

    def test_target_setup_precedes_the_first_scheduled_interval(self):
        # Charge a cold binding import more than one tick without relying on host speed.
        import builtins
        import perf_processes
        from types import SimpleNamespace

        config = _config(["--live", "--duration", "2", "--warmup", "0",
                          "--target-pid", "42", "--target-start", "123"])
        now = 0
        loaded = False
        original = builtins.__import__

        def delayed_import(name, *args, **kwargs):
            nonlocal loaded, now
            if name == "perf_processes" and not loaded:
                loaded = True
                now += 100_000_000
            return original(name, *args, **kwargs)

        def wait(seconds):
            nonlocal now
            now += round(seconds * 1_000_000_000)

        with mock.patch.object(soak.sys, "platform", "linux"), \
             mock.patch.object(perf_processes, "LinuxProcessTable") as table, \
             mock.patch("builtins.open", mock.mock_open(read_data="VmRSS: 321 kB\nThreads: 4\n")), \
             mock.patch.object(soak.time, "monotonic_ns", lambda: now), \
             mock.patch.object(soak.time, "time_ns", lambda: now), \
             mock.patch.object(soak.time, "sleep", wait), \
             mock.patch.object(builtins, "__import__", delayed_import):
            table.return_value.read.return_value = SimpleNamespace(pid=42, start="123")
            result = soak.produce(config)
        self.assertEqual(result["status"], "ok", result["error"])
        self.assertEqual([sample["elapsed_ms"] for sample in result["samples"]], [0, 10])

    def test_short_collection_cannot_return_ok_even_if_the_sampler_returns_normally(self):
        config = _config(["--live", "--duration", "3", "--warmup", "0",
                          "--target-pid", "42", "--target-start", "123"])
        with mock.patch.object(soak, "_collect_target", return_value=None):
            result = soak.produce(config)
        self.assertEqual(result["status"], "error")
        self.assertFalse(any(result["capabilities"].values()))

    def test_only_explicit_live_external_targets_are_admitted(self):
        base = ["--live", "--target-pid", "42", "--target-start", "123"]
        for args in (base[1:], base[:3], ["--live", *base[3:]],
                     *([*base[:2], pid, *base[3:]] for pid in
                       ("-1", "0", "1", str(os.getpid()), str(2**32 + 42))),
                     *([*base[:-1], token] for token in ("", "0", "-1", "secret text", "1e6")),
                     *([*base, "--max-seconds", limit] for limit in ("0", "-1", "nan", "inf")),
                     [*base, "--cadence", "0"], [*base, "--canonical"], [*base, "--warmup", "64"]):
            with self.subTest(args=args):
                self.assertTrue(soak._validate(_config(args)))
        self.assertFalse(soak._validate(_config(base)))

    @unittest.skipUnless(sys.platform in ("linux", "darwin", "win32"), "native sampler")
    def test_cli_measures_only_our_child_and_rejects_wrong_creation_token(self):
        # A child blocked on our pipe is quiescent and exits at EOF. Never enumerate other PIDs.
        import perf_processes

        child = subprocess.Popen([sys.executable, "-I", "-S", "-c", "import sys; sys.stdin.read()"],
                                 stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            if sys.platform == "win32":
                kernel = perf_processes.Kernel32()
                handle = kernel.open_process(perf_processes.PROCESS_QUERY_LIMITED_INFORMATION, child.pid)
                try:
                    token = str(kernel.creation_time(handle))
                finally:
                    kernel.close(handle)
            else:
                token = perf_processes.make_process_table().read(child.pid).start
            for supplied in (token, "123"):
                command = [sys.executable, "-B", _HARNESS_PATH, "--live", "--duration", "2",
                           "--warmup", "0", "--cadence", "250", "--max-seconds", "5",
                           "--target-pid", str(child.pid), "--target-start", supplied]
                run = subprocess.run(command, capture_output=True, timeout=10)
                self.assertEqual(run.returncode, 0 if supplied == token else 1, run.stderr)
                result = json.loads(run.stdout)
                self.assertEqual(result["schema_version"], "soak-harness/3")
                self.assertEqual(result["data_source"], "target")
                self.assertEqual(result["params"]["target_pid"], child.pid)
                self.assertEqual(result["params"]["target_start"], supplied)
                if supplied != token:
                    self.assertEqual(result["status"], "error")
                    self.assertEqual(result["samples"], [])
                    self.assertFalse(result["capabilities"][_FOOTPRINT])
                    self.assertFalse(result["analysis"]["fields"][_FOOTPRINT]["available"])
                    continue
                self.assertEqual(result["status"], "ok")
                self.assertEqual(result["sample_count"], 2)
                self.assertTrue(result["capabilities"]["rss_bytes"])
                # Only Darwin can supply the child's current physical footprint. RSS and
                # Windows private usage are independent metrics, never fallback values.
                darwin = sys.platform == "darwin"
                self.assertEqual(result["capabilities"][_FOOTPRINT], darwin)
                field = result["analysis"]["fields"][_FOOTPRINT]
                self.assertEqual((field["available"], field["count"]), (darwin, 2 if darwin else 0))
                for sample in result["samples"]:
                    self.assertEqual((sample["pid"], sample["start"]), (child.pid, token))
                    self.assertGreater(sample["rss_bytes"], 0)
                    self.assertIsNone(sample["ledger_value"])
                    if darwin:
                        self.assertIs(type(sample[_FOOTPRINT]), int)
                        self.assertGreater(sample[_FOOTPRINT], 0)
                        self.assertIsNone(sample["private_bytes"])
                    else:
                        self.assertIsNone(sample[_FOOTPRINT])
                    if sys.platform == "win32":
                        self.assertGreater(sample["private_bytes"], 0)
                self.assertNotIn("sys.stdin", run.stdout.decode())
                self.assertIsNone(child.poll())
        finally:
            child.stdin.close()
            try:
                child.wait(timeout=5)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait(timeout=5)

    def test_clock_identity_and_metric_gaps_never_become_complete(self):
        # Inject observations, not host identities. The first good sample must survive every failure.
        for problem in ("gone", "replaced", "rss", "threads", "late", "slow", "limit", "signal", "none"):
            with self.subTest(problem=problem):
                config = _config(["--live", "--target-pid", "42", "--target-start", "123",
                                  "--duration", "3", "--warmup", "0", "--cadence", "100",
                                  "--max-seconds", "0.05" if problem == "limit" else "1"])
                now = 0
                calls = []

                def wait(seconds):
                    nonlocal now
                    now += round(seconds * 1_000_000_000)
                    if problem == "late":
                        now += 100_000_000
                    if problem == "signal":
                        soak._request_stop(2, None)

                def capture(_table, pid, start):
                    nonlocal now
                    calls.append((pid, start))
                    metrics = {"rss_bytes": 1024, "thread_count": 4}
                    if len(calls) == 2:
                        if problem == "gone":
                            raise ProcessLookupError("gone")
                        if problem == "replaced":
                            start = "124"
                        if problem == "rss":
                            metrics["rss_bytes"] = None
                        if problem == "threads":
                            metrics["thread_count"] = None
                        if problem == "slow":
                            now += 100_000_000
                    return dict(metrics, pid=pid, start=start)

                with mock.patch.dict(soak._STOP, requested=False, reason=""), \
                     mock.patch.object(soak.time, "monotonic_ns", lambda: now), \
                     mock.patch.object(soak.time, "time_ns", lambda: now), \
                     mock.patch.object(soak.time, "sleep", wait), \
                     mock.patch.object(soak, "_target_metrics", capture), \
                     mock.patch.object(soak, "_live_metrics", side_effect=AssertionError("self probe")):
                    result = soak.produce(config)
                if problem == "none":
                    self.assertEqual(result["status"], "ok", result["error"])
                    self.assertEqual([row["elapsed_ms"] for row in result["samples"]], [0, 100, 200])
                    self.assertFalse(result["capabilities"]["private_bytes"])
                    self.assertEqual(calls, [(42, "123")] * 3)
                else:
                    self.assertNotEqual(result["status"], "ok")
                    self.assertEqual(result["sample_count"], 1, result["error"])
                if problem in ("signal", "limit", "late"):
                    self.assertEqual(len(calls), 1)
                if problem == "limit":
                    self.assertEqual(now, 50_000_000)
                    self.assertEqual(result["stop_reason"], "max_seconds")

    def test_unsupported_target_never_probes_self(self):
        config = _config(["--live", "--target-pid", "42", "--target-start", "123"])
        with mock.patch.object(soak.sys, "platform", "unsupported"), \
             mock.patch.object(soak, "_live_metrics", side_effect=AssertionError("self probe")):
            result = soak.produce(config)
        self.assertEqual(result["status"], "error")
        self.assertIn("unsupported", result["error"])
        self.assertFalse(any(result["capabilities"].values()))
        self.assertFalse(result["analysis"]["fields"]["rss_bytes"]["available"])

    def test_windows_uses_a_single_live_handle_and_always_closes_it(self):
        import perf_processes

        for failure in ("start", "exit", "rss", "none"):
            with self.subTest(failure=failure):
                kernel = _FakeKernel32(memory_ok=failure != "rss")
                bindings = mock.create_autospec(perf_processes.Kernel32, instance=True)
                bindings.open_process.return_value = 456
                bindings.creation_time.return_value = 13 if failure == "start" else 12
                bindings.is_alive.side_effect = [True, failure != "exit"]
                table = perf_processes.WindowsProcessTable(bindings)
                with mock.patch.object(soak.sys, "platform", "win32"), \
                     mock.patch.object(ctypes, "WinDLL", return_value=kernel, create=True):
                    if failure == "none":
                        metrics = soak._target_metrics(table, 123, "12")
                        self.assertEqual(metrics["rss_bytes"], 123_456)
                        self.assertEqual(metrics["private_bytes"], 98_765)
                        self.assertIsNone(metrics.get(_FOOTPRINT))
                        self.assertEqual(metrics["handle_or_fd_count"], 42)
                        self.assertEqual((kernel.seen_memory_handle, kernel.seen_handle_handle), (456, 456))
                    else:
                        with self.assertRaises(OSError):
                            soak._target_metrics(table, 123, "12")
                bindings.close.assert_called_once_with(456)
                if failure == "start":
                    self.assertIsNone(kernel.seen_memory_handle)

    def test_linux_reads_current_rss_and_rechecks_identity(self):
        import perf_processes

        for last in ("123", "456", None):
            with self.subTest(last=last):
                table = mock.create_autospec(perf_processes.LinuxProcessTable, instance=True)
                table.read.side_effect = [mock.Mock(pid=42, start="123"),
                                          None if last is None else mock.Mock(pid=42, start=last)]
                with mock.patch.object(soak.sys, "platform", "linux"), \
                     mock.patch("builtins.open", mock.mock_open(read_data="VmRSS: 321 kB\nThreads: 4\n")) as opened:
                    if last == "123":
                        metrics = soak._target_metrics(table, 42, "123")
                        self.assertEqual((metrics["rss_bytes"], metrics["thread_count"]), (321 * 1024, 4))
                        self.assertIsNone(metrics.get(_FOOTPRINT))
                    else:
                        with self.assertRaises(OSError):
                            soak._target_metrics(table, 42, "123")
                    self.assertEqual(opened.call_args.args[0], "/proc/42/status")
                    self.assertEqual(table.read.call_args_list, [mock.call(42), mock.call(42)])

    def test_partial_target_exit_and_schema_cannot_be_confused_with_self(self):
        argv = ["--live", "--target-pid", "42", "--target-start", "123", "--max-samples", "1"]
        with tempfile.TemporaryDirectory() as directory:
            output = os.path.join(directory, "partial.json")
            with mock.patch.object(soak, "_target_metrics", return_value=dict(pid=42, start="123", rss_bytes=1)), \
                 mock.patch.object(soak, "_install_signal_handlers"):
                self.assertEqual(soak.main([*argv, "--out", output]), 3)
            with open(output, encoding="utf-8") as stream:
                result = json.load(stream)
            self.assertEqual(result["status"], "hard_stop")
            self.assertEqual(result["stop_reason"], "max_samples")
            self.assertEqual(len(result["samples"]), 1)
            self.assertEqual(soak.main([*argv, "--print-schema", "--out", output]), 0)
            with open(output, encoding="utf-8") as stream:
                schema = json.load(stream)
            self.assertEqual(schema["schema_version"], result["schema_version"])
            self.assertEqual(result["schema_version"], "soak-harness/3")
            self.assertEqual(set(schema["sample_keys"]), set(result["samples"][0]))
        self.assertEqual(_config(["--live"]).data_source, "live")


class ValidationAndCliTests(unittest.TestCase):
    def test_output_path_error_falls_back_to_stdout_artifact(self):
        import json as _json

        class _FakeStdout:
            def __init__(self):
                self.buffer = io.BytesIO()

        fake = _FakeStdout()
        original = soak.sys.stdout
        try:
            soak.sys.stdout = fake
            with tempfile.TemporaryDirectory() as directory:
                code = soak.main([
                    "--scenario", "noop", "--duration", "2", "--warmup", "0",
                    "--out", directory,
                ])
        finally:
            soak.sys.stdout = original
        result = _json.loads(fake.buffer.getvalue().decode("utf-8"))
        self.assertEqual(code, 1)
        self.assertEqual(result["schema_version"], soak.SCHEMA_VERSION)
        self.assertEqual(result["status"], "error")
        self.assertTrue(result["error"].startswith("emit: "), result["error"])
        self.assertIn("Error:", result["error"])
        self.assertEqual(result["sample_count"], 2)

    def test_zero_duration_is_usage_error(self):
        self.assertEqual(soak.main(["--duration", "0", "--out", "-"]), 2)

    def test_negative_warmup_is_usage_error(self):
        self.assertEqual(soak.main(["--warmup", "-1", "--out", "-"]), 2)

    def test_fail_on_hard_stop_exit_code(self):
        code = soak.main([
            "--scenario", "control", "--max-samples", "2",
            "--fail-on-hard-stop", "--out", os.devnull,
        ])
        self.assertEqual(code, 3)

    def test_main_writes_canonical_golden_to_file(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = os.path.join(tmp, "result.json")
            code = soak.main(["--scenario", "control", "--canonical", "--out", out])
            self.assertEqual(code, 0)
            with open(out, "rb") as handle:
                data = handle.read()
            self.assertNotIn(b"\r", data)
            self.assertEqual(hashlib.sha256(data).hexdigest(),
                             soak.GOLDEN_CONTROL_SHA256)

    def test_print_schema_is_valid_and_deterministic(self):
        import json as _json

        class _FakeStdout:
            def __init__(self):
                self.buffer = io.BytesIO()

        fake = _FakeStdout()
        original = soak.sys.stdout
        try:
            soak.sys.stdout = fake
            self.assertEqual(soak.main(["--print-schema"]), 0)
        finally:
            soak.sys.stdout = original
        payload = _json.loads(fake.buffer.getvalue().decode("utf-8"))
        self.assertEqual(payload["schema_version"], soak.SCHEMA_VERSION)


if __name__ == "__main__":
    unittest.main(verbosity=2)
