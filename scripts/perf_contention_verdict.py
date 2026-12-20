"""S13's contention verdict: whether a 2x2 grid with one sustained flood keeps the idle pane's typing as
responsive as two side-by-side panes, read from each variant's counters runs.

The rule:

- Each variant needs at least `MIN_SAMPLES` credited typing samples, every run's window counters
  (the miss attribution included), and the flood alive throughout `typing` and `tail`: the harness
  observes the flooding pane's own scrolled-line count every 100 ms of `typing` and `tail`, and in
  each phase, from its start to its end, no stretch may pass `max_flood_gap_ms` without a reading
  that advanced: an unobserved prefix or suffix, busy-only looks and a stall all count (`vt.parse_bytes`
  of at least `MIN_FLOOD_BYTES` per phase is a second, coarse floor). The flooding and typing panes
  of both variants must have the same grid within `SPLIT_ROUNDING_CELLS` per axis, the rounding of a
  split, so pane count is the only difference.
  Otherwise there is no verdict.
- `unchanged` holds when the 4-pane p95 is within `P95_TOLERANCE` of the 2-pane p95 and the fraction
  of failed 4-pane collections is under `FAILURE_LIMIT`. Otherwise the verdict is `not unchanged`.

Compare only like collection methods. Guarded collections each record one window `parser_lock_wait_us`
sample, hit or miss. Snapshot collections count whole-window attempts, including pending ones.
"""

from __future__ import annotations

import math
from fractions import Fraction
from typing import Iterable, Sequence

import perf_latency_schema
from perf_attribution_schema import _is_count

SCENARIO = "S13"
TWO_PANES = "S13/default"
FOUR_PANES = "S13/sustained-4"
# The release-only equal grids, in doubling order, with each layout's pane count. Every layout asks
# for 30x5 panes; a host may size the window differently (a macOS host gave 31x3), so the rule needs
# every pane of every layout and run to match the others, which keeps the per-pane workload equal.
WIDE = ("S13/wide-8", "S13/wide-16", "S13/wide-32")
WIDE_PANES = (8, 16, 32)
SCALES = "scales"
DOES_NOT_SCALE = "does not scale"
MIN_SAMPLES = 200
P95_TOLERANCE = 0.10
FAILURE_LIMIT = 0.01
# Compare integer counts at the declared decimal threshold, never a rounded display percentage.
_FAILURE_RATIO = Fraction(str(FAILURE_LIMIT))
# A stopped flood leaves the busy parser idle and the comparison meaningless; a live `yes` writes many
# megabytes in a 5 s hold, so 1 MiB per phase is a floor, not an estimate of throughput.
MIN_FLOOD_BYTES = 1 << 20
# Stacked panes in a window whose height does not divide evenly differ by at most this many cells.
SPLIT_ROUNDING_CELLS = 1
FAILURE_FIELDS = ("contention_parser", "contention_images", "contention_budget_expired")
LIVENESS_PHASES = ("typing", "tail")
UNCHANGED = "unchanged"
NOT_UNCHANGED = "not unchanged"
NO_VERDICT = "no verdict"
COLUMNS = ("Variant", "Samples", "p95 (ms)", "Collections", "Failed (parser/images/budget or pending/images)", "Failed %",
           "Flood bytes typing/tail (min)", "VT lock wait p95", "VT parse p95")
