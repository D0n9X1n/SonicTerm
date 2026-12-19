#!/usr/bin/env python3
"""Deterministic cross-platform resource soak/stress harness (skeleton).

This harness drives a resource scenario for a fixed number of logical ticks,
records a per-tick resource sample, and computes plateau/slope analysis from the
fixed sample series. It always emits a schema-versioned JSON result -- including
on hard-stop (signal or ceiling) or internal error -- so an outer gate can make
a decision from the artifact regardless of how the run terminated.

Design constraints:

* Standard library and repository helpers only; runs on macOS, Windows and Linux.
* Control/no-op scenarios are fully deterministic: a virtual clock and a
  seed-derived synthetic series with no sleeps and no real time or memory in any
  asserted field. All synthetic math uses integers and exact rationals
  (fractions.Fraction) and avoids transcendental functions, so the samples and
  analysis are byte-identical across platforms and Python builds for the same
  seed and parameters.
* Plain --live observes the harness. Only --live with both target arguments
  observes an external process; unsupported metrics are null. Target success
  means every requested interval was sampled, not a soak-duration verdict.
  Tick zero is the first observation, not an elapsed interval.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import platform
import re
import signal
import sys
import time
from fractions import Fraction

# Bumping any observable JSON contract (fields, semantics) requires a new
# schema_version so downstream consumers can gate on it.
SCHEMA_VERSION = "soak-harness/1"
TARGET_SCHEMA = "soak-harness/3"

# SHA-256 of the canonical (deterministic-subset) bytes of the default control
# run: `--scenario control --seed 0 --duration 64 --warmup 8 --cadence 10`.
# This is the shared cross-platform reference: every OS must reproduce these
# exact bytes, so a local gate on each OS compares against the same constant
# rather than only re-running itself. If the synthetic model or JSON contract
# changes intentionally, regenerate both this constant and the golden file with:
#   python3 scripts/soak-harness.py --scenario control --canonical \
#     --out scripts/soak-harness.golden.json
#   python3 -c "import hashlib;print(hashlib.sha256(open(
#     'scripts/soak-harness.golden.json','rb').read()).hexdigest())"
GOLDEN_CONTROL_SHA256 = (
    "725085eab7042fed6d8647a3c01d32b86d7084b897fe294c94b8145d5801fedc"
)

# Keys of the deterministic subset: everything whose value is a pure function of
# seed + params. Excludes environment (platform/machine/python/timestamp) and
# capabilities (OS-dependent), which vary legitimately across hosts.
CANONICAL_KEYS = (
    "schema_version",
    "status",
    "stop_reason",
    "error",
    "scenario",
    "data_source",
    "params",
    "sample_count",
    "samples",
    "analysis",
)

# Metric fields captured per sample and analyzed. Order is fixed and used for
# deterministic JSON emission and analysis iteration.
METRIC_FIELDS = (
    "rss_bytes",
    "private_bytes",
    "gpu_estimate_bytes",
    "thread_count",
    "handle_or_fd_count",
    "process_count",
    "ledger_value",
)
TARGET_METRIC_FIELDS = METRIC_FIELDS + ("physical_footprint_bytes",)

SCENARIOS = ("control", "noop")

# Fixed synthetic baseline for control/no-op scenarios (bytes / counts). These
# are arbitrary but stable; determinism depends only on them being constant.
_BASE_RSS = 100_000_000
_BASE_PRIVATE = 80_000_000
_BASE_GPU = 16_000_000
_BASE_THREADS = 8
_BASE_FDS = 24
_BASE_PROCS = 1
_BASE_LEDGER = 100_000_000

# Control-scenario growth shape: a saturating curve baseline + amp*t/(t+tau)
# with a decaying seed-derived jitter. Only +, -, *, / on integers/Fractions.
_CTRL_AMPLITUDE = 40_000_000
_CTRL_TAU = 12
_CTRL_JITTER = 500_000

# Fixed analysis constants.
_PLATEAU_EPSILON = Fraction(1, 100)  # 1% relative band around the final value.
_FIXED_PLACES = 6  # Decimal places for fixed-point rational serialization.


class HardStop(Exception):
    """Raised to stop collection at a safety ceiling or on a stop signal."""

    def __init__(self, reason: str) -> None:
        super().__init__(reason)
        self.reason = reason


# Set by signal handlers; polled by the collection loop so a stop is handled at
# a deterministic point (tick boundary) rather than mid-sample.
_STOP = {"requested": False, "reason": ""}


def _request_stop(signum, _frame) -> None:
    _STOP["requested"] = True
    _STOP["reason"] = "signal:{}".format(signum)


# ---------------------------------------------------------------------------
# Deterministic synthetic series (control / no-op)
# ---------------------------------------------------------------------------


def _unit_jitter(seed: int, tick: int, salt: str) -> Fraction:
    """Return a deterministic rational in [0, 1) derived from seed/tick/salt.

    Uses SHA-256 so the value is identical across platforms and Python builds,
    unlike the ``random`` module's internal state which is only stable per
    implementation. The result is an exact Fraction, never a float.
    """
    payload = "{}:{}:{}".format(seed, tick, salt).encode("utf-8")
    digest = hashlib.sha256(payload).digest()
    numerator = int.from_bytes(digest[:8], "big")
    return Fraction(numerator, 1 << 64)


def _synthetic_metrics(scenario: str, seed: int, tick: int) -> dict:
    """Compute the deterministic metric values for one synthetic tick."""
    if scenario == "noop":
        # Flat baseline: zero growth, zero jitter -> zero slope, immediate
        # plateau. Exercises the "no leak" reference path.
        return {
            "rss_bytes": _BASE_RSS,
            "private_bytes": _BASE_PRIVATE,
            "gpu_estimate_bytes": _BASE_GPU,
            "thread_count": _BASE_THREADS,
            "handle_or_fd_count": _BASE_FDS,
            "process_count": _BASE_PROCS,
            "ledger_value": _BASE_LEDGER,
        }

    # control: saturating growth with decaying jitter.
    growth = Fraction(_CTRL_AMPLITUDE * tick, tick + _CTRL_TAU)
    jitter_amp = Fraction(_CTRL_JITTER * _CTRL_TAU, tick + _CTRL_TAU)
    centered = (_unit_jitter(seed, tick, "rss") - Fraction(1, 2)) * 2
    rss = int(_BASE_RSS + growth + centered * jitter_amp)

    # Derive the remaining metrics deterministically from rss/tick so the
    # series has cross-metric variety without extra entropy sources.
    private = int(Fraction(rss * 4, 5))
    gpu = int(Fraction(rss, 8))
    threads = _BASE_THREADS + (tick // 16)
    fds = _BASE_FDS + (tick // 8)
    procs = _BASE_PROCS
    ledger = rss
    return {
        "rss_bytes": rss,
        "private_bytes": private,
        "gpu_estimate_bytes": gpu,
        "thread_count": threads,
        "handle_or_fd_count": fds,
        "process_count": procs,
        "ledger_value": ledger,
    }


# ---------------------------------------------------------------------------
# Best-effort live capture (never used by asserted control/no-op fields)
# ---------------------------------------------------------------------------


def _live_rss_bytes():
    try:
        import resource
    except ImportError:
        return _windows_working_set()
    try:
        usage = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
    except (AttributeError, OSError, ValueError):
        return None
    # macOS reports ru_maxrss in bytes; Linux reports kibibytes.
    if sys.platform == "darwin":
        return int(usage)
    return int(usage) * 1024


def _windows_process_memory(handle=None):
    try:
        import ctypes
        from ctypes import wintypes
    except (ImportError, ValueError):
        return None

    class _CountersEx(ctypes.Structure):
        _fields_ = [
            ("cb", wintypes.DWORD),
            ("PageFaultCount", wintypes.DWORD),
            ("PeakWorkingSetSize", ctypes.c_size_t),
            ("WorkingSetSize", ctypes.c_size_t),
            ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
            ("QuotaPagedPoolUsage", ctypes.c_size_t),
            ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
            ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
            ("PagefileUsage", ctypes.c_size_t),
            ("PeakPagefileUsage", ctypes.c_size_t),
            ("PrivateUsage", ctypes.c_size_t),
        ]

    try:
        kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
        if handle is None:
            kernel32.GetCurrentProcess.argtypes = []
            kernel32.GetCurrentProcess.restype = wintypes.HANDLE
            handle = kernel32.GetCurrentProcess()

        query = getattr(kernel32, "K32GetProcessMemoryInfo", None)
        if query is None:
            psapi = ctypes.WinDLL("psapi", use_last_error=True)
            query = psapi.GetProcessMemoryInfo
        query.argtypes = [
            wintypes.HANDLE,
            ctypes.POINTER(_CountersEx),
            wintypes.DWORD,
        ]
        query.restype = wintypes.BOOL

        counters = _CountersEx()
        counters.cb = ctypes.sizeof(_CountersEx)
        if not query(handle, ctypes.byref(counters), counters.cb):
            return None
        return {
            "rss_bytes": int(counters.WorkingSetSize),
            "private_bytes": int(counters.PrivateUsage),
        }
    except (OSError, AttributeError, TypeError, ctypes.ArgumentError):
        return None


def _windows_working_set():
    memory = _windows_process_memory()
    return memory["rss_bytes"] if memory is not None else None


def _live_private_bytes():
    # Private bytes have a cheap cross-API source only on Windows in this
    # skeleton; POSIX private/anonymous accounting is deferred.
    if sys.platform.startswith("win"):
        return _windows_private_usage()
    return None


def _windows_private_usage():
    memory = _windows_process_memory()
    return memory["private_bytes"] if memory is not None else None


def _live_handle_or_fd_count():
    # POSIX: count open file descriptors. Windows: kernel handle count.
    for fd_dir in ("/proc/self/fd", "/dev/fd"):
        if os.path.isdir(fd_dir):
            try:
                return len(os.listdir(fd_dir))
            except OSError:
                return None
    if sys.platform.startswith("win"):
        return _windows_handle_count()
    return None


def _windows_handle_count(handle=None):
    try:
        import ctypes
        from ctypes import wintypes
    except (ImportError, ValueError):
        return None
    try:
        kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
        if handle is None:
            kernel32.GetCurrentProcess.argtypes = []
            kernel32.GetCurrentProcess.restype = wintypes.HANDLE
            handle = kernel32.GetCurrentProcess()
        query = kernel32.GetProcessHandleCount
        query.argtypes = [wintypes.HANDLE, ctypes.POINTER(wintypes.DWORD)]
        query.restype = wintypes.BOOL

        count = wintypes.DWORD(0)
        if not query(handle, ctypes.byref(count)):
            return None
        return int(count.value)
    except (OSError, AttributeError, TypeError, ctypes.ArgumentError):
        return None


def _live_thread_count():
    # threading.active_count reflects interpreter-managed threads only, which is
    # a lower bound but a stable, dependency-free signal for the skeleton.
    import threading

    return int(threading.active_count())


def _live_metrics():
    if sys.platform.startswith("win"):
        memory = _windows_process_memory()
        rss_bytes = memory["rss_bytes"] if memory is not None else None
        private_bytes = memory["private_bytes"] if memory is not None else None
    else:
        rss_bytes = _live_rss_bytes()
        private_bytes = _live_private_bytes()
    return {
        "rss_bytes": rss_bytes,
        "private_bytes": private_bytes,
        "gpu_estimate_bytes": None,  # Deferred to a later work package.
        "thread_count": _live_thread_count(),
        "handle_or_fd_count": _live_handle_or_fd_count(),
        "process_count": None,  # Child-process accounting deferred.
        "ledger_value": None,  # Governor ledger not wired in the skeleton.
    }


def _target_metrics(table, pid, start):
    """Read a single process, never its command line, descendants or the observer's metrics."""
    import perf_processes

    if sys.platform == "win32":
        # One read-only handle pins the kernel object through both queries, even on PID reuse.
        kernel = table.api
        query_and_read = 0x0400 | 0x0010  # PROCESS_QUERY_INFORMATION | PROCESS_VM_READ
        handle = kernel.open_process(query_and_read | perf_processes.SYNCHRONIZE, pid)
        if not handle:
            raise ProcessLookupError("target exited")
        try:
            observed = str(kernel.creation_time(handle))
            if observed != start or not kernel.is_alive(handle):
                raise ProcessLookupError("target exited or replaced")
            memory = _windows_process_memory(handle)
            handles = _windows_handle_count(handle)
            if not kernel.is_alive(handle):
                raise ProcessLookupError("target exited during sample")
            if memory is None or handles is None:
                raise OSError("target memory or handle count unavailable")
            return dict(memory, pid=pid, start=observed, handle_or_fd_count=handles)
        finally:
            kernel.close(handle)

    if sys.platform == "darwin":
        import ctypes
        import struct

        # PROC_PIDTASKALLINFO returns proc_bsdinfo and proc_taskinfo in one kernel read.
        # The latter contains six uint64s followed by twelve int32s (sys/proc_info.h).
        offset = perf_processes.BSDINFO_SIZE
        buffer = ctypes.create_string_buffer(offset + struct.calcsize("=6Q12i"))
        if table._libproc.proc_pidinfo(pid, 2, 0, buffer, len(buffer)) != len(buffer):
            raise OSError("target task information unavailable")
        info = perf_processes.decode_bsdinfo(buffer.raw, 0)
        if info is None or info.pid != pid or info.start != start:
            raise ProcessLookupError("target exited or replaced")
        task = struct.unpack_from("=6Q12i", buffer.raw, offset)
        # sys/resource.h rusage_info_v0: 16-byte UUID, then ten uint64s. Use aligned
        # storage; ri_phys_footprint is the eighth counter, not the preceding resident size.
        footprint = None
        try:
            query = table._libproc.proc_pid_rusage
            query.argtypes = (ctypes.c_int, ctypes.c_int, ctypes.POINTER(ctypes.c_uint64))
            query.restype = ctypes.c_int
            usage = (ctypes.c_uint64 * 12)()
            if query(pid, 0, usage) == 0:  # RUSAGE_INFO_V0
                footprint = usage[9] or None
        except (AttributeError, OSError):
            pass  # The optional probe may be unavailable; target identity is still mandatory.
        after = table.read(pid)
        if after is None or after.pid != pid or after.start != start:
            raise ProcessLookupError("target exited or replaced during sample")
        return dict(pid=info.pid, start=info.start, rss_bytes=task[1], thread_count=task[15],
                    physical_footprint_bytes=footprint)

    if sys.platform.startswith("linux"):
        before = table.read(pid)
        if before is None or before.pid != pid or before.start != start:
            raise ProcessLookupError("target exited or replaced")
        # Read only the numeric counters. A second identity read brackets the procfs lookup.
        with open(f"/proc/{pid}/status", encoding="ascii", errors="replace") as stream:
            status = stream.read(65536)
        after = table.read(pid)
        if after is None or after.pid != pid or after.start != start:
            raise ProcessLookupError("target exited or replaced during sample")
        rss = re.search(r"^VmRSS:[ \t]+([0-9]+) kB$", status, re.MULTILINE)
        threads = re.search(r"^Threads:[ \t]+([0-9]+)$", status, re.MULTILINE)
        if not rss or not threads:
            raise OSError("target RSS or thread count unavailable")
        return dict(pid=after.pid, start=after.start, rss_bytes=int(rss[1]) * 1024,
                    thread_count=int(threads[1]))
    raise OSError("unsupported target sampler")


