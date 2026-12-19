"""Perf driver tests."""

from __future__ import annotations
import contextlib
import io
import json
import os
from pathlib import Path
import signal
import tempfile
import unittest
from unittest import mock

import perf_arguments
import perf_build_tests
import perf_counter_rows
import perf_counter_schema_tests
import perf_display_tests
import perf_driver
import perf_execution
import perf_focus_tests
import perf_harness_sources
import perf_home_tests
import perf_host_info
import perf_host_tests
import perf_inventory
import perf_linux_validation_tests
import perf_metrics
import perf_outcomes
import perf_outcomes_tests
import perf_scenarios
import perf_sets
import perf_sets_tests
import perf_settings
import perf_smoke
import perf_smoke_tests
import perf_watcher_tests
import perf_worktrees


class CompareHarness:
    """Drives `_compare` with fake git, Cargo and runs; shared by the driver, strict-base and feature tests."""

    SHAS = {"main": "1" * 40, "HEAD": "2" * 40}

    def compare(self, base_build="PASS", assets=("base", "head"), options=(), environ=None,
                head_manifest=perf_home_tests.HEAD_MANIFEST, listing=None, scenarios=("S1",), base_manifest=perf_home_tests.BASE_MANIFEST,
                logging_api=("base", "head"), build_status="PASS", list_fail=(), base_run=None,
                head_build="PASS", hook_trees=(), head_run=None,
                trim_trees=(), counters_run=None, api_trees=("base", "head"), linux_environ=None, base_listing=None):
        """Drive the comparison with fake git, Cargo and runs; return the exit code, gate, git calls and paths.

        A counters run answers with the gate on; what the comparison printed is kept in `self.printed`.
        `list_fail` names the sides whose `--list` fails; `base_run`, when given, answers every base run,
        and `head_run` every head run outside the counters set.
        `trim_trees` names the trees whose app source defines the trim hook method;
        `hook_trees` names the trees whose app source defines the
        checkpoint-memory hook method; `api_trees` the trees that define S1/atlas-retry's App and renderer
        methods (by default both, as two current trees do).
        """
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        work, out = root / "work", root / "out"
        out.mkdir()
        git_calls = []

        def host_run(argv, timeout_s=perf_scenarios.GIT_TIMEOUT_S):
            # Resolve this runtime-only dependency after module initialization.
            import perf_atlas_tests
            import perf_fallback_tests
            git_calls.append(tuple(argv))
            if tuple(argv) == ("rustc", "-vV"):
                return perf_focus_tests.command(argv, perf_host_tests.RUSTC_VV)
            if tuple(argv) == ("cargo", "-V"):
                return perf_focus_tests.command(argv, "cargo 1.99.0 (abcdef 2026-09-01)\n")
            if tuple(argv[:2]) == ("git", "rev-parse"):
                ref = argv[-1].split("^")[0]
                return perf_focus_tests.command(argv, self.SHAS.get(ref, ref) + "\n")
            if tuple(argv[:3]) == ("git", "worktree", "add"):
                tree = Path(argv[-2])
                manifest = head_manifest if tree.name == "head" else base_manifest
                (tree / perf_settings.APP_MANIFEST).parent.mkdir(parents=True)
                (tree / perf_settings.APP_MANIFEST).write_text(manifest, encoding="utf-8")
                # Each tree's logging crate, with the filtered init only for the trees in `logging_api`.
                (tree / perf_counter_schema_tests.LOGGING_LIB).parent.mkdir(parents=True)
                (tree / perf_counter_schema_tests.LOGGING_LIB).write_text(perf_counter_schema_tests.LOGGING_WITH_FILTER if tree.name in logging_api
                                                else perf_counter_schema_tests.LOGGING_WITHOUT_FILTER, encoding="utf-8")
                if tree.name in hook_trees:
                    hook = tree / perf_harness_sources.APP_SOURCE_DIRECTORY / "app" / "memory_snapshot.rs"
                    hook.parent.mkdir(parents=True, exist_ok=True)
                    hook.write_text(perf_fallback_tests.HOOK_SOURCE, encoding="utf-8")
                if tree.name in api_trees:
                    perf_watcher_tests.write_atlas_retry_api(tree)
                if tree.name in trim_trees:
                    trim = tree / perf_harness_sources.APP_SOURCE_DIRECTORY / "app" / "retention.rs"
                    trim.parent.mkdir(parents=True, exist_ok=True)
                    trim.write_text(perf_atlas_tests.TRIM_SOURCE, encoding="utf-8")
                if tree.name in assets:
                    font = tree / "assets" / "fonts" / "SymbolsNerdFontMono-Regular.ttf"
                    font.parent.mkdir(parents=True)
                    font.write_bytes(b"font")
                if tree.name == "head":
                    (tree / perf_settings.HARNESS_DIRECTORY).mkdir(parents=True)
                    (tree / perf_settings.HARNESS_DIRECTORY / "main.rs").write_text("fn main() {}\n", encoding="utf-8")
            return perf_focus_tests.command(argv, "")

        def answer(step):
            if step.id.startswith("build-"):
                side, example = step.id.split("-", 2)[1:]
                if (side == "base" and base_build != "PASS") or (side == "head" and head_build != "PASS"):
                    return "FAIL", 101, "error[E0599]: no method named `run_action` found\n"
                artifact = {"reason": "compiler-artifact", "target": {"name": example, "kind": ["example"]},
                            "executable": f"/{side}/{example}"}
                return build_status, 0, json.dumps(artifact) + "\n"
            # A listing step's argv[0] is the binary, whose path names its side.
            if any(f"/{side}/" in step.argv[0].replace(os.sep, "/") for side in list_fail):
                return "FAIL", 1, "dyld: Library not loaded: libcairo.2.dylib\n"
            if base_listing is not None and "/base/" in step.argv[0].replace(os.sep, "/"):
                return "PASS", 0, json.dumps(base_listing) + "\n"
            return "PASS", 0, json.dumps(listing or perf_build_tests.LIST_JSON) + "\n"
        gate = perf_watcher_tests.FakeGate(answer)
        args = perf_arguments.parse_args(["--base", "main", "--head", "HEAD", "--scenario", *scenarios, "--runs", "1",
                                          *options])
        plans = []
        # Kept on the test, so a test whose comparison raises still reads its evidence and the runs it planned.
        self.out, self.plans = out, plans
        monitor = {"name": "Built-in Display", "refresh_rate_millihertz": 60000, "scale_factor": 2.0}

        collaborators = None
        if linux_environ is not None:
            collaborators = perf_outcomes.Host(gate, None, host_run, root / "home", root, set(), {}, platform="linux")

        def fake_run(plan, host, evidence):
            plans.append(plan)
            if linux_environ is not None:
                self.assertEqual(host.environ, linux_environ)
                self.assertEqual(os.environ.get("DISPLAY"), ":unowned")
            # When: a test supplies counters runs, they answer every counters plan of either side.
            if counters_run is not None and getattr(plan, "counters", False):
                return counters_run(plan)
            if base_run is not None and plan.side == "base":
                return base_run(plan)
            if head_run is not None and plan.side == "head" and not getattr(plan, "counters", False):
                return head_run(plan)
            if getattr(plan, "counters", False):
                return perf_outcomes_tests.make_outcome(plan=plan, result=perf_counter_schema_tests.counters_result({"window.attempts": 5}, monitor=monitor))
            return perf_display_tests.display_run(60000)(plan)
        printed = io.StringIO()
        # An installed Linux package's assets would win over the worktree's, so this host has none.
        with mock.patch.object(perf_scenarios, "LINUX_SHARED_ASSETS", root / "no-installed-assets"), \
                mock.patch.object(perf_smoke, "production_host", return_value=collaborators), \
                mock.patch.object(perf_execution, "execute_run", side_effect=fake_run), \
                mock.patch.dict(os.environ, environ or {}), \
                contextlib.redirect_stdout(printed):
            context = {"linux_environ": linux_environ} if linux_environ is not None else {}
            code = perf_driver._compare(args, gate, out, work, perf_worktrees.Worktrees(host_run, work), host_run, **context)
        self.printed = printed.getvalue()
        return code, gate, git_calls, plans, work, out


