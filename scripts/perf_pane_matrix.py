"""Offline pane matrix, schema 1. No workflow selection, artifact discovery or ordinary profile admission.

Supply trusted {platform: identity} separately from decoded receipts; reject duplicate JSON keys
when decoding. Identity binds base_sha, head_sha, harness_hash, run_id, run_attempt, platform and
backend. All platforms must share one run and attempt. Each supplies a list of {cell: 'panes:load',
trials: [...]}. Each trial repeats identity, cell, one-based slot in ORDER, side, measured sha and
SETTINGS, with status, exit_code, cleanup, cpu_s and peak_rss_bytes. Linux also supplies the owned
display and focus receipts.

Role order is layout order; foreground is role 1 for a split, 0 otherwise. Each role records its
pane ID, cols/rows, alive/loaded flags, parsed load_bytes (excluding echo), progress_ns advances
and max_gap_ns over [go_ns, end_ns], the workload interval, not process lifetime. In that clock,
window-input samples bind sequential index, pane, input and inject_ns to the matching PTY echo
and presented revision. The trusted slot side fixes proof_source and every credited present.source:
legacy-guarded on the pinned base, committed on the head. Omissions retain the injection and reason,
with null echo and present.
The producer reports credited, omitted, p95_ns and p99_ns except for S3, which has no typing.

Malformed or incomplete evidence raises ValueError, never a partial verdict. A comparable cell returns
base/head metric summaries (median, minimum, maximum, runs), failed metric names and a pass bit.
"""

from __future__ import annotations

from dataclasses import asdict
from fractions import Fraction
import re
import sys

import perf_linux_focus
import perf_linux_validation
import perf_metrics
import perf_sets
import perf_statistics
from perf_guard_release import _require, _unsigned
from perf_latency_schema import _is_number


BASE_SHA = "21ab89c918ee73d1e8cf8426e62b000ffba46f90"
BACKENDS = {"macos": "metal", "windows": "software", "linux": "lavapipe"}
CELLS = tuple(f"{panes}:{load}" for panes in (1, 2, 4, 8, 16, 32)
              for load in ("quiet", "one", "multiple", "all")
              if panes > {"quiet": 0, "one": 1, "multiple": 2, "all": 0}[load]) + ("1:control-S2", "1:control-S3")
SETTINGS = dict(short=False, counters=False, laps=False, alloc=False, managed=True, runs=3)
# Three accepted runs a side consume the first six slots of the comparison scheduler.
ORDER = perf_statistics.AbbaSchedule.PATTERN + perf_statistics.AbbaSchedule.PATTERN[:2]
PROOF_SOURCE = {"base": "legacy-guarded", "head": "committed"}
SYMBOLS = "abcdefghijklmnopqrstuvwxyz0123456789"
OMISSIONS = ("lock-busy", "echo-during-frame", "revision-changed", "no-candidate")
SECOND_NS = 1_000_000_000
# The full S3 workload delivers two bytes per line plus the bulk fixture.
FLOOD_BYTES = 2 * 2_000_000 + (50 << 20)


def _positive(value: object) -> bool:
    return _unsigned(value) and value > 0


def _identity(expected: dict) -> None:
    """Check the caller's metadata too: two identical malformed identities are not evidence."""
    _require(isinstance(expected, dict) and set(expected) == {
        "base_sha", "head_sha", "harness_hash", "run_id", "run_attempt", "platform", "backend"}, "missing or extra identity fields")
    for key, pattern in (("head_sha", "[0-9a-f]{40}"), ("harness_hash", "[0-9a-f]{64}"), ("run_id", "[1-9][0-9]*")):
        _require(isinstance(expected[key], str) and re.fullmatch(pattern, expected[key]) is not None, f"invalid {key}")
    platform = expected["platform"]
    _require(expected["base_sha"] == BASE_SHA and expected["head_sha"] != BASE_SHA and _positive(expected["run_attempt"])
             and isinstance(platform, str) and platform in BACKENDS and expected["backend"] == BACKENDS[platform],
             "invalid base, head, attempt or platform/backend")


def _matches(actual: object, expected: dict) -> bool:
    # JSON booleans must not impersonate numeric slots or settings.
    return isinstance(actual, dict) and actual == expected and all(type(actual[key]) is type(value)
                                                                 for key, value in expected.items())


