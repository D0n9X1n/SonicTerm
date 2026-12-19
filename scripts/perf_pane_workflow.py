"""Plan pane-count jobs and replay same-attempt receipts from the verified PR checkout."""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import sys

# Isolated Python deliberately omits the script directory. Import only from this checkout,
# never the current directory or a downloaded artifact.
if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))

import perf_harness_sources
import perf_pane_driver as driver
import perf_pane_matrix as matrix
import perf_settings
from perf_guard_release import _require


RUNNERS = {"macos": "macos-15", "windows": "windows-latest", "linux": "ubuntu-latest"}


def shards() -> list[dict]:
    """One sequential selection per hosted runner, keeping quiet and its loads together."""
    groups = {}
    for cell in matrix.CELLS:
        groups.setdefault(int(cell.partition(":")[0]), []).append(cell)
    return [dict(platform=platform, runner=runner, panes=panes,
                 selection=" ".join(f"--pane-matrix {cell}" for cell in cells))
            for panes, cells in groups.items() for platform, runner in RUNNERS.items()]


def identities(environ) -> dict:
    """Build independent expectations from plan outputs, the checkout and this attempt, never the upload."""
    digest = perf_harness_sources.tree_harness_hash(perf_settings.ROOT)
    attempt = environ.get("GITHUB_RUN_ATTEMPT", "")
    _require(digest == environ.get("HARNESS_HASH") and re.fullmatch(r"[1-9][0-9]*", attempt),
             "wrong checkout hash or run attempt")
    expected = {}
    for platform, backend in matrix.BACKENDS.items():
        identity = dict(base_sha=environ.get("BASE"), head_sha=environ.get("HEAD"), harness_hash=digest,
                        run_id=environ.get("GITHUB_RUN_ID"), run_attempt=int(attempt), platform=platform, backend=backend)
        matrix._identity(identity)
        expected[platform] = identity
    return expected


def _value(summary: dict) -> str:
    return f"{summary['median']} [{summary['minimum']}, {summary['maximum']}]"


def verdict(inventory: dict, expected: dict, problems: list[str]) -> tuple[bool, str]:
    """Only a complete inventory can pass. Salvage individual comparisons for diagnostics only."""
    try:
        result = matrix.validate_inventory(inventory, expected)
    except ValueError:
        result = dict(passed=False, cells={})
        for platform, entries in inventory.items():
            trials = {entry["cell"]: entry["trials"] for entry in entries}
            for cell, records in trials.items():
                quiet = trials.get(cell.partition(":")[0] + ":quiet")
                try:
                    result["cells"][f"{platform}:{cell}"] = matrix.compare_cell(records, expected[platform], cell, quiet=quiet)
                except ValueError:
                    # An incomparable cell has no trusted median, even if its native result claimed one.
                    continue
    passed = result["passed"] and not problems
    identity = expected["macos"]
    lines = [f"## Pane snapshot: {'PASS' if passed else 'FAIL'}", "",
             f"Run {identity['run_id']}, attempt {identity['run_attempt']}. "
             f"Base `{identity['base_sha']}`, head `{identity['head_sha']}`.",
             f"Harness `{identity['harness_hash']}`. Three trials per side. "
             "Both loaded p95 rows compare the foreground with the same-count quiet head, not the base. "
             "INFO rows are diagnostics, not gates. CPU per MB uses decimal MB of parsed load.", "",
             *(f"- {problem}" for problem in problems), "",
             "| Platform | Cell | Metric | Reference median [min, max] | Head median [min, max] | Verdict |",
             "|---|---|---|---:|---:|---|"]
    for platform in matrix.BACKENDS:
        for cell in matrix.CELLS:
            count, load = cell.split(":")
            report = result["cells"].get(f"{platform}:{cell}")
            metrics = ["cpu_s", "peak_rss_bytes"]
            if load != "control-S3":
                metrics.extend(("credited", "omitted", "p95_ns", "p99_ns"))
            if load not in ("quiet", "control-S2"):
                metrics.extend(("throughput_bps", "cpu_s_per_mb"))
            if load in ("one", "multiple", "all"):
                metrics.extend(("loaded_p95_ns", "loaded_p95_change_pct"))
            for metric in metrics:
                row = f"| {platform} | {cell} | {metric} |"
                if report is None:
                    lines.append(f"{row} — | — | MISSING |")
                    continue
                if metric == "loaded_p95_change_pct":
                    lines.append(f"{row} {count}:quiet head | {report[metric]:+.1f}% | INFO |")
                    continue
                if metric == "cpu_s_per_mb":
                    # An unrepresentable ratio on one side does not invalidate the other side or the raw gates.
                    state = "INFO" if metric in report["base"] and metric in report["head"] else "MISSING"
                    values = [_value(report[side][metric]) if metric in report[side] else "—" for side in ("base", "head")]
                    lines.append(f"{row} {values[0]} | {values[1]} | {state} |")
                    continue
                if metric == "loaded_p95_ns":
                    reference = result["cells"][f"{platform}:{count}:quiet"]["head"]["p95_ns"]
                    head = report["head"]["p95_ns"]
                else:
                    reference, head = report["base"][metric], report["head"][metric]
                state = "FAIL" if metric in report["failures"] else "OK"
                lines.append(f"{row} {_value(reference)} | {_value(head)} | {state} |")
    shards = [dict(entries=entries, identity=expected[platform]) for platform, entries in inventory.items()]
    diagnostics = driver.efficiency_table(shards, result["cells"])
    if diagnostics:
        lines.extend(("", diagnostics.rstrip()))
    return passed, "\n".join(lines)


