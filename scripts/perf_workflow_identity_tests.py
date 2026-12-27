"""Perf workflow identity tests."""

from __future__ import annotations
import os
import re
import shutil
from pathlib import Path
import tempfile
import unittest

import perf_execution
import perf_expression_fixture
import perf_shards
import perf_workflow_fixture
import perf_workflow_tests


# (context, eligible): perf added, alone or beside another label; another label on a perf pull request; a push while
# perf is set, which starts nothing; and a label that only starts alike.
ELIGIBILITY_CASES = (
    (perf_workflow_fixture.pull_request_github("labeled", ["perf"], "perf"), True),
    (perf_workflow_fixture.pull_request_github("labeled", ["bug", "perf"], "perf"), True),
    (perf_workflow_fixture.pull_request_github("labeled", ["perf", "bug"], "bug"), False),
    (perf_workflow_fixture.pull_request_github("labeled", ["perf", "perf-full"], "perf-full"), False),
    (perf_workflow_fixture.pull_request_github("synchronize", ["perf"]), False),
    (perf_workflow_fixture.pull_request_github("opened", ["bug"]), False),
)
SKIP_WITHOUT_BASH = (os.name == "nt" or shutil.which("bash") is None, "runs a workflow bash step with fake tools")


class ResultIdentityTests(unittest.TestCase):
    """Only an eligible run publishes the real result name, and only eligible runs share a concurrency group."""

    def test_only_a_label_event_starts_the_workflow(self):
        # A tag push or a push to a labelled pull request must not start comparisons, which hold macOS runners.
        self.assertEqual(perf_workflow_fixture.load_perf_workflow()["on"], {"pull_request": {"types": ["labeled"]}})

    def test_only_an_eligible_run_publishes_the_result_name(self):
        # An ineligible run's skipped result job reads "(not run)", so it can never hide an eligible run's check.
        job = perf_workflow_fixture.load_perf_workflow()["jobs"]["perf-result"]
        for context, eligible in ELIGIBILITY_CASES:
            with self.subTest(event=context["github"]["event"]["action"], eligible=eligible):
                self.assertEqual(perf_expression_fixture.substitute(job["name"], context),
                                 perf_workflow_fixture.RESULT_NAME if eligible else perf_workflow_fixture.RESULT_NOT_RUN)
                self.assertEqual(perf_expression_fixture.condition_holds(job["if"], context, False), eligible)

    def concurrency(self, context):
        """The workflow-level group and cancel-in-progress for one event."""
        block = perf_workflow_fixture.load_perf_workflow()["concurrency"]
        return (perf_expression_fixture.substitute(block["group"], context),
                perf_expression_fixture.substitute(block["cancel-in-progress"], context))

    def test_eligible_runs_share_a_group_and_ineligible_runs_cancel_nothing(self):
        # Two eligible runs of one PR share a cancelling group; each ineligible run has a group of its own.
        first, newer = (self.concurrency(perf_workflow_fixture.pull_request_github("labeled", ["perf"], "perf", run_id=run_id))
                        for run_id in ("70", "80"))
        self.assertEqual((first, newer), (("perf-comparison-1575", "true"),) * 2)
        ineligible = [self.concurrency(perf_workflow_fixture.pull_request_github("labeled", ["perf", "bug"], "bug",
                                                                                 run_id=str(run_id)))
                      for run_id in (81, 82)]
        self.assertEqual([group for group, _cancel in ineligible], ["perf-ineligible-81", "perf-ineligible-82"])

    @unittest.skipIf(*SKIP_WITHOUT_BASH)
    def test_a_skipped_duplicate_run_is_all_skipped_under_its_own_name(self):
        # Another label on a perf PR starts a run whose every job skips; its result check reads "(not run)".
        context = perf_workflow_fixture.pull_request_github("labeled", ["perf", "bug"], "bug")
        with tempfile.TemporaryDirectory() as temp:
            simulator = perf_workflow_tests.PushSimulator(perf_workflow_fixture.load_perf_workflow(), Path(temp),
                                                          github=context["github"]).run()
        self.assertEqual(simulator.results, {job: "skipped" for job in perf_workflow_fixture.PERF_JOBS})
        self.assertEqual(simulator.names["perf-result"], perf_workflow_fixture.RESULT_NOT_RUN)
        self.assertEqual(self.concurrency(context)[0], "perf-ineligible-70")

    @unittest.skipIf(*SKIP_WITHOUT_BASH)
    def test_a_superseded_eligible_run_never_reports_success(self):
        # A newer eligible run cancels this one: its result job still runs (always()), under the real name, and fails.
        job = perf_workflow_fixture.load_perf_workflow()["jobs"]["perf-result"]
        context = perf_workflow_fixture.pull_request_github("labeled", ["perf"], "perf")
        self.assertTrue(perf_expression_fixture.condition_holds(job["if"], context, False))
        self.assertEqual(perf_expression_fixture.substitute(job["name"], context), perf_workflow_fixture.RESULT_NAME)
        for results in (("cancelled", "cancelled", "cancelled"), ("success", "cancelled", "success"),
                        ("success", "skipped", "cancelled"), ("skipped", "skipped", "skipped")):
            with self.subTest(results=results):
                environ = dict(zip(("PLAN", "MACOS", "WINDOWS"), results))
                self.assertEqual(perf_workflow_tests.run_bash_step(job["steps"][0]["run"], environ).code, 1)


