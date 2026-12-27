"""The Performance comparison workflow's partitions: which variants each comparison job measures, and how.

`scripts/perf-shards.json` names the sampling (timed runs and counters runs a side) and, per platform, a list of
partitions: a name and the variants it runs. A bare scenario ID is its default variant. Every variant runs its
timed set and the counters set.

perf.yml's plan job runs `python3 scripts/perf_shards.py`, which checks the whole file and prints `macos=<json>` and
`windows=<json>` for GITHUB_OUTPUT: each a list of matrix entries holding the platform, the partition name and
`selection`, the perf-compare.py options that select and sample that partition. A file that breaks a rule exits 1,
so no runner builds anything for a layout that cannot run.
"""

from __future__ import annotations
import argparse
import json
from pathlib import Path
import re
import sys
from typing import NamedTuple, Sequence

SHARDS_FILE = Path(__file__).with_name("perf-shards.json")
SCHEMA_VERSION = 2
PLATFORMS = ("macOS", "Windows")
# The GITHUB_OUTPUT key each platform's matrix is published under.
OUTPUT_KEYS = {"macOS": "macos", "Windows": "windows"}
# A partition name is part of a check name and an artifact name, so it stays a plain lowercase word.
_PARTITION_NAME = re.compile(r"[a-z0-9]+(?:-[a-z0-9]+)*")
# `S<n>` or `S<n>/<variant>`, the spelling perf-compare.py's --scenario takes.
_VARIANT = re.compile(r"S[0-9]+(?:/[a-z0-9]+(?:-[a-z0-9]+)*)?")
_LAYOUT_KEYS = ("schema_version", "runs", "counters_runs", "partitions")


class ShardError(ValueError):
    """perf-shards.json breaks a rule; the message names the platform and partition."""


class Partition(NamedTuple):
    """One comparison job's share of a platform: its name and its variants in run order."""

    name: str
    variants: tuple[str, ...]


class Layout(NamedTuple):
    """The comparison's sampling and its partitions per platform."""

    runs: int
    counters_runs: int
    partitions: dict[str, tuple[Partition, ...]]


def variant_label(variant: str) -> str:
    """The `ID/variant` label of a selection; a bare ID is its default variant."""
    return variant if "/" in variant else f"{variant}/default"


def _positive(value: object, where: str) -> int:
    """An integer of at least 1; a boolean, which Python counts as an integer, is refused."""
    if isinstance(value, bool) or not isinstance(value, int) or value < 1:
        raise ShardError(f"{where} is {value!r}, not a positive integer")
    return value


def _partition(entry: object, where: str) -> Partition:
    """Read one partition: its name and its distinct variant spellings."""
    if not isinstance(entry, dict) or set(entry) != {"name", "variants"}:
        raise ShardError(f"{where} must hold exactly name and variants")
    name, variants = entry["name"], entry["variants"]
    if not isinstance(name, str) or not _PARTITION_NAME.fullmatch(name):
        raise ShardError(f"{where} has name {name!r}, not a lowercase word with hyphens")
    if not isinstance(variants, list) or not variants:
        raise ShardError(f"{where} ({name}) variants is not a nonempty list")
    for item in variants:
        if not isinstance(item, str) or not _VARIANT.fullmatch(item):
            raise ShardError(f"{where} ({name}) holds {item!r}, which is not S<n> or S<n>/<variant>")
    return Partition(name, tuple(variants))


def _platform_partitions(entries: object, platform: str) -> tuple[Partition, ...]:
    """Read a platform's partitions: unique names, and every variant in exactly one of them."""
    if not isinstance(entries, list) or not entries:
        raise ShardError(f"{platform} has no partitions")
    read = tuple(_partition(item, f"{platform} partition {index}") for index, item in enumerate(entries, 1))
    if len({partition.name for partition in read}) != len(read):
        raise ShardError(f"{platform} names a partition twice")
    seen: dict[str, str] = {}
    for partition in read:
        for label in map(variant_label, partition.variants):
            if label in seen:
                raise ShardError(f"{platform} runs {label} in both {seen[label]} and {partition.name}")
            seen[label] = partition.name
    return read


def load_layout(path: Path = SHARDS_FILE) -> Layout:
    """Read and check perf-shards.json; any broken rule raises ShardError."""
    try:
        document = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        raise ShardError(f"cannot read {path}: {error}") from error
    if not isinstance(document, dict) or set(document) != set(_LAYOUT_KEYS):
        raise ShardError(f"{path.name} must hold exactly {', '.join(_LAYOUT_KEYS)}")
    if document["schema_version"] != SCHEMA_VERSION:
        raise ShardError(f"{path.name} schema_version {document['schema_version']!r} is not {SCHEMA_VERSION}")
    platforms = document["partitions"]
    if not isinstance(platforms, dict) or set(platforms) != set(PLATFORMS):
        raise ShardError(f"partitions must name exactly {', '.join(PLATFORMS)}")
    return Layout(_positive(document["runs"], "runs"), _positive(document["counters_runs"], "counters_runs"),
                  {platform: _platform_partitions(platforms[platform], platform) for platform in PLATFORMS})


def partition_arguments(layout: Layout, partition: Partition) -> list[str]:
    """The perf-compare.py options that select and sample one partition; the run length is the workflow's."""
    return ["--scenario", *partition.variants, "--runs", str(layout.runs),
            "--counters", "--counters-runs", str(layout.counters_runs)]


def matrix(layout: Layout, platform: str) -> list[dict[str, str]]:
    """A platform's matrix entries; `selection` splits on spaces, since no variant or option holds one."""
    return [{"platform": platform, "partition": partition.name,
             "selection": " ".join(partition_arguments(layout, partition))}
            for partition in layout.partitions[platform]]


def main(argv: Sequence[str] | None = None) -> int:
    """Print the matrix per platform as GITHUB_OUTPUT lines; 1 when the file breaks a rule."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--shards", type=Path, default=SHARDS_FILE, help="the partition file (default: %(default)s)")
    args = parser.parse_args(argv)
    try:
        layout = load_layout(args.shards)
    except ShardError as error:
        print(f"perf-shards: {error}", file=sys.stderr)
        return 1
    for platform in PLATFORMS:
        print(f"{OUTPUT_KEYS[platform]}={json.dumps(matrix(layout, platform), separators=(',', ':'))}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