def _capabilities() -> dict:
    """Report which metrics this OS can capture live, by probing once."""
    live = _live_metrics()
    return {field: live[field] is not None for field in METRIC_FIELDS}


# ---------------------------------------------------------------------------
# Sampling
# ---------------------------------------------------------------------------


def _build_sample(config, tick: int, start_ns: int) -> dict:
    if config.data_source == "synthetic":
        metrics = _synthetic_metrics(config.scenario, config.seed, tick)
        # Virtual clock: purely a function of tick and cadence, no real time.
        elapsed_ms = tick * config.cadence
    else:
        metrics = _live_metrics()
        elapsed_ms = (time.monotonic_ns() - start_ns) // 1_000_000
    sample = {"tick": tick, "elapsed_ms": elapsed_ms}
    for field in METRIC_FIELDS:
        sample[field] = metrics[field]
    return sample


def _collect_target(config, samples):
    """One verified reading per scheduled interval; never catch up by inventing samples."""
    import perf_processes

    # Load native bindings once, before starting the interval clock. Never walk the process list.
    table = perf_processes.make_process_table()
    interval = config.cadence * 1_000_000
    limit = None if config.max_seconds is None else int(config.max_seconds * 1_000_000_000)
    origin = time.monotonic_ns()
    wall = time.time_ns()

    def elapsed():
        if _STOP["requested"]:
            raise HardStop(_STOP["reason"] or "signal")
        duration = time.monotonic_ns() - origin
        if limit is not None and duration >= limit:
            raise HardStop("max_seconds")
        # Suspend can pause the monotonic clock. Wall-clock jumps cannot certify coverage.
        if duration < 0 or abs(time.time_ns() - wall - duration) >= interval:
            raise OSError("target interval missing: clock discontinuity")
        return duration

    for tick in range(config.duration):
        if tick >= config.max_samples:
            raise HardStop("max_samples")
        due = tick * interval
        now = elapsed()
        while now < due:
            # Bound signal latency even when the requested cadence is long.
            until = min(due, limit) if limit is not None else due
            time.sleep(min(until - now, 1_000_000_000) / 1_000_000_000)
            now = elapsed()
        if now >= due + interval:
            raise OSError("target interval missing before sample")
        metrics = _target_metrics(table, config.target_pid, config.target_start)
        finished = elapsed()
        if not now <= finished < due + interval:
            raise OSError("target interval missing during sample")
        if metrics["pid"] != config.target_pid or metrics["start"] != config.target_start:
            raise ProcessLookupError("target identity changed")
        sample = {field: metrics.get(field) for field in TARGET_METRIC_FIELDS}
        for field, value in sample.items():
            if value is None and field != "rss_bytes" and (not samples or samples[0][field] is None):
                continue
            if type(value) is not int or value <= 0 or (samples and samples[0][field] is None):
                raise OSError(f"target {field} unavailable or inconsistent")
        samples.append(dict(sample, tick=tick, elapsed_ms=finished // 1_000_000,
                            pid=metrics["pid"], start=metrics["start"]))
        if config.max_rss_bytes is not None and sample["rss_bytes"] > config.max_rss_bytes:
            raise HardStop("max_rss_bytes")


