"""Perf cli."""

from __future__ import annotations
import argparse
import os
import re
from pathlib import Path
import shutil
import sys
import time
from typing import Callable, Iterable, Mapping, NamedTuple, Sequence

import perf_build_policy
import perf_driver
import perf_focus
import perf_harness_sources
import perf_linux_display
import perf_signals
import perf_report
import perf_scenarios
import perf_sets
import perf_settings
import perf_worktrees


def previous_release(host_run: Callable, root: Path) -> tuple[str, str, str] | None:
    """`(head SHA, previous tag, its commit)` by the release workflow's rule, applied to HEAD's parent: the nearest
    `v[0-9]*` tag merged into it. None for a parentless HEAD or when no earlier tag exists. A shallow
    clone is refused, because its missing history and tags could select the wrong tag."""
    def git(*argv: str) -> str:
        record = host_run(("git", "-C", str(root), *argv))
        if perf_focus._command_failure(record):
            raise ValueError(f"git {' '.join(argv)} failed: {record.stderr.strip() or record.stdout.strip()}")
        return record.stdout.strip()
    if git("rev-parse", "--is-shallow-repository") != "false":
        raise ValueError("the checkout is shallow; the previous release check needs every tag and commit")
    head_sha = git("rev-parse", "--verify", "HEAD^{commit}")
    parents = git("rev-list", "--parents", "-n", "1", head_sha).split()
    if len(parents) < 2:
        return None
    if not git("tag", "--list", "v[0-9]*", "--merged", parents[1]):
        return None
    tag = git("describe", "--tags", "--abbrev=0", "--match", "v[0-9]*", parents[1])
    return head_sha, tag, git("rev-parse", "--verify", f"{tag}^{{commit}}")


def check_previous_release(gate, host_run: Callable, out: Path, work: Path, environ: Mapping[str, str],
                           head_root: Path = perf_settings.ROOT) -> int:
    """Overlay the head's harness and example declarations on the previous release tag and check both harness
    examples there, in an isolated target directory, with the features and harness cfgs a comparison would
    derive. Removes only the worktree and target it created."""
    found = previous_release(host_run, head_root)
    if found is None:
        print("[perf-compare] previous release: no earlier release tag, nothing to check", flush=True)
        return perf_settings.EXIT_PASS
    head_sha, tag, base_sha = found
    worktrees = perf_worktrees.Worktrees(host_run, work)
    try:
        tree = worktrees.create("base", base_sha)
        perf_harness_sources.overlay_harness(head_root, tree)
        if perf_harness_sources.tree_harness_hash(tree) != perf_harness_sources.tree_harness_hash(head_root):
            raise ValueError("the overlaid harness differs from the head's")
        harness_cfgs, tree_cfgs = perf_harness_sources.harness_cfg_decision({"head": head_root, "base": tree}, gate.HARNESS_API_CFGS)
        features = perf_harness_sources.tree_features(tree)
        step = gate.PREVIOUS_RELEASE_CHECKS[(harness_cfgs, features)]
        # The flags a comparison would compose; an inherited flag against the decision fails before the check.
        rustflags = gate.compose_harness_rustflags(environ, harness_cfgs)
        print(f"[perf-compare] previous release: head={head_sha} base={tag}={base_sha} "
              f"features={','.join(features) or 'none'} harness cfgs={','.join(harness_cfgs) or 'none'} "
              f"(base defines {','.join(tree_cfgs['base']) or 'none'}) rustflags={' '.join(rustflags)}", flush=True)
        out.mkdir(parents=True, exist_ok=True)
        result = gate.run_step(step, 1, tree, out, dict(environ, CARGO_TARGET_DIR=str(work / "target")))
        if not perf_scenarios.build_passed(result):
            print(perf_scenarios.log_tail(perf_scenarios.read_log(result.log_path), 40), flush=True)
            print(f"[perf-compare] FAIL: the head's harness does not build on {tag} ({result.status}; "
                  f"log {result.log_path})", flush=True)
            return perf_settings.EXIT_FAIL
        print(f"[perf-compare] PASS: the head's harness builds on {tag}", flush=True)
        return perf_settings.EXIT_PASS
    finally:
        for failure in worktrees.remove():
            print(f"[perf-compare] worktree removal failed: {failure}", file=sys.stderr)
        shutil.rmtree(work / "target", ignore_errors=True)
        try:
            work.rmdir()
        except OSError:
            pass  # A worktree git could not remove stays, and was reported above.


def previous_release_main(args: argparse.Namespace) -> int:
    """The `perf-previous-release` gate step: check the head's harness on the previous release tag."""
    gate = perf_settings.load_gate()
    problem = perf_build_policy.gate_problem(gate)
    if problem:
        print(f"[perf-compare] {problem}", file=sys.stderr)
        return perf_settings.EXIT_FAIL
    stamp = time.strftime("%Y%m%dT%H%M%SZ", time.gmtime()) + f"-{os.getpid()}"
    out = (args.out or perf_settings.ROOT / "target" / "perf-compare" / f"previous-release-{stamp}").resolve()
    work = perf_worktrees.work_directory(f"previous-release-{stamp}")
    if os.path.lexists(work):
        print(f"[perf-compare] {work} already exists; the check only removes what it created", file=sys.stderr)
        return perf_report.EXIT_USAGE
    runner = gate.SMOKE_RUNNER.run_command

    def host_run(argv: Sequence[str], timeout_s: int = perf_driver.PREVIOUS_RELEASE_TIMEOUT_S) -> CommandRecord:
        return perf_focus.bounded_command(runner, argv, timeout_s)

    try:
        return check_previous_release(gate, host_run, out, work, os.environ)
    except (OSError, ValueError) as error:
        print(f"[perf-compare] {error}", file=sys.stderr)
        return perf_settings.EXIT_FAIL