# The microsecond histogram bucket bounds the VT parser's counters use, as `perf_result_schema` declares.
US_BOUNDS = (10, 50, 100, 500, 1000, 5000)
HEADER = "| " + " | ".join(COLUMNS) + " |\n|" + "---|" * len(COLUMNS) + "\n"
NOTE = (f"Head counters runs only. Verdict rule, fixed before CI: at least {MIN_SAMPLES} samples per variant; "
        f"`{UNCHANGED}` when the 4-pane p95 is within {P95_TOLERANCE:.0%} of the 2-pane p95 and all failed "
        f"collections are under {FAILURE_LIMIT:.0%} of collections in the 4-pane variant. Guarded rows count "
        "window `parser_lock_wait_us` samples and parser/image/budget misses. Snapshot rows count "
        "`snapshot_collections`; failures are missing views (`snapshot_pending`) plus busy image stores "
        "(`snapshot_image_misses`), counted once per window attempt. "
        f"Mixed methods, missing attribution, too few samples or a stopped flood give `{NO_VERDICT}`. "
        f"A release run adds the wide layouts: `{SCALES}` unless one fails {FAILURE_LIMIT:.0%} or more of its "
        f"collections or its p95 grows more than {P95_TOLERANCE:.0%} per doubling; this is reported, not a gate.")


def percentile_95(values: Sequence[float]) -> float:
    """The nearest-rank 95th percentile."""
    ordered = sorted(values)
    return ordered[max(0, math.ceil(0.95 * len(ordered)) - 1)]


def _phase(record: dict, name: str) -> dict:
    """A missing or ambiguous phase cannot supply counters or a progress observation."""
    phases = record.get("phases")
    if not isinstance(phases, list):
        return {}
    matches = [phase for phase in phases if isinstance(phase, dict) and phase.get("name") == name]
    return matches[0] if len(matches) == 1 else {}


def _histogram_p95(histograms: Sequence[dict]) -> str:
    """The pooled histograms' nearest-rank p95 as a bucket bound in µs, `n/a` when none was recorded (a base
    older than the field) or no event fell in any bucket."""
    pooled = [0] * (len(US_BOUNDS) + 1)
    for histogram in histograms:
        counts = histogram.get("counts") if isinstance(histogram, dict) else None
        if isinstance(counts, list) and len(counts) == len(pooled) and all(map(_is_count, counts)):
            pooled = [total + count for total, count in zip(pooled, counts)]
    events = sum(pooled)
    if events == 0:
        return "n/a"
    rank, running = (95 * events + 99) // 100, 0
    for index, count in enumerate(pooled):
        running += count
        if running >= rank:
            return f"≤{US_BOUNDS[index]} µs" if index < len(US_BOUNDS) else f">{US_BOUNDS[-1]} µs"
    return "n/a"


def _window_collections(window: object) -> tuple[str, int]:
    """Validate one typing window before pooling, so another trial cannot mask missing attempts."""
    if not isinstance(window, dict) or not all(_is_count(window.get(name)) for name in FAILURE_FIELDS):
        raise ValueError("missing or invalid typing miss attribution")
    wait = window.get("parser_lock_wait_us")
    counts = wait.get("counts") if isinstance(wait, dict) else None
    if (not isinstance(counts, list) or not counts or not all(map(_is_count, counts))
            or not _is_count(wait.get("sum_us")) or "sum" in wait or wait.get("unit") != "us"):
        raise ValueError("missing or invalid typing parser_lock_wait_us")
    guarded = sum(counts)
    if not _is_count(guarded):
        raise ValueError("guarded collection count exceeds u64")
    misses = sum(window[name] for name in FAILURE_FIELDS)
    fields = ("snapshot_collections", "snapshot_pending", "snapshot_image_misses")
    if any(name in window for name in fields) and not all(name in window for name in fields):
        raise ValueError("incomplete snapshot counters")
    snapshots = window.get("snapshot_collections", 0)
    pending = window.get("snapshot_pending", 0)
    images = window.get("snapshot_image_misses", 0)
    if not all(map(_is_count, (snapshots, pending, images))) or pending + images > snapshots:
        raise ValueError("invalid snapshot counters")
    # Guarded records can omit the bucket boundaries. Snapshot runs must provide every
    # empty wait bucket, so a truncated histogram cannot masquerade as zero guarded work.
    if snapshots or wait.get("bounds") != []:
        if wait.get("bounds") != list(US_BOUNDS) or len(counts) != len(US_BOUNDS) + 1:
            raise ValueError("invalid typing parser_lock_wait_us buckets")
    if snapshots:
        if guarded or wait["sum_us"] or misses:
            raise ValueError("snapshot collections also recorded guarded waits or misses")
        return "snapshot", snapshots
    if not guarded:
        raise ValueError("no collection was recorded")
    if misses > guarded:
        raise ValueError("guarded misses exceed collections")
    return "guarded", guarded


