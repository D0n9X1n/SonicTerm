"""Perf driver."""

from __future__ import annotations
import argparse
from dataclasses import dataclass, field, replace
import os
from pathlib import Path
import sys
import time
from typing import Callable, Iterable, Mapping, NamedTuple, Sequence

import perf_atlas_rows
import perf_attribution_report
import perf_build_policy
import perf_comparison_rows
import perf_contention_verdict
import perf_counter_rows
import perf_delivery
import perf_execution
import perf_fallback_rows
import perf_focus
import perf_harness_sources
import perf_host_info
import perf_inventory
import perf_metrics
import perf_outcomes
import perf_report
import perf_result_schema
import perf_scenarios
import perf_sets
import perf_settings
import perf_signals
import perf_smoke
import perf_worktrees


def builds_line(args: argparse.Namespace, work: Path) -> str:
    """The details line saying how this job built both refs; every comparison builds its own binaries."""
    command_text = " ".join(perf_scenarios.build_argv(perf_settings.HARNESS_EXAMPLE, release=True))
    return f"- Builds: `{command_text}` in each worktree, one CARGO_TARGET_DIR per ref"


def write_timing(out: Path, marks: Mapping[str, float], environ: Mapping[str, str]) -> None:
    """Write timing.json: this job's run, attempt, job name, shard and the comparison's marks in unix seconds.

    perf-critical-path.py splits a comparison step's time into prepare, scenarios and report with it.
    """
    perf_outcomes._write_json(out / perf_build_policy.TIMING_FILE, {
        "schema_version": perf_settings.SCHEMA_VERSION, "run_id": environ.get("GITHUB_RUN_ID", ""),
        "run_attempt": environ.get("GITHUB_RUN_ATTEMPT", ""), "job": environ.get("PERF_JOB_NAME", ""),
        "shard": environ.get("PERF_SHARD", ""), "marks": {name: marks[name] for name in perf_build_policy.TIMING_MARKS}})


def stop_reason(error: BaseException, signals: perf_signals.StopSignals) -> str:
    """Why the comparison stopped: the signals received, for a cancel, else the error's own words."""
    if signals.received:
        cancelled = f"cancelled by {signals.describe()}"
        # When: run_step turned the signal into an interrupted run, the stop that run raised is named too.
        return f"{cancelled} ({error})" if isinstance(error, perf_sets.StopComparison) else cancelled
    if isinstance(error, perf_sets.StopComparison):
        return str(error)
    return f"{type(error).__name__}: {error}"


def prepare_trees(args: argparse.Namespace, worktrees: perf_worktrees.Worktrees,
                  host_run: Callable) -> tuple[dict[str, str], dict[str, Path], str]:
    """Resolve the production refs and overlay the head harness, or the pinned campaign's for adjacent pairs."""
    edge = getattr(args, "adjacent", None)
    if edge is not None and (args.base, args.head) != (edge.parent, edge.candidate):
        raise ValueError("comparison arguments differ from the planned edge")
    shas = {side: perf_build_policy._resolve_sha(host_run, ref) for side, ref in (("base", args.base), ("head", args.head))}
    if edge is not None:
        if (shas != {"base": edge.parent, "head": edge.candidate}
                or perf_build_policy._resolve_sha(host_run, "HEAD") != edge.campaign
                or perf_harness_sources.tree_harness_hash(perf_settings.ROOT) != edge.harness_hash):
            raise ValueError("adjacent comparison refs or campaign harness changed after planning")
    trees = {"head": worktrees.create("head", shas["head"])}
    trees["base"] = worktrees.create("base", shas["base"])
    if edge is not None:
        # A child may predate the campaign harness. Replace only its example sources and tables;
        # the ordinary child-to-parent overlay then gives both builds exactly that harness.
        perf_harness_sources.overlay_harness(perf_settings.ROOT, trees["head"])
    perf_harness_sources.overlay_harness(trees["head"], trees["base"])
    hashes = {side: perf_harness_sources.tree_harness_hash(trees[side]) for side in perf_settings.SIDES}
    if hashes["base"] != hashes["head"]:
        raise ValueError(f"harness hashes differ after the overlay: base {hashes['base']}, head {hashes['head']}")
    if edge is not None and hashes["head"] != edge.harness_hash:
        raise ValueError("overlaid harness differs from the planned campaign")
    print(f"[perf-compare] base={shas['base']} head={shas['head']} harness_hash={hashes['head']}", flush=True)
    return shas, trees, hashes["head"]