def _collect(config, samples) -> None:
    """Append per-tick samples to ``samples`` until done or a hard stop.

    Samples are appended in place (not returned) so a caller catching HardStop
    still sees every sample collected before the stop -- the always-emit
    guarantee depends on partial progress surviving the exception.
    """
    start_ns = time.monotonic_ns()
    for tick in range(config.duration):
        if _STOP["requested"]:
            raise HardStop(_STOP["reason"] or "signal")
        if len(samples) >= config.max_samples:
            raise HardStop("max_samples")

        sample = _build_sample(config, tick, start_ns)
        samples.append(sample)

        rss = sample["rss_bytes"]
        if config.max_rss_bytes is not None and rss is not None:
            if rss > config.max_rss_bytes:
                raise HardStop("max_rss_bytes")

        if config.data_source == "live":
            if config.max_seconds is not None:
                elapsed_s = (time.monotonic_ns() - start_ns) / 1e9
                if elapsed_s >= config.max_seconds:
                    raise HardStop("max_seconds")
            if config.cadence > 0 and tick + 1 < config.duration:
                time.sleep(config.cadence / 1000.0)


# ---------------------------------------------------------------------------
# Analysis (deterministic, exact rational arithmetic)
# ---------------------------------------------------------------------------


def _fixed_point(value: Fraction, places: int = _FIXED_PLACES) -> str:
    """Serialize an exact Fraction as a fixed-point decimal string.

    Avoids float formatting so the textual result is identical across
    platforms. Uses round-half-to-even on the exact rational.
    """
    scale = 10 ** places
    scaled = round(value * scale)  # round(Fraction) -> int, banker's rounding.
    sign = "-" if scaled < 0 else ""
    scaled = abs(scaled)
    whole, frac = divmod(scaled, scale)
    return "{}{}.{:0{}d}".format(sign, whole, frac, places)