def variant_evidence(results: Iterable[dict]) -> dict:
    """Pool one variant's counters runs: its typing samples, collections, failures and flood liveness.

    `problems` names everything that keeps the variant from a verdict.
    """
    samples: list[float] = []
    collections = 0
    methods: set[str] = set()
    failures = {name: 0 for name in FAILURE_FIELDS}
    flood_bytes = {name: [] for name in LIVENESS_PHASES}
    pane_grids: list[tuple[tuple, tuple]] = []
    all_grids: list[list[tuple]] = []
    # Reported, never part of the verdict: the typing phase's VT histograms.
    lock_waits: list[dict] = []
    parses: list[dict] = []
    problems: list[str] = []
    results = list(results)
    if not results:
        problems.append("no counters run")
    for index, result in enumerate(results, start=1):
        if not isinstance(result, dict):
            problems.append(f"run {index} is not a counters result")
            continue
        values = perf_latency_schema.latency_values(result.get("latency"))
        if values is None or not all(_is_count(value) if isinstance(value, int)
                                     else perf_latency_schema._finite_nonnegative(value) for value in values):
            problems.append(f"run {index} has no readable latency")
        else:
            samples.extend(values)
        window = None
        for name in LIVENESS_PHASES:
            counters = _phase(result, name).get("frame_counters")
            vt = counters.get("vt") if isinstance(counters, dict) else None
            parsed = vt.get("parse_bytes") if isinstance(vt, dict) else None
            if not _is_count(parsed):
                problems.append(f"run {index} lacks {name}'s vt.parse_bytes")
            else:
                flood_bytes[name].append(parsed)
                if parsed < MIN_FLOOD_BYTES:
                    problems.append(f"run {index}'s flood stopped: {name} parsed {parsed} bytes")
            if name == "typing":
                window = counters.get("window") if isinstance(counters, dict) else None
                if isinstance(vt, dict):
                    lock_waits.append(vt.get("parser_lock_wait_us"))
                    parses.append(vt.get("parse_us"))
        try:
            method, attempts = _window_collections(window)
            methods.add(method)
            if len(methods) > 1:
                raise ValueError("mixed guarded and snapshot collection methods")
        except ValueError as error:
            problems.append(f"{error} (run {index})")
        else:
            collections += attempts
            if method == "snapshot":
                for name in ("snapshot_pending", "snapshot_image_misses"):
                    failures[name] = failures.get(name, 0) + window[name]
            else:
                for name in FAILURE_FIELDS:
                    failures[name] += window[name]
        contention = result.get("contention")
        flood = contention.get("flood") if isinstance(contention, dict) else None
        if not isinstance(flood, dict) or not _is_count(contention.get("max_flood_gap_ms")):
            problems.append(f"run {index} has no flood progress record")
            continue
        limit = contention["max_flood_gap_ms"]
        for name in LIVENESS_PHASES:
            phase = _phase(flood, name)
            gap = phase.get("longest_gap_ms")
            if not _is_count(gap) or not _is_count(phase.get("duration_ms")):
                # Every measured phase must have been watched from its start to its end.
                problems.append(f"run {index} did not watch the flood through {name}")
            elif gap > limit:
                # The gap spans the phase's start to its end: unobserved, busy-only and stalled
                # stretches all count, so a missing prefix or suffix fails like a stall.
                problems.append(f"run {index}'s flood showed no progress for {gap} ms in {name} (limit {limit} ms)")
        grids = contention.get("role_grids")
        if isinstance(grids, list) and len(grids) >= 2 and all(
                isinstance(grid, list) and len(grid) == 2 and all(_is_count(axis) and axis > 0 for axis in grid)
                for grid in grids):
            pane_grids.append((tuple(grids[0]), tuple(grids[1])))
            all_grids.append([tuple(grid) for grid in grids])
        else:
            problems.append(f"run {index} has no flooding and typing pane grids")
    if len(samples) < MIN_SAMPLES:
        problems.append(f"{len(samples)} samples, below {MIN_SAMPLES}")
    return {"samples": samples, "collections": collections, "methods": methods, "failures": failures,
            "flood_bytes": flood_bytes, "pane_grids": pane_grids, "all_grids": all_grids, "problems": problems,
            "lock_wait_p95": _histogram_p95([value for value in lock_waits if value]),
            "parse_p95": _histogram_p95([value for value in parses if value])}