def build_sides(args: argparse.Namespace, gate, trees: Mapping[str, Path], features: Mapping[str, Sequence[str]],
                examples: Sequence[str], out: Path, work: Path,
                harness_cfgs: Sequence[str] = ()) -> tuple[dict[str, dict[str, object]], int]:
    """Build every example of both refs through the gate's reviewed steps; return the builds and the last log index.

    A build maps an example to its binary, or, for a lenient base, to the reason it cannot run.
    """
    builds: dict[str, dict[str, object]] = {side: {} for side in perf_settings.SIDES}
    index = 0
    # One build at a time, each with its ref's own target directory; the head goes first, so a head
    # that cannot build fails before the base's build time is spent.
    for side in ("head", "base"):
        environ = dict(os.environ, CARGO_TARGET_DIR=str(work / f"target-{side}"))
        for example in examples:
            index += 1
            # A tree builds with exactly the perf features it declares and the comparison's harness cfgs; each
            # build is the gate's own reviewed step, whose flags the gate composes at launch.
            catalog = gate.PERF_CFG_BUILDS[(tuple(harness_cfgs), tuple(features[side]))]
            step = catalog[f"build-{side}-{example}"]
            result = gate.run_step(step, index, trees[side], out, environ)
            text = perf_scenarios.read_log(result.log_path)
            binary = perf_scenarios.artifact_executable(text, example)
            built = perf_scenarios.build_passed(result)
            problem = perf_scenarios.asset_problem(binary, trees[side]) if built and binary else None
            # A strict comparison treats the base like the head: no build or asset problem is tolerated.
            strict = side == "head" or args.require_base
            if built and binary is not None and problem is None:
                builds[side][example] = binary
            elif problem is not None and strict:
                raise ValueError(f"the {side} cannot run {example}: {problem}")
            elif problem is not None:
                builds[side][example] = f"base cannot run {example}: {problem}"
            elif strict:
                raise ValueError(f"the {side} cannot build {example}: {perf_worktrees.build_error(text)} (log {result.log_path})")
            else:
                builds[side][example] = f"base cannot build {example}: {perf_worktrees.build_error(text)}"
    return builds, index


@dataclass
class ComparisonProgress:
    """Where a comparison is, so a stop at any step finalizes a report that names it."""

    signals: perf_signals.StopSignals
    step: str = "resolving the refs and adding the worktrees"
    # Rewrites the preparing comparison.md for a step; None until the guard installs the writer.
    on_step: Callable[[str], None] | None = None
    # Set once measuring starts: the measured report's writer, the results so far and the variant in flight.
    write: Callable[[str | None], str] | None = None
    results: list = field(default_factory=list)
    failure: perf_sets.VariantFailure | None = None

    def advance(self, step: str) -> None:
        """Enter a preparation step; the preparing comparison.md names it, so a kill leaves the step on disk."""
        self.step = step
        if self.on_step is not None:
            self.on_step(step)


def write_preparing(args: argparse.Namespace, out: Path, step: str, stop: str | None = None) -> None:
    """Write comparison.md before measuring: preparing with the step in flight, or stopped during it.

    run-identity.json waits until the listing makes its identity complete (SHAs, harness hash, capabilities):
    perf-flags refuses a run when any of its artifacts holds an incomplete identity.
    """
    details = [f"- Base: `{args.base}`", f"- Head: `{args.head}`",
               f"- Command: `{perf_build_policy.comparison_command(args)}`", f"- Evidence: `{out}`"]
    if stop is None:
        banner = f"**Comparison preparing:** {step}; no variant is measured yet."
    else:
        # A build or listing error carries its log tail; the banner keeps its first line, the details the rest.
        first, *rest = stop.splitlines() or [""]
        banner = (f"**Stopped comparison:** {first}, while {step}. No variant was measured, so the comparison has no "
                  "evidence for any of them.")
        if rest:
            details += ["", "```text", *rest, "```"]
    perf_report.write_atomically(out / "comparison.md",
                                 f"{banner}\n\n## Performance comparison\n\n" + "\n".join(details) + "\n")


def finalize_report(args: argparse.Namespace, out: Path, progress: ComparisonProgress, stop: str) -> None:
    """Write the report a stopped comparison leaves: the measured one once measuring started, else the preparing one."""
    try:
        if progress.write is None:
            write_preparing(args, out, progress.step, stop)
            return
        failure = progress.failure
        if failure is not None and failure.current is not None and not any(
                result is failure.current for result in progress.results):
            # When: the stop came mid-set, that set is kept as stopped, so its attempts stay in the inventory.
            progress.results.append(perf_sets.end_set(failure.current, f"stopped: {stop}"))
        progress.write(stop)
    except Exception as report_error:
        # The stop's own reason is what the comparison reports; a partial report that failed is named beside it.
        print(f"[perf-compare] the partial report could not be written: {report_error}", file=sys.stderr, flush=True)