def _linreg_slope(points) -> Fraction:
    """Exact least-squares slope over integer (x, y) points."""
    count = len(points)
    if count < 2:
        return Fraction(0)
    sum_x = sum(tick for tick, _ in points)
    sum_y = sum(value for _, value in points)
    sum_xx = sum(tick * tick for tick, _ in points)
    sum_xy = sum(tick * value for tick, value in points)
    denominator = count * sum_xx - sum_x * sum_x
    if denominator == 0:
        return Fraction(0)
    return Fraction(count * sum_xy - sum_x * sum_y, denominator)


def _plateau(points):
    """Return (reached, start_tick) for the maximal in-band trailing run.

    Walks backward from the final value while each earlier value stays within a
    fixed relative epsilon band of it. The plateau is "reached" when that
    trailing run covers at least a quarter of the window (min two points).
    """
    count = len(points)
    if count < 2:
        return (False, None)
    last = points[-1][1]
    band = _PLATEAU_EPSILON * max(1, abs(last))
    index = count - 1
    while index - 1 >= 0 and abs(points[index - 1][1] - last) <= band:
        index -= 1
    trailing = count - index
    reached = trailing >= max(2, count // 4)
    start_tick = points[index][0] if reached else None
    return (reached, start_tick)


def _analyze_field(window, field: str) -> dict:
    points = [
        (sample["tick"], sample[field]) for sample in window if sample.get(field) is not None
    ]
    if len(points) < 2:
        return {
            "available": False,
            "count": len(points),
            "first": points[0][1] if points else None,
            "last": points[-1][1] if points else None,
            "min": None,
            "max": None,
            "delta": None,
            "mean_fixed6": None,
            "slope_per_tick_fixed6": None,
            "plateau_reached": False,
            "plateau_start_tick": None,
        }
    values = [value for _, value in points]
    first = points[0][1]
    last = points[-1][1]
    mean = Fraction(sum(values), len(values))
    slope = _linreg_slope(points)
    reached, start_tick = _plateau(points)
    return {
        "available": True,
        "count": len(points),
        "first": first,
        "last": last,
        "min": min(values),
        "max": max(values),
        "delta": last - first,
        "mean_fixed6": _fixed_point(mean),
        "slope_per_tick_fixed6": _fixed_point(slope),
        "plateau_reached": reached,
        "plateau_start_tick": start_tick,
    }


def _analyze(config, samples) -> dict:
    window = [sample for sample in samples if sample["tick"] >= config.warmup]
    metrics = TARGET_METRIC_FIELDS if config.data_source == "target" else METRIC_FIELDS
    fields = {field: _analyze_field(window, field) for field in metrics}
    return {
        "warmup_ticks": config.warmup,
        "analyzed_samples": len(window),
        "total_samples": len(samples),
        "fields": fields,
    }


# ---------------------------------------------------------------------------
# Result assembly and emission
# ---------------------------------------------------------------------------


def _result_params(config) -> dict:
    return {
        **({"target_pid": config.target_pid, "target_start": config.target_start}
           if config.data_source == "target" else {}),
        "seed": config.seed,
        "duration": config.duration,
        "warmup": config.warmup,
        "cadence": config.cadence,
        "max_samples": config.max_samples,
        "max_rss_bytes": config.max_rss_bytes,
        "max_seconds": config.max_seconds,
    }


def _result_environment() -> dict:
    return {
        "platform": sys.platform,
        "machine": platform.machine(),
        "python_version": platform.python_version(),
        "generated_at_unix": int(time.time()),
    }


def _minimal_result(config, samples, error) -> dict:
    """Build a schema-compatible artifact without fallible derived sections."""
    return {
        "schema_version": TARGET_SCHEMA if config.data_source == "target" else SCHEMA_VERSION,
        "status": "error",
        "stop_reason": None,
        "error": error,
        "scenario": config.scenario,
        "data_source": config.data_source,
        "params": _result_params(config),
        "environment": {
            "platform": sys.platform,
            "machine": None,
            "python_version": None,
            "generated_at_unix": None,
        },
        "capabilities": None,
        "sample_count": len(samples),
        "samples": samples,
        "analysis": None,
    }


def _build_result(config, samples, status, reason, error) -> dict:
    return {
        "schema_version": TARGET_SCHEMA if config.data_source == "target" else SCHEMA_VERSION,
        "status": status,
        "stop_reason": reason,
        "error": error,
        "scenario": config.scenario,
        "data_source": config.data_source,
        "params": _result_params(config),
        "environment": _result_environment(),
        "capabilities": ({field: bool(samples) and samples[0][field] is not None
                          for field in TARGET_METRIC_FIELDS} if config.data_source == "target" else _capabilities()),
        "sample_count": len(samples),
        "samples": samples,
        "analysis": _analyze(config, samples),
    }


def _canonical_subset(result) -> dict:
    """Project the deterministic subset of a result (seed/params only)."""
    return {key: result[key] for key in CANONICAL_KEYS}


def _render_bytes(payload) -> bytes:
    """Render a payload to platform-independent, byte-identical UTF-8.

    Fixed separators, sorted keys, ASCII escaping, and an explicit trailing
    ``\\n`` mean the bytes depend only on the payload, never on the OS text mode
    (Windows would otherwise translate ``\\n`` to ``\\r\\n``) or locale. All
    analysis numbers are ints or fixed-point strings -- never floats -- so there
    is no cross-platform float-formatting drift.
    """
    text = json.dumps(
        payload,
        indent=2,
        sort_keys=True,
        ensure_ascii=True,
        separators=(",", ": "),
    )
    return (text + "\n").encode("utf-8")


def _write_bytes(data: bytes, out_path) -> None:
    if out_path is None or out_path == "-":
        sys.stdout.buffer.write(data)
        sys.stdout.buffer.flush()
    else:
        with open(out_path, "wb") as handle:
            handle.write(data)


def _emit(result, out_path, canonical: bool) -> None:
    payload = _canonical_subset(result) if canonical else result
    _write_bytes(_render_bytes(payload), out_path)


def canonical_sha256(result) -> str:
    """Return the SHA-256 hex of a result's canonical bytes."""
    return hashlib.sha256(_render_bytes(_canonical_subset(result))).hexdigest()


def schema(target=False) -> dict:
    """Return a machine-readable description of the emitted result contract."""
    metrics = list(TARGET_METRIC_FIELDS if target else METRIC_FIELDS)
    return {
        "schema_version": TARGET_SCHEMA if target else SCHEMA_VERSION,
        "metric_fields": metrics,
        "scenarios": list(SCENARIOS),
        "statuses": ["ok", "hard_stop", "error"],
        "stop_reasons": [
            "max_samples",
            "max_rss_bytes",
            "max_seconds",
            "signal:<n>",
        ],
        "top_level_keys": [
            "schema_version",
            "status",
            "stop_reason",
            "error",
            "scenario",
            "data_source",
            "params",
            "environment",
            "capabilities",
            "sample_count",
            "samples",
            "analysis",
        ],
        "sample_keys": ["tick", "elapsed_ms"] + metrics + (["pid", "start"] if target else []),
        "field_analysis_keys": [
            "available",
            "count",
            "first",
            "last",
            "min",
            "max",
            "delta",
            "mean_fixed6",
            "slope_per_tick_fixed6",
            "plateau_reached",
            "plateau_start_tick",
        ],
    }


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="soak-harness",
        description="Deterministic cross-platform resource soak/stress harness.",
    )
    parser.add_argument(
        "--scenario", choices=SCENARIOS, default="control",
        help="Scenario to drive (default: control).",
    )
    parser.add_argument("--seed", type=int, default=0, help="Deterministic seed.")
    parser.add_argument(
        "--duration", type=int, default=64,
        help="Number of logical ticks to sample (default: 64).",
    )
    parser.add_argument(
        "--warmup", type=int, default=8,
        help="Leading ticks excluded from analysis (default: 8).",
    )
    parser.add_argument(
        "--cadence", type=int, default=10,
        help="Virtual ms per tick; real sleep only in live mode (default: 10).",
    )
    parser.add_argument("--out", default=None, help="Output path ('-' = stdout).")
    parser.add_argument(
        "--max-samples", type=int, default=100_000,
        help="Hard ceiling on collected samples (default: 100000).",
    )
    parser.add_argument(
        "--max-rss-bytes", type=int, default=None,
        help="Hard-stop when a sample's rss_bytes exceeds this.",
    )
    parser.add_argument(
        "--max-seconds", type=float, default=None,
        help="Wall-clock ceiling (live scenarios only).",
    )
    parser.add_argument(
        "--live", action="store_true",
        help="Sample the harness itself unless an explicit target identity is supplied.",
    )
    parser.add_argument("--target-pid", type=int, help="External process ID, requires --live and --target-start.")
    parser.add_argument("--target-start", help="Creation token: macOS seconds.microseconds, Linux start ticks, Windows FILETIME.")
    parser.add_argument(
        "--fail-on-hard-stop", action="store_true",
        help="Exit non-zero (3) when the run ends in a hard stop.",
    )
    parser.add_argument(
        "--canonical", action="store_true",
        help="Emit only the deterministic subset (for cross-platform gating).",
    )
    parser.add_argument(
        "--print-schema", action="store_true",
        help="Print the result schema as JSON and exit.",
    )
    parser.add_argument(
        "--list-scenarios", action="store_true",
        help="Print available scenarios and exit.",
    )
    return parser