def verdict(two: dict, four: dict) -> tuple[str, str]:
    """The rule's verdict on the pooled evidence, and why."""
    problems = [f"{TWO_PANES}: {problem}" for problem in two["problems"]]
    problems += [f"{FOUR_PANES}: {problem}" for problem in four["problems"]]
    if not problems and two["methods"] != four["methods"]:
        problems.append("mixed guarded and snapshot collection methods across variants")
    # Pane count must be the only difference: every run's flooding and typing panes share one grid,
    # within a cell of rounding at the split.
    grids = [grid for evidence in (two, four) for pair in evidence["pane_grids"] for grid in pair]
    # One cell per axis is split rounding: a window whose height does not divide evenly gives stacked
    # panes rows that differ by one (a macOS runner gave 8 and 7 in a 17-row window). Anything more is a
    # different workload and leaves no verdict.
    if not problems and grids and any(abs(grid[axis] - other[axis]) > SPLIT_ROUNDING_CELLS
                                      for grid in grids for other in grids for axis in (0, 1)):
        problems.append(f"pane grids differ: {sorted(set(grids))}")
    if problems:
        return NO_VERDICT, "; ".join(problems)
    two_p95, four_p95 = percentile_95(two["samples"]), percentile_95(four["samples"])
    failed = sum(four["failures"].values())
    fraction = Fraction(failed, four["collections"])
    reasons = []
    if four_p95 > two_p95 * (1 + P95_TOLERANCE):
        reasons.append(f"4-pane p95 {four_p95:.1f} ms exceeds 2-pane {two_p95:.1f} ms by more than "
                       f"{P95_TOLERANCE:.0%}")
    if fraction >= _FAILURE_RATIO:
        reasons.append(f"{failed} of {four['collections']} 4-pane collections failed "
                       f"({float(fraction):.1%}, limit {FAILURE_LIMIT:.0%})")
    if reasons:
        return NOT_UNCHANGED, "; ".join(reasons)
    return UNCHANGED, (f"4-pane p95 {four_p95:.1f} ms vs 2-pane {two_p95:.1f} ms; {failed} of "
                       f"{four['collections']} collections failed ({float(fraction):.2%})")


def _row(label: str, evidence: dict) -> list[str]:
    samples = evidence["samples"]
    failures = evidence["failures"]
    collections = evidence["collections"]
    failed = sum(failures.values())
    minimum = [str(min(values)) if values else "n/a" for values in evidence["flood_bytes"].values()]
    if len(evidence["methods"]) > 1:
        attempts, attribution, collections = "mixed", "n/a", 0
    elif "snapshot" in evidence["methods"]:
        attempts = f"{collections} snapshot"
        attribution = f"{failures['snapshot_pending']} pending / {failures['snapshot_image_misses']} images"
    else:
        attempts = str(collections)
        attribution = "/".join(str(failures[name]) for name in FAILURE_FIELDS)
    return [label, str(len(samples)), f"{percentile_95(samples):.1f}" if samples else "n/a", attempts,
            attribution, f"{failed / collections:.2%}" if collections else "n/a", "/".join(minimum),
            evidence["lock_wait_p95"], evidence["parse_p95"]]


