"""Live X11 focus samples and their offline GO-to-end verdict."""

from __future__ import annotations

import json
from pathlib import Path
import re
import time
from typing import Callable, Mapping

import perf_focus
import perf_guard_release
import perf_settings
import perf_watcher


def sample_x11(watcher: perf_watcher.RunWatcher, environ: Mapping[str, str], run: Callable) -> dict:
    """Bracket both X11 lookups with the live harness's accepted process identity."""
    context = watcher.context
    pid, start = watcher.harness_pid, watcher.harness_start
    sample = dict(start_ns=time.monotonic_ns(), xid=None, pid=None, error=None)

    def check_leader() -> None:
        if not start:
            raise ValueError("no live harness start token")
        problem = perf_watcher.validate_harness_leader(context.table, pid, context.launch_unix_s,
                                                      context.harness_command, start)
        if problem:
            raise ValueError(problem)

    def query(command: str, argument: str) -> int:
        completed = run(["xdotool", command, argument], perf_settings.ROOT, 1, environ)
        raw = completed.stdout.strip()
        if completed.returncode or not re.fullmatch(rb"[1-9][0-9]{0,9}", raw):
            raise ValueError(f"xdotool {command} exit {completed.returncode}: {raw!r} {completed.stderr!r}")
        return int(raw)

    try:
        display = environ.get("DISPLAY", "")
        if (not re.fullmatch(r":[0-9]+", display) or display != environ.get("SONICTERM_PERF_X11_DISPLAY")
                or not re.fullmatch(r"[1-9][0-9]*", environ.get("SONICTERM_PERF_XVFB_PID", ""))):
            raise ValueError("missing or inconsistent owned X11 display")
        check_leader()
        sample["xid"] = query("getwindowfocus", "-f")
        sample["pid"] = query("getwindowpid", str(sample["xid"]))
        check_leader()
    except (ValueError, OSError) as error:
        sample["error"] = str(error)
    sample["end_ns"] = time.monotonic_ns()
    return sample


def companion_problems(scratch: Path, linux: dict, display: str | None) -> list[str]:
    """Bind each retained window and clock receipt to the result and the owned display."""
    window = linux.get("window")
    if not isinstance(window, dict) or not display or window.get("display") != display:
        return ["Linux measurement window does not match the owned display"]
    identity = dict(pid=window.get("pid"), xid=window.get("xid"))
    expected = {"linux-window.json": dict(identity, display=display),
                "linux-go.json": dict(identity, monotonic_ns=linux.get("go_ns")),
                "linux-end.json": dict(identity, monotonic_ns=linux.get("end_ns"))}
    problems = []
    for name, fields in expected.items():
        try:
            record = json.loads((scratch / name).read_text(encoding="utf-8"), object_pairs_hook=perf_guard_release._unique)
        except (OSError, ValueError) as error:
            problems.append(f"{name} cannot be read: {error}")
            continue
        # Python compares true and 1.0 equal to 1, but neither is a valid integer receipt.
        if record != fields or any(type(record[key]) is not type(value) for key, value in fields.items()):
            problems.append(f"{name} differs from result.linux")
    return problems


def _positive(value: object) -> bool:
    return type(value) is int and value > 0


def _interval(start: object, end: object) -> bool:
    return type(start) is int and type(end) is int and 0 <= start <= end


def judge_x11(samples: object, window: object, go_ns: object, end_ns: object) -> perf_focus.FocusVerdict:
    """Require a complete measured sample and reject any overlapping loss or failed query."""
    if (not isinstance(samples, list) or not isinstance(window, dict) or not _positive(window.get("xid"))
            or not _positive(window.get("pid")) or not isinstance(window.get("display"), str)
            or not re.fullmatch(r":[0-9]+", window["display"]) or not _interval(go_ns, end_ns) or go_ns == end_ns):
        return perf_focus.FocusVerdict(False, (), ["invalid X11 samples, window or GO/end interval"], False)
    problems = []
    complete = theft = False
    for index, sample in enumerate(samples):
        if (not isinstance(sample, dict) or set(sample) != {"start_ns", "end_ns", "xid", "pid", "error"}
                or not _interval(sample["start_ns"], sample["end_ns"])
                or (sample["error"] is not None and not (isinstance(sample["error"], str) and sample["error"].strip()))
                or any(not _positive(sample[key]) and not (sample["error"] and sample[key] is None)
                       for key in ("pid", "xid"))):
            problems.append(f"malformed X11 focus sample {index}")
            continue
        start, end = sample["start_ns"], sample["end_ns"]
        if end < go_ns or start > end_ns:
            continue
        if sample["error"]:
            problems.append(f"X11 focus sample {index}: {sample['error']}")
        elif sample["xid"] != window["xid"] or sample["pid"] != window["pid"]:
            theft = True
            problems.append(f"X11 focus sample {index} does not match the measured window: {sample}")
        elif go_ns <= start and end <= end_ns:
            complete = True
    if not complete:
        problems.append("no complete matching X11 focus sample within GO/end")
    return perf_focus.FocusVerdict(theft, (), problems, complete)
