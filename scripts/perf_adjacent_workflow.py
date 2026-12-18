"""Run one adjacent comparison shard or verify all seven from a single hosted attempt."""

from __future__ import annotations

import argparse
from dataclasses import asdict
import json
import os
from pathlib import Path
import re
import sys

# With Python isolation, load helpers only from the checked-out campaign, never the downloads.
if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))

import perf_adjacent
import perf_adjacent_evidence
import perf_cli
import perf_focus
from perf_guard_release import _require, _unique
import perf_harness_sources
import perf_inventory
import perf_main
import perf_report
import perf_settings


RECEIPT = "adjacent-receipt.json"
BINDINGS = ("campaign", "parent", "candidate", "harness_hash", "run_id", "attempt")


def read_plan(environ) -> dict:
    """Rebuild the plan from the triggering event and this checkout, not an uploaded file."""
    run_id, attempt = environ.get("GITHUB_RUN_ID", ""), environ.get("GITHUB_RUN_ATTEMPT", "")
    _require(all(re.fullmatch(r"[1-9][0-9]*", value) for value in (run_id, attempt)), "invalid run or attempt")
    event = json.loads(Path(environ["GITHUB_EVENT_PATH"]).read_bytes(), object_pairs_hook=_unique)
    root = perf_settings.ROOT
    plan = perf_adjacent.plan(event, event_name=environ["GITHUB_EVENT_NAME"], repository=environ["GITHUB_REPOSITORY"],
                              ref=environ["GITHUB_REF"], root=root, harness_hash=perf_harness_sources.tree_harness_hash(root))
    return dict(plan, run_id=run_id, attempt=int(attempt))


def outputs(plan: dict) -> dict[str, str]:
    """Pass only runner coordinates through the matrix. Resolve arguments independently on each host."""
    matrix = [{key: shard[key] for key in ("platform", "partition", "runner")} for shard in plan["shards"]]
    return {**{key: str(plan[key]) for key in BINDINGS}, "shards": json.dumps(matrix, separators=(",", ":"))}


def verified_plan(environ) -> dict:
    plan = read_plan(environ)
    _require(environ.get("PLAN_RESULT") == "success" and all(
        environ.get("PLAN_" + key.upper()) == str(plan[key]) for key in BINDINGS), "plan failed or changed")
    return plan


def _receipt(folder: Path, plan: dict, edge: perf_adjacent.Edge) -> dict:
    sets, trials = perf_adjacent_evidence.validate_shard(folder, edge, plan["run_id"], plan["attempt"])
    return dict(asdict(edge), run_id=plan["run_id"], attempt=plan["attempt"], sets=sets, trials=trials)


def measure(environ, out: Path) -> None:
    """Write a completion receipt only after measurement, raw replay and a second checkout check."""
    plan = verified_plan(environ)
    platform = environ["PLATFORM"]
    _require(platform.lower() == perf_inventory.host_platform(), "comparison assigned to wrong host")
    args = perf_adjacent.shard_args(plan, platform, environ["PARTITION"], out)
    _require(not os.path.lexists(out), "comparison output already exists")
    _require(perf_cli.compare_main(args) == perf_settings.EXIT_PASS, "comparison failed")
    receipt = _receipt(out, plan, args.adjacent)
    _require(verified_plan(environ) == plan, "campaign changed while measuring")
    _require(not os.path.lexists(out / RECEIPT), "unexpected existing campaign receipt")
    perf_report.write_json_atomically(out / RECEIPT, receipt)


def aggregate(environ, folder: Path) -> tuple[bool, str]:
    """Recompute every receipt. Report only trusted coordinates and counts, never downloaded text."""
    if any(environ.get(key) != "success" for key in ("PLAN_RESULT", "MEASURE_RESULT", "DOWNLOAD_RESULT")):
        return False, "Adjacent comparison incomplete: planning, measurement or download failed."
    plan = verified_plan(environ)
    _require(folder.is_dir() and not folder.is_symlink(), "expected an isolated download directory")
    remaining = set(folder.iterdir())
    lines = [f"Adjacent campaign `{plan['campaign']}` · run {plan['run_id']}, attempt {plan['attempt']}",
             f"Parent `{plan['parent']}` → candidate `{plan['candidate']}`", f"Harness `{plan['harness_hash']}`", ""]
    total_sets = total_trials = 0
    valid = True
    for shard in plan["shards"]:
        platform, partition = shard["platform"], shard["partition"]
        name = f"adjacent-{plan['run_id']}-{plan['attempt']}-{plan['campaign']}-{platform}-{partition}"
        artifact = folder / name
        try:
            _require(artifact in remaining and not artifact.is_symlink() and artifact.is_dir(), "missing shard")
            remaining.remove(artifact)
            edge = perf_adjacent.Edge(plan["campaign"], plan["harness_hash"], plan["parent"], plan["candidate"],
                                      platform, partition)
            expected = _receipt(artifact, plan, edge)
            file = artifact / RECEIPT
            _require(file.is_file() and not file.is_symlink(), "missing receipt")
            actual = json.loads(file.read_bytes(), object_pairs_hook=_unique)
            # JSON booleans and floats must not compare equal to integer counters or attempt numbers.
            _require(actual == expected and all(type(actual[key]) is type(value) for key, value in expected.items()),
                     "receipt mismatch")
        except (ValueError, OSError, KeyError, TypeError, IndexError, OverflowError, RecursionError):
            valid = False
            lines.append(f"- {platform}/{partition}: missing or invalid")
            continue
        total_sets += expected["sets"]
        total_trials += expected["trials"]
        lines.append(f"- {platform}/{partition}: {expected['sets']} sets, {expected['trials']} trials")
    if remaining:
        valid = False
        lines.append("Unexpected artifacts outside the plan.")
    valid = valid and len(plan["shards"]) == 7
    lines.append(f"\nComplete: {total_sets} sets, {total_trials} trials." if valid else "\nIncomplete comparison.")
    return valid, "\n".join(lines)


def main() -> int:
    perf_main.use_utf8_output()
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("plan")
    for mode in ("measure", "aggregate"):
        commands.add_parser(mode).add_argument("folder", type=Path)
    args = parser.parse_args()
    if perf_focus.has_user_session(os.environ):
        print("Adjacent comparison requires a GitHub-hosted runner.", file=sys.stderr)
        return 1
    try:
        if args.command == "plan":
            for key, value in outputs(read_plan(os.environ)).items():
                print(f"{key}={value}")
        elif args.command == "measure":
            measure(os.environ, args.folder)
        else:
            passed, summary = aggregate(os.environ, args.folder)
            print(summary)
            return 0 if passed else 1
    except (ValueError, OSError, KeyError, TypeError, OverflowError, RecursionError):
        print(f"Adjacent comparison {args.command} failed verification.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
