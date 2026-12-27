"""Perf cfg tests."""

from __future__ import annotations
import json
from pathlib import Path
import tempfile
import unittest

import perf_build_tests
import perf_counter_schema_tests
import perf_driver_tests
import perf_harness_sources
import perf_metrics
import perf_outcomes_tests
import perf_sets
import perf_settings
import perf_trim_tests
import perf_watcher_tests


class HarnessCfgDetectionTests(unittest.TestCase):
    """One harness cfg decision for both sides, from each tree's owning crates."""

    def test_a_cfg_is_on_only_when_both_trees_define_every_method_in_code(self):
        # Every method in both trees turns the cfg on; one missing from either tree, or present only in a comment,
        # a string, a unit-test file, test-only code (a file, module, impl or the method's own attributes), or in
        # another crate than its owner, turns it off for both. Other attributes on the method leave it counted.
        table = perf_build_tests.REAL_GATE.HARNESS_API_CFGS
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)

            def tree(name, skip=None, extra=None):
                built = root / name
                perf_watcher_tests.write_atlas_retry_api(built, skip=skip)
                if extra is not None:
                    relative, body = extra
                    (built / relative).parent.mkdir(parents=True, exist_ok=True)
                    (built / relative).write_text(body, encoding="utf-8")
                return built
            full = tree("full")
            cases = {
                "both": (full, tree("both"), ("perf_atlas_retry_api",)),
                "base lacks one": (full, tree("lacks", skip="last_missing_chrome"), ()),
                "head lacks one": (tree("head-lacks", skip="font_fallback_notice_id"), full, ()),
                "a comment": (full, tree("comment", "last_missing_chrome", (
                    "crates/sonicterm-gpu/src/notes.rs", "// pub fn last_missing_chrome(\n")), ()),
                "a string": (full, tree("string", "last_missing_chrome", (
                    "crates/sonicterm-gpu/src/notes.rs", 'const NAME: &str = "\npub fn last_missing_chrome(";\n')),
                    ()),
                "a unit-test file": (full, tree("tests", "last_missing_chrome", (
                    "crates/sonicterm-gpu/src/core_tests.rs", "pub fn last_missing_chrome() {}\n")), ()),
                "another crate": (full, tree("crate", "last_missing_chrome", (
                    "crates/sonicterm-app/src/other.rs", "pub fn last_missing_chrome() {}\n")), ()),
                "another owner": (full, tree("owner", "last_missing_chrome", (
                    "crates/sonicterm-gpu/src/other.rs", "impl Api {\n    pub fn last_missing_chrome(&self) {}\n}\n")),
                    ()),
                "a free function": (full, tree("free", "last_missing_chrome", (
                    "crates/sonicterm-gpu/src/other.rs", "pub fn last_missing_chrome() {}\n")), ()),
                "a test-only impl": (full, tree("test-impl", "last_missing_chrome", (
                    "crates/sonicterm-gpu/src/other.rs",
                    "#[cfg(test)]\nimpl GpuRenderer {\n    pub fn last_missing_chrome(&self) {}\n}\n")), ()),
                "a test-only module": (full, tree("test-mod", "last_missing_chrome", (
                    "crates/sonicterm-gpu/src/other.rs",
                    "#[cfg(test)]\nmod tests {\n    impl GpuRenderer {\n        pub fn last_missing_chrome(&self) {}\n"
                    "    }\n}\n")), ()),
                "a test-only file": (full, tree("test-file", "last_missing_chrome", (
                    "crates/sonicterm-gpu/src/other.rs",
                    "#![cfg(test)]\nimpl GpuRenderer {\n    pub fn last_missing_chrome(&self) {}\n}\n")), ()),
                "a test-only method": (full, tree("test-method", "last_missing_chrome", (
                    "crates/sonicterm-gpu/src/other.rs",
                    "impl GpuRenderer {\n    #[cfg(test)]\n    pub fn last_missing_chrome(&self) {}\n}\n")), ()),
                "a test-only method under other attributes": (full, tree("test-method-attrs", "last_missing_chrome", (
                    "crates/sonicterm-gpu/src/other.rs",
                    "impl GpuRenderer {\n    #[doc(hidden)]\n    #[cfg(test)]\n    #[inline]\n"
                    "    pub fn last_missing_chrome(&self) {}\n}\n")), ()),
                "a method with other attributes": (full, tree("method-attrs", "last_missing_chrome", (
                    "crates/sonicterm-gpu/src/other.rs",
                    "impl GpuRenderer {\n    #[doc(hidden)]\n    #[inline]\n"
                    "    pub fn last_missing_chrome(&self) {}\n}\n")), ("perf_atlas_retry_api",)),
                "a path-qualified owner": (full, tree("path", "last_missing_chrome", (
                    "crates/sonicterm-gpu/src/other.rs",
                    "impl crate::core::GpuRenderer {\n    pub fn last_missing_chrome(&self) {}\n}\n")),
                    ("perf_atlas_retry_api",)),
                "a trait impl": (full, tree("trait", "last_missing_chrome", (
                    "crates/sonicterm-gpu/src/other.rs",
                    "impl Chrome for GpuRenderer {\n    fn last_missing_chrome(&self) {}\n}\n")), ()),
                # A trait impl defines no inherent method even when its trait shares the owner's name.
                "a trait named like the owner": (full, tree("trait-named", "last_missing_chrome", (
                    "crates/sonicterm-gpu/src/other.rs",
                    "impl GpuRenderer<Frame> for Painter {\n    pub fn last_missing_chrome(&self) {}\n}\n")), ()),
            }
            for name, (head, base, expected) in cases.items():
                with self.subTest(name):
                    decided, _per_tree = perf_harness_sources.harness_cfg_decision({"head": head, "base": base}, table)
                    self.assertEqual(decided, expected)