def _compare(args: argparse.Namespace, gate, out: Path, work: Path, worktrees: perf_worktrees.Worktrees,
             host_run: Callable, *, linux_environ: Mapping[str, str] | None = None) -> int:
    """Run the comparison's steps under the stop signals, so every exit path leaves comparison.md.

    comparison.md reads `preparing` with the step in flight from the start; a failed step, a stop or a cancel
    finalizes it with the reason and the step, and once measuring has started with every variant measured.
    compare_main owns the worktrees' removal, which runs whatever this raises.
    """
    progress = ComparisonProgress(perf_signals.StopSignals())
    with progress.signals:
        try:
            progress.on_step = lambda step: write_preparing(args, out, step)
            progress.on_step(progress.step)
            return _compare_steps(args, gate, out, work, worktrees, host_run, progress, linux_environ=linux_environ)
        except BaseException as error:
            # From here a later signal is only recorded, so a second one cannot cut the partial report short.
            progress.signals.hold()
            stop = stop_reason(error, progress.signals)
            finalize_report(args, out, progress, stop)
            # When: a signal arrived, even one a build turned into a failed step, the comparison was cancelled.
            if isinstance(error, KeyboardInterrupt) or progress.signals.received:
                # A cancel ends the comparison like any stop: exit 1, after compare_main removes the worktrees.
                raise perf_sets.StopComparison(stop) from error
            raise