class _Config:
    def __init__(self, args) -> None:
        self.scenario = args.scenario
        self.seed = args.seed
        self.duration = args.duration
        self.warmup = args.warmup
        self.cadence = args.cadence
        self.out = args.out
        self.max_samples = args.max_samples
        self.max_rss_bytes = args.max_rss_bytes
        self.max_seconds = args.max_seconds
        self.fail_on_hard_stop = args.fail_on_hard_stop
        # Control and no-op are deterministic synthetic scenarios unless the
        # operator explicitly opts into live capture.
        self.live = args.live
        self.canonical = args.canonical
        self.target_pid = args.target_pid
        self.target_start = args.target_start

    @property
    def data_source(self):
        if self.target_pid is not None or self.target_start is not None:
            return "target"
        return "live" if self.live else "synthetic"


def _validate(config) -> str:
    if config.duration < 1:
        return "--duration must be >= 1"
    if config.warmup < 0:
        return "--warmup must be >= 0"
    if config.cadence < 0:
        return "--cadence must be >= 0"
    if config.max_samples < 1:
        return "--max-samples must be >= 1"
    if config.max_rss_bytes is not None and config.max_rss_bytes < 1:
        return "--max-rss-bytes must be >= 1"
    if config.data_source == "target":
        pid = config.target_pid
        if not config.live or config.canonical or pid is None or config.target_start is None:
            return "target mode requires --live, --target-pid and --target-start without --canonical"
        if not 1 < pid < 2**31 or pid == os.getpid():
            return "--target-pid must identify an external process"
        if not re.fullmatch(r"[1-9][0-9]{0,19}(?:\.[0-9]{6})?", config.target_start):
            return "invalid --target-start creation token"
        if config.cadence < 1 or config.duration - config.warmup < 2:
            return "target mode requires positive cadence and two post-warmup samples"
        if config.max_seconds is not None and not (0 < config.max_seconds < math.inf):
            return "--max-seconds must be finite and positive"
    return ""