def compare_main(args: argparse.Namespace) -> int:
    """Compare two refs; remove the worktrees and target directories it created unless --keep."""
    linux = sys.platform == "linux"
    matrix = getattr(args, "pane_matrix", None)
    if matrix:
        if (sys.platform not in (*perf_report.RUN_PLATFORMS, "linux") or perf_focus.has_user_session(os.environ)
                or not all(re.fullmatch(r"[1-9][0-9]*", os.environ.get(key, ""))
                           for key in ("GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT"))):
            print("[perf-compare] BLOCKED: pane matrix requires an identified GitHub-hosted run", file=sys.stderr)
            return perf_settings.EXIT_BLOCKED
    elif linux:
        if (args.smoke or args.check_previous_release or not args.require_base or not args.short or args.runs != 2
                or args.scenario != ["S2", "S3", "S7"] or args.keep or args.alloc or args.laps or args.laps_scenario
                or args.counters or args.counters_scenario
                or any(len(ref) != 40 or not perf_report._SHA.fullmatch(ref) for ref in (args.base, args.head))):
            print("[perf-compare] Linux requires --base SHA --head SHA --require-base --short --runs 2 "
                  "--scenario S2 S3 S7, without extra sets or --keep", file=sys.stderr)
            return perf_report.EXIT_USAGE
        if perf_focus.has_user_session(os.environ):
            print("[perf-compare] BLOCKED: Linux comparison unavailable outside GitHub-hosted runners", flush=True)
            return perf_settings.EXIT_BLOCKED
    elif sys.platform not in perf_report.RUN_PLATFORMS:
        print("[perf-compare] BLOCKED: unsupported comparison host", flush=True)
        return perf_settings.EXIT_BLOCKED
    gate = perf_settings.load_gate()
    problem = perf_build_policy.gate_problem(gate)
    if problem:
        if linux:
            print(f"[perf-compare] BLOCKED: Linux comparison unavailable: {problem}", file=sys.stderr)
            return perf_settings.EXIT_BLOCKED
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
    focus_rule = "X11 focus must match the measured window and harness PID" if linux else perf_focus.focus_rule_line(os.environ)
    print(f"[perf-compare] {focus_rule}", flush=True)
    runner = gate.SMOKE_RUNNER.run_command

    def host_run(argv: Sequence[str], timeout_s: int = perf_scenarios.GIT_TIMEOUT_S) -> CommandRecord:
        return perf_focus.bounded_command(runner, argv, timeout_s)

    worktrees = perf_worktrees.Worktrees(host_run, work)
    try:
        if matrix:
            import perf_pane_driver
            with perf_signals.StopSignals() as signals:
                signals.hold()
                try:
                    shard = perf_pane_driver.measure(args, gate, out, work, worktrees, host_run, signals)
                finally:
                    failures = _remove_work(worktrees, work)
                signals.check()
                if failures or os.path.lexists(work):
                    raise ValueError("pane matrix worktree or build cleanup failed")
                perf_report.write_atomically(out / "comparison.md", perf_pane_driver.efficiency_table([shard]))
                perf_report.write_json_atomically(out / perf_pane_driver.SHARD, shard)
                return perf_settings.EXIT_PASS
        if linux:
            # Defer cancellation during child registration and teardown. The driver installs
            # its own interruptible handlers while measuring and restores these on exit.
            with perf_signals.StopSignals() as signals:
                signals.hold()
                try:
                    with perf_linux_display.owned_display(os.environ, out, runner) as env:
                        signals.check()
                        code = perf_driver._compare(args, gate, out, work, worktrees, host_run, linux_environ=env)
                finally:
                    failures = _remove_work(worktrees, work)
                signals.check()
                return perf_settings.EXIT_FAIL if failures else code
        try:
            return perf_driver._compare(args, gate, out, work, worktrees, host_run)
        finally:
            if args.keep:
                print(f"[perf-compare] kept the worktrees and target directories under {work}", flush=True)
            else:
                _remove_work(worktrees, work)
    except perf_linux_display.Unavailable as error:
        print(f"[perf-compare] BLOCKED: Linux display unavailable: {error}", file=sys.stderr)
        return perf_settings.EXIT_BLOCKED
    except (perf_sets.StopComparison, perf_signals.Terminated) as error:
        print(f"[perf-compare] stopped: {error}", file=sys.stderr)
        return perf_settings.EXIT_FAIL
    except (OSError, ValueError) as error:
        print(f"[perf-compare] {error}", file=sys.stderr)
        return perf_settings.EXIT_FAIL


def _remove_work(worktrees: perf_worktrees.Worktrees, work: Path) -> list[str]:
    failures = worktrees.remove()
    for failure in failures:
        print(f"[perf-compare] worktree removal failed: {failure}", file=sys.stderr)
    for side in perf_settings.SIDES:
        shutil.rmtree(work / f"target-{side}", ignore_errors=True)
    try:
        work.rmdir()
    except FileNotFoundError:
        pass  # Setup can fail before the first tree is created.
    except OSError as error:
        if sys.platform == "linux":
            raise OSError(f"comparison cleanup failed: {error}") from error
    return failures


def positive_int(text: str) -> int:
    """Parse a positive integer option."""
    value = int(text)
    if value < 1:
        raise argparse.ArgumentTypeError(f"{text} is not a positive integer")
    return value
