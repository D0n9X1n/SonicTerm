"""Replay a single raw comparison shard without borrowing runs from other attempts."""

from __future__ import annotations

import json
import os
from pathlib import Path

from perf_adjacent import Edge
import perf_echo_analysis
import perf_echo_loader
from perf_guard_release import _require, _unique
import perf_inventory
import perf_outcomes
import perf_settings
import perf_shards
import perf_statistics


# The expected short-run ceilings come from the reviewed scenario catalogue, not the upload.
# A smaller count on both sides must not turn an incomplete comparison into a valid pair.
SHORT_CAPS = {
    "S1/atlas-retry": 2, "S1/status-line": 1, "S2/flood": 2, "S2/glide": 1, "S2/keys": 2, "S6/rest": 2,
    "S7/default": 3, "S8/history": 2, "S8/dense-stream": 2, "S11/release": 1, "S11/gdi": 2,
    "S11/wgpu": 2, "S11/kitty-placeholders": 2, "S12/status-line": 1, "S13/default": 1, "S13/sustained-4": 2,
}
PROFILE = {"lto": {"base": "off", "head": "off"},
           "overrides": "CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 CARGO_PROFILE_RELEASE_LTO=off"}


def expected_sets(platform: str, partition: str) -> dict[tuple[str, str, str], int]:
    """Map every required measurement set to the exact number of accepted trials per side."""
    if (platform, partition) == ("Linux", "full-software"):
        return {("linux", f"{name}/default", "timed"): 2 for name in ("S2", "S3", "S7")}
    profile = perf_shards.load_profiles()["full"]
    matches = [part for part in profile.partitions.get(platform, ()) if part.name == partition]
    _require(len(matches) == 1, "unknown full comparison partition")
    part = matches[0]
    requested = {"timed": profile.runs, "counters": profile.counters_runs, "laps": profile.laps_runs}
    expected = {}
    for variant in part.variants:
        label = perf_shards.variant_label(variant)
        for dataset in perf_shards.permitted_datasets(part, variant):
            count = requested[dataset]
            expected[platform.lower(), label, dataset] = min(count, SHORT_CAPS.get(label, count))
    if (platform, partition) == ("macOS", "full-2"):
        for label in ("S1/startup", "S2/spawn"):
            expected["macos", label, "timed"] = profile.runs
            expected["macos", label, "counters"] = profile.counters_runs
        expected["macos", "S1/startup", "alloc"] = profile.runs
        expected["macos", "S1/startup", "laps"] = 2
    return expected


def check_order(data, count: int) -> None:
    """Replay valid and retryable slots, using the same side and failure limits as run_set."""
    schedule = perf_statistics.AbbaSchedule(count)
    streaks = perf_statistics.FailureStreaks(perf_outcomes.SHARED_FAILURE_KINDS)
    accepted = {side: [] for side in perf_settings.SIDES}
    for index, (name, files) in enumerate(sorted(data.evidence.items()), 1):
        side = schedule.next_side()
        _require(side is not None and name == f"{index:02d}-{side}", f"unexpected trial slot {name}")
        classification = json.loads(files[perf_inventory.CLASSIFICATION_FILE], object_pairs_hook=_unique)
        kind = classification["kind"]
        # compare_verdict defaults unknown kinds to invalid. Only known comparison retries count;
        # a deliberate kill at GO is a smoke exercise, not a measured attempt.
        _require(kind in perf_echo_analysis.ECHO_CLASSIFICATION_KINDS and kind != "deadline"
                 and perf_outcomes.compare_verdict(kind) in ("valid", "invalid"), f"invalid classification for {name}")
        streaks.record(side, kind)
        schedule.record(side, kind == "valid")
        _require(not streaks.shared and not schedule.failed_side, f"retry budget exhausted at {name}")
        if kind == "valid":
            accepted[side].append(name)
    _require(schedule.complete, "missing accepted trials")
    for side, names in accepted.items():
        entry = data.entry[side]
        _require(not entry["status"] and entry["accepted"] == names
                 and [name for name, _ in data.results[side]] == names, f"incomplete or reordered {side} inventory")


def _walk_error(error: OSError) -> None:
    raise ValueError("cannot inspect every file of the comparison shard") from error


def validate_shard(folder: Path, edge: Edge, run_id: str, attempt: int) -> tuple[int, int]:
    """Require one complete raw shard for this pair. Campaign association is checked separately."""
    _require(isinstance(run_id, str) and perf_echo_analysis.ECHO_RUN_ID.fullmatch(run_id)
             and type(attempt) is int and attempt > 0, "invalid comparison run or attempt")
    expected = expected_sets(edge.platform, edge.partition)
    # The general evidence reader intentionally combines multiple artifacts. Reject those layouts
    # and aliases before it reads any identity or chooses the latest inventory for each set.
    _require(not folder.is_symlink() and folder.is_dir(), "expected a real shard directory")
    identity_path = folder / "run-identity.json"
    for current, directories, files in os.walk(folder, onerror=_walk_error, followlinks=False):
        for name in directories + files:
            path = Path(current) / name
            _require(not path.is_symlink(), "linked file in comparison shard")
            _require(name != identity_path.name or path == identity_path, "nested comparison identity")
    _require(identity_path.is_file(), "missing comparison identity")
    flags = perf_echo_loader._perf_flags_module()
    try:
        evidence = flags.load_evidence(folder)
    except flags.NotComparable as error:
        raise ValueError(str(error)) from error
    _require(evidence.sets.keys() == expected.keys(), "wrong comparison set inventory")
    for key, count in expected.items():
        data = evidence.sets[key]
        identity = data.identity
        _require(identity["run_id"] == run_id and identity["run_attempt"] == attempt
                 and identity["platform"] == edge.platform.lower() and identity["base_sha"] == edge.parent
                 and identity["head_sha"] == edge.candidate and identity["harness_hash"] == edge.harness_hash,
                 f"wrong run, attempt or pair for {key}")
        settings = identity["settings"]
        _require(settings["short"] and settings["counters"] == (edge.platform != "Linux")
                 and settings["profile"] == PROFILE, f"wrong build or measurement profile for {key}")
        check_order(data, count)
    return len(expected), 2 * sum(expected.values())