def scaling_verdict(wide: Sequence[dict]) -> tuple[str, str]:
    """The release rule on the wide layouts, in doubling order: each needs the evidence a variant
    needs and equal panes (one cell of rounding per axis); it `scales` unless a layout's failed
    collections reach `FAILURE_LIMIT` or its p95 grows more than `P95_TOLERANCE` over the layout half
    its size. A failure is reported, never a release gate: it asks for whole-frame collection to be
    revisited."""
    problems = [f"{label}: {problem}" for label, evidence in zip(WIDE, wide) for problem in evidence["problems"]]
    for label, evidence, panes in zip(WIDE, wide, WIDE_PANES):
        for grids in evidence["all_grids"]:
            if len(grids) != panes:
                problems.append(f"{label}: {len(grids)} panes, not {panes}")
    if not problems and any(item["methods"] != wide[0]["methods"] for item in wide):
        problems.append("mixed guarded and snapshot collection methods across layouts")
    # One per-pane workload across every layout and run: pane count is the only thing that doubles.
    every_grid = [grid for evidence in wide for grids in evidence["all_grids"] for grid in grids]
    if every_grid and any(abs(grid[axis] - other[axis]) > SPLIT_ROUNDING_CELLS
                          for grid in every_grid for other in every_grid for axis in (0, 1)):
        problems.append(f"pane grids differ across the layouts: {sorted(set(every_grid))}")
    if problems:
        return NO_VERDICT, "; ".join(problems)
    reasons = []
    for label, evidence in zip(WIDE, wide):
        fraction = Fraction(sum(evidence["failures"].values()), evidence["collections"])
        if fraction >= _FAILURE_RATIO:
            reasons.append(f"{label}: {float(fraction):.1%} of collections failed (limit {FAILURE_LIMIT:.0%})")
    p95s = [percentile_95(evidence["samples"]) for evidence in wide]
    for (smaller, larger), (before, after) in zip(zip(WIDE, WIDE[1:]), zip(p95s, p95s[1:])):
        if after > before * (1 + P95_TOLERANCE):
            reasons.append(f"{larger} p95 {after:.1f} ms grew more than {P95_TOLERANCE:.0%} over {smaller} "
                           f"{before:.1f} ms")
    if reasons:
        return DOES_NOT_SCALE, "; ".join(reasons)
    return SCALES, "p95 " + " / ".join(f"{value:.1f}" for value in p95s) + " ms across 8, 16 and 32 panes"


def verdict_rows(heads: dict[str, Sequence[dict]]) -> list[list[str]]:
    """The S13 section's rows from each variant's head counters results; empty when S13 did not run.
    The wide layouts, which only a release run measures, add their rows and the scaling rule."""
    rows = []
    groups = [(title, labels) for title, labels in (("Verdict", (TWO_PANES, FOUR_PANES)), ("Scaling", WIDE))
              if any(label in heads for label in labels)]
    evidence = {label: variant_evidence(heads.get(label, ())) for _, labels in groups for label in labels}
    # A combined report must not endorse two different methods, even if each group is uniform.
    methods = set().union(*(item["methods"] for item in evidence.values()))
    for title, labels in groups:
        group = [evidence[label] for label in labels]
        outcome, why = scaling_verdict(group) if labels == WIDE else verdict(*group)
        if len(methods) > 1 and outcome != NO_VERDICT:
            outcome, why = NO_VERDICT, "mixed guarded and snapshot collection methods across variants"
        rows += [_row(label, evidence[label]) for label in labels]
        rows.append([title, outcome, why] + [""] * (len(COLUMNS) - 3))
    return rows