def _linux(record: dict) -> tuple:
    """Rejudge the private display and measured focus interval; never use a supplied focus verdict."""
    receipt = record.get("linux")
    _require(isinstance(receipt, dict) and isinstance(receipt.get("window"), dict), "missing Linux window")
    window = receipt["window"]
    pids = [receipt.get(key) for key in ("xvfb_pid", "wm_pid", "harness_pid")]
    _require(all(_positive(pid) for pid in pids) and len(set(pids)) == 3 and receipt.get("settled") is True
             and receipt.get("problems") == [] and window.get("display") == receipt.get("display")
             and window.get("pid") == receipt["harness_pid"] and _is_number(receipt.get("scale")) and receipt["scale"] == 1
             and receipt.get("native_focused_at_go") is True and receipt.get("has_focus_at_go") is True
             and receipt.get("focus_lost") is False, "invalid Linux display, focus or teardown")
    focus = perf_linux_focus.judge_x11(receipt.get("samples"), window, record["go_ns"], record["end_ns"])
    problems = perf_linux_validation.attempt_problems(receipt, receipt, focus, record["cleanup"], receipt.get("icd"))
    _require(not problems, "; ".join(problems))
    # Each private X server can get a different number. The forced ICD and actual adapter must still match.
    return receipt["icd"], perf_sets.renderer_identity(receipt["renderer"])


def _roles(record: dict, count: int, load: str) -> tuple[tuple, int, int]:
    """Return measured grids, foreground pane and delivered load bytes, excluding the typing echo."""
    roles = record.get("roles")
    foreground = 1 if count > 1 else 0
    _require(isinstance(roles, list) and len(roles) == count and _unsigned(record.get("foreground"))
             and record["foreground"] == foreground, "wrong roles or foreground")
    background = [role for role in range(count) if role != foreground]
    writers = {"quiet": [], "one": background[:1], "multiple": background[:2], "all": range(count),
               "control-S2": [], "control-S3": [0]}[load]
    panes, grids, delivered = set(), [], 0
    for index, role in enumerate(roles):
        _require(isinstance(role, dict) and _unsigned(role.get("role")) and role["role"] == index
                 and _positive(role.get("pane")) and role["pane"] not in panes and role.get("alive") is True
                 and _positive(role.get("cols")) and _positive(role.get("rows")), f"invalid role or grid {index}")
        panes.add(role["pane"])
        grids.append((role["cols"], role["rows"]))
        active = index in writers
        _require(role.get("loaded") is active and _unsigned(role.get("load_bytes")) and "max_gap_ns" in role,
                 f"wrong load for role {index}")
        gap, progress = role["max_gap_ns"], role.get("progress_ns")
        if active:
            # Each recorded advance represents at least one new load byte. Count both unwatched edges too.
            _require(isinstance(progress, list) and 0 < len(progress) <= role["load_bytes"]
                     and _positive(gap) and gap <= SECOND_NS, f"stalled writer {index}")
            previous, longest = record["go_ns"], 0
            for stamp in progress:
                _require(_unsigned(stamp) and previous < stamp <= record["end_ns"], f"bad role {index} progress")
                longest = max(longest, stamp - previous)
                previous = stamp
            _require(max(longest, record["end_ns"] - previous) == gap, f"wrong role {index} gap")
            delivered += role["load_bytes"]
        else:
            _require(role["load_bytes"] == 0 and gap is None and progress == [], f"unexpected load for role {index}")
    if load == "control-S3":
        _require(delivered == FLOOD_BYTES, "incomplete full S3 flood")
    return tuple(grids), roles[foreground]["pane"], delivered


