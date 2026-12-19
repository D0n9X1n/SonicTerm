"""Compare SonicTerm performance between two Git refs with the perf_scenarios harness.

`--base <ref> --head <ref>` builds each ref in its own worktree and target
directory with the head's harness overlaid, runs every selected scenario in
alternating A B B A order until each side has `--runs` valid runs, and prints
the comparison table, the host block, both SHAs and the harness hash.
`--smoke` is the `macos-perf-smoke` gate step: a debug build of the current
tree, short S1 and S3 runs and one S1 run ended the way a step deadline ends
it, checking the result schema, focus safety and cleanup, with no timing
assertion.

Every child process for a build, a harness run or a `footprint` sample goes
through local-gate.py's `run_step`, which bounds it and reaps its process
tree. PTY sessions leave that tree through `setsid`, so each run's sessions
are cleaned through the anchor records the scenario scripts write: the anchor
is revalidated, every live member of the recorded session is enumerated and
rechecked immediately before it is signalled, and the anchor is signalled
last. No pid that failed validation is ever signalled.

On Windows the gate's job object owns every process a run starts, so the
job's custody record, not anchor records, proves a run's teardown. Each role
program's record is acknowledged once its process is the harness's child,
runs the harness image and was created after the launch, and the deadline
case ends the harness with TerminateProcess after rechecking its image and
creation time.

The module imports on every host. POSIX-only calls (`os.getsid`,
`os.killpg`, `signal.SIGKILL`), the macOS libproc binding and the Windows
kernel32 binding are resolved inside the code paths that need them, so the
tests drive fakes everywhere.
"""

from __future__ import annotations
import argparse
from pathlib import Path
from typing import Callable, Iterable, Mapping, NamedTuple, Sequence