class PlanJobTests(unittest.TestCase):
    """The plan: the one job that resolves both SHAs and emits each platform's matrix."""

    def job(self):
        return perf_workflow_fixture.load_perf_workflow()["jobs"]["plan"]

    def test_the_plan_runs_on_ubuntu_and_publishes_the_refs_and_matrices(self):
        # It builds nothing: a full-history checkout, the ref step and the partition step, whose outputs the other
        # jobs read, so a comparison job that starts late never resolves a base of its own.
        job = self.job()
        self.assertEqual((job["name"], job["runs-on"]), (perf_workflow_fixture.PLAN_NAME, "ubuntu-latest"))
        self.assertEqual(job["outputs"], {
            "base": "${{ steps.refs.outputs.base }}", "head": "${{ steps.refs.outputs.head }}",
            "macos": "${{ steps.partitions.outputs.macos }}", "windows": "${{ steps.partitions.outputs.windows }}"})
        names = [step.get("name") or step["uses"].split("@")[0] for step in job["steps"]]
        self.assertEqual(names, ["actions/checkout", perf_workflow_fixture.REF_STEP, perf_workflow_fixture.PARTITION_STEP])
        self.assertEqual(job["steps"][0]["with"]["fetch-depth"], "0")
        self.assertEqual([step.get("id") for step in job["steps"][1:]], ["refs", "partitions"])

    def test_only_the_plan_resolves_refs(self):
        # The SHAs are resolved once, so a late comparison job can never measure a base that moved.
        workflow = perf_workflow_fixture.load_perf_workflow()
        counts = {job_id: sum(step.get("name") == perf_workflow_fixture.REF_STEP for step in job["steps"])
                  for job_id, job in workflow["jobs"].items()}
        self.assertEqual(counts, {"plan": 1, "compare-macos": 0, "compare-windows": 0, "perf-result": 0})