def _latency(record: dict, pane: int, count: int, proof: str) -> dict:
    """Reconstruct every credit from the foreground input, echo and frame, never from reported percentiles."""
    samples = record.get("samples")
    _require(isinstance(samples, list) and len(samples) == count, f"expected {count} inputs")
    previous = record["go_ns"] - 1
    last_seq = last_revision = 0
    latencies = []
    for index, sample in enumerate(samples):
        character = SYMBOLS[index % len(SYMBOLS)]
        _require(isinstance(sample, dict) and _unsigned(sample.get("index")) and sample["index"] == index
                 and _positive(sample.get("pane")) and sample["pane"] == pane and sample.get("input") == character
                 and sample.get("route") == "window-input"
                 and _unsigned(sample.get("inject_ns")) and previous < sample["inject_ns"] < record["end_ns"]
                 and "echo" in sample and "present" in sample, f"invalid input {index}")
        injected = sample["inject_ns"]
        echo, present = sample["echo"], sample["present"]
        if sample.get("reason") in OMISSIONS:
            _require(echo is None and present is None, f"conflicting omission {index}")
            previous = injected
            continue
        _require(sample.get("reason") == "credited" and all(
            isinstance(event, dict) and _unsigned(event.get("index")) and event["index"] == index
            and _positive(event.get("pane")) and event["pane"] == pane and _positive(event.get("revision"))
            and _unsigned(event.get("time_ns")) for event in (echo, present)), f"invalid echo or present {index}")
        # An echo first seen during dispatch cannot prove what that frame presented.
        _require(echo.get("source") == "pty" and echo.get("character") == character
                 and present.get("source") == proof and last_revision < echo["revision"] == present["revision"]
                 and _positive(present.get("seq")) and present["seq"] > last_seq and _unsigned(present.get("start_ns"))
                 and injected < echo["time_ns"] <= present["start_ns"] <= present["time_ns"] <= record["end_ns"],
                 f"stale or wrong frame {index}")
        previous, last_seq, last_revision = present["time_ns"], present["seq"], echo["revision"]
        latencies.append(previous - injected)
    credited = len(latencies)
    _require(_unsigned(record.get("credited")) and record["credited"] == credited and _unsigned(record.get("omitted"))
             and record["omitted"] == count - credited and credited * 100 >= 80 * count, "invalid trial coverage")
    metrics = {"credited": credited, "omitted": count - credited}
    for percent in (95, 99):
        key = f"p{percent}_ns"
        metrics[key] = perf_statistics.nearest_rank(latencies, percent)
        _require(_positive(record.get(key)) and record[key] == metrics[key], f"incorrect {key}")
    return metrics


def validate_trial(record: dict, expected: dict, cell: str, slot: int) -> dict:
    """Check a decoded receipt against a trusted identity, layout and slot. Return verified trial metrics."""
    _identity(expected)
    _require(cell in CELLS and _positive(slot) and slot <= len(ORDER), "invalid expected cell or slot")
    side = ORDER[slot - 1]
    _require(isinstance(record, dict) and _matches(record.get("identity"), expected) and record.get("cell") == cell
             and _positive(record.get("slot")) and record["slot"] == slot and record.get("side") == side
             and record.get("sha") == expected[side + "_sha"], f"{cell} slot {slot}: stale or mismatched identity")
    result = measured_facts(record, cell, side)
    result["display"] = _linux(record) if expected["platform"] == "linux" else None
    return result


def measured_facts(record: dict, cell: str, side: str) -> dict:
    """Check the workload immediately; display teardown can be proven only after the last trial."""
    _require(_positive(record.get("schema_version")) and record["schema_version"] == 1
             and _matches(record.get("settings"), SETTINGS) and record.get("status") == "valid"
             and _unsigned(record.get("exit_code")) and record["exit_code"] == 0, "invalid trial settings or status")
    _require(record.get("proof_source") == PROOF_SOURCE[side], "wrong presentation proof source")
    cleanup = record.get("cleanup")
    _require(isinstance(cleanup, dict) and cleanup.get("settled") is True and cleanup.get("problems") == []
             and cleanup.get("survivors") == [], "unsettled trial cleanup")
    _require(_unsigned(record.get("go_ns")) and _unsigned(record.get("end_ns")) and record["go_ns"] < record["end_ns"]
             and _is_number(record.get("cpu_s")) and 0 < record["cpu_s"] <= sys.float_info.max
             and _positive(record.get("peak_rss_bytes")), "invalid interval, CPU or peak RSS")
    count, load = cell.split(":")
    grids, pane, delivered = _roles(record, int(count), load)
    result = dict(grids=grids, cpu_s=record["cpu_s"], peak_rss_bytes=record["peak_rss_bytes"])
    if load == "control-S3":
        _require(record.get("samples") == [] and not {"credited", "omitted", "p95_ns", "p99_ns"}.intersection(record),
                 "unexpected S3 latency data")
    else:
        result.update(_latency(record, pane, 200 if load == "control-S2" else 600, PROOF_SOURCE[side]))
    if delivered:
        # The median and the 98% gate need the exact byte/time ratio, not its rounded display value.
        result["throughput_bps"] = Fraction(delivered * SECOND_NS, record["end_ns"] - record["go_ns"])
        # Scale the verified bytes first: multiplying finite process seconds can overflow before division.
        cpu_s_per_mb = record["cpu_s"] / (delivered / 1_000_000)
        if 0 < cpu_s_per_mb <= sys.float_info.max:
            result["cpu_s_per_mb"] = cpu_s_per_mb
    return result


