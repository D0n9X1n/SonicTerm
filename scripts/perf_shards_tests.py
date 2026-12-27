"""Perf shards tests."""

from __future__ import annotations
import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest

import perf_shards


def minimal_document():
    """A valid partition file: one partition a platform."""
    return {"schema_version": perf_shards.SCHEMA_VERSION, "runs": 5, "counters_runs": 2,
            "partitions": {platform: [{"name": "core-1", "variants": ["S1", "S2/flood"]}]
                           for platform in perf_shards.PLATFORMS}}


class ShardLoaderTests(unittest.TestCase):
    """perf_shards.load_layout reads the partition file and refuses any layout a comparison could not run."""

    def load(self, document):
        """Write `document` (or raw text) to a temporary file and load it."""
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "perf-shards.json"
            path.write_text(document if isinstance(document, str) else json.dumps(document), encoding="utf-8")
            return perf_shards.load_layout(path)

    def refused(self, change, pattern):
        """Apply `change` to a valid document and expect the loader to refuse it with `pattern`."""
        document = minimal_document()
        change(document)
        with self.assertRaisesRegex(perf_shards.ShardError, pattern):
            self.load(document)

    def test_the_repository_layout_is_the_reviewed_one(self):
        # The variants a performance pull request must keep measuring, balanced so no partition decides the budget:
        # the lighter ones share the other jobs, and S13's two- and four-pane runs stay side by side.
        expected = {
            "macOS": [
                ("S1", "S2", "S2/flood", "S3", "S6/rest", "S9", "S12"),
                ("S10/sync", "S11", "S13", "S13/sustained-4"),
            ],
            "Windows": [
                ("S1", "S2", "S3", "S9"),
                ("S2/flood", "S6/rest", "S10/sync", "S11", "S12"),
                ("S2/keys", "S13", "S13/sustained-4"),
            ],
        }
        layout = perf_shards.load_layout()
        self.assertEqual(tuple(layout.partitions), perf_shards.PLATFORMS)
        for platform_name, variants in expected.items():
            with self.subTest(platform=platform_name):
                self.assertEqual([partition.variants for partition in layout.partitions[platform_name]], variants)
        # One short S13 counters run still types 300 characters, above the contention verdict's 200-sample floor.
        self.assertEqual((layout.runs, layout.counters_runs), (5, 1))

    def test_a_valid_document_reads_its_sampling_and_partitions(self):
        layout = self.load(minimal_document())
        self.assertEqual((layout.runs, layout.counters_runs), (5, 2))
        self.assertEqual(layout.partitions["macOS"], (perf_shards.Partition("core-1", ("S1", "S2/flood")),))

    def test_the_document_shape_is_exact(self):
        # Unreadable JSON, another schema, and a missing or unknown key are all refused.
        with self.assertRaisesRegex(perf_shards.ShardError, "cannot read"):
            self.load("{broken")
        self.refused(lambda document: document.update(schema_version=9), "schema_version 9")
        self.refused(lambda document: document.pop("runs"), "exactly schema_version")
        self.refused(lambda document: document.update(extra=1), "exactly schema_version")
        self.refused(lambda document: document["partitions"]["macOS"][0].update(laps=["S1"]), "exactly name and variants")
        self.refused(lambda document: document["partitions"]["macOS"][0].pop("name"), "exactly name and variants")

    def test_the_sampling_is_a_positive_integer(self):
        # Zero, a negative, a float, a string or a boolean run count is refused.
        for key in ("runs", "counters_runs"):
            for value in (0, -1, 2.5, "5", True):
                with self.subTest(key=key, value=value):
                    self.refused(lambda document, key=key, value=value: document.update({key: value}),
                                 "not a positive integer")

    def test_partition_names_and_variant_spellings_are_checked(self):
        # A name is part of a check and an artifact name; a variant is spelled as --scenario takes it.
        for name in ("Core-1", "core 1", "core/1", "", "-core"):
            with self.subTest(name=name):
                self.refused(lambda document, name=name: document["partitions"]["macOS"][0].update(name=name),
                             "lowercase word")
        for variant in ("s1", "S1/", "S1/Flood", "S", "all", 1):
            with self.subTest(variant=variant):
                self.refused(lambda document, variant=variant: document["partitions"]["macOS"][0]
                             .update(variants=["S1", variant]), "not S<n>")

    def test_a_variant_runs_once_per_platform(self):
        # Within a partition, across partitions, and as a bare ID beside its own default variant.
        def second_partition(document, name, variants):
            document["partitions"]["Windows"].append({"name": name, "variants": variants})
        self.refused(lambda document: second_partition(document, "core-2", ["S1"]), "S1/default in both core-1 and core-2")
        self.refused(lambda document: second_partition(document, "core-2", ["S1/default"]), "in both")
        self.refused(lambda document: document["partitions"]["macOS"][0].update(variants=["S1", "S1/default"]),
                     "in both core-1 and core-1")
        self.refused(lambda document: second_partition(document, "core-1", ["S3"]), "names a partition twice")

    def test_both_platforms_need_partitions(self):
        self.refused(lambda document: document["partitions"].pop("Windows"), "exactly macOS")
        self.refused(lambda document: document["partitions"].update(Windows=[]), "no partitions")
        self.refused(lambda document: document["partitions"]["macOS"][0].update(variants=[]), "nonempty")

    def test_a_matrix_entry_names_its_platform_partition_and_selection(self):
        # `selection` is the perf-compare.py options joined by spaces, which the compare step splits into words.
        self.assertEqual(perf_shards.matrix(self.load(minimal_document()), "Windows"), [
            {"platform": "Windows", "partition": "core-1",
             "selection": "--scenario S1 S2/flood --runs 5 --counters --counters-runs 2"}])


class ShardCommandTests(unittest.TestCase):
    """`python3 scripts/perf_shards.py`: GITHUB_OUTPUT lines, or exit 1 for a broken file."""

    def run_main(self, argv):
        stdout, stderr = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            code = perf_shards.main(argv)
        return code, stdout.getvalue(), stderr.getvalue()

    def test_the_command_prints_one_compact_line_a_platform(self):
        # Each line is `key=<json>` on one line, as GITHUB_OUTPUT needs, holding the platform's matrix.
        code, stdout, _stderr = self.run_main([])
        self.assertEqual(code, 0)
        lines = stdout.splitlines()
        self.assertEqual([line.split("=", 1)[0] for line in lines], ["macos", "windows"])
        layout = perf_shards.load_layout()
        for line, platform_name in zip(lines, perf_shards.PLATFORMS, strict=True):
            self.assertEqual(json.loads(line.split("=", 1)[1]), perf_shards.matrix(layout, platform_name))

    def test_a_broken_file_exits_1_with_its_reason(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "perf-shards.json"
            path.write_text(json.dumps(dict(minimal_document(), schema_version=9)), encoding="utf-8")
            code, stdout, stderr = self.run_main(["--shards", str(path)])
        self.assertEqual((code, stdout), (1, ""))
        self.assertIn("perf-shards: ", stderr)
        self.assertIn("schema_version", stderr)
