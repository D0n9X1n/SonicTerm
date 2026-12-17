"""Linux short comparison receipts shared by live and downloaded runs."""

from __future__ import annotations

import sys

import perf_font_diagnostics
from perf_latency_schema import _is_int, _is_number


MEASURED = {"S2": ("typing",), "S3": ("flood",), "S7": ("print", "scroll")}


def _finite_nonnegative(value: object) -> bool:
    # JSON integers can exceed the float range; converting those with math.isfinite would raise.
    return _is_number(value) and 0 <= value <= sys.float_info.max


def _positive(value: object) -> bool:
    return _is_int(value) and value > 0


def _text(value: object) -> bool:
    return isinstance(value, str) and bool(value.strip())


def _typing_ok(latency: object) -> bool:
    """Recompute credits from injections. Coverage thresholds belong to the comparison, not the schema."""
    if not isinstance(latency, dict) or not isinstance(latency.get("samples"), list) \
            or len(latency["samples"]) != 200 or not _is_int(latency.get("total")) or latency["total"] != 200:
        return False
    credits = 0
    for sample in latency["samples"]:
        if not isinstance(sample, dict) or "latency_ms" not in sample or not _finite_nonnegative(sample.get("inject_unix_s")):
            return False
        credited = sample["latency_ms"] is not None
        if sample.get("attributed") is not credited or not _text(sample.get("reason")) \
                or (sample["reason"] == "credited") != credited or (credited and not _finite_nonnegative(sample["latency_ms"])):
            return False
        credits += credited
    return (_positive(latency.get("attributed")) and latency["attributed"] == credits
            and _finite_nonnegative(latency.get("coverage")) and latency["coverage"] == credits / 200)