def _install_signal_handlers() -> None:
    for name in ("SIGINT", "SIGTERM"):
        signum = getattr(signal, name, None)
        if signum is None:
            continue  # SIGTERM is absent on some Windows Python builds.
        try:
            signal.signal(signum, _request_stop)
        except (ValueError, OSError):
            # Not on the main thread, or unsupported: best-effort only.
            pass


def produce(config) -> dict:
    """Run collection and assemble a result, always returning an artifact.

    Never raises for a scenario-level failure: a safety ceiling or stop signal
    yields ``status="hard_stop"`` and any other exception yields
    ``status="error"`` with a partial sample series, so callers always get a
    schema-versioned result to emit.
    """
    status = "ok"
    reason = None
    error = None
    samples = []
    try:
        if config.data_source == "target":
            message = _validate(config)
            if message:
                raise ValueError(message)
            _collect_target(config, samples)
            if len(samples) != config.duration:
                raise OSError("incomplete target sample series")
        else:
            _collect(config, samples)
    except HardStop as stop:
        status = "hard_stop"
        reason = stop.reason
    except Exception as exc:  # noqa: BLE001 - always emit an artifact.
        status = "error"
        error = "{}: {}".format(type(exc).__name__, exc)
    try:
        return _build_result(config, samples, status, reason, error)
    except Exception as exc:  # noqa: BLE001 - preserve the partial artifact.
        return _minimal_result(
            config,
            samples,
            "assembly: {}: {}".format(type(exc).__name__, exc),
        )


def main(argv=None) -> int:
    args = _parser().parse_args(argv)

    if args.print_schema:
        target = args.target_pid is not None or args.target_start is not None
        _write_bytes(_render_bytes(schema(target)), args.out if target else None)
        return 0
    if args.list_scenarios:
        sys.stdout.write("\n".join(SCENARIOS) + "\n")
        return 0

    config = _Config(args)
    message = _validate(config)
    if message:
        sys.stderr.write("soak-harness: {}\n".format(message))
        return 2

    _install_signal_handlers()

    result = produce(config)
    try:
        _emit(result, config.out, args.canonical)
    except Exception as exc:  # noqa: BLE001 - retry the artifact on stdout.
        result = _minimal_result(
            config,
            result["samples"],
            "emit: {}: {}".format(type(exc).__name__, exc),
        )
        _emit(result, None, False)

    status = result["status"]
    if status == "error":
        return 1
    if status == "hard_stop" and (config.fail_on_hard_stop or config.data_source == "target"):
        return 3
    return 0


if __name__ == "__main__":
    sys.exit(main())
