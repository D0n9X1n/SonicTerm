"""Read optional worker release bounds against already validated S13 guard takes, never a verdict input."""

from __future__ import annotations

from bisect import bisect_right
import json
from operator import itemgetter
from typing import Iterable

_MARKER = " sonic::perf_release: release_bounds "
_BUDGET_NS = 2_000_000
_KINDS = ("skipped", "busy_expired", "timed_out", "late")


def _require(valid: bool, reason: str) -> None:
    if not valid:
        raise ValueError(reason)


def _unique(pairs: list) -> dict:
    result = dict(pairs)
    _require(len(result) == len(pairs), "duplicate field")
    return result


def _unsigned(value: object) -> bool:
    return type(value) is int and 0 <= value < 1 << 64


def _rows(row: dict, width: int, limit: int) -> list:
    records = row.get("records")
    _require(_unsigned(row.get("dropped")), "invalid drop count")
    _require(isinstance(records, list) and len(records) <= limit, "record limit")
    for record in records:
        _require(isinstance(record, list) and len(record) == width and all(map(_unsigned, record)), "bad record")
    return records


def _worker(row: dict, sections: list, holds: list) -> int | None:
    # An unreadable release increments dropped but not checked. Only complete accounting
    # against the retained V1 sections can distinguish capacity overflow from a bad clock.
    _require(_unsigned(row["checked"]) and row["checked"] == len(sections), "unaccounted worker sections")
    records = _rows(row, 3, 128)
    positions = {record["section_seq"]: index for index, record in enumerate(sections)}
    _require(all(earlier["section_seq"] < later["section_seq"] for earlier, later in zip(sections, sections[1:])),
             "out-of-order worker sections")
    previous = 0
    for seq, before, after in records:
        _require(seq in positions and seq > previous, "unknown or repeated section")
        index = positions[seq]
        locked = sections[index]["locked_at_ns"]
        _require(locked <= before <= after and after - locked >= _BUDGET_NS, "invalid release bounds")
        if index + 1 < len(sections):
            _require(after <= sections[index + 1]["before_lock_ns"], "release after next attempt")
        holds.append((row["pane_id"], locked, before, after))
        previous = seq
    if not row["dropped"]:
        return None
    # The worker never overwrites a candidate. All capacity drops must fit after its last
    # retained candidate, whose acquisition is a conservative lower bound on the lost suffix.
    _require(len(records) == 128 and row["dropped"] <= len(sections) - positions[previous] - 1,
             "unexplained worker loss")
    return sections[positions[previous]]["locked_at_ns"]


def _read(take: dict, digest: str, lines: Iterable[str]) -> tuple[list, list, int, int | None]:
    # Only the harness knows the sidecar digest and run nonce. Its binding and the App's
    # detached rows must name the same process, transfer and epoch-relative take clock.
    common = dict(schema=1, pid=take["clock"]["pid"], take_seq=take["take_seq"], taken_at_ns=take["taken_at_ns"])
    expected = dict(common, kind="binding", phase_index=take["phase_index"], phase_name="typing",
                    run_nonce=take["run_nonce"], harness_hash=take["harness_hash"], sha256=digest)
    panes = {pane["pane_id"]: pane for pane in take["panes"]}
    _require(0 < len(panes) <= 32, "pane limit")
    seen = set()
    holds = []
    misses = []
    cutoffs = []
    dropped = 0
    count = 0
    for line in lines:
        if _MARKER not in line:
            continue
        count += 1
        _require(count <= 3 * 34 and len(line) <= 65536, "diagnostic log limit")
        row = json.loads(line.partition(_MARKER)[2], object_pairs_hook=_unique)
        _require(isinstance(row, dict) and all(_unsigned(row.get(key)) for key in common), "bad header")
        if row["take_seq"] != take["take_seq"]:
            continue
        _require(all(row[key] == value for key, value in common.items()), "unbound release row")
        kind = row.get("kind")
        if kind == "binding":
            _require(_unsigned(row.get("phase_index")) and row == expected, "binding mismatch")
            identity = kind
        elif kind == "worker":
            _require(set(row) == set(common) | {"kind", "pane_id", "checked", "dropped", "records"}, "worker fields")
            identity = row["pane_id"]
            _require(_unsigned(identity) and identity in panes and identity not in seen, "unknown or duplicate pane")
            cutoff = _worker(row, panes[identity]["records"], holds)
            if cutoff is not None:
                cutoffs.append(cutoff)
                dropped += row["dropped"]
        elif kind == "ui":
            _require(set(row) == set(common) | {"kind", "dropped", "records"}, "UI fields")
            _require(row["dropped"] == 0, "dropped UI records")
            identity = kind
            previous = 0
            batch = take["spans"]
            for seq, pane, start, deadline, end, subtype in _rows(row, 6, 256):
                _require(batch["prev_next_collection_seq"] <= seq < batch["next_collection_seq"] and seq > previous
                         and pane in panes, "invalid miss identity")
                _require(subtype < len(_KINDS) and start <= end and deadline <= end
                         and (start >= deadline if subtype == 0 else start < deadline), "invalid attempt bounds")
                misses.append((pane, start, deadline, end, subtype))
                previous = seq
        else:
            raise ValueError("unknown release record")
        _require(identity not in seen, "duplicate release row")
        seen.add(identity)
    _require(seen == set(panes) | {"binding", "ui"}, "missing release rows")
    return holds, misses, dropped, min(cutoffs, default=None)