def aggregate(folder: Path, expected: dict, measure: str, download: str) -> tuple[bool, str]:
    """Require the exact artifact set and successful jobs, replaying raw evidence even on partial failure."""
    problems = []
    if measure != "success":
        problems.append("One or more measurement jobs did not succeed.")
    if download != "success":
        problems.append("Artifact download did not succeed.")
    inventory = {platform: [] for platform in matrix.BACKENDS}
    remaining = set(folder.iterdir()) if folder.is_dir() and not folder.is_symlink() else set()
    for shard in shards():
        platform, panes = shard["platform"], shard["panes"]
        identity = expected[platform]
        artifact = folder / (f"pane-{identity['run_id']}-{identity['run_attempt']}-{identity['base_sha']}-"
                             f"{identity['head_sha']}-{platform}-{panes}")
        status = artifact / "job-status.txt"
        try:
            _require(artifact in remaining and not artifact.is_symlink() and artifact.is_dir(), "missing artifact")
            remaining.remove(artifact)
            _require(status.is_file() and not status.is_symlink() and status.read_text(encoding="utf-8") == "success\n",
                     "unsuccessful attempt")
            cells = shard["selection"].split()[1::2]
            inventory[platform].extend(driver.load_shard(artifact, identity, cells))
        except (ValueError, OSError):
            # Never put untrusted receipt text or filenames into GitHub's Markdown summary.
            problems.append(f"{platform}, {panes} panes: missing, failed or invalid shard.")
    if remaining:
        problems.append("Unexpected evidence outside the planned shards.")
    return verdict(inventory, expected, problems)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("plan")
    commands.add_parser("aggregate").add_argument("folder", type=Path)
    args = parser.parse_args()
    if args.command == "plan":
        print(f"harness_hash={perf_harness_sources.tree_harness_hash(perf_settings.ROOT)}")
        print("shards=" + json.dumps(shards(), separators=(",", ":")))
        return 0
    passed, table = aggregate(args.folder, identities(os.environ), os.environ.get("MEASURE_RESULT", ""),
                              os.environ.get("DOWNLOAD_RESULT", ""))
    print(table)
    return 0 if passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
