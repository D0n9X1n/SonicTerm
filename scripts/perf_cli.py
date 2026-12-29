"""Perf cli."""

from __future__ import annotations
import argparse
from contextlib import nullcontext
import os
from pathlib import Path
import shutil
import sys
import time
from typing import Iterable, NamedTuple, Sequence

import perf_build_policy
import perf_driver
import perf_focus
import perf_linux_display
import perf_linux_validation
import perf_signals
import perf_report
import perf_scenarios
import perf_sets
import perf_settings
import perf_worktrees


def compare_main(args: argparse.Namespace) -> int:
    """Compare two refs; remove the worktrees and target directories it created unless --keep."""
    if sys.platform not in perf_report.RUN_PLATFORMS:
        print("[perf-compare] BLOCKED: unsupported comparison host", flush=True)
        return perf_settings.EXIT_BLOCKED
    linux = sys.platform == "linux"
    if linux and (problem := perf_linux_validation.request_problem(args)):
        print(f"[perf-compare] {problem}", file=sys.stderr)
        return perf_report.EXIT_USAGE
    gate = perf_settings.load_gate()
    problem = perf_build_policy.gate_problem(gate)
    if problem:
        print(f"[perf-compare] {problem}", file=sys.stderr)
        return perf_settings.EXIT_FAIL
    stamp = time.strftime("%Y%m%dT%H%M%SZ", time.gmtime()) + f"-{os.getpid()}"
    out = (args.out or perf_settings.ROOT / "target" / "perf-compare" / f"out-{stamp}").resolve()
    work = perf_worktrees.work_directory(stamp)
    if out.exists() and (not out.is_dir() or any(out.iterdir())):
        print(f"[perf-compare] --out {out} is not an empty directory; two comparisons never share evidence",
              file=sys.stderr)
        return perf_report.EXIT_USAGE
    if os.path.lexists(work):
        print(f"[perf-compare] {work} already exists; a comparison only removes what it created", file=sys.stderr)
        return perf_report.EXIT_USAGE
    out.mkdir(parents=True, exist_ok=True)
    print(f"[perf-compare] evidence={out}", flush=True)
    focus_rule = f"focus rule: {perf_linux_validation.FOCUS_NOTE}" if linux else perf_focus.focus_rule_line(os.environ)
    print(f"[perf-compare] {focus_rule}", flush=True)
    runner = gate.SMOKE_RUNNER.run_command

    def host_run(argv: Sequence[str], timeout_s: int = perf_scenarios.GIT_TIMEOUT_S) -> CommandRecord:
        return perf_focus.bounded_command(runner, argv, timeout_s)

    worktrees = perf_worktrees.Worktrees(host_run, work)
    try:
        try:
            # A Linux run draws on a display this comparison starts and stops; elsewhere it uses the host's own.
            with perf_linux_display.owned_display(os.environ, out, runner) if linux else nullcontext(os.environ) as environ:
                return perf_driver._compare(args, gate, out, work, worktrees, host_run, environ)
        finally:
            if args.keep:
                print(f"[perf-compare] kept the worktrees and target directories under {work}", flush=True)
            else:
                _remove_work(worktrees, work)
    except perf_linux_display.Unavailable as error:
        print(f"[perf-compare] BLOCKED: the Linux display is unavailable: {error}", file=sys.stderr)
        return perf_settings.EXIT_BLOCKED
    except (perf_sets.StopComparison, perf_signals.Terminated) as error:
        print(f"[perf-compare] stopped: {error}", file=sys.stderr)
        return perf_settings.EXIT_FAIL
    except (OSError, ValueError) as error:
        print(f"[perf-compare] {error}", file=sys.stderr)
        return perf_settings.EXIT_FAIL


def _remove_work(worktrees: perf_worktrees.Worktrees, work: Path) -> None:
    """Remove the worktrees and target directories this comparison created, naming each failure."""
    for failure in worktrees.remove():
        print(f"[perf-compare] worktree removal failed: {failure}", file=sys.stderr)
    for side in perf_settings.SIDES:
        shutil.rmtree(work / f"target-{side}", ignore_errors=True)
    try:
        work.rmdir()
    except OSError:
        pass  # Setup can fail before it exists, and a worktree Git could not remove stays, reported above.


def positive_int(text: str) -> int:
    """Parse a positive integer option."""
    value = int(text)
    if value < 1:
        raise argparse.ArgumentTypeError(f"{text} is not a positive integer")
    return value