def _window(window: dict, holds: list, misses: list, cutoff: int | None, sections: dict) -> dict:
    left, right = window["start_ns"], window["end_ns"]
    bounds = dict(start_ns=left, end_ns=right)
    if window["verdict"] != "complete":
        return dict(bounds, status="incomplete", reason=window["reason"])
    if cutoff is not None and right >= cutoff:
        return dict(bounds, status="incomplete", reason="worker candidate capacity reached")

    def crosses(start: int, end: int) -> bool:
        return start < left <= end or start <= right < end

    # Check incoming as well as outgoing edges before filtering by acquisition time.
    if any(crosses(locked, after) for _, locked, _, after in holds) or any(
            crosses(start, end) for _, start, _, end, _ in misses):
        return dict(bounds, status="incomplete", reason="release or attempt crosses an edge")
    attempts = {kind: 0 for kind in _KINDS}
    long_overlaps = uncertain_overlaps = long_covering_deadline = worker_turnover = 0
    local = [entry for entry in holds if left <= entry[1] < right]
    for pane, start, deadline, end, subtype in misses:
        if not left <= start < right:
            continue
        attempts[_KINDS[subtype]] += 1
        if subtype == 0:
            # The pane was never probed, so there was no attempt to overlap.
            continue
        # V1 validates sequential worker clocks and _worker checks storage order. Two acquisitions
        # fully inside the remaining budget imply an intervening release, not a runnable UI thread.
        records = sections[pane]
        second = bisect_right(records, start, key=itemgetter("before_lock_ns")) + 1
        if second < len(records) and records[second]["locked_at_ns"] < deadline:
            worker_turnover += 1
        possible = False
        for owner, locked, before, after in local:
            if owner != pane or locked >= end or after <= start:
                continue
            if before - locked >= _BUDGET_NS and before > start:
                long_overlaps += 1
                # Same-pane sections are sequential. Only the first overlapping long section
                # can cover the start; the probe may have less than the full collection budget.
                long_covering_deadline += int(locked <= start and before >= deadline)
                break
            possible = True
        else:
            uncertain_overlaps += int(possible)
    return dict(bounds, status="observed", attempts=attempts, candidates=len(local), long_overlaps=long_overlaps,
                long_covering_deadline=long_covering_deadline, uncertain_overlaps=uncertain_overlaps,
                worker_turnover=worker_turnover)


def release_report(take: dict, report: dict, digest: str, lines: Iterable[str]) -> dict:
    """Only positive overlap is evidence. A missing row, a gap or no match never assigns a cause."""
    try:
        holds, misses, dropped, cutoff = _read(take, digest, lines)
        sections = {pane["pane_id"]: pane["records"] for pane in take["panes"]}
        windows = [_window(window, holds, misses, cutoff, sections) for window in report["windows"]]
    except (ValueError, KeyError, TypeError, RecursionError, OSError) as error:
        return {"schema": 1, "status": "unavailable", "reason": str(error) if type(error) is ValueError else "invalid log"}
    covered = sum(window["end_ns"] - window["start_ns"] for window in windows if window["status"] == "observed")
    return dict(schema=1, status="observed" if covered else "incomplete", run_nonce=take["run_nonce"],
                harness_hash=take["harness_hash"], take_seq=take["take_seq"], phase_index=take["phase_index"],
                sha256=digest, covered_ns=covered, duration_ns=report["duration_ns"], windows=windows,
                worker_dropped=dropped, worker_cutoff_ns=cutoff,
                scope="Only retained worker candidates reaching 2 ms at the upper bound; overlap is not causation.")