class TaskbarProgressCfgTests(unittest.TestCase):
    """S12/status-line's taskbar checks need the App's counting surface on both sides."""

    def test_a_base_without_the_counting_surface_turns_the_taskbar_cfg_off_for_both_sides(self):
        # The head defines both methods; a base that predates them (as 08874f7a) or has only the install
        # leaves the cfg off for both, so the head's harness never names an App method the base lacks.
        table = perf_build_tests.REAL_GATE.HARNESS_API_CFGS
        entry = next(entry for entry in table if entry.name == "perf_taskbar_progress_api")
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)

            def tree(name, methods):
                built = root / name
                source = built / "crates/sonicterm-app/src/program_state.rs"
                source.parent.mkdir(parents=True, exist_ok=True)
                source.write_text("".join(f"impl App {{\n    #[doc(hidden)]\n    pub fn {method}(&mut self) {{}}\n}}\n"
                                          for method in methods), encoding="utf-8")
                return built
            every = [method for _crate, _owner, method in entry.methods]
            head = tree("head", every)
            cases = {"both": (tree("both", every), True), "base predates both": (tree("old", []), False),
                     "base has only the install": (tree("install", every[:1]), False)}
            for name, (base, expected) in cases.items():
                with self.subTest(name):
                    decided, _ = perf_harness_sources.harness_cfg_decision({"head": head, "base": base}, table)
                    self.assertEqual("perf_taskbar_progress_api" in decided, expected)