import perf_cli
import perf_echo_analysis
import perf_pane_matrix
import perf_report
import perf_result_schema
import perf_settings


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    """Parse the command line: `--smoke` alone, or a comparison of `--base` and `--head`."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--smoke", action="store_true",
                        help="run the macos-perf-smoke gate step: a debug build of this tree, short S1 and S3 "
                             "runs and S1 ended as a step deadline ends it")
    parser.add_argument("--check-previous-release", action="store_true",
                        help="check that the head's harness, overlaid on the previous release tag, still builds "
                             "(the perf-previous-release gate step); takes only --out")
    parser.add_argument("--base", help="the baseline ref, usually the merge-base")
    parser.add_argument("--head", help="the ref under test")
    parser.add_argument("--pane-matrix", action="append", metavar="N:LOAD",
                        help="hosted full pane matrix cell; repeat only for the same pane count")
    parser.add_argument("--scenario", action="extend", nargs="+", metavar="ID[/VARIANT]",
                        help="`all` (every scenario's default variant), an ID or an ID/variant; several values "
                             "or repeated flags run in the order given, without repeats (default: all)")
    parser.add_argument("--runs", type=perf_cli.positive_int,
                        help=f"valid runs per side and scenario (default: {perf_settings.DEFAULT_RUNS})")
    parser.add_argument("--short", action="store_true",
                        help="run every scenario with the harness's --short holds (5 s) and smaller floods, "
                             "for a quick comparison; the table says so")
    parser.add_argument("--laps", action="store_true",
                        help="also run a --laps set and print its render_timing laps table")
    parser.add_argument("--laps-scenario", action="append", metavar="ID[/VARIANT]",
                        help="run the separate laps set for this selected variant only (a bare ID is its default "
                             "variant); repeatable; an error with --laps")
    parser.add_argument("--laps-runs", type=perf_cli.positive_int, metavar="N",
                        help="valid runs of the laps set (default: --runs); needs --laps or --laps-scenario")
    parser.add_argument("--alloc", action="store_true",
                        help="also build and run perf_scenarios_alloc and print allocations per frame")
    parser.add_argument("--counters", action="store_true",
                        help="when the head declares the perf-counters feature, also run a --counters set on "
                             "it, and on the base too when the base declares it; print the frame-counter "
                             "table and the S2/S3 overhead table")
    parser.add_argument("--counters-scenario", action="extend", nargs="+", metavar="ID[/VARIANT]",
                        help="run the counters set for these selected variants only (a bare ID is its default "
                             "variant); several values or repeated flags; an error with --counters")
    parser.add_argument("--counters-runs", type=perf_cli.positive_int, metavar="N",
                        help="valid runs of the counters set (default: --runs); needs --counters or "
                             "--counters-scenario")
    parser.add_argument("--keep", action="store_true", help="keep the worktrees and target directories")
    parser.add_argument("--require-base", action="store_true",
                        help="fail unless the base builds, lists and gets every valid run the head does (CI "
                             "passes it); a counters set on a base without perf-counters still reads n/a")
    parser.add_argument("--out", type=Path,
                        help="an empty directory for the evidence and comparison.md "
                             "(default: target/perf-compare/out-<stamp>)")
    parser.add_argument("--echo-attribution", nargs="+", type=Path, metavar="ARTIFACT_DIR",
                        help="analysis only: apply the fixed attribution procedure to the S2/flood echo timelines of "
                             "two replay executions' downloaded perf-comparison artifacts; builds and runs nothing")
    parser.add_argument("--echo-control", nargs=2, action="append", metavar=("NAME", "ARTIFACT_DIR"),
                        help="with --echo-attribution: one control execution's artifact, NAME one of C1-C5; give "
                             "each control twice, paired in order with the replay executions")
    parser.add_argument("--echo-platform", choices=perf_echo_analysis.ECHO_PLATFORMS,
                        help="with --echo-attribution: the platform whose S2/flood counters set is read "
                             "(default: macos)")
    args = parser.parse_args(argv)
    if args.pane_matrix:
        cells = args.pane_matrix
        if (args.base != perf_pane_matrix.BASE_SHA or not args.head or len(args.head) != 40
                or not perf_report._SHA.fullmatch(args.head) or args.head == args.base
                or not args.require_base or args.runs != 3 or args.short or args.smoke or args.check_previous_release
                or args.scenario or args.alloc or args.keep or args.laps or args.laps_runs or args.laps_scenario
                or args.counters or args.counters_runs or args.counters_scenario or args.echo_attribution
                or args.echo_control or args.echo_platform or len(set(cells)) != len(cells)
                or any(cell not in perf_pane_matrix.CELLS for cell in cells)
                or len({cell.partition(":")[0] for cell in cells}) != 1):
            parser.error("--pane-matrix needs distinct same-count cells, pinned --base, exact --head, "
                         "--require-base --runs 3 and no other mode")
        return args
    if args.echo_attribution is not None:
        options = (args.base, args.head, args.scenario, args.runs, args.counters_runs, args.laps_runs, args.out,
                   args.counters_scenario)
        if any(value is not None for value in options) or args.smoke or args.check_previous_release or args.short \
                or args.laps or args.alloc or args.keep or args.counters or args.require_base or args.laps_scenario:
            parser.error("--echo-attribution is analysis only: it takes no comparison, build, smoke or --out option")
        for name, _artifact in args.echo_control or []:
            if name not in perf_echo_analysis.ECHO_CONTROL_NAMES:
                parser.error(f"--echo-control NAME is one of {', '.join(perf_echo_analysis.ECHO_CONTROL_NAMES)}, not {name!r}")
        return args
    if args.echo_control or args.echo_platform:
        parser.error("--echo-control and --echo-platform need --echo-attribution")
    if args.check_previous_release:
        options = (args.base, args.head, args.scenario, args.runs, args.counters_runs, args.laps_runs,
                   args.counters_scenario)
        if any(value is not None for value in options) or args.smoke or args.short or args.laps or args.alloc \
                or args.keep or args.counters or args.require_base or args.laps_scenario:
            parser.error("--check-previous-release takes only --out")
        return args
    if args.smoke:
        options = (args.base, args.head, args.scenario, args.runs, args.out, args.counters_runs, args.counters_scenario)
        if any(value is not None for value in options) or args.short or args.laps or args.alloc \
                or args.keep or args.counters or args.require_base or args.laps_scenario \
                or args.laps_runs is not None:
            parser.error("--smoke takes no comparison option")
    elif args.base is None or args.head is None:
        parser.error("a comparison needs --base and --head (or run --smoke)")
    elif args.laps and args.laps_scenario:
        parser.error("--laps-scenario restricts the laps set; it is an error with --laps")
    elif args.laps_runs is not None and not (args.laps or args.laps_scenario):
        parser.error("--laps-runs needs --laps or --laps-scenario")
    elif args.counters and args.counters_scenario:
        parser.error("--counters-scenario restricts the counters set; it is an error with --counters")
    elif args.counters_runs is not None and not (args.counters or args.counters_scenario):
        parser.error("--counters-runs needs --counters or --counters-scenario")
    else:
        # A counters-only variant measures nothing outside the counters set, so a selection that leaves one without
        # it is refused here, before either ref is built.
        problem = perf_result_schema.counters_only_problem(
            [_variant_pair(value) for value in args.scenario or [] if value != "all"],
            None if args.counters else [_variant_pair(value) for value in args.counters_scenario or []])
        if problem is not None:
            parser.error(problem)
    return args


def _variant_pair(value: str) -> tuple[str, str]:
    """An `ID[/VARIANT]` value as (ID, variant); a bare ID is its default variant."""
    scenario_id, _separator, variant = value.partition("/")
    return scenario_id, variant or "default"
