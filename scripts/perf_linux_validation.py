"""What a Linux comparison may ask for, and what a valid Linux run must record."""

from __future__ import annotations

import argparse
from typing import Mapping

import perf_focus
import perf_latency_schema


# The scenarios probe_linux.rs admits from the comparison: each one's default variant, short.
SCENARIOS = ("S1", "S2", "S3", "S10", "S12", "S13")
FOCUS_NOTE = "no front application is sampled on Linux; the harness checked its window's native X11 focus itself"


def request_problem(args: argparse.Namespace) -> str | None:
    """Why the harness would refuse a comparison on Linux, before either ref is built; None when it runs."""
    unknown = [value for value in args.scenario or ["all"] if value.removesuffix("/default") not in SCENARIOS]
    if unknown:
        return (f"Linux compares only the default variants of {', '.join(SCENARIOS)}; name them with --scenario, "
                f"not {', '.join(unknown)}")
    if not args.short:
        return "Linux compares only short runs; pass --short"
    if args.laps or args.laps_scenario or args.counters or args.counters_scenario or args.alloc:
        return "Linux runs no laps, counters or allocation set"
    return None


def _positive(value: object) -> bool:
    return perf_latency_schema._is_int(value) and value > 0


def focus_verdict(result: Mapping | None) -> perf_focus.FocusVerdict:
    """The run's focus safety from the harness's own X11 record: focused at GO and never lost before the end.

    The harness itself ends a run that breaks it as invalid, with the reason, so nothing is a problem here.
    """
    linux = (result or {}).get("linux")
    held = (isinstance(linux, Mapping) and linux.get("native_focused_at_go") is True
            and linux.get("has_focus_at_go") is True and linux.get("focus_lost") is False)
    return perf_focus.FocusVerdict(False, (), [], held)


def result_problems(result: Mapping) -> list[str]:
    """What a result that claims to be valid lacks as evidence of a measured X11 window drawn by software Vulkan."""
    problems = []
    if result.get("scenario") not in SCENARIOS or result.get("variant") != "default" or result.get("short") is not True:
        problems.append(f"Linux measures only the short default variants of {', '.join(SCENARIOS)}")
    presenter = result.get("presenter")
    if not (isinstance(presenter, Mapping) and presenter.get("software_rendering") is True
            and presenter.get("windows_gdi") is False):
        problems.append("a valid Linux result has no presenter that draws in software without GDI")
    if result.get("synthetic_occlusion") is True and result.get("scenario") != "S12":
        # Only S12 covers its window, so only there may the harness deliver an occlusion X11 did not report.
        problems.append("synthetic_occlusion is true outside S12")
    linux = result.get("linux")
    if not isinstance(linux, Mapping):
        return problems + ["a valid Linux result has no linux record"]
    window = linux.get("window")
    if not (isinstance(window, Mapping) and _positive(window.get("xid")) and _positive(window.get("pid"))
            and window["pid"] == result.get("harness_pid")):
        problems.append("linux.window does not name the harness's own X11 window")
    if linux.get("display_server") != "x11":
        problems.append(f"linux.display_server is {linux.get('display_server')!r}, not 'x11'")
    if linux.get("graphics_backend") != "Vulkan":
        problems.append(f"linux.graphics_backend is {linux.get('graphics_backend')!r}, not 'Vulkan'")
    if not (_positive(linux.get("go_ns")) and _positive(linux.get("end_ns")) and linux["go_ns"] < linux["end_ns"]):
        problems.append("linux needs a monotonic interval from GO to the end")
    if not focus_verdict(result).judged:
        problems.append("linux needs native X11 focus at GO that was never lost")
    return problems


def adapter_problem(renderer: Mapping | None) -> str | None:
    """Why the adapter the App logged is not the software Vulkan driver the display forces, or None."""
    if renderer is None:
        return "the App logged no `wgpu adapter selected` or `wgpu adapter reused` line, so the run's adapter is unknown"
    if (renderer.get("backend"), renderer.get("device_type"), renderer.get("software_rendering")) != ("Vulkan", "Cpu", True):
        return f"the run drew through {renderer.get('name')} ({renderer.get('backend')} {renderer.get('device_type')}), not software Vulkan"
    return None