class CompareDriverTests(CompareHarness, unittest.TestCase):
    def test_startup_shard_counts_allocations_only_for_launch_and_reports_both_typing_tails(self):
        # Inject the verified edge at the tree-preparation boundary. Keep selection, sets, plans and report real.
        from perf_adjacent import Edge
        prepare = perf_driver.prepare_trees
        listing = {"schema_version": 1, "scenarios": [perf_build_tests.LIST_JSON["scenarios"][0],
                   dict(id="S2", variants=["default", "spawn"], title="Typing", timeout_s=120, short_timeout_s=30)]}
        controls = ("S1/default", "S2/default", "S2/spawn")
        for platform, partition, checkpoint in (("macOS", "full-2", True), ("macOS", "full-1", False),
                                                 ("Windows", "full-2", False)):
            def prepared(args, *rest):
                shas, trees, digest = prepare(args, *rest)
                args.adjacent = Edge("3" * 40, digest, shas["base"], shas["head"], platform, partition)
                return shas, trees, digest

            selected = (*controls, "S1/startup") if checkpoint else controls
            with self.subTest(platform=platform, partition=partition), \
                    mock.patch.object(perf_driver, "prepare_trees", side_effect=prepared):
                code, _, _, plans, _, out = self.compare(options=("--short", "--alloc"), listing=listing,
                                                         scenarios=selected)
                self.assertEqual(code, 0)
                counted = ("S1/startup",) if checkpoint else selected
                self.assertCountEqual([(plan.side, f"{plan.scenario.id}/{plan.variant}", plan.binary.name)
                                       for plan in plans],
                                      [(side, label, example) for side in ("base", "head")
                                       for example, labels in ((perf_settings.HARNESS_EXAMPLE, selected),
                                                               (perf_settings.ALLOC_EXAMPLE, counted))
                                       for label in labels])
                report = (out / "comparison.md").read_text(encoding="utf-8")
                tails = [line.split("|")[1].strip() for line in report.splitlines()
                         if "keypress-to-present latency p99 (ms)" in line]
                self.assertCountEqual(tails, ["S2/default", "S2/spawn"] if checkpoint else [])

    def test_the_counters_set_runs_on_the_head_only_after_the_timed_set(self):
        # Only the head declares perf-counters: it builds with it and runs a head-only counters set after the
        # timed set, and the base and change cells read n/a.
        code, gate, _calls, plans, _work, out = self.compare(options=("--counters", "--counters-runs", "2"),
                                                             head_manifest=perf_counter_schema_tests.COUNTERS_MANIFEST)
        self.assertEqual(code, 0)
        self.assertEqual([(plan.side, plan.counters) for plan in plans],
                         [("base", False), ("head", False), ("head", True), ("head", True)])
        builds = {step.id: step.argv for step in gate.steps if step.id.startswith("build-")}
        self.assertIn("perf-counters", builds["build-head-perf_scenarios"])
        self.assertNotIn("--features", builds["build-base-perf_scenarios"])
        document = (out / "comparison.md").read_text(encoding="utf-8")
        self.assertIn("| S1/default |  | status | n/a | 2 valid runs |  |", document)
        self.assertIn("| S1/default | workload | window.attempts (count) | n/a | 5 (5–5) | n/a |", document)
        self.assertIn("- Built with `--features perf-counters`: head", document)
        self.assertIn("--counters --counters-runs 2", document)

    def test_the_counters_set_runs_on_both_sides_when_the_base_declares_the_feature(self):
        # Both refs build with the feature, the counters set runs base and head runs after the timed set, and the
        # table compares them like the timed table.
        code, gate, _calls, plans, _work, out = self.compare(options=("--counters", "--counters-runs", "2"),
                                                             head_manifest=perf_counter_schema_tests.COUNTERS_MANIFEST,
                                                             base_manifest=perf_counter_schema_tests.BASE_COUNTERS_MANIFEST)
        self.assertEqual(code, 0)
        self.assertEqual([(plan.side, plan.counters) for plan in plans[:2]], [("base", False), ("head", False)])
        self.assertEqual(sorted(plan.side for plan in plans[2:] if plan.counters), ["base", "base", "head", "head"])
        self.assertEqual(len(plans), 6)
        builds = {step.id: step.argv for step in gate.steps if step.id.startswith("build-")}
        self.assertIn("perf-counters", builds["build-base-perf_scenarios"])
        document = (out / "comparison.md").read_text(encoding="utf-8")
        self.assertIn("| S1/default |  | status | 2 valid runs | 2 valid runs |  |", document)
        self.assertIn("| S1/default | workload | window.attempts (count) | 5 (5–5) | 5 (5–5) | +0.0% |", document)
        self.assertIn("- Built with `--features perf-counters`: base, head", document)

    def test_the_counters_run_count_defaults_to_runs(self):
        # Without --counters-runs the counters set takes --runs.
        _code, _gate, _calls, plans, _work, _out = self.compare(options=("--counters",),
                                                                head_manifest=perf_counter_schema_tests.COUNTERS_MANIFEST)
        self.assertEqual(sum(1 for plan in plans if plan.counters), 1)

    def test_a_base_with_the_feature_but_no_filtered_logging_init_runs_head_only(self):
        # The 4d19e855 case: the base declares perf-counters but lacks the logging API the head's harness calls,
        # so it builds without the feature and the counters set runs on the head only, base n/a.
        code, gate, _calls, plans, _work, out = self.compare(options=("--counters", "--counters-runs", "2"),
                                                             head_manifest=perf_counter_schema_tests.COUNTERS_MANIFEST,
                                                             base_manifest=perf_counter_schema_tests.BASE_COUNTERS_MANIFEST,
                                                             logging_api=("head",))
        self.assertEqual(code, 0)
        builds = {step.id: step.argv for step in gate.steps if step.id.startswith("build-")}
        self.assertNotIn("perf-counters", builds["build-base-perf_scenarios"])
        self.assertIn("perf-counters", builds["build-head-perf_scenarios"])
        self.assertEqual([plan.side for plan in plans if plan.counters], ["head", "head"])
        document = (out / "comparison.md").read_text(encoding="utf-8")
        self.assertIn("| S1/default | workload | window.attempts (count) | n/a | 5 (5–5) | n/a |", document)
        self.assertIn("- Built with `--features perf-counters`: head\n", document)

    def test_a_head_without_the_feature_skips_the_counters_set_and_says_so(self):
        # No head build gets --features, no counters run is planned, and both the log and the table say why.
        code, gate, _calls, plans, _work, out = self.compare(options=("--counters",))
        self.assertEqual(code, 0)
        self.assertFalse(any(plan.counters for plan in plans))
        self.assertFalse(any("--features" in step.argv for step in gate.steps))
        self.assertIn("counters: head does not support them", self.printed)
        self.assertIn("counters: head does not support them", (out / "comparison.md").read_text(encoding="utf-8"))

    def test_contention_overhead_uses_only_the_two_head_populations(self):
        # The head has one timed run and two counters runs; the base lacks counters. An
        # overhead row must still name both head populations, separate from the verdict.
        listing = {"schema_version": 1, "scenarios": [
            {"id": "S13", "variants": ["default"], "title": "Contention", "timeout_s": 120, "short_timeout_s": 30}]}
        for enabled in (True, False):
            options = ("--counters", "--counters-runs", "2") if enabled else ()
            code, _gate, _calls, plans, _work, out = self.compare(
                options=options, head_manifest=perf_counter_schema_tests.COUNTERS_MANIFEST,
                listing=listing, scenarios=("S13",))
            self.assertEqual(code, 0)
            document = (out / "comparison.md").read_text(encoding="utf-8")
            if not enabled:
                self.assertNotIn("### Counters overhead", document)
                continue
            self.assertEqual([plan.side for plan in plans if plan.counters], ["head", "head"])
            self.assertIn("### Counters overhead (S2, S3 and S13)", document)
            overhead = document.split("### Counters overhead", 1)[1].split("###", 1)[0]
            self.assertIn("| S13/default | status | 1 valid run | 2 valid runs |", overhead)
            self.assertNotIn("| Verdict |", overhead)

    def test_the_overhead_table_includes_typing_but_not_startup(self):
        # The head's counters runs against its timed runs, for S2 here and never for S1.
        listing = {"schema_version": 1, "scenarios": perf_build_tests.LIST_JSON["scenarios"] + [
            {"id": "S2", "variants": ["default"], "title": "Typing", "timeout_s": 120, "short_timeout_s": 30}]}
        _code, _gate, _calls, _plans, _work, out = self.compare(
            options=("--counters",), head_manifest=perf_counter_schema_tests.COUNTERS_MANIFEST, listing=listing, scenarios=("S1", "S2"))
        document = (out / "comparison.md").read_text(encoding="utf-8")
        overhead = document.split("### Counters overhead", 1)[1].split("###", 1)[0]
        self.assertIn("counters-on vs counters-off on the head; sequential sets, not interleaved", overhead)
        self.assertIn("| S2/default | status | 1 valid run | 1 valid run |", overhead)
        self.assertNotIn("S1/default", overhead)

    def test_a_build_whose_compiler_helper_was_cleaned_still_builds(self):
        # On Windows a finished build whose linker helper the gate cleaned ends CLEANED_NOT_NATURAL, exit 0;
        # its binary is used, and each build is the gate's reviewed step.
        code, gate, _git_calls, plans, _work, _out = self.compare(build_status="CLEANED_NOT_NATURAL")
        self.assertEqual(code, 0)
        # Both fixture trees define S1/atlas-retry's methods, so both build the plain set with that cfg on.
        plain = gate.PERF_CFG_BUILDS[(("perf_atlas_retry_api",), ())]
        self.assertIs(gate.steps[0], plain["build-head-perf_scenarios"])
        self.assertIs(gate.steps[1], plain["build-base-perf_scenarios"])
        self.assertEqual({plan.binary for plan in plans}, {Path("/base/perf_scenarios"), Path("/head/perf_scenarios")})

    def test_comparison_builds_each_tree_with_its_own_target_and_writes_the_table(self):
        # Head first, one CARGO_TARGET_DIR per ref, the head's harness on both trees, runs alternating.
        code, gate, git_calls, plans, work, out = self.compare()
        self.assertEqual(code, 0)
        adds = [call for call in git_calls if call[1:3] == ("worktree", "add")]
        self.assertEqual(adds, [("git", "worktree", "add", "--detach", str(work / "head"), self.SHAS["HEAD"]),
                                ("git", "worktree", "add", "--detach", str(work / "base"), self.SHAS["main"])])
        self.assertEqual(gate.roots[:2], [work / "head", work / "base"])
        self.assertEqual([environ["CARGO_TARGET_DIR"] for environ in gate.environs[:2]],
                         [str(work / "target-head"), str(work / "target-base")])
        self.assertIn("--release", gate.steps[0].argv)
        self.assertEqual(perf_harness_sources.tree_harness_hash(work / "base"), perf_harness_sources.tree_harness_hash(work / "head"))
        self.assertEqual([plan.side for plan in plans], ["base", "head"])
        self.assertEqual({plan.binary for plan in plans}, {Path("/base/perf_scenarios"), Path("/head/perf_scenarios")})
        document = (out / "comparison.md").read_text(encoding="utf-8")
        self.assertIn("| S1/default | status | 1 valid run | 1 valid run |", document)
        self.assertIn(self.SHAS["main"], document)
        self.assertIn(perf_harness_sources.tree_harness_hash(work / "head"), document)
        self.assertIn("- Measurement display: Built-in Display, 60 Hz, scale 2", document)

    def test_a_short_comparison_plans_short_runs_and_says_so(self):
        # `--short` reaches every run, and the table's details say the runs were short and how it was invoked.
        _code, _gate, _git_calls, plans, _work, out = self.compare(options=("--short",))
        self.assertTrue(plans and all(plan.short for plan in plans))
        document = (out / "comparison.md").read_text(encoding="utf-8")
        self.assertIn("--runs 1 --short", document)
        self.assertIn("- Run length: short", document)
        _code, _gate, _git_calls, plans, _work, out = self.compare()
        self.assertFalse(any(plan.short for plan in plans))
        self.assertIn("- Run length: full", (out / "comparison.md").read_text(encoding="utf-8"))

    def test_the_details_record_release_profile_overrides(self):
        # A CI run that relaxes the release profile to fit its time budget says so beside the table.
        overrides = {"CARGO_PROFILE_RELEASE_LTO": "off", "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "16"}
        with mock.patch.dict(os.environ, {}, clear=False):
            for name in list(os.environ):
                if name.startswith("CARGO_PROFILE_RELEASE_"):
                    del os.environ[name]
            _code, _gate, _git_calls, _plans, _work, out = self.compare(environ=overrides)
            document = (out / "comparison.md").read_text(encoding="utf-8")
            self.assertIn("- Release profile overrides (both refs): CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 "
                          "CARGO_PROFILE_RELEASE_LTO=off", document)
            _code, _gate, _git_calls, _plans, _work, out = self.compare()
            self.assertIn("- Release profile overrides (both refs): none",
                          (out / "comparison.md").read_text(encoding="utf-8"))

    def test_each_side_runs_in_its_own_worktree(self):
        # A run's cwd is the worktree that built its binary, so asset_dir() finds that ref's own assets.
        _code, _gate, _git_calls, plans, work, _out = self.compare()
        self.assertEqual({(plan.side, plan.source_root) for plan in plans},
                         {("base", work / "base"), ("head", work / "head")})

    def test_a_tree_without_its_own_assets_cannot_run(self):
        # A base without its assets is blocked with the reason; a head without them fails the comparison.
        code, _gate, _git_calls, plans, _work, out = self.compare(assets=("head",))
        self.assertEqual(code, 0)
        self.assertEqual([plan.side for plan in plans], ["head"])
        self.assertIn("blocked: base cannot run perf_scenarios", (out / "comparison.md").read_text(encoding="utf-8"))
        with self.assertRaises(ValueError):
            self.compare(assets=("base",))

    def test_a_base_that_cannot_build_prints_blocked_with_the_error(self):
        # The head is still measured, and the table names the base's compiler error.
        code, _gate, _git_calls, plans, _work, out = self.compare(base_build="FAIL")
        self.assertEqual(code, 0)
        self.assertEqual([plan.side for plan in plans], ["head"])
        self.assertIn("blocked: base cannot build perf_scenarios: error[E0599]", (out / "comparison.md").read_text(encoding="utf-8"))



class StrictBaseTests(CompareHarness, unittest.TestCase):
    """`--require-base`: a CI comparison whose base cannot build, list or measure fails instead of passing."""

    STRICT = ("--require-base",)

    LINUX_OPTIONS = ("--require-base", "--short", "--runs", "2")
    LINUX_SCENARIOS = ("S2", "S3", "S7")

    def linux_listing(self):
        """The short comparison selects defaults even when the catalogue advertises other variants."""
        return {"schema_version": 1, "capabilities": {"latency_split_schema": 1, "phase_kinds": 1},
                "scenarios": [dict(id=name, title=name, variants=["default", "other"], timeout_s=120,
                                   short_timeout_s=30, run_caps={"default": 2, "other": 1}) for name in self.LINUX_SCENARIOS]}

    def compare_linux(self, options=LINUX_OPTIONS, scenarios=LINUX_SCENARIOS, listing=None,
                      head_run=perf_linux_validation_tests.linux_outcome, **changes):
        """Inject a private display distinct from the process's, with valid CPU-rendered Linux receipts."""
        environ = dict(DISPLAY=":unowned", CARGO_PROFILE_RELEASE_LTO="off", CARGO_PROFILE_RELEASE_CODEGEN_UNITS="16",
                       GITHUB_RUN_ID="77", GITHUB_RUN_ATTEMPT="2", PERF_SHARD="full-software",
                       PERF_JOB_NAME="Linux before/after comparison (full-software)", HOSTNAME="private-runner-name")
        linux_environ = dict(environ, DISPLAY=":91", VK_ICD_FILENAMES=perf_linux_validation_tests.ICD,
                             SONICTERM_PERF_X11_DISPLAY=":91", WINIT_X11_SCALE_FACTOR="1", PRIVATE_VALUE="not-for-report")
        with mock.patch.object(perf_driver.sys, "platform", "linux"):
            return self.compare(options=("--base", self.SHAS["main"], "--head", self.SHAS["HEAD"], *options),
                                scenarios=scenarios, listing=listing or self.linux_listing(), environ=environ,
                                linux_environ=linux_environ, base_run=perf_linux_validation_tests.linux_outcome,
                                head_run=head_run, **changes)

    def test_linux_builds_both_examples_but_measures_only_the_three_default_pairs(self):
        # Both roots must compile under each ref's own target. Only the normal binary gets the timed ABBA runs.
        code, gate, calls, plans, work, out = self.compare_linux(
            base_manifest=perf_counter_schema_tests.BASE_COUNTERS_MANIFEST,
            head_manifest=perf_counter_schema_tests.COUNTERS_MANIFEST)
        self.assertEqual(code, perf_settings.EXIT_PASS)
        self.assertEqual([step.id for step in gate.steps], ["build-head-perf_scenarios", "build-head-perf_scenarios_alloc",
                         "build-base-perf_scenarios", "build-base-perf_scenarios_alloc", "list-scenarios", "list-scenarios"])
        for index, side in enumerate(("head", "head", "base", "base")):
            self.assertEqual(gate.roots[index], work / side)
            self.assertEqual(gate.environs[index]["CARGO_TARGET_DIR"], str(work / f"target-{side}"))
            self.assertEqual(gate.environs[index]["CARGO_PROFILE_RELEASE_LTO"], "off")
            self.assertEqual(gate.environs[index]["CARGO_PROFILE_RELEASE_CODEGEN_UNITS"], "16")
            self.assertIn("--release", gate.steps[index].argv)
            self.assertIn("perf-counters", gate.steps[index].argv)
            self.assertEqual(tuple(gate.steps[index].harness_cfgs), ("perf_atlas_retry_api",))
        self.assertFalse(set(calls).intersection(perf_worktrees.HOST_COMMANDS.values()))
        self.assertEqual([(plan.scenario.id, plan.side) for plan in plans],
                         [(name, side) for name in self.LINUX_SCENARIOS for side in ("base", "head", "head", "base")])
        for plan in plans:
            self.assertEqual((plan.variant, plan.short, plan.laps, plan.counters), ("default", True, False, False))
            self.assertEqual(plan.binary, Path(f"/{plan.side}/perf_scenarios"))
            self.assertEqual(plan.harness_hash, perf_harness_sources.tree_harness_hash(work / plan.side))
        identity = json.loads((out / perf_inventory.RUN_IDENTITY_FILE).read_text(encoding="utf-8"))
        self.assertEqual((identity["base_sha"], identity["head_sha"]), (self.SHAS["main"], self.SHAS["HEAD"]))
        self.assertEqual({plan.harness_hash for plan in plans}, {identity["harness_hash"]})
        self.assertIs(identity["guard_api"], False)
        self.assertEqual(identity["capabilities"]["phase_kinds"], 1)
        self.assertEqual([(entry["label"], entry["dataset"]) for entry in identity["sets"]],
                         [(f"{name}/default", "timed") for name in self.LINUX_SCENARIOS])
        for entry in identity["sets"]:
            self.assertEqual(entry["base"]["accepted"], ["01-base", "04-base"])
            self.assertEqual(entry["head"]["accepted"], ["02-head", "03-head"])
        timing = json.loads((out / "timing.json").read_text(encoding="utf-8"))
        self.assertEqual((timing["run_id"], timing["run_attempt"], timing["shard"]), ("77", "2", "full-software"))
        document = (out / "comparison.md").read_text(encoding="utf-8")
        for text in ("private X11/Xvfb :91", "screen, unknown Hz, scale 1", "llvmpipe", "software-only", "informational",
                     "linux-display.json", "perf_scenarios_alloc"):
            self.assertIn(text, document)
        for text in (":unowned", "not-for-report", "private-runner-name", "Low Power Mode"):
            self.assertNotIn(text, document)

    def test_linux_rejects_incomplete_or_different_catalogues_before_any_attempt(self):
        # A base must build and list the same harness contract; even identical low caps cannot shrink the pair.
        changed = self.linux_listing()
        changed["capabilities"].pop("phase_kinds")
        missing = self.linux_listing()
        missing["scenarios"][1]["variants"] = ["other"]
        missing["scenarios"][1].pop("run_caps")
        capped = self.linux_listing()
        capped["scenarios"][2]["run_caps"]["default"] = 1
        for changes, reason in ((dict(base_build="FAIL"), "base cannot build"), (dict(list_fail=("base",)), "--list"),
                                (dict(base_listing=changed), "catalogues differ"), (dict(base_listing=missing), "catalogues differ"),
                                (dict(listing=missing), "unknown scenario"), (dict(listing=capped), "cap")):
            with self.subTest(reason=reason):
                with self.assertRaisesRegex(ValueError, reason):
                    self.compare_linux(**changes)
                self.assertEqual(self.plans, [])
                self.assertIn("Stopped comparison", (self.out / "comparison.md").read_text(encoding="utf-8"))

    def test_linux_rejects_nonstandard_sets_and_variants(self):
        # The explicit Linux context cannot fall back to a smaller sample, a lenient base or extra sets.
        for options in (("--short", "--runs", "2"), ("--require-base", "--runs", "2"), ("--require-base", "--short"),
                        *(self.LINUX_OPTIONS + (flag,) for flag in ("--alloc", "--counters", "--laps"))):
            with self.subTest(options=options), self.assertRaisesRegex(ValueError, "Linux"):
                self.compare_linux(options=options)
        with self.assertRaisesRegex(ValueError, "Linux"):
            self.compare_linux(scenarios=("S2/other", "S3", "S7"))
        with self.assertRaisesRegex(ValueError, "Linux"):
            self.compare_linux(options=(*self.LINUX_OPTIONS, "--base", "main"))

    def test_linux_host_reads_only_display_and_machine_facts_without_a_hostname(self):
        # Read fresh system facts for each comparison, never the node name or the entire environment.
        files = {Path("/etc/os-release"): 'PRETTY_NAME="Ubuntu Linux"\n',
                 Path("/proc/cpuinfo"): "model name\t: Test CPU\n", Path("/proc/meminfo"): "MemTotal: 8388608 kB\n"}
        environ = {"DISPLAY": ":91", "HOSTNAME": "private-name", "OTHER": "unrelated"}
        with mock.patch.object(Path, "read_text", autospec=True, side_effect=lambda source, **kwargs: files[source]):
            outputs = perf_host_info.linux_host_outputs(environ)
        self.assertEqual(outputs, {"os": "Ubuntu Linux", "cpu": "Test CPU", "memory": "8 GiB", "display": ":91"})
        text = "\n".join(perf_host_info.host_block_linux(outputs, None, None))
        for fact in ("Ubuntu Linux", "Test CPU", "8 GiB", "private X11/Xvfb :91"):
            self.assertIn(fact, text)
        with mock.patch.object(Path, "read_text", side_effect=OSError):
            unavailable = perf_host_info.linux_host_outputs({"DISPLAY": ":93"})
        self.assertEqual(unavailable, {"os": "unavailable", "cpu": "unavailable", "memory": "unavailable", "display": ":93"})

    def test_linux_stop_keeps_accepted_attempts_and_marks_unreached_variants(self):
        # A cleanup failure in S3 stops before S7, without dropping the completed S2 inventory.
        with self.assertRaisesRegex(perf_sets.StopComparison, "S3/default timed head: cleanup"):
            self.compare_linux(head_run=on_scenario("S3", perf_smoke_tests.outcome_of("survivor"),
                                                   perf_linux_validation_tests.linux_outcome))
        identity = json.loads((self.out / perf_inventory.RUN_IDENTITY_FILE).read_text(encoding="utf-8"))
        self.assertEqual(identity["sets"][0]["head"]["accepted"], ["02-head", "03-head"])
        document = (self.out / "comparison.md").read_text(encoding="utf-8")
        self.assertIn("S7/default: not measured", document)
        self.assertIn("linux-display.json", document)
        self.assertFalse((self.out / "timing.json").exists())

    def test_search_history_plans_the_same_overlay_for_base_and_head_in_both_sets(self):
        # The base fixture has no harness of its own. Its overlaid binary must get this variant, not S8/default.
        listing = {"schema_version": 1, "scenarios": [{"id": "S8", "variants": ["default", "history"],
                   "title": "search", "timeout_s": 300, "short_timeout_s": 240, "run_caps": {"history": 2}}]}
        code, _gate, _calls, plans, _work, _out = self.compare(
            scenarios=("S8/history",), listing=listing, options=(*self.STRICT, "--counters", "--short"),
            base_manifest=perf_counter_schema_tests.BASE_COUNTERS_MANIFEST,
            head_manifest=perf_counter_schema_tests.COUNTERS_MANIFEST)
        self.assertEqual(code, perf_settings.EXIT_PASS)
        self.assertCountEqual([(plan.side, plan.variant, plan.counters) for plan in plans],
                              [(side, "history", counters) for side in ("base", "head") for counters in (False, True)])
        self.assertEqual(len({plan.harness_hash for plan in plans}), 1)

    def test_a_base_build_failure_raises_like_the_heads(self):
        # Under --require-base the base's compiler error ends the comparison before any run.
        with self.assertRaisesRegex(ValueError, "the base cannot build perf_scenarios: error\\[E0599\\]"):
            self.compare(base_build="FAIL", options=self.STRICT)

    def test_a_base_asset_problem_raises_like_the_heads(self):
        # A base whose own assets are missing would measure another font, so the strict comparison stops.
        with self.assertRaisesRegex(ValueError, "the base cannot run perf_scenarios"):
            self.compare(assets=("head",), options=self.STRICT)

    def test_a_base_that_cannot_list_raises(self):
        # Both binaries must load and list their scenarios before anything is measured.
        with self.assertRaisesRegex(ValueError, "--list"):
            self.compare(list_fail=("base",), options=self.STRICT)

    def test_a_base_blocked_at_runtime_fails_and_marks_the_table_incomplete(self):
        # A base retired by an exit-5 run leaves a head-only table: exit 1, and comparison.md says so first.
        code, _gate, _calls, _plans, _work, out = self.compare(base_run=perf_smoke_tests.outcome_of("blocked"), options=self.STRICT)
        self.assertEqual(code, perf_settings.EXIT_FAIL)
        document = (out / "comparison.md").read_text(encoding="utf-8")
        self.assertTrue(document.startswith("**Incomplete comparison:**"), document[:200])
        self.assertIn("S1/default timed base", document.split("\n", 1)[0])

    def test_a_base_out_of_retries_fails(self):
        # A base that never produces a valid run is retired by the schedule; strict mode fails on it.
        code, _gate, _calls, _plans, _work, out = self.compare(base_run=perf_smoke_tests.outcome_of("invalid"), options=self.STRICT)
        self.assertEqual(code, perf_settings.EXIT_FAIL)
        self.assertTrue((out / "comparison.md").read_text(encoding="utf-8").startswith("**Incomplete comparison:**"))

    def test_both_sides_blocked_fail_rather_than_report_blocked(self):
        # Without the flag a blocked head exits 3; under it every missing side is a failure.
        blocked = perf_sets.SetResult("S1/default", "timed", perf_metrics.SideRuns(blocked="exit 5"),
                                 perf_metrics.SideRuns(blocked="exit 5"), target_runs=5)
        self.assertEqual(perf_sets.comparison_exit([blocked], require_base=False), perf_settings.EXIT_BLOCKED)
        self.assertEqual(perf_sets.comparison_exit([blocked], require_base=True), perf_settings.EXIT_FAIL)
        self.assertEqual(len(perf_sets.strict_problems([blocked])), 2)

    def test_a_side_short_of_its_runs_is_a_problem(self):
        # Valid runs below the set's target are incomplete even when nothing was marked blocked.
        short = perf_sets.SetResult("S1/default", "timed", perf_metrics.SideRuns(outcomes=[object()] * 5),
                               perf_metrics.SideRuns(outcomes=[object()] * 4), target_runs=5)
        self.assertEqual(perf_sets.strict_problems([short]), ["S1/default timed head: 4 of 5 valid runs"])

    def test_an_empty_result_set_fails(self):
        # A strict comparison that ran no set measured nothing, so it cannot pass; a lenient one is unchanged.
        self.assertEqual(perf_sets.strict_problems([]), ["no scenario set ran"])
        self.assertEqual(perf_sets.comparison_exit([], require_base=True), perf_settings.EXIT_FAIL)
        self.assertEqual(perf_sets.comparison_exit([], require_base=False), perf_settings.EXIT_PASS)

    def test_a_set_without_a_positive_target_fails(self):
        # A set whose target was never set (0) would pass with no runs at all; each side is named.
        unset = perf_sets.SetResult("S1/default", "timed", perf_metrics.SideRuns(), perf_metrics.SideRuns())
        self.assertEqual(perf_sets.strict_problems([unset]), ["S1/default timed base: target 0 is not positive",
                                                         "S1/default timed head: target 0 is not positive"])
        self.assertEqual(perf_sets.comparison_exit([unset], require_base=True), perf_settings.EXIT_FAIL)

    def test_more_valid_runs_than_the_target_fails(self):
        # Counts must be exact: six base runs against a target of five is not the comparison that was planned.
        extra = perf_sets.SetResult("S1/default", "timed", perf_metrics.SideRuns(outcomes=[object()] * 6),
                               perf_metrics.SideRuns(outcomes=[object()] * 5), target_runs=5)
        self.assertEqual(perf_sets.strict_problems([extra]), ["S1/default timed base: 6 of 5 valid runs"])
        self.assertEqual(perf_sets.comparison_exit([extra], require_base=True), perf_settings.EXIT_FAIL)

    def test_the_counters_exception_survives_exact_counts(self):
        # A head-only counters set (base without perf-counters) still passes when the head has exactly its runs.
        head_only = perf_sets.SetResult("S1/default", "counters", perf_metrics.SideRuns(blocked=perf_counter_rows.COUNTERS_HEAD_ONLY),
                                   perf_metrics.SideRuns(outcomes=[object()] * 2), target_runs=2)
        self.assertEqual(perf_sets.strict_problems([head_only]), [])

    def test_a_counters_set_whose_base_has_no_feature_still_passes_with_n_a(self):
        # The one allowed gap: a base without perf-counters runs no counters set, and its cells read n/a.
        code, _gate, _calls, _plans, _work, out = self.compare(
            options=self.STRICT + ("--counters", "--counters-runs", "2"), head_manifest=perf_counter_schema_tests.COUNTERS_MANIFEST)
        self.assertEqual(code, perf_settings.EXIT_PASS)
        document = (out / "comparison.md").read_text(encoding="utf-8")
        self.assertNotIn("Incomplete comparison", document)
        self.assertIn("| S1/default | workload | window.attempts (count) | n/a | 5 (5–5) | n/a |", document)
        self.assertIn("--require-base", document)

    def test_without_the_flag_a_blocked_base_still_passes(self):
        # A local comparison stays lenient: the head is measured and the base reads blocked, exit 0.
        code, _gate, _calls, _plans, _work, out = self.compare(base_run=perf_smoke_tests.outcome_of("blocked"))
        self.assertEqual(code, perf_settings.EXIT_PASS)
        self.assertNotIn("Incomplete comparison", (out / "comparison.md").read_text(encoding="utf-8"))


# S1 and S2, so a test can show what happens to the variant after the one that failed.
TWO_VARIANTS = {"schema_version": 1, "scenarios": perf_build_tests.LIST_JSON["scenarios"] + [
    {"id": "S2", "variants": ["default"], "title": "Typing", "timeout_s": 120, "short_timeout_s": 30}]}


def on_scenario(scenario_id, failing, otherwise=None):
    """A run answer that gives `failing(plan)` for `scenario_id`'s runs and a valid display run for the others."""
    def answer(plan):
        if plan.scenario.id == scenario_id:
            return failing(plan)
        return (otherwise or perf_display_tests.display_run(60000))(plan)
    return answer


class FailureDriverTests(CompareHarness, unittest.TestCase):
    """A failing variant costs little time, stops only itself unless the host is unsafe, and always leaves a table."""

    def document(self):
        return (self.out / "comparison.md").read_text(encoding="utf-8")

    def incomplete(self):
        """The Incomplete section's lines."""
        return self.document().split("### Incomplete", 1)[1].split("###", 1)[0]

    def test_a_shared_timeout_stops_after_one_retry_a_side_and_skips_the_counters_set(self):
        # Both sides time out on every run: two runs a side end the variant, the counters set never runs, and the
        # comparison fails quickly, naming the gap as missing evidence.
        code, _gate, _calls, plans, _work, _out = self.compare(
            options=("--counters",), head_manifest=perf_counter_schema_tests.COUNTERS_MANIFEST,
            base_run=perf_sets_tests.timeout_run, head_run=perf_sets_tests.timeout_run)
        self.assertEqual(code, perf_settings.EXIT_FAIL)
        self.assertEqual([plan.side for plan in plans], ["base", "head", "head", "base"])
        self.assertFalse(any(plan.counters for plan in plans))
        incomplete = self.incomplete()
        self.assertIn("- S1/default timed: base and head both failed with timeout on 2 consecutive runs each", incomplete)
        self.assertIn("missing comparison evidence, not proof of a harness defect", incomplete)
        self.assertIn("- S1/default counters: not run: the variant ended in its timed set", incomplete)
        self.assertNotIn("| S1/default | status", self.document())

    def test_a_head_only_timeout_keeps_the_full_budget_and_fails(self):
        # The base measures; the head is retried RETRY_LIMIT times, keeps its failed row, and its counters set is
        # skipped because the variant already failed.
        code, _gate, _calls, plans, _work, _out = self.compare(
            options=("--counters",), head_manifest=perf_counter_schema_tests.COUNTERS_MANIFEST,
            head_run=perf_sets_tests.timeout_run)
        self.assertEqual(code, perf_settings.EXIT_FAIL)
        self.assertEqual([plan.side for plan in plans], ["base"] + ["head"] * (perf_settings.RETRY_LIMIT + 1))
        self.assertIn("| S1/default | status | 1 valid run | failed: no 1 valid runs", self.document())
        self.assertIn("- S1/default timed head: failed: no 1 valid runs after 3 retries", self.incomplete())
        self.assertIn("- S1/default counters: not run: the variant ended in its timed set", self.incomplete())

    def test_a_focus_failure_on_both_sides_still_retries(self):
        # The runner can cause a focus failure, so both sides keep their budgets: seven runs before the head fails.
        theft = perf_smoke_tests.outcome_of("theft")
        code, _gate, _calls, plans, _work, _out = self.compare(base_run=theft, head_run=theft)
        self.assertEqual(code, perf_settings.EXIT_FAIL)
        self.assertEqual([plan.side for plan in plans], ["base", "head", "head", "base", "base", "head", "head"])
        self.assertIn("- S1/default timed head: failed: no 1 valid runs after 3 retries: focus", self.incomplete())

    def test_a_schema_error_mid_set_marks_only_its_variant_incomplete(self):
        # S1's head result breaks the schema: S1 is recorded incomplete with the reason, S2 still runs and keeps its
        # table row, and the comparison fails because S1 has no evidence.
        code, _gate, _calls, plans, _work, _out = self.compare(
            scenarios=("S1", "S2"), listing=TWO_VARIANTS, head_run=on_scenario("S1", perf_sets_tests.schema_run))
        self.assertEqual(code, perf_settings.EXIT_FAIL)
        self.assertEqual([(plan.scenario.id, plan.side) for plan in plans],
                         [("S1", "base"), ("S1", "head"), ("S2", "base"), ("S2", "head")])
        document = self.document()
        self.assertTrue(document.startswith("## Performance comparison"), document[:120])
        self.assertIn("| S2/default | status | 1 valid run | 1 valid run |", document)
        self.assertNotIn("| S1/default | status", document)
        self.assertIn("- S1/default timed: head: schema: phases is not a list of objects", self.incomplete())

    def test_a_cleanup_failure_stops_everything_and_leaves_a_partial_report(self):
        # Survivors of S1's head run may disturb every later run, so the comparison stops at once: S2 never runs,
        # and comparison.md and run-identity.json still name both variants' state.
        with self.assertRaises(perf_sets.StopComparison) as raised:
            self.compare(scenarios=("S1", "S2"), listing=TWO_VARIANTS,
                         head_run=on_scenario("S1", perf_smoke_tests.outcome_of("survivor")))
        self.assertIn("S1/default timed head: cleanup", str(raised.exception))
        self.assertEqual([(plan.scenario.id, plan.side) for plan in self.plans], [("S1", "base"), ("S1", "head")])
        document = self.document()
        self.assertTrue(document.startswith("**Stopped comparison:** S1/default timed head: cleanup"), document[:200])
        incomplete = self.incomplete()
        self.assertIn("- S1/default timed: stopped: S1/default timed head: cleanup", incomplete)
        self.assertIn("- S2/default: not measured: the comparison stopped before reaching it", incomplete)
        identity = json.loads((self.out / perf_inventory.RUN_IDENTITY_FILE).read_text(encoding="utf-8"))
        self.assertEqual([(entry["label"], entry["dataset"]) for entry in identity["sets"]], [("S1/default", "timed")])
        self.assertTrue(identity["sets"][0]["head"]["status"].startswith("stopped: "))
        self.assertEqual(identity["sets"][0]["base"]["accepted"], [])

    def test_sigterm_mid_comparison_writes_a_partial_report(self):
        # A cancelled job sends SIGTERM: the handler the comparison installed ends the run in flight, the measured S1
        # keeps its row in its existing format, S2 is named incomplete, and the previous handler is restored.
        before = signal.getsignal(signal.SIGTERM)
        progress = []

        def cancel(plan):
            progress.append(self.document())
            handler = signal.getsignal(signal.SIGTERM)
            self.assertTrue(callable(handler) and handler is not before, handler)
            handler(signal.SIGTERM, None)
            raise AssertionError("the handler did not end the run")
        with self.assertRaises(perf_sets.StopComparison) as raised:
            self.compare(scenarios=("S1", "S2"), listing=TWO_VARIANTS, head_run=on_scenario("S2", cancel))
        self.assertEqual(str(raised.exception), "cancelled by SIGTERM")
        self.assertIs(signal.getsignal(signal.SIGTERM), before)
        self.assertTrue(progress[0].startswith("**Comparison in progress:** 1 of 2 variants measured."), progress[0][:120])
        document = self.document()
        self.assertTrue(document.startswith("**Stopped comparison:** cancelled by SIGTERM."), document[:200])
        self.assertIn("| S1/default | status | 1 valid run | 1 valid run |", document)
        incomplete = self.incomplete()
        self.assertIn("- S2/default timed: stopped: cancelled by SIGTERM", incomplete)
        self.assertIn("- S2/default: the comparison stopped while measuring it", incomplete)

    def test_run_identity_and_a_progress_report_exist_before_the_first_run(self):
        # A job killed outright still leaves both files: they are written before measuring and on every variant.
        seen = []

        def first(plan):
            identity = json.loads((self.out / perf_inventory.RUN_IDENTITY_FILE).read_text(encoding="utf-8"))
            seen.append((identity["sets"], self.document().split("\n", 1)[0]))
            return perf_display_tests.display_run(60000)(plan)
        code, _gate, _calls, _plans, _work, _out = self.compare(base_run=first)
        self.assertEqual(code, perf_settings.EXIT_PASS)
        self.assertEqual(seen[0], ([], "**Comparison in progress:** 0 of 1 variants measured."))
        self.assertNotIn("Comparison in progress", self.document())
        self.assertNotIn("### Incomplete", self.document())
        self.assertFalse(any(path.name.endswith(".partial") for path in self.out.iterdir()))


class PreparingReportTests(CompareHarness, unittest.TestCase):
    """A comparison that stops before measuring still leaves comparison.md naming the step, and its handlers."""

    PREPARING = "**Comparison preparing:** building and listing both refs; no variant is measured yet."

    def document(self):
        return (self.out / "comparison.md").read_text(encoding="utf-8")

    def assert_stopped_while_preparing(self, reason):
        """comparison.md opens stopped with `reason` during the build-and-list step; nothing measured, no identity."""
        document = self.document()
        self.assertTrue(document.startswith(f"**Stopped comparison:** {reason}"), document[:300])
        self.assertIn(", while building and listing both refs. No variant was measured", document)
        self.assertEqual(self.plans, [])
        # An incomplete identity would make perf-flags refuse the run's other artifacts, so none is written.
        self.assertFalse((self.out / perf_inventory.RUN_IDENTITY_FILE).exists())

    def test_a_head_build_failure_leaves_a_report_and_restores_the_handler(self):
        # The head's compiler error ends the comparison as before (ValueError, exit 1 in compare_main), and the
        # report says so instead of being absent.
        before = signal.getsignal(signal.SIGTERM)
        with self.assertRaisesRegex(ValueError, "the head cannot build perf_scenarios"):
            self.compare(head_build="FAIL")
        self.assert_stopped_while_preparing("ValueError: the head cannot build perf_scenarios")
        self.assertIs(signal.getsignal(signal.SIGTERM), before)

    def test_a_failed_listing_leaves_a_report_and_restores_the_handler(self):
        # A head binary that cannot load fails its `--list`; the banner keeps the error's first line and the
        # details keep its log tail.
        before = signal.getsignal(signal.SIGTERM)
        with self.assertRaisesRegex(ValueError, "--list"):
            self.compare(list_fail=("head",))
        self.assert_stopped_while_preparing("ValueError: `")
        self.assertIn("libcairo.2.dylib", self.document())
        self.assertIs(signal.getsignal(signal.SIGTERM), before)

    def test_sigterm_during_a_build_is_a_cancel_with_a_report(self):
        # A cancelled job's SIGTERM reaches the comparison's handler mid-build; run_step turns the interrupt into a
        # failed build, which the comparison reports as the cancel it was, while the report read preparing.
        before = signal.getsignal(signal.SIGTERM)
        during = []

        def cancelled_build(*_args, **_kwargs):
            during.append(self.document())
            handler = signal.getsignal(signal.SIGTERM)
            self.assertTrue(callable(handler) and handler is not before, handler)
            try:
                handler(signal.SIGTERM, None)
            except KeyboardInterrupt:
                # run_step catches the interrupt, kills the build and reports it INTERRUPTED, a failed build.
                pass
            raise ValueError("the head cannot build perf_scenarios: interrupted")
        with mock.patch.object(perf_driver, "build_sides", side_effect=cancelled_build), \
                self.assertRaises(perf_sets.StopComparison) as raised:
            self.compare()
        self.assertEqual(str(raised.exception), "cancelled by SIGTERM")
        self.assertTrue(during[0].startswith(self.PREPARING), during[0][:200])
        self.assert_stopped_while_preparing("cancelled by SIGTERM")
        self.assertIs(signal.getsignal(signal.SIGTERM), before)


class BuildingComparisonRecordTests(CompareHarness, unittest.TestCase):
    """What a comparison that builds both refs itself records about those builds and its own timing."""

    def test_timing_marks_are_written_in_order(self):
        # timing.json carries the run, attempt, job, partition and ordered marks the critical-path report reads.
        environ = {"GITHUB_RUN_ID": "37118041050", "GITHUB_RUN_ATTEMPT": "2",
                   "PERF_JOB_NAME": "macOS before/after comparison (core-1)", "PERF_SHARD": "core-1"}
        with mock.patch.dict(os.environ, environ):
            _code, _gate, _calls, _plans, _work, out = self.compare()
        timing = json.loads((out / "timing.json").read_text(encoding="utf-8"))
        self.assertEqual((timing["run_id"], timing["run_attempt"], timing["job"], timing["shard"]),
                         ("37118041050", "2", "macOS before/after comparison (core-1)", "core-1"))
        marks = [timing["marks"][name] for name in perf_driver.perf_build_policy.TIMING_MARKS]
        self.assertEqual(marks, sorted(marks))

    def test_the_details_name_this_jobs_own_builds(self):
        # Every comparison builds both refs on its own runner, one target directory per ref.
        _code, _gate, _calls, _plans, _work, out = self.compare()
        self.assertIn("in each worktree, one CARGO_TARGET_DIR per ref", (out / "comparison.md").read_text(encoding="utf-8"))

    def test_the_lto_setting_is_read_from_the_tree_without_an_override(self):
        # run-identity.json's profile: the CARGO_PROFILE_RELEASE_LTO override when set, else the tree's own
        # [profile.release] lto, else `unset`; another table's lto never counts.
        manifest_text = '[workspace]\n\n[profile.release]\nopt-level = 3\nlto = "fat"\n\n[profile.dev]\nlto = false\n'
        with tempfile.TemporaryDirectory() as temp:
            (Path(temp) / "Cargo.toml").write_text(manifest_text, encoding="utf-8")
            release_lto = perf_driver.perf_build_policy.release_lto
            self.assertEqual(release_lto(Path(temp), {}), "fat")
            self.assertEqual(release_lto(Path(temp), {"CARGO_PROFILE_RELEASE_LTO": "off"}), "off")
            self.assertEqual(release_lto(Path(temp) / "missing", {}), "unset")