def _physical(record: dict, cell: str) -> dict:
    """Only an externally bound quiet endpoint or a settled, finite S3 control has a memory reading."""
    count, load = cell.split(":")
    trace = record.get("efficiency")
    phase = "typing" if load == "quiet" else "flood"
    if (load not in ("quiet", "control-S3") or record["identity"]["platform"] != "macos"
            or not perf_metrics.bound_efficiency(trace, record.get("harness_pid"), record.get("harness_start"),
                                                 phase, int(count), True)
            or trace["panes"] != [role["pane"] for role in record["roles"]]):
        return {}
    if load == "quiet":
        return {"end_bytes": trace["end_bytes"]} if _positive(trace.get("end_bytes")) else {}
    return {name if name.endswith("pct") else name + "_bytes": value
            for name, value in perf_metrics.footprint_values(trace, False).items()}


def marginal_bytes(small: list, large: list, expected: dict, panes: int) -> dict:
    """Pair adjacent quiet slots on one revision and attempt. An absent trial never shrinks the sample."""
    if expected.get("platform") != "macos" or not _positive(panes) or panes not in (1, 2, 4, 8, 16):
        return {}
    lower, upper = f"{panes}:quiet", f"{panes * 2}:quiet"
    try:
        _summaries(small, expected, lower)
        _summaries(large, expected, upper)
    except ValueError:
        return {}
    values = {"base": [], "head": []}
    for side, first, second in zip(ORDER, small, large):
        low = _physical(first, lower).get("end_bytes")
        high = _physical(second, upper).get("end_bytes")
        if low is None or high is None or (first["harness_pid"], first["harness_start"]) == (
                second["harness_pid"], second["harness_start"]):
            continue
        values[side].append((high - low) / panes)
    return {side: asdict(perf_statistics.run_summary(samples)) for side, samples in values.items() if len(samples) == 3}


def _summaries(records: list, expected: dict, cell: str) -> tuple[dict, tuple]:
    """Exactly three comparable trials per side. Pair coverage by side ordinal, not by pooled samples."""
    _require(isinstance(records, list) and len(records) == len(ORDER), f"{cell}: need six interleaved trials")
    sides = {"base": [], "head": []}
    reference = None
    previous = 0
    for slot, record in enumerate(records, 1):
        metrics = validate_trial(record, expected, cell, slot)
        layout = metrics.pop("grids"), metrics.pop("display")
        _require(reference is None or layout == reference, f"{cell}: grid or display mismatch")
        reference = layout
        _require(previous <= record["go_ns"], f"{cell}: overlapping or reordered trials")
        previous = record["end_ns"]
        metrics.update({"phys_footprint_" + key: value for key, value in _physical(record, cell).items()})
        sides[ORDER[slot - 1]].append(metrics)
    for base, head in zip(sides["base"], sides["head"]):
        if "credited" in base:
            total = base["credited"] + base["omitted"]
            _require(perf_metrics.latency_acceptance((base["credited"], total), (head["credited"], total)),
                     f"{cell}: paired coverage gap")
    # Never summarize just the representable ratios. All raw metrics remain mandatory.
    return {side: {key: asdict(perf_statistics.run_summary(item[key] for item in trials)) for key in trials[0]
                   if all(key in item for item in trials)}
            for side, trials in sides.items()}, reference


def compare_cell(records: list, expected: dict, cell: str, *, quiet: list | None = None) -> dict:
    """Apply strict median gates. Every loaded typing cell needs its platform's same-layout quiet trials."""
    summaries, layout = _summaries(records, expected, cell)
    base, head = summaries["base"], summaries["head"]
    failures = []
    limits = {"cpu_s": 105, "peak_rss_bytes": 110}
    if cell.startswith("1:"):
        if "p95_ns" in head:
            limits.update(p95_ns=102, p99_ns=102)
        if "throughput_bps" in head:
            limits["throughput_bps"] = 98
    for key, percent in limits.items():
        # Compare decimal CPU seconds without rounding the inclusive threshold to a binary float.
        measured = Fraction(str(head[key]["median"])) * 100
        limit = Fraction(str(base[key]["median"])) * percent
        if (measured < limit if key == "throughput_bps" else measured > limit):
            failures.append(key)
    if expected["platform"] == "macos" and cell.startswith("32:"):
        for key, limit_ns in (("p95_ns", 18_000_000), ("p99_ns", 33_000_000)):
            if head[key]["median"] > limit_ns:
                failures.append(key)
    diagnostics = {}
    panes, load = cell.split(":")
    if load in ("one", "multiple", "all"):
        reference, quiet_layout = _summaries(quiet, expected, f"{panes}:quiet")
        _require(layout == quiet_layout, "quiet and loaded grids or renderers differ")
        loaded_ns = head["p95_ns"]["median"]
        quiet_ns = reference["head"]["p95_ns"]["median"]
        if loaded_ns * 100 > quiet_ns * 115:
            failures.append("loaded_p95_ns")
        # Both medians are positive verified nanoseconds. Only the display uses the percentage.
        diagnostics["loaded_p95_change_pct"] = (loaded_ns - quiet_ns) * 100 / quiet_ns
        if load in ("one", "multiple"):
            # Duplex also loads the foreground and therefore cannot isolate background work.
            for percentile in ("p95", "p99"):
                key = percentile + "_ns"
                diagnostics[f"isolation_{percentile}_ratio"] = {
                    side: summary[key]["median"] / reference[side][key]["median"]
                    for side, summary in summaries.items()}
    # Convert only the report values, after every gate, so callers can serialize the verdict directly.
    for summary in summaries.values():
        if "throughput_bps" in summary:
            for key in ("median", "minimum", "maximum"):
                summary["throughput_bps"][key] = float(summary["throughput_bps"][key])
    return dict(**summaries, **diagnostics, passed=not failures, failures=failures)