class ComparisonJobTests(unittest.TestCase):
    """Each comparison job runs the plan's partitions for its platform, building both refs on its own runner."""

    def test_each_comparison_job_takes_its_matrix_and_refs_from_the_plan(self):
        # It needs the plan and nothing else; its matrix, checkout and SHAs are the plan's outputs. The comparison has no
        # condition, and its summary and evidence steps run even when it fails.
        workflow = perf_workflow_fixture.load_perf_workflow()
        for job_id in perf_workflow_fixture.COMPARISON_JOBS:
            with self.subTest(job=job_id):
                job = workflow["jobs"][job_id]
                self.assertEqual((job["needs"], job["runs-on"]), ("plan", perf_workflow_fixture.COMPARISON_RUNNERS[job_id]))
                self.assertEqual(job["name"], "${{ matrix.platform }} before/after comparison (${{ matrix.partition }})")
                self.assertEqual(job["strategy"]["fail-fast"], "false")
                # GitHub runs five macOS jobs at once, so a comparison leaves room for CI and releases.
                self.assertEqual(job["strategy"].get("max-parallel"), "2" if job_id == "compare-macos" else None)
                output = perf_workflow_fixture.COMPARISON_OUTPUTS[job_id]
                self.assertEqual(job["strategy"]["matrix"], {"include": f"${{{{ fromJSON(needs.plan.outputs.{output}) }}}}"})
                self.assertEqual(job["steps"][0]["with"], {"ref": "${{ needs.plan.outputs.head }}", "fetch-depth": "0"})
                step = perf_expression_fixture.job_step(workflow, job_id, perf_workflow_fixture.COMPARE_STEP)
                self.assertNotIn("if", step)
                self.assertEqual({key: step["env"][key] for key in ("BASE_SHA", "HEAD_SHA", "SELECTION", "PERF_SHARD")},
                                 {"BASE_SHA": "${{ needs.plan.outputs.base }}", "HEAD_SHA": "${{ needs.plan.outputs.head }}",
                                  "SELECTION": "${{ matrix.selection }}",
                                  "PERF_SHARD": "${{ matrix.partition }}"})
                for name in (perf_workflow_fixture.SUMMARY_STEP, perf_workflow_fixture.EVIDENCE_STEP):
                    self.assertEqual(perf_expression_fixture.job_step(workflow, job_id, name)["if"],
                                     "always()")

    def test_both_refs_build_with_one_relaxed_release_profile(self):
        # Workflow-level, so every partition builds alike; fat LTO would not fit the budget.
        env = perf_workflow_fixture.load_perf_workflow()["env"]
        self.assertEqual({name: value for name, value in env.items() if name.startswith("CARGO_PROFILE_")},
                         {"CARGO_PROFILE_RELEASE_LTO": "off", "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "16"})

    def test_windows_legs_get_cairo_and_bash(self):
        # Windows builds need Cairo from vcpkg, restored from CI's cache and never written, and the shared step
        # scripts need bash; no job or step sets timeout-minutes.
        workflow = perf_workflow_fixture.load_perf_workflow()
        cairo = perf_expression_fixture.job_step(workflow, "compare-windows", "Install Cairo for Windows")
        self.assertEqual((cairo["shell"], cairo["run"]), ("pwsh", ".\\scripts\\setup-windows-cairo.ps1"))
        self.assertEqual(workflow["jobs"]["compare-windows"]["defaults"]["run"]["shell"], "bash")
        restore = perf_expression_fixture.job_step(workflow, "compare-windows", "Restore vcpkg binaries (Cairo)")
        self.assertTrue(restore["uses"].startswith("actions/cache/restore@"))
        self.assertNotIn("timeout-minutes", perf_workflow_fixture.PERF_WORKFLOW.read_text(encoding="utf-8"))


class EvidenceArtifactTests(unittest.TestCase):
    """The CI comparison's artifact is the only copy of its evidence once the runner is gone."""

    EVIDENCE_ROOT = "${{ runner.temp }}/perf-comparison"

    def upload_patterns(self, job_id):
        """Return a comparison job's evidence `path:` lines, each as (excluded, pattern relative to the evidence root)."""
        step = perf_expression_fixture.job_step(perf_workflow_fixture.load_perf_workflow(), job_id,
                                                perf_workflow_fixture.EVIDENCE_STEP)
        patterns = []
        for entry in step["with"]["path"].splitlines():
            entry = entry.strip()
            excluded = entry.startswith("!")
            entry = entry.lstrip("!")
            self.assertTrue(entry.startswith(self.EVIDENCE_ROOT), entry)
            patterns.append((excluded, entry[len(self.EVIDENCE_ROOT):].lstrip("/")))
        return patterns

    @staticmethod
    def matches(relative, pattern):
        """Match a path relative to the evidence root against an upload glob, `**` spanning directories."""
        if not pattern:
            return True
        expression = re.escape(pattern).replace(r"\*\*", "\0").replace(r"\*", "[^/]*").replace("\0", ".*")
        return re.fullmatch(f"{expression}(/.*)?", relative) is not None

    def test_every_evidence_name_carries_its_platform_partition_and_attempt(self):
        # A rerun's evidence never shares a name with the attempt before it, and the platforms' partitions never
        # share a name with each other.
        workflow = perf_workflow_fixture.load_perf_workflow()
        for job_id in perf_workflow_fixture.COMPARISON_JOBS:
            with self.subTest(job=job_id):
                name = perf_expression_fixture.job_step(workflow, job_id, perf_workflow_fixture.EVIDENCE_STEP)["with"]["name"]
                self.assertTrue(name.endswith("-${{ matrix.platform }}-${{ matrix.partition }}-${{ github.run_attempt }}"))

    def test_the_artifact_keeps_every_record_a_run_copies_from_its_scratch(self):
        # The workflow uploads the evidence tree; excluding a run's kept scratch would drop result.json,
        # progress.json, the App's logs and the checkpoint footprints, the raw data behind the CI-only table.
        with tempfile.TemporaryDirectory() as temp:
            scratch, evidence = Path(temp) / "scratch", Path(temp) / "evidence"
            for name in ("result.json", "progress.json", "harness.pid", "logs/sonicterm.log.2026-10-02",
                         "sessions/0.json", "acks/0", "checkpoints/0-end.json", "go/0", "workload/fixture.bin"):
                (scratch / name).parent.mkdir(parents=True, exist_ok=True)
                (scratch / name).write_text("x", encoding="utf-8")
            run = evidence / "runs" / "S1-default" / "timed" / "01-base"
            run.mkdir(parents=True)
            perf_execution._keep_scratch(scratch, run / "scratch")
            for name in ("comparison.md", "timing.json", "runs/S1-default/timed/01-base/outcome.json",
                         "runs/S1-default/timed/01-base/01-harness.log"):
                (evidence / name).parent.mkdir(parents=True, exist_ok=True)
                (evidence / name).write_text("x", encoding="utf-8")
            for job_id in perf_workflow_fixture.COMPARISON_JOBS:
                patterns = self.upload_patterns(job_id)
                archived = set()
                for file in evidence.rglob("*"):
                    if file.is_file():
                        relative = file.relative_to(evidence).as_posix()
                        included = any(self.matches(relative, pattern) for excluded, pattern in patterns
                                       if not excluded)
                        dropped = any(self.matches(relative, pattern) for excluded, pattern in patterns if excluded)
                        if included and not dropped:
                            archived.add(relative)
                kept = "runs/S1-default/timed/01-base/scratch/"
                for name in ("result.json", "progress.json", "logs/sonicterm.log.2026-10-02",
                             "checkpoints/0-end.json", "sessions/0.json"):
                    self.assertIn(kept + name, archived)
                for name in ("comparison.md", "timing.json", "runs/S1-default/timed/01-base/outcome.json",
                             "runs/S1-default/timed/01-base/01-harness.log"):
                    self.assertIn(name, archived)
                self.assertFalse(any("workload" in name for name in archived), archived)


class ShardLayoutTests(unittest.TestCase):
    """scripts/perf-shards.json against the harness catalogue and each runner's limits, read from the real file."""

    @classmethod
    def setUpClass(cls):
        cls.layout = perf_shards.load_layout()

    def labels(self, platform_name):
        """Each variant label a platform runs, in partition order."""
        return [perf_shards.variant_label(variant) for partition in self.layout.partitions[platform_name]
                for variant in partition.variants]

    def test_every_listed_variant_is_in_the_harness_catalogue(self):
        # A variant the harness does not list would fail its comparison's selection after both builds.
        catalogue = perf_workflow_fixture.harness_catalogue()
        for platform_name in perf_shards.PLATFORMS:
            with self.subTest(platform=platform_name):
                self.assertEqual(set(self.labels(platform_name)) - catalogue, set())

    def test_both_platforms_measure_the_same_variants_except_the_platform_only_ones(self):
        # A regression on either platform shows in the same rows; no platform runs what only the other can measure.
        shared = [set(self.labels(platform_name)) - set(perf_workflow_fixture.PLATFORM_ONLY)
                  for platform_name in perf_shards.PLATFORMS]
        self.assertEqual(shared[0], shared[1])
        for platform_name in perf_shards.PLATFORMS:
            for label in self.labels(platform_name):
                self.assertIn(perf_workflow_fixture.PLATFORM_ONLY.get(label), (None, platform_name), label)

    def test_variants_one_report_reads_together_share_a_partition(self):
        # S13's verdict reads its two- and four-pane variants from one comparison.
        for platform_name in perf_shards.PLATFORMS:
            holder = {perf_shards.variant_label(variant): partition.name
                      for partition in self.layout.partitions[platform_name] for variant in partition.variants}
            for group in perf_workflow_fixture.SHARED_PARTITION:
                with self.subTest(platform=platform_name, group=group):
                    self.assertEqual(len({holder[label] for label in group}), 1)
