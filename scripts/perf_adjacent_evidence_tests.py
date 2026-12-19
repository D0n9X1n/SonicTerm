"""An adjacent shard must be complete in its own right, not completed by a different attempt."""

from __future__ import annotations

import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest import mock

from perf_adjacent import Edge
import perf_echo_loader
import perf_inventory


class AdjacentEvidenceTests(unittest.TestCase):
    def setUp(self):
        import perf_adjacent_evidence
        self.reader = perf_adjacent_evidence
        self.edge = Edge("a" * 40, "b" * 64, "c" * 40, "d" * 40, "Linux", "full-software")
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.identity = self.root / "run-identity.json"
        self.identity.write_text("{}", encoding="utf-8")

    def test_full_campaign_matches_the_reviewed_counts_in_each_partition(self):
        sizes = {"macOS": ((18, 94), (17, 90), (19, 98)), "Windows": ((14, 72), (17, 100), (23, 114))}
        total_sets = total_trials = 0
        for platform, shards in sizes.items():
            for index, size in enumerate(shards, 1):
                expected = self.reader.expected_sets(platform, f"full-{index}")
                # Strip only the additional checkpoint sets; every ordinary partition must still match.
                if platform == "macOS" and index == 2:
                    for label in ("S1/startup", "S2/spawn"):
                        self.assertEqual(expected.pop(("macos", label, "timed"), None), 5)
                        self.assertEqual(expected.pop(("macos", label, "counters"), None), 2)
                    self.assertEqual(expected.pop(("macos", "S1/startup", "laps"), None), 2)
                    self.assertEqual(expected.pop(("macos", "S1/startup", "alloc"), None), 5)
                    self.assertEqual(expected["macos", "S2/default", "timed"], 5)
                    self.assertEqual(expected["macos", "S2/default", "counters"], 2)
                self.assertEqual((len(expected), 2 * sum(expected.values())), size)
                total_sets += len(expected)
                total_trials += 2 * sum(expected.values())
        linux = self.reader.expected_sets("Linux", "full-software")
        self.assertEqual(linux, {("linux", f"{name}/default", "timed"): 2 for name in ("S2", "S3", "S7")})
        self.assertEqual((total_sets + len(linux), total_trials + 2 * sum(linux.values())), (111, 580))
        for platform, partition in (("macOS", "core-1"), ("Linux", "full-1"), ("other", "full-software")):
            with self.assertRaises(ValueError):
                self.reader.expected_sets(platform, partition)

    @staticmethod
    def dataset(order="bhhb", failures=None):
        # A small stand-in for already schema-validated files; the real reader is exercised separately.
        entry = {side: {"accepted": [], "status": ""} for side in ("base", "head")}
        evidence = {}
        for index, letter in enumerate(order, 1):
            side = {"b": "base", "h": "head"}[letter]
            kind = (failures or {}).get(index, "valid")
            name = f"{index:02d}-{side}"
            if kind == "valid":
                entry[side]["accepted"].append(name)
            evidence[name] = {perf_inventory.CLASSIFICATION_FILE: json.dumps({"side": side, "kind": kind}).encode()}
        results = {side: [(name, {}) for name in data["accepted"]] for side, data in entry.items()}
        return SimpleNamespace(entry=entry, evidence=evidence, results=results)

    def sample(self):
        settings = {"short": True, "counters": False, "profile": {"lto": {"base": "off", "head": "off"},
                    "overrides": "CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 CARGO_PROFILE_RELEASE_LTO=off"}}
        identity = dict(run_id="71", run_attempt=2, platform="linux", base_sha=self.edge.parent,
                        head_sha=self.edge.candidate, harness_hash=self.edge.harness_hash, settings=settings)
        sets = {}
        for scenario in ("S2", "S3", "S7"):
            data = self.dataset()
            data.identity = identity
            sets["linux", scenario + "/default", "timed"] = data
        return SimpleNamespace(sets=sets)

    def validate(self, sample, run_id="71", attempt=2):
        with mock.patch.object(perf_echo_loader._perf_flags_module(), "load_evidence", return_value=sample):
            return self.reader.validate_shard(self.root, self.edge, run_id, attempt)

    def test_identity_and_build_settings_come_from_the_expected_attempt(self):
        sample = self.sample()
        self.assertEqual(self.validate(sample), (3, 12))
        data = next(iter(sample.sets.values()))
        for key, value in (("run_id", "72"), ("run_attempt", 1), ("platform", "windows"), ("base_sha", self.edge.candidate),
                           ("head_sha", self.edge.campaign), ("harness_hash", "e" * 64)):
            with self.subTest(field=key), mock.patch.dict(data.identity, {key: value}), self.assertRaises(ValueError):
                self.validate(sample)
        for run_id, attempt in (("0", 2), ("071", 2), ("71", True), ("71", 0)):
            with mock.patch.dict(data.identity, run_id=run_id, run_attempt=attempt), self.assertRaises(ValueError):
                self.validate(sample, run_id, attempt)
        settings = data.identity["settings"]
        for changes in ({"short": False}, {"counters": True}, {"profile": {}},
                        {"profile": dict(settings["profile"], overrides="")},
                        {"profile": dict(settings["profile"], lto={"base": "on", "head": "off"})}):
            with mock.patch.dict(settings, changes), self.assertRaises(ValueError):
                self.validate(sample)

    def test_partial_or_unplanned_trials_never_fill_a_shard(self):
        sample = self.sample()
        key = next(iter(sample.sets))
        data = sample.sets[key]
        with mock.patch.dict(sample.sets, {("linux", "S1/default", "timed"): data}), self.assertRaises(ValueError):
            self.validate(sample)
        with mock.patch.dict(data.entry["head"], status="blocked"), self.assertRaises(ValueError):
            self.validate(sample)
        with mock.patch.dict(data.results, base=data.results["base"][:1]), self.assertRaises(ValueError):
            self.validate(sample)
        data.entry["head"]["accepted"].reverse()
        with self.assertRaises(ValueError):
            self.validate(sample)
        del sample.sets[key]
        with self.assertRaises(ValueError):
            self.validate(sample)

    def test_replay_requires_the_interleaved_schedule_even_when_totals_match(self):
        # Invalid base and head samples cost their own slots; neither can count as accepted.
        self.reader.check_order(self.dataset("bhhbbh", {1: "focus", 2: "grid"}), 2)
        for order in ("bbhh", "hbbh", "bhh", "bhhbb"):
            with self.subTest(order=order), self.assertRaises(ValueError):
                self.reader.check_order(self.dataset(order), 2)
        for kind in ("deadline", "unknown", "blocked", "cleanup", "schema", "refused", "provenance"):
            with self.subTest(kind=kind), self.assertRaises(ValueError):
                self.reader.check_order(self.dataset("bhhbb", {1: kind}), 2)
        with self.assertRaises(ValueError):
            self.reader.check_order(self.dataset("bhhbbhhb", dict.fromkeys((1, 2, 3, 4), "timeout")), 2)
        with self.assertRaises(ValueError):
            self.reader.check_order(self.dataset("bhhbbbbb", dict.fromkeys((1, 4, 5, 6), "focus")), 2)
        data = self.dataset()
        data.evidence["05-base"] = data.evidence.pop("04-base")
        data.entry["base"]["accepted"][-1] = "05-base"
        data.results["base"][-1] = ("05-base", {})
        with self.assertRaises(ValueError):
            self.reader.check_order(data, 2)

    def test_real_reader_rejects_invalid_raw_identity_and_layout_before_replay(self):
        with self.assertRaises(ValueError):
            self.reader.validate_shard(self.root, self.edge, "71", 2)
        nested = self.root / "other" / self.identity.name
        nested.parent.mkdir()
        nested.write_bytes(self.identity.read_bytes())
        with self.assertRaises(ValueError):
            self.validate(self.sample())
        self.identity.unlink()
        with self.assertRaises(ValueError):
            self.validate(self.sample())

    def test_symlinked_artifacts_are_rejected_before_loading(self):
        target = self.root / "other"
        target.mkdir()
        try:
            (self.root / "alias").symlink_to(target, target_is_directory=True)
        except OSError as error:
            self.skipTest(f"cannot create a directory link on this host: {error}")
        with self.assertRaises(ValueError):
            self.validate(self.sample())
