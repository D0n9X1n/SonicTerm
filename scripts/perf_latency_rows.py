"""The slow end of keypress latency: its p99, its maximum and the key presses without a frame."""

from __future__ import annotations
from typing import NamedTuple

import perf_latency_schema
import perf_metrics
import perf_statistics

NOTE = ("Keypress latency ends when the event that drew the echo has been handled, not when the echo is on the screen. "
        "Its p99 is given as a range: a key press without a matching frame counts once as the fastest and once as the "
        "slowest.")


class Tail(NamedTuple):
    """One side's pooled p99, which lies between `fastest_ms` and `slowest_ms`, and its slowest matched sample.

    `slowest_ms` is None when the p99 itself may be a key press without a frame: it is then above any known figure.
    """

    fastest_ms: float
    slowest_ms: float | None
    maximum_ms: float


def latency_tail(matched_ms: list[float], unmatched_count: int) -> Tail | None:
    """The tail of `matched_ms`, where `unmatched_count` more samples could lie anywhere."""
    if not matched_ms:
        return None
    ordered = sorted(matched_ms)
    rank = perf_statistics.nearest_index(len(ordered) + unmatched_count, 99)
    # Unmatched samples that were the fastest would fill the first places and could hold the p99 themselves.
    fastest_ms = ordered[rank - unmatched_count] if rank >= unmatched_count else 0.0
    return Tail(fastest_ms, ordered[rank] if rank < len(ordered) else None, ordered[-1])


def _tail(side) -> Tail | None:
    """The pooled tail of a side's valid runs."""
    matched_ms: list[float] = []
    unmatched_count = 0
    for outcome in side.outcomes:
        latency = (outcome.result or {}).get("latency")
        values = perf_latency_schema.latency_values(latency)
        if values is not None:
            matched_ms.extend(values)
            unmatched_count += len(latency["samples"]) - len(values)
    return latency_tail(matched_ms, unmatched_count)


def _reasons(side) -> str:
    """How many of a side's key presses had no frame, by reason and most frequent first."""
    counts: dict[str, int] = {}
    for outcome in side.outcomes:
        latency = (outcome.result or {}).get("latency")
        for sample in (latency.get("samples") if isinstance(latency, dict) else None) or []:
            if isinstance(sample, dict) and sample.get("latency_ms") is None:
                reason = str(sample.get("reason") or "no reason recorded")
                counts[reason] = counts.get(reason, 0) + 1
    return ", ".join(f"{reason} {count}" for reason, count in sorted(counts.items(), key=lambda item: (-item[1], item[0])))


def _verdict(base: Tail | None, head: Tail | None) -> str:
    """What the two p99 ranges prove: nothing while they overlap, unless both are a single figure."""
    if base is None or head is None:
        return "n/a"
    if base.fastest_ms == base.slowest_ms and head.fastest_ms == head.slowest_ms:
        return perf_metrics.percent_change(base.fastest_ms, head.fastest_ms)
    if base.slowest_ms is not None and head.fastest_ms > base.slowest_ms:
        return "slower"
    if head.slowest_ms is not None and head.slowest_ms < base.fastest_ms:
        return "faster"
    return "open: depends on the key presses without a frame"


def latency_tail_rows(label: str, base, head) -> list[list[str]]:
    """The p99, maximum and unmatched rows of a scenario that measured latency."""
    sides = (base, head)
    tails = [None if side.blocked else _tail(side) for side in sides]
    if not any(tails):
        return []

    def percentile_cell(tail: Tail) -> str:
        if tail.slowest_ms is None:
            return f"{tail.fastest_ms:.2f} to over {tail.maximum_ms:.2f}"
        if tail.slowest_ms == tail.fastest_ms:
            return f"{tail.fastest_ms:.2f}"
        return f"{tail.fastest_ms:.2f} to {tail.slowest_ms:.2f}"

    def cells(render) -> list[str]:
        return [perf_metrics._missing_cell(side) if tail is None else render(tail) for side, tail in zip(sides, tails)]

    maxima_ms = [None if tail is None else tail.maximum_ms for tail in tails]
    return [
        [label, "keypress-to-present latency p99 (ms)", *cells(percentile_cell), _verdict(*tails)],
        [label, "keypress-to-present latency maximum (ms)", *cells(lambda tail: f"{tail.maximum_ms:.2f}"),
         perf_metrics.percent_change(*maxima_ms)],
        [label, "key presses without a frame (count by reason)",
         *(perf_metrics._missing_cell(side) if tail is None else _reasons(side) or "0" for side, tail in zip(sides, tails)), ""],
    ]