def _delivery_problems(data: dict, linux: dict, scenario: str, columns: int) -> list[str]:
    """Only presentations in the named workload phases can prove delivery."""
    phases, baselines = data.get("phases"), linux.get("phase_start_seq")
    required = MEASURED[scenario]
    if not isinstance(phases, list) or not all(isinstance(phase, dict) for phase in phases) \
            or not isinstance(baselines, dict) or set(baselines) != set(required):
        return ["Linux measured phases or phase_start_seq missing or malformed"]
    for phase in phases:
        for key in ("cpu_user_s", "cpu_system_s", "start_unix_s", "end_unix_s"):
            if not _finite_nonnegative(phase.get(key)):
                return [f"Linux phase {phase.get('name')!r} lacks finite nonnegative {key}"]
        if phase["end_unix_s"] < phase["start_unix_s"]:
            return [f"Linux phase {phase.get('name')!r} ends before it starts"]
    measured = [phase for phase in phases if phase.get("name") in required]
    if tuple(phase["name"] for phase in measured) != required:
        return [f"Linux {scenario} needs exactly the measured phases {required} in order"]
    previous = 0
    for phase in measured:
        name = phase["name"]
        start, first, last = baselines[name], phase.get("first_present_seq"), phase.get("last_present_seq")
        if not (all(_is_int(value) for value in (start, first, last)) and previous <= start < first <= last
                and _positive(phase.get("presented_frames")) and "present_missing" not in phase):
            return [f"Linux {name} lacks a fresh presentation after phase_start_seq"]
        previous = last
    if scenario == "S2" and not _typing_ok(data.get("latency")):
        return ["Linux typing latency must reconcile all 200 samples, credits and coverage"]
    if scenario == "S3":
        flood, throughput = linux.get("flood"), data.get("throughput")
        # Each 127-column fixture line wraps on the actual measured grid, between the ready and sentinel rows.
        rows = 200000 + 40960 * ((127 + columns - 1) // columns)
        if not (isinstance(flood, dict) and flood.get("verified") is True and _is_int(flood.get("ready_row"))
                and flood["ready_row"] >= 0 and _is_int(flood.get("sentinel_row"))
                and flood["sentinel_row"] - flood["ready_row"] - 1 == rows):
            return [f"Linux flood lacks verified delivery of {rows} grid rows"]
        if not (isinstance(throughput, dict) and _is_int(throughput.get("bytes")) and throughput["bytes"] == 5642880
                and _finite_nonnegative(throughput.get("seconds")) and throughput["seconds"] > 0):
            return ["Linux flood needs 5642880 throughput bytes and positive seconds"]
    if scenario == "S7":
        scroll = linux.get("scroll")
        if not (isinstance(scroll, dict) and _is_int(scroll.get("history_seq")) and _is_int(scroll.get("live_seq"))
                and first <= scroll["history_seq"] < scroll["live_seq"] <= last
                and _positive(data.get("scrollback_rows_retained"))):
            return ["Linux scroll needs retained rows and history then live presentations within scroll"]
    return []


def result_problems(data: dict, scope: tuple[str, str] | None) -> list[str]:
    """Additional evidence required only for a Linux report claiming success."""
    scenario, variant = data.get("scenario"), data.get("variant")
    if not isinstance(scenario, str) or scenario not in MEASURED or variant != "default" \
            or (scope is not None and scope != (scenario, variant)):
        return ["Linux requires the requested S2, S3 or S7 default scenario"]
    if not (data.get("short") is True and data.get("managed") is True and data.get("laps") is False
            and data.get("alloc_counting") is False and data.get("frame_counters") in ("off", "unsupported")
            and data.get("finish_session_settled") is True and data.get("window_path") == "production"):
        return ["Linux needs a settled, managed short production run without laps, allocations or counters"]
    grid, monitor, presenter = data.get("grid"), data.get("monitor"), data.get("presenter")
    if not isinstance(grid, dict) or not _positive(grid.get("cols")) or not _positive(grid.get("rows")):
        return ["Linux grid needs positive integer cols and rows"]
    if not (isinstance(monitor, dict) and _text(monitor.get("name")) and _finite_nonnegative(monitor.get("scale_factor"))
            and monitor["scale_factor"] == 1):
        return ["Linux needs a named monitor at scale 1"]
    if not (isinstance(presenter, dict) and presenter.get("software_rendering") is True
            and presenter.get("windows_gdi") is False):
        return ["Linux presenter must use software rendering without GDI"]
    linux = data.get("linux")
    if not isinstance(linux, dict) or not isinstance(linux.get("window"), dict):
        return ["Linux window evidence missing"]
    window = linux["window"]
    if not (_positive(window.get("pid")) and _positive(window.get("xid")) and _text(window.get("display"))
            and _positive(data.get("harness_pid")) and window["pid"] == data["harness_pid"]):
        return ["Linux window pid, xid or display missing or inconsistent with harness_pid"]
    if not (_is_int(linux.get("go_ns")) and _is_int(linux.get("end_ns")) and 0 <= linux["go_ns"] < linux["end_ns"]):
        return ["Linux needs a monotonic GO to end interval"]
    if linux.get("native_focused_at_go") is not True or linux.get("has_focus_at_go") is not True \
            or linux.get("focus_lost") is not False:
        return ["Linux needs native and app focus at GO without focus loss"]
    return _delivery_problems(data, linux, scenario, grid["cols"])


def attempt_problems(result: dict, outcome: dict, focus, cleanup: dict, icd: str | None) -> list[str]:
    """Bind a schema-checked result to the measured process, judged X11 samples, cleanup and renderer."""
    problems = []
    if not _positive(outcome.get("harness_pid")) or outcome["harness_pid"] != result.get("harness_pid"):
        problems.append("Linux outcome harness_pid differs from the measurement window's pid")
    if focus.judged is not True or focus.theft is not False or focus.failed or focus.problems:
        problems.append("Linux X11 focus unproven or lost during measurement")
    if not isinstance(cleanup, dict) or cleanup.get("settled") is not True or cleanup.get("problems") != [] \
            or cleanup.get("survivors") != []:
        problems.append("Linux cleanup unsettled or reports problems or survivors")
    if not perf_font_diagnostics.linux_lavapipe(outcome.get("renderer"), icd):
        problems.append("Linux requires a Vulkan CPU software adapter under the forced Mesa lavapipe ICD")
    return problems