def efficiency_rows(entries: list, identity: dict, reports: dict | None = None) -> list[list[str]]:
    """Render the same diagnostics in a single-count comparison and the cross-count aggregate."""
    platform = identity["platform"]
    cells = {entry["cell"]: entry["trials"] for entry in entries}
    rows = []

    def add(cell, name, readings):
        def value(side):
            reading = readings.get(side)
            if reading is None:
                return "n/a"
            if isinstance(reading, dict):
                return f"{reading['median']:.2f} [{reading['minimum']:.2f}, {reading['maximum']:.2f}]"
            return f"{reading:.4f}"
        rows.append([platform, cell, name, value("base"), value("head"), "INFO"])

    for cell, trials in cells.items():
        count, load = cell.split(":")
        if reports is None:
            try:
                report = compare_cell(trials, identity, cell, quiet=cells.get(count + ":quiet"))
            except ValueError:
                # A standalone loaded cell may lack its quiet companion. Keep raw CPU rows independent.
                report, _ = _summaries(trials, identity, cell)
        else:
            report = reports.get(f"{platform}:{cell}")
            if not report:
                continue
        if load in ("one", "multiple"):
            for name in ("isolation_p95_ratio", "isolation_p99_ratio"):
                add(cell, name, report.get(name, {}))
        if reports is None and load not in ("quiet", "control-S2"):
            add(cell, "cpu_s_per_mb", {side: report[side].get("cpu_s_per_mb") for side in ("base", "head")})
        if platform != "macos":
            continue
        if load in ("quiet", "control-S3"):
            names = ("end_bytes",) if load == "quiet" else (
                "pre_bytes", "peak_bytes", "end_bytes", "idle_bytes", "recovered_bytes", "recovered_pct")
            for suffix in names:
                name = "phys_footprint_" + suffix
                add(cell, name, {side: report[side].get(name) for side in ("base", "head")})
        if load == "quiet" and int(count) > 1 and reports is not None:
            smaller = int(count) // 2
            lower = f"{smaller}:quiet"
            values = marginal_bytes(cells.get(lower), trials, identity, smaller)
            add(f"{smaller}→{count}", "marginal_phys_footprint_bytes_per_pane", values)
    return rows


def validate_inventory(inventory: dict, expected: dict) -> dict:
    """Require all 63 workload cells and six controls before issuing a matrix verdict."""
    _require(isinstance(inventory, dict) and isinstance(expected, dict) and set(inventory) == set(expected) == set(BACKENDS),
             "need all three platforms")
    reports = {}
    for platform in BACKENDS:
        identity = expected[platform]
        _identity(identity)
        shared = ("head_sha", "harness_hash", "run_id", "run_attempt")
        _require(identity["platform"] == platform and all(identity[key] == expected["macos"][key] for key in shared),
                 "mixed matrix identities")
        entries = inventory[platform]
        _require(isinstance(entries, list) and len(entries) == len(CELLS), f"{platform}: incomplete matrix")
        cells = {}
        for entry in entries:
            _require(isinstance(entry, dict) and entry.get("cell") in CELLS and entry["cell"] not in cells
                     and "trials" in entry, f"{platform}: unknown or duplicate cell")
            cells[entry["cell"]] = entry["trials"]
        for cell in CELLS:
            quiet = cells[cell.split(":")[0] + ":quiet"]
            reports[f"{platform}:{cell}"] = compare_cell(cells[cell], identity, cell, quiet=quiet)
    return dict(cells=reports, passed=all(report["passed"] for report in reports.values()))