class AtlasRetryAvailabilityTests(perf_driver_tests.CompareHarness, unittest.TestCase):
    """S1/atlas-retry is a declared diagnostic: unavailable on both sides when its harness cfg is off."""

    def test_an_older_base_leaves_the_ordinary_sets_and_marks_atlas_retry_unavailable(self):
        # A base without the methods turns the cfg off for both sides: S1/default still runs both its
        # sets strictly, and S1/atlas-retry runs nothing, with its reason in the table and the details.
        code, gate, _calls, plans, _work, out = self.compare(
            listing=perf_trim_tests.ATLAS_RETRY_LIST, scenarios=("S1", "S1/atlas-retry"), api_trees=("head",),
            options=("--counters", "--counters-runs", "1", "--require-base"),
            head_manifest=perf_counter_schema_tests.COUNTERS_MANIFEST, base_manifest=perf_counter_schema_tests.BASE_COUNTERS_MANIFEST)
        self.assertEqual(code, perf_settings.EXIT_PASS, self.printed)
        self.assertTrue(plans)
        self.assertEqual({plan.variant for plan in plans}, {"default"}, "atlas-retry is never planned")
        self.assertTrue(all(step.harness_cfgs == () for step in gate.steps if step.id.startswith("build-")))
        document = (out / "comparison.md").read_text(encoding="utf-8")
        self.assertIn("unavailable on both sides: perf_atlas_retry_api is off because the base tree lacks", document)
        self.assertIn("| S1/atlas-retry | counters set | unavailable | unavailable |", document)

    def test_two_current_trees_schedule_atlas_retry_and_need_its_runs(self):
        # Both trees have the methods, so the cfg is on and S1/atlas-retry runs its counters plans, needing every
        # valid run under --require-base.
        code, gate, _calls, plans, _work, _out = self.compare(
            listing=perf_trim_tests.ATLAS_RETRY_LIST, scenarios=("S1/atlas-retry",),
            options=("--counters", "--counters-runs", "2", "--require-base"),
            head_manifest=perf_counter_schema_tests.COUNTERS_MANIFEST, base_manifest=perf_counter_schema_tests.BASE_COUNTERS_MANIFEST)
        self.assertEqual(code, perf_settings.EXIT_PASS, self.printed)
        self.assertEqual(sorted(plan.side for plan in plans), ["base", "base", "head", "head"])
        self.assertTrue(all(step.harness_cfgs == ("perf_atlas_retry_api",)
                            for step in gate.steps if step.id.startswith("build-")))
        short = [perf_sets.SetResult("S1/atlas-retry", "counters", perf_metrics.SideRuns([perf_outcomes_tests.make_outcome()]),
                                perf_metrics.SideRuns([]), target_runs=1)]
        self.assertTrue(perf_sets.strict_problems(short), "a missing atlas-retry run is still a strict problem")

    def test_a_selection_of_only_unavailable_diagnostics_does_not_pass(self):
        # With the cfg off, selecting only S1/atlas-retry leaves nothing runnable: blocked without --require-base
        # and failed with it, never passed.
        for options, expected in ((("--counters",), perf_settings.EXIT_BLOCKED),
                                  (("--counters", "--require-base"), perf_settings.EXIT_FAIL)):
            with self.subTest(options=options):
                code, *_rest = self.compare(listing=perf_trim_tests.ATLAS_RETRY_LIST, scenarios=("S1/atlas-retry",),
                                            api_trees=("head",), options=options,
                                            head_manifest=perf_counter_schema_tests.COUNTERS_MANIFEST, base_manifest=perf_counter_schema_tests.BASE_COUNTERS_MANIFEST)
                self.assertEqual(code, expected, self.printed)
        unavailable = [perf_sets.SetResult("S1/atlas-retry", "counters", perf_metrics.SideRuns(blocked="off"),
                                      perf_metrics.SideRuns(blocked="off"), unavailable="off")]
        self.assertEqual(perf_sets.strict_problems(unavailable), ["no runnable scenario set: S1/atlas-retry off"])

    def test_unexpected_blocking_stays_a_strict_problem(self):
        # Only a set declared unavailable is excused; any other blocked side still fails --require-base.
        blocked = [perf_sets.SetResult("S1/default", "timed", perf_metrics.SideRuns(blocked="the base cannot build"),
                                  perf_metrics.SideRuns([perf_outcomes_tests.make_outcome()]), target_runs=1)]
        self.assertEqual(perf_sets.comparison_exit(blocked, require_base=True), perf_settings.EXIT_FAIL)