def _compare_steps(args: argparse.Namespace, gate, out: Path, work: Path, worktrees: perf_worktrees.Worktrees,
                   host_run: Callable, progress: ComparisonProgress, *, linux_environ: Mapping[str, str] | None = None) -> int:
    """Build both refs with the head's harness, run every selected set and write comparison.md.

    compare_main owns the worktrees' removal, which runs whatever this raises.
    """
    marks = {"start": time.time()}
    runs = args.runs or perf_settings.DEFAULT_RUNS
    linux = linux_environ is not None
    if linux and (not args.require_base or not args.short or args.runs != 2 or args.scenario != ["S2", "S3", "S7"]
                  or args.alloc or args.laps or args.laps_scenario or args.counters or args.counters_scenario):
        raise ValueError("Linux requires --require-base --short --runs 2 --scenario S2 S3 S7 without extra sets")
    shas, trees, digest = prepare_trees(args, worktrees, host_run)
    if linux and (shas["base"], shas["head"]) != (args.base, args.head):
        raise ValueError("Linux must compare the exact planned base and head SHAs")
    progress.advance("building and listing both refs")
    # Linux verifies both example roots compile, but only --alloc adds an allocation set.
    examples = (perf_settings.HARNESS_EXAMPLE,) + ((perf_settings.ALLOC_EXAMPLE,) if args.alloc or linux else ())
    # A tree builds every harness with the perf features it declares, and only with those.
    features = {side: perf_harness_sources.tree_features(trees[side]) for side in perf_settings.SIDES}
    supports = {side: perf_harness_sources.COUNTERS_FEATURE in features[side] for side in perf_settings.SIDES}
    # One harness cfg decision for both sides, and the flags it composes; an inherited flag against it fails here.
    harness_cfgs, tree_cfgs = perf_harness_sources.harness_cfg_decision(trees, gate.HARNESS_API_CFGS)
    rustflags = gate.compose_harness_rustflags(os.environ, harness_cfgs)
    print(f"[perf-compare] harness cfgs (both sides): {', '.join(harness_cfgs) or 'none'}", flush=True)
    builds, index = build_sides(args, gate, trees, features, examples, out, work, harness_cfgs)
    index += 1
    scenarios = perf_smoke.list_scenarios(gate, builds["head"][perf_settings.HARNESS_EXAMPLE], out, index)
    if args.require_base:
        # The base must load and list too, so a binary that cannot start fails before anything is measured.
        index += 1
        base_scenarios = perf_smoke.list_scenarios(gate, builds["base"][perf_settings.HARNESS_EXAMPLE], out, index)
        if linux and base_scenarios != scenarios:
            raise ValueError("Linux base and head scenario catalogues differ")
    marks["listed"] = time.time()
    progress.advance("selecting the variants and reading the host")
    edge = getattr(args, "adjacent", None)
    startup = edge is not None and (edge.platform, edge.partition) == ("macOS", "full-2")
    if startup:
        # Private to the verified checkpoint: inherit S1's timeouts and capabilities, not a catalogue entry.
        scenarios = [replace(spec, variants=(*spec.variants, "startup")) if spec.id == "S1" else spec
                     for spec in scenarios]
    by_id = {scenario.id: scenario for scenario in scenarios}
    selected = perf_scenarios.select_scenarios(args.scenario or ["all"], scenarios)
    if linux and any(perf_scenarios.capped_runs(by_id[name], variant, runs, args.short) < runs for name, variant in selected):
        raise ValueError("Linux short run cap would reduce the required two runs per side")
    host = perf_smoke.production_host(gate)
    if linux_environ is not None:
        # Only the measured processes and their observer use the owned display, never the parent process.
        host.environ = linux_environ
    # Only these variants run the laps set; every selected one with --laps, none without a laps selection.
    laps_selection = (perf_scenarios.select_laps_scenarios(args.laps_scenario, scenarios, selected) if args.laps_scenario
                      else selected if args.laps else [])
    # Only these variants run the counters set: every selected one with --counters, the named ones with
    # --counters-scenario, none without either.
    counters_selection = (perf_scenarios.select_counters_scenarios(args.counters_scenario, scenarios, selected)
                          if args.counters_scenario else selected if args.counters else [])
    counters_requested = bool(args.counters or args.counters_scenario)
    # Each set is (name, example, laps, counters, valid runs per side).
    sets = [("timed", perf_settings.HARNESS_EXAMPLE, False, False, runs)]
    if laps_selection:
        sets.append(("laps", perf_settings.HARNESS_EXAMPLE, True, False, args.laps_runs or runs))
    counters_note = ""
    if counters_requested and supports["head"]:
        sets.append(("counters", perf_settings.HARNESS_EXAMPLE, False, True, args.counters_runs or runs))
    elif counters_requested:
        counters_note = perf_counter_rows.COUNTERS_UNSUPPORTED
        print(f"[perf-compare] {perf_counter_rows.COUNTERS_UNSUPPORTED}", flush=True)
    if args.alloc:
        sets.append(("alloc", perf_settings.ALLOC_EXAMPLE, False, False, runs))
    # Checked once the sets are known: a head without perf-counters runs no counters set for any variant.
    counters_run = counters_selection if any(set_name == "counters" for set_name, *_ in sets) else []
    refusal = perf_result_schema.counters_only_problem(selected, counters_run)
    if refusal is not None:
        raise ValueError(refusal)
    results = []
    # A diagnostic whose harness cfg is off is unavailable on both sides; it is excluded from the measured sets.
    unavailable = {}
    for (scenario_id, variant), cfg_name in perf_result_schema.HARNESS_CFG_VARIANTS.items():
        if (scenario_id, variant) in selected and cfg_name not in harness_cfgs:
            lacking = [side for side in perf_settings.SIDES if cfg_name not in tree_cfgs[side]]
            unavailable[f"{scenario_id}/{variant}"] = (
                f"unavailable on both sides: {cfg_name} is off because the {' and '.join(lacking)} "
                f"tree{'s lack' if len(lacking) > 1 else ' lacks'} its App and renderer methods")
    marks["measure_start"] = time.time()
    # The host's figures, read once before measuring, so every report, even one written after a stop, names the host.
    if linux_environ is not None:
        host_outputs = perf_host_info.linux_host_outputs(linux_environ)
    elif sys.platform == "win32":
        host_outputs = perf_host_info.windows_host_outputs(host_run)
    else:
        host_outputs = {}
        for name, argv in perf_worktrees.HOST_COMMANDS.items():
            record = host_run(argv, perf_host_info.HOST_COMMAND_TIMEOUT_S)
            host_outputs[name] = "" if perf_focus._command_failure(record) else record.stdout
    profile = {"lto": {side: perf_build_policy.release_lto(trees[side], os.environ) for side in perf_settings.SIDES},
               "overrides": perf_build_policy.release_profile_overrides(os.environ)}
    # One reference for every set, so all valid runs of the comparison share one refresh rate and scale.
    display = perf_sets.DisplayReference()
    # Each delivered scenario's replay record and problem, filled before the first measured run.
    deliveries: dict[str, DeliveryOutcome] = {}
    # The variants whose every set has its final result; each report lists the others as pending.
    finished: set[str] = set()
    signals = progress.signals

    def write_report(stop: str | None = None) -> str:
        """Write comparison.md, run-identity.json and their companions for the results so far; return the document.

        It runs before the first run, after each variant and on every exit path, so a comparison that stops or is
        cancelled keeps the variants it measured and an Incomplete section naming the rest. `stop` is why it stopped.
        """
        counters_text = counters_note
        timed_rows, lap_rows, alloc_rows, counters_table, overhead = [], [], [], [], []
        unclassified_rows: list[list[str]] = []
        counters_only_rows: list[list[str]] = []
        recovery_rows: list[list[str]] = []
        split_details: list[str] = []
        timed_heads: dict[str, SideRuns] = {}
        timed_results: dict[str, SetResult] = {}
        attribution_rows: list[list[str]] = []
        attribution_evidence: dict[str, dict] = {}
        omitted = 0
        presenter_notes: list[str] = []
        # S13's head counters results by variant, for its contention verdict.
        contention_heads: dict[str, list[dict]] = {}
        for result in results:
            # Lookups stay keyed by the plain label; only the rows carry the cap.
            shown = perf_sets.capped_label(result)
            if result.unavailable is not None:
                timed_rows.append([shown, f"{result.set_name} set", "unavailable", "unavailable", result.unavailable])
                continue
            if result.stopped is not None:
                # When: the set ended without its runs, it has no row; the Incomplete section names it.
                continue
            if result.set_name == "timed":
                # An older harness's rows cannot be read by kind, so they leave the main table for their own block.
                destination = unclassified_rows if perf_comparison_rows.unclassified_result(result) else timed_rows
                destination.extend(perf_comparison_rows.comparison_rows(shown, result.base, result.head))
                if startup and result.label in ("S2/default", "S2/spawn"):
                    destination.append(perf_metrics.checkpoint_p99(shown, result.base, result.head))
                timed_heads[result.label] = result.head
                timed_results[result.label] = result
                if result.label in deliveries:
                    destination.extend(perf_delivery.delivery_rows(result.label, *deliveries[result.label]))
            elif result.set_name == "laps":
                lap_rows.extend(perf_atlas_rows.laps_rows(shown, result.base, result.head))
                lap_rows.extend(perf_fallback_rows.fallback_rows(shown, result.base, result.head))
            elif result.set_name == "counters":
                if tuple(result.label.split("/", 1)) in perf_result_schema.COUNTERS_ONLY_VARIANTS:
                    # When: the variant runs only in the counters set, its kind-aware rows come from these runs, in
                    # their own section; an older harness's go to the unclassified block, labelled with the dataset.
                    if perf_comparison_rows.unclassified_result(result):
                        unclassified_rows.extend(perf_comparison_rows.comparison_rows(f"{shown} [counters]", result.base, result.head))
                    else:
                        counters_only_rows.extend(perf_comparison_rows.comparison_rows(shown, result.base, result.head))
                rows, left_out = perf_counter_rows.counter_rows(shown, result.base, result.head)
                counters_table.extend(rows)
                if result.label.split("/")[0] == perf_contention_verdict.SCENARIO:
                    label = result.label if "/" in result.label else f"{result.label}/default"
                    contention_heads[label] = [outcome.result or {} for outcome in result.head.outcomes]
                recovery_rows.extend(perf_attribution_report.atlas_recovery_rows(result.label, result.base, result.head))
                counters_table.extend(perf_atlas_rows.glyph_atlas_reconciliation_rows(shown, result.base, result.head))
                split_details.extend(perf_counter_rows.attempt_split_details(shown, result.base, result.head))
                if result.label.startswith("S10/"):
                    rows, evidence = perf_attribution_report.attribution_report(result.label, result, timed_results.get(result.label),
                                                        tuple(features["base"]) == tuple(features["head"]))
                    attribution_rows.extend(rows)
                    attribution_evidence[result.label] = evidence
                counters_table.extend(perf_counter_rows.split_rows(result.label, result.base, result.head,
                                                 by_id[result.label.split("/")[0]].latency_split_schema))
                counters_table.extend(perf_counter_rows.timeline_rows(result.label, result.base, result.head))
                omitted += left_out
                for side_name, side in (("base", result.base), ("head", result.head)):
                    presenter_notes.extend(perf_counter_rows.presenter_counter_notes(result.label, side_name, side))
                # The timed set always comes first, so its head runs are the counters-off side.
                if perf_counter_rows.overhead_applies(result.label) and result.label in timed_heads:
                    overhead.extend(perf_comparison_rows.comparison_rows(result.label, timed_heads[result.label], result.head))
            else:
                alloc_rows.extend(perf_comparison_rows.comparison_rows(shown, result.base, result.head, perf_build_policy._allocation_metric))
        capped = [f"{result.label} {result.set_name} {result.target_runs} of {result.requested_runs} runs"
                  for result in results if 0 < result.target_runs < result.requested_runs]
        capped_note = f"Capped variants (--short): {'; '.join(capped)}." if capped else ""
        if counters_table:
            counters_text = ("Counts are the median of each phase's per-run delta (range in brackets); a histogram's "
                             "p95 and max are bucket bounds over every run's events, its mean is sum_us/count in its "
                             "unit. A change compares a count's medians or a histogram's means. The baseline reads n/a "
                             "when the base does not declare perf-counters, or for a field its contract lacks. "
                             f"{omitted} counter(s) that were 0 on both sides are left out. "
                             "A glyph_atlas_growths, snapshot/counted row compares, per run and live window, the "
                             "growths in the checkpoint's memory snapshot with those the window's counters recorded at "
                             "the same sample; only equal figures are consistent. A run without that per-window "
                             "reading is inconclusive and shows the snapshot's and its phases' sums.")
            # A run whose frame counts contradict its recorded presenter is named, never passed silently.
            counters_text += "".join(f" Presenter mismatch: {note}." for note in presenter_notes)
        if linux:
            host_lines = perf_host_info.host_block_linux(host_outputs, display.monitor, perf_build_policy.comparison_renderer(results))
        elif sys.platform == "win32":
            host_lines = perf_host_info.host_block_windows(host_outputs, display.monitor, perf_build_policy.comparison_renderer(results))
        else:
            host_lines = perf_host_info.host_block(host_outputs, display.monitor)
        pending = {}
        for scenario_id, variant in selected:
            label = f"{scenario_id}/{variant}"
            if label in finished:
                continue
            if stop is None:
                pending[label] = "not measured yet"
            elif any(result.label == label for result in results):
                pending[label] = "the comparison stopped while measuring it, so its remaining sets did not run"
            else:
                pending[label] = "not measured: the comparison stopped before reaching it"
        run_template = perf_scenarios.harness_argv(Path("<binary>"), "<ID>", "<variant>", digest, Path("<new scratch path>"))
        details = [f"- Base: `{args.base}` = `{shas['base']}`", f"- Head: `{args.head}` = `{shas['head']}`",
                   f"- Harness hash (both trees): `{digest}`", f"- Command: `{perf_build_policy.comparison_command(args)}`",
                   f"- Run length: {'short (--short: every hold 5 s, smaller floods)' if args.short else 'full'}",
                   f"- Release profile overrides (both refs): {perf_build_policy.release_profile_overrides(os.environ)}",
                   builds_line(args, work),
                   *([f"- Also built on both refs, not run: `{perf_settings.ALLOC_EXAMPLE}`"] if linux else []),
                   f"- Runs: `{' '.join(run_template)}`",
                   f"- Built with `--features {perf_harness_sources.COUNTERS_FEATURE}`: "
                   f"{', '.join(side for side in perf_settings.SIDES if supports[side]) or 'neither ref'}",
                   f"- Built with `--features {perf_harness_sources.FRAME_TEXTURE_FEATURE}`: "
                   f"{', '.join(side for side in perf_settings.SIDES if perf_harness_sources.FRAME_TEXTURE_FEATURE in features[side]) or 'neither ref'}",
                   f"- Built with `--features {perf_harness_sources.CHECKPOINT_MEMORY_FEATURE}`: "
                   f"{', '.join(side for side in perf_settings.SIDES if perf_harness_sources.CHECKPOINT_MEMORY_FEATURE in features[side]) or 'neither ref'}",
                   f"- Built with `--features {perf_harness_sources.ECHO_TRACE_FEATURE}`: "
                   f"{', '.join(side for side in perf_settings.SIDES if perf_harness_sources.ECHO_TRACE_FEATURE in features[side]) or 'neither ref'}",
                   f"- Built with `--features {perf_harness_sources.TRIM_HOOK_FEATURE}`: "
                   f"{', '.join(side for side in perf_settings.SIDES if perf_harness_sources.TRIM_HOOK_FEATURE in features[side]) or 'neither ref'}",
                   f"- Harness API cfgs (both refs): {', '.join(harness_cfgs) or 'none'}; compiler flags "
                   f"`{' '.join(rustflags)}`",
                   *(f"- {label}: {reason}" for label, reason in unavailable.items()),
                   f"- Evidence: `{out}`", "", "Raw logs:", ""]
        for result in results:
            for side, evidence, kind, _reasons in result.attempts:
                details.append(f"- {result.label} {result.set_name} {side} {kind}: `{evidence}/01-harness.log`")
        if split_details:
            details += ["", "Per-run render-attempt splits (phases with a render attempt):", ""] + split_details
        completeness = perf_report.completeness_rows(results, shas, os.environ)
        details += perf_report.completeness_lines(completeness)
        document = perf_report.comparison_document(timed_rows, lap_rows, alloc_rows, host_lines, details,
                                       counter_rows=counters_table, counters_note=counters_text, overhead_rows=overhead,
                                       capped_note=capped_note, recovery_rows=recovery_rows,
                                       flag_checks=perf_comparison_rows.flag_checks(results), unclassified_rows=unclassified_rows,
                                       counters_only_rows=counters_only_rows, attribution_rows=attribution_rows,
                                       contention_rows=perf_contention_verdict.verdict_rows(contention_heads),
                                       incomplete=perf_report.incomplete_lines(results, pending, args.require_base))
        if attribution_evidence:
            perf_outcomes._write_json(out / perf_attribution_report.ATTRIBUTION_FILE, {
                "schema_version": perf_settings.SCHEMA_VERSION, "harness_cfgs": list(harness_cfgs),
                "features": {side: list(features[side]) for side in perf_settings.SIDES}, "sets": attribution_evidence})
        if stop is not None:
            # The first line says the comparison stopped, so nobody reads its partial tables as the whole comparison.
            document = (f"**Stopped comparison:** {stop}. The tables hold only the variants measured before the stop; "
                        "the Incomplete section names the rest.\n\n" + document)
        elif pending:
            # When: variants remain, this is the progress copy, rewritten after each variant.
            document = f"**Comparison in progress:** {len(finished)} of {len(selected)} variants measured.\n\n" + document
        else:
            problems = perf_sets.strict_problems(results) if args.require_base else []
            if problems:
                # The first line says the table is partial, so nobody reads a head-only table as a comparison.
                document = f"**Incomplete comparison:** {'; '.join(problems)}\n\n" + document
        perf_report.write_atomically(out / "comparison.md", document)
        if completeness:
            # When: S9 or S12 ran, their perf-end rows are kept for the start-size table.
            perf_outcomes._write_json(out / perf_report.COMPLETENESS_FILE, {"schema_version": perf_settings.SCHEMA_VERSION, "rows": completeness})
        perf_report.write_json_atomically(out / perf_inventory.RUN_IDENTITY_FILE, perf_inventory.run_identity_document(shas, digest, features, args.short, profile,
                                                                   counters_requested, os.environ, results,
                                                                   perf_inventory.listed_capabilities(scenarios),
                                                                   perf_attribution_report.GUARD_SPANS_CFG in harness_cfgs))
        return document

    def run_case(plan: perf_outcomes.RunPlan, evidence: Path) -> perf_outcomes.RunOutcome:
        # A signal that something swallowed still ends the comparison before another run starts.
        signals.check()
        return perf_execution.execute_run(plan, host, evidence)

    def measure_variant(scenario_id: str, variant: str, failure: perf_sets.VariantFailure) -> None:
        """Run every set of one variant, or record why none runs; its sets share `failure`."""
        label = f"{scenario_id}/{variant}"
        if label in unavailable:
            # When: the label's harness cfg is off, each of its sets is recorded unavailable and none runs.
            print(f"[perf-compare] {label} {unavailable[label]}", flush=True)
            results.extend(perf_sets.SetResult(label, set_name, perf_metrics.SideRuns(blocked=unavailable[label]),
                                     perf_metrics.SideRuns(blocked=unavailable[label]), unavailable=unavailable[label])
                           for set_name, *_ in perf_result_schema.variant_sets(scenario_id, variant, sets))
            return
        delivery_problem = deliveries.get(label, (None, None))[1]
        if delivery_problem is not None:
            # When: the replay could not show how ConPTY delivered the scenario, no set of it is measured.
            results.extend(perf_comparison_rows.blocked_set_results(label, delivery_problem, [
                set_name for set_name, *_ in perf_result_schema.variant_sets(scenario_id, variant, sets)
                if (set_name != "laps" or (scenario_id, variant) in laps_selection)
                and (set_name != "counters" or (scenario_id, variant) in counters_selection)]))
            return
        for set_name, example, laps, counters, requested_runs in perf_result_schema.variant_sets(scenario_id, variant, sets):
            if startup and set_name == "alloc" and label != "S1/startup":
                # The checkpoint profiles allocations only for launch, never the other full workloads.
                continue
            if laps and (scenario_id, variant) not in laps_selection:
                # When: --laps-scenario does not name this variant, it runs no laps set.
                continue
            if counters and (scenario_id, variant) not in counters_selection:
                # When: --counters-scenario does not name this variant, it runs no counters set.
                continue
            # A capped variant takes min(requested, cap) runs in every set under --short.
            set_runs = perf_scenarios.capped_runs(by_id[scenario_id], variant, requested_runs, args.short)
            built = {side: builds[side][example] for side in perf_settings.SIDES}
            # A base that did not build is retired before its first slot, so its placeholder path never runs.
            # Both sides run the head's overlaid harness (equal hashes), so the head's list decides the split schema.
            plans = {side: perf_outcomes.RunPlan(by_id[scenario_id], variant, side,
                                   built[side] if isinstance(built[side], Path) else Path("unbuilt"),
                                   digest, short=args.short, laps=laps, counters=counters, source_root=trees[side],
                                   latency_split_schema=by_id[scenario_id].latency_split_schema,
                                   phase_kinds=by_id[scenario_id].phase_kinds,
                                   attribution_api=perf_attribution_report.ATTRIBUTION_CFG in harness_cfgs,
                                   attribution_schema=by_id[scenario_id].attribution_schema,
                                   echo_timeline_schema=by_id[scenario_id].echo_timeline_schema,
                                   guard_correlation_schema=by_id[scenario_id].guard_correlation_schema,
                                   guard_api=perf_attribution_report.GUARD_SPANS_CFG in harness_cfgs)
                     for side in perf_settings.SIDES}
            base_blocked = built["base"] if isinstance(built["base"], str) else None
            if counters and not supports["base"]:
                # A base without the feature has no counters, so the set runs on the head only, base n/a.
                base_blocked = perf_counter_rows.COUNTERS_HEAD_ONLY
            result = perf_sets.run_set(label, plans, base_blocked, set_runs, run_case,
                             out / "runs" / f"{scenario_id}-{variant}" / set_name, set_name, display=display,
                             variant=failure)
            result.requested_runs = requested_runs
            results.append(result)

    # Measuring writes the measured report itself, so the step is recorded without a preparing copy.
    progress.step = "measuring"
    progress.results, progress.write = results, write_report
    # A signal a build turned into a failed lenient base step was recorded; it stops the comparison here.
    signals.check()
    # run-identity.json and comparison.md exist before the first run, and every pending variant is listed.
    document = write_report()
    # One untimed replay per delivered scenario, before any measured run; both sides share the overlaid harness.
    replay_evidence = out / "delivery"
    for scenario_id, variant in selected:
        if f"{scenario_id}/{variant}" in unavailable:
            # When: the diagnostic is unavailable, it is not measured, so its delivery is not replayed either.
            continue
        if perf_delivery.delivery_replayed(scenario_id, sys.platform):
            replay_evidence.mkdir(parents=True, exist_ok=True)
            index += 1
            deliveries[f"{scenario_id}/{variant}"] = perf_delivery.run_delivery_replay(
                gate, builds["head"][perf_settings.HARNESS_EXAMPLE], scenario_id, variant, replay_evidence, index + 1,
                short=args.short, timeout_s=perf_scenarios.run_timeout_s(by_id[scenario_id], False, args.short),
                temp_root=host.temp_root, environ=host.environ)
    for scenario_id, variant in selected:
        progress.failure = perf_sets.VariantFailure()
        measure_variant(scenario_id, variant, progress.failure)
        finished.add(f"{scenario_id}/{variant}")
        progress.failure = None
        if len(finished) < len(selected):
            # When: variants remain, the progress copy is rewritten; the final report follows the loop.
            write_report()
    marks["measure_end"] = time.time()
    document = write_report()
    marks["report_written"] = time.time()
    write_timing(out, marks, os.environ)
    print(document, flush=True)
    return perf_sets.comparison_exit(results, args.require_base)


# --- The previous release tag must still build the head's harness --------------------------------------------

PREVIOUS_RELEASE_TIMEOUT_S = perf_scenarios.GIT_TIMEOUT_S
