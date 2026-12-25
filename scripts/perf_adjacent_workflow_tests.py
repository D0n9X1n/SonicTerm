"""Offline invocation and inventory checks. No fixture starts a comparison or impersonates a runner."""

from __future__ import annotations

import copy
import json
import os
import re
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

import perf_adjacent
import perf_adjacent_evidence
import perf_expression_fixture as expressions
import perf_settings
import perf_workflow_fixture as fixture


WORKFLOW = fixture.PERF_WORKFLOW.with_name("perf-adjacent.yml")


class AdjacentWorkflowTests(unittest.TestCase):
    def setUp(self):
        import perf_adjacent_workflow as workflow
        self.workflow = workflow
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.event = self.root / "event.json"
        self.event.write_text('{}', encoding="utf-8")
        self.env = dict(GITHUB_EVENT_PATH=str(self.event), GITHUB_REPOSITORY="fixture/app", GITHUB_REF="refs/pull/2/merge",
                        GITHUB_EVENT_NAME="pull_request", GITHUB_RUN_ID="83", GITHUB_RUN_ATTEMPT="2",
                        PLAN_RESULT="success", MEASURE_RESULT="success", DOWNLOAD_RESULT="success",
                        PLATFORM="Linux", PARTITION="full-software")
        campaign, parent, candidate, digest = "a" * 40, "b" * 40, "c" * 40, "d" * 64
        pull = {"number": 2, "labels": [{"name": "perf-adjacent"}],
                "body": f"perf-adjacent: {campaign} {parent} {candidate}",
                "head": {"repo": {"full_name": "fixture/app"}, "sha": campaign},
                "base": {"repo": {"full_name": "fixture/app"}}}
        self.event.write_text(json.dumps(dict(pull_request=pull, action="labeled", label=pull["labels"][0], number=2)),
                              encoding="utf-8")
        # The first-parent walk has real repository tests. Substitute only Git and the fixture's harness bytes.
        history = mock.patch.object(perf_adjacent, "_check_history")
        history.start()
        self.addCleanup(history.stop)
        hashes = mock.patch.object(workflow.perf_harness_sources, "tree_harness_hash", return_value=digest)
        self.digest = hashes.start()
        self.addCleanup(hashes.stop)
        self.planned = workflow.read_plan(self.env)
        self.outputs = workflow.outputs(self.planned)
        self.env.update({"PLAN_" + name.upper(): value for name, value in self.outputs.items()})
        self.folder = self.root / "downloads"
        self.folder.mkdir()

    def test_workflow_requires_label_addition_and_rechecks_eligibility_at_aggregation(self):
        document = fixture.WorkflowYaml.parse(WORKFLOW.read_text(encoding="utf-8"))
        self.assertEqual(document["on"], {"pull_request": {"types": ["labeled"]}})
        jobs = document["jobs"]
        self.assertEqual(set(jobs), {"plan", "measure", "aggregate"})
        self.assertEqual(jobs["measure"]["needs"], "plan")
        self.assertEqual(jobs["aggregate"]["needs"], ["plan", "measure"])
        self.assertIn("always()", jobs["aggregate"]["if"])
        eligible = {"event_name": "pull_request", "repository": "fixture/app", "ref": "refs/pull/2/merge",
                    "event": json.loads(self.event.read_bytes()), "run_id": "83"}
        cases = [(eligible, True), (fixture.manual_github()["github"], False)]
        for key, value in (("event.action", "synchronize"), ("event.label.name", "perf-full"),
                           ("event.pull_request.labels", []), ("event.number", 3), ("ref", "refs/heads/main"),
                           ("event.pull_request.head.repo.full_name", "fork/app"),
                           ("event.pull_request.base.repo.full_name", "fork/app")):
            changed = copy.deepcopy(eligible)
            target = changed
            for field in key.split(".")[:-1]:
                target = target[field]
            target[key.split(".")[-1]] = value
            cases.append((changed, False))
        for github, expected in cases:
            context = {"github": github, "status": {"always": True}}
            for job in ("plan", "aggregate"):
                parsed = expressions._ExpressionParser(jobs[job]["if"]).parse()
                self.assertEqual(bool(expressions.evaluate_expression(parsed, context, expressions.VALUE_REFERENCES)), expected)
            group = expressions.evaluate_value(document["concurrency"]["group"], context)
            self.assertEqual(group, "adjacent-pr-2" if expected else "adjacent-unused-" + github["run_id"])
        self.assertEqual(document["concurrency"]["cancel-in-progress"], "false")

    def test_workflow_binds_checkout_plan_matrix_and_isolated_attempt(self):
        text = WORKFLOW.read_text(encoding="utf-8")
        document = fixture.WorkflowYaml.parse(text)
        self.assertEqual(document["permissions"], {"contents": "read"})
        self.assertNotRegex(text, r"(?i)secrets\b|github\.token|timeout-minutes|continue-on-error|pull_request_target|self-hosted")
        self.assertEqual(text.count("permissions:"), 1)
        pinned = WORKFLOW.with_name("pane-snapshot.yml").read_text(encoding="utf-8")
        for action in re.findall(r"uses: (\S+)", text):
            self.assertRegex(action, r"@[0-9a-f]{40}$")
            self.assertIn("uses: " + action, pinned)
        jobs = document["jobs"]
        for name, job in jobs.items():
            checkout = job["steps"][0]
            self.assertTrue(checkout["uses"].startswith("actions/checkout@"))
            self.assertEqual(checkout["with"]["fetch-depth"], "0")
            self.assertEqual(checkout["with"]["persist-credentials"], "false")
            live = "refs/pull/${{ github.event.pull_request.number }}/head"
            self.assertEqual(checkout["with"]["ref"], "${{ needs.plan.outputs.campaign }}" if name == "measure" else live)
            verify = job["steps"][1]
            self.assertIn("git rev-parse --verify 'HEAD^{commit}'", verify["run"])
            self.assertIn('"$PR_HEAD"', verify["run"])
            self.assertEqual(verify["env"]["PR_HEAD"], "${{ github.event.pull_request.head.sha }}")
            for step in job["steps"]:
                self.assertNotIn("${{", step.get("run", ""))
            if name == "plan":
                self.assertEqual(job["outputs"], {key: "${{ steps.plan.outputs." + key + " }}" for key in self.outputs})
                self.assertEqual(verify["id"], "plan")
                self.assertIn('python3 -I scripts/perf_adjacent_workflow.py plan >>"$GITHUB_OUTPUT"', verify["run"])
            else:
                self.assertEqual(job["env"]["PLAN_RESULT"], "${{ needs.plan.result }}")
                for key in self.workflow.BINDINGS:
                    self.assertEqual(job["env"]["PLAN_" + key.upper()], "${{ needs.plan.outputs." + key + " }}")
        measure = jobs["measure"]
        self.assertEqual(measure["runs-on"], "${{ matrix.runner }}")
        self.assertEqual(measure["strategy"]["fail-fast"], "false")
        context = {"needs": {"plan": {"outputs": self.outputs}}}
        matrix = expressions.evaluate_value(measure["strategy"]["matrix"]["include"], context)
        self.assertEqual(matrix, json.loads(self.outputs["shards"]))
        for key in ("platform", "partition"):
            self.assertEqual(measure["env"][key.upper()], "${{ matrix." + key + " }}")
        self.assertEqual(measure["env"]["CARGO_PROFILE_RELEASE_LTO"], "off")
        self.assertEqual(measure["env"]["CARGO_PROFILE_RELEASE_CODEGEN_UNITS"], "16")
        self.assertEqual(measure["steps"][2]["with"]["toolchain"], "stable")
        original = fixture.WorkflowYaml.parse(pinned)["jobs"]["measure"]
        self.assertEqual(measure["steps"][2:6], original["steps"][2:6])
        invoke, upload = measure["steps"][-2:]
        self.assertIn('"$python" -I scripts/perf_adjacent_workflow.py measure "$RUNNER_TEMP/adjacent"', invoke["run"])
        self.assertIn("python=python;", invoke["run"])
        self.assertIn("github-hosted", invoke["run"])
        self.assertTrue(upload["uses"].startswith("actions/upload-artifact@"))
        self.assertEqual(upload["if"], "always()")
        prefix = "adjacent-${{ github.run_id }}-${{ github.run_attempt }}-${{ needs.plan.outputs.campaign }}-"
        self.assertEqual(upload["with"], {"name": prefix + "${{ matrix.platform }}-${{ matrix.partition }}",
                                          "path": "${{ runner.temp }}/adjacent", "if-no-files-found": "error"})
        aggregate = jobs["aggregate"]
        verify, download, replay = aggregate["steps"][1:]
        for guard in ('"$PLAN_RESULT" == success', '"$PLAN_CAMPAIGN" == "$PR_HEAD"',
                      '"$PLAN_RUN_ID" == "$GITHUB_RUN_ID"', '"$PLAN_ATTEMPT" == "$GITHUB_RUN_ATTEMPT"',
                      'mkdir "$RUNNER_TEMP/adjacent-downloads"'):
            self.assertIn(guard, verify["run"])
        self.assertTrue(download["uses"].startswith("actions/download-artifact@"))
        self.assertNotIn("if", download)
        self.assertEqual(download["with"], {"pattern": prefix + "*", "path": "${{ runner.temp }}/adjacent-downloads",
                                            "merge-multiple": "false"})
        self.assertEqual(replay["if"], "always() && steps.verify.outcome == 'success'")
        self.assertEqual(replay["env"]["MEASURE_RESULT"], "${{ needs.measure.result }}")
        self.assertEqual(replay["env"]["DOWNLOAD_RESULT"], "${{ steps.download.outcome }}")
        self.assertIn('python3 -I scripts/perf_adjacent_workflow.py aggregate "$RUNNER_TEMP/adjacent-downloads"', replay["run"])
        self.assertIn('>>"$GITHUB_STEP_SUMMARY"', replay["run"])

    def test_workflow_is_linted_and_documented_in_both_languages(self):
        root = perf_settings.ROOT
        supply = (root / "scripts/check-workflow-supply-chain.sh").read_text(encoding="utf-8")
        self.assertIn('"$ROOT/.github/workflows/perf-adjacent.yml"', supply)
        for script in (root / "scripts").glob("perf_adjacent*.py"):
            self.assertIn(f'"$ROOT/scripts/{script.name}"', supply)
        for topic in ("Development-and-Release", "CI-and-Coverage"):
            for suffix, reciprocal in (("", "-zh-CN"), ("-zh-CN", "")):
                page = (root / "wiki" / f"{topic}{suffix}.md").read_text(encoding="utf-8")
                self.assertIn(f"]({topic}{reciprocal})", page)
                for fact in ("perf-adjacent", "v1.5.8", "perf-full", "perf-pane-snapshot"):
                    self.assertIn(fact, page)
                if topic == "Development-and-Release":
                    self.assertIn("perf-adjacent: <campaign> <parent> <candidate>", page)

    def test_host_guard_refuses_a_real_isolated_local_invocation(self):
        runner = perf_settings.load_gate().SMOKE_RUNNER
        env = {key: os.environ[key] for key in ("PATH", "SYSTEMROOT", "TMP", "TEMP") if key in os.environ}
        command = [sys.executable, "-I", "-B", str(Path(self.workflow.__file__).resolve()), "plan"]
        result = runner.run_command(command, self.root, 30, env)
        self.assertEqual(result.returncode, 1)
        self.assertIn(b"GitHub-hosted", result.stderr)
        self.assertEqual(result.stdout, b"")

    def test_only_controlled_values_cross_the_plan_boundary(self):
        self.assertEqual(set(self.outputs), {"parent", "candidate", "campaign", "harness_hash", "run_id", "attempt", "shards"})
        self.assertEqual(json.loads(self.outputs["shards"]),
                         [{key: job[key] for key in ("platform", "partition", "runner")} for job in self.planned["shards"]])
        self.assertEqual(self.workflow.verified_plan(self.env), self.planned)
        for key in ("PARENT", "CANDIDATE", "CAMPAIGN", "HARNESS_HASH", "RUN_ID", "ATTEMPT"):
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.workflow.verified_plan(dict(self.env, **{"PLAN_" + key: "wrong"}))
        for key in ("GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT"):
            for value in ("", "0", "03", "1\n"):
                with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                    self.workflow.read_plan(dict(self.env, **{key: value}))
        self.event.write_text('{"number":2,' + self.event.read_text(encoding="utf-8")[1:], encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "duplicate"):
            self.workflow.read_plan(self.env)

    @staticmethod
    def counts(folder, edge, run_id, attempt):
        expected = perf_adjacent_evidence.expected_sets(edge.platform, edge.partition)
        return len(expected), sum(expected.values()) * 2

    def measure(self, out, env=None, code=0, replay=None, host="linux"):
        def compare(args):
            self.assertEqual(args.out, out)
            self.assertTrue(args.require_base and args.short)
            self.assertEqual(args.adjacent.platform.lower(), host)
            if host == "linux":
                self.assertEqual((args.scenario, args.runs), (["S2", "S3", "S7"], 2))
            out.mkdir()
            return code

        with mock.patch.object(self.workflow.perf_cli, "compare_main", side_effect=compare), \
                mock.patch.object(self.workflow.perf_inventory, "host_platform", return_value=host), \
                mock.patch.object(perf_adjacent_evidence, "validate_shard", side_effect=replay or self.counts):
            self.workflow.measure(self.env if env is None else env, out)

    def test_only_a_verified_success_gets_a_receipt(self):
        out = self.root / "attempt"
        self.measure(out)
        receipt = json.loads((out / "adjacent-receipt.json").read_bytes())
        self.assertEqual((receipt["sets"], receipt["trials"], receipt["attempt"], receipt["run_id"]), (3, 12, 2, "83"))
        for key in ("campaign", "parent", "candidate", "harness_hash"):
            self.assertEqual(receipt[key], self.outputs[key])
        for name, options in (("wrong-host", {"host": "macos"}), ("failed", {"code": 1}),
                              ("partial", {"replay": ValueError("incomplete")}),
                              ("stale", {"env": dict(self.env, PLAN_RUN_ID="1")}),
                              ("plan", {"env": dict(self.env, PLAN_RESULT="failure")}), ("existing", {})):
            attempt = self.root / name
            if name == "existing":
                attempt.mkdir()
            with self.subTest(case=name), self.assertRaises(ValueError):
                self.measure(attempt, **options)
            self.assertFalse((attempt / "adjacent-receipt.json").exists())

    def test_drift_while_measuring_never_certifies_a_shard(self):
        def change(folder, edge, run_id, attempt):
            self.digest.return_value = "e" * 64
            return self.counts(folder, edge, run_id, attempt)

        out = self.root / "attempt"
        with self.assertRaises(ValueError):
            self.measure(out, replay=change)
        self.assertFalse((out / "adjacent-receipt.json").exists())
        self.digest.return_value = self.outputs["harness_hash"]
        with mock.patch.object(perf_adjacent, "_check_history", side_effect=[None, ValueError("moved")]), \
                self.assertRaises(ValueError):
            self.measure(self.root / "moved")
        self.assertFalse((self.root / "moved" / "adjacent-receipt.json").exists())

    def populate(self):
        for job in self.planned["shards"]:
            platform, partition = job["platform"], job["partition"]
            out = self.folder / f"adjacent-83-2-{self.outputs['campaign']}-{platform}-{partition}"
            self.measure(out, dict(self.env, PLATFORM=platform, PARTITION=partition), host=platform.lower())
        return next(iter(sorted(self.folder.iterdir()))) / "adjacent-receipt.json"

    def aggregate(self, replay=None, **overrides):
        with mock.patch.object(perf_adjacent_evidence, "validate_shard", side_effect=replay or self.counts):
            return self.workflow.aggregate(dict(self.env, **overrides), self.folder)

    def test_only_seven_same_attempt_receipts_with_raw_evidence_pass(self):
        receipt = self.populate()
        passed, text = self.aggregate()
        self.assertTrue(passed)
        # Six additional sets require 42 accepted trials without replacing a full-profile attempt.
        for field in ("117", "622", "campaign", self.outputs["harness_hash"], self.outputs["parent"], self.outputs["candidate"]):
            self.assertIn(field, text)
        for job in self.planned["shards"]:
            self.assertIn(f"{job['platform']}/{job['partition']}", text)
        for key in ("PLAN_RESULT", "MEASURE_RESULT", "DOWNLOAD_RESULT"):
            self.assertFalse(self.aggregate(**{key: "skipped"})[0])
        self.assertFalse(self.aggregate(GITHUB_RUN_ATTEMPT="3", PLAN_ATTEMPT="3")[0])
        private = "unexpected-filename-never-printed"
        passed, text = self.aggregate(replay=ValueError(private))
        self.assertFalse(passed)
        self.assertNotIn(private, text)
        more = self.folder / private
        more.mkdir()
        passed, text = self.aggregate()
        self.assertFalse(passed)
        self.assertNotIn(private, text)
        more.rmdir()
        original = json.loads(receipt.read_bytes())
        for field in original:
            for value in (True, private):
                receipt.write_text(json.dumps(dict(original, **{field: value})), encoding="utf-8")
                passed, text = self.aggregate()
                self.assertFalse(passed, field)
                self.assertNotIn(private, text)
        receipt.write_text('{"attempt":2,' + json.dumps(original)[1:], encoding="utf-8")
        self.assertFalse(self.aggregate()[0])
        receipt.unlink()
        self.assertFalse(self.aggregate()[0])
        receipt.parent.rmdir()
        self.assertFalse(self.aggregate()[0])

    def test_receipt_or_directory_aliases_do_not_fill_a_missing_slot(self):
        receipt = self.populate()
        original = receipt.rename(self.root / "saved.json")
        try:
            receipt.symlink_to(original)
        except OSError as error:
            self.skipTest(f"cannot create a file link on this host: {error}")
        self.assertFalse(self.aggregate()[0])
        receipt.unlink()
        original.rename(receipt)
        saved = receipt.parent.rename(self.root / "saved")
        receipt.parent.symlink_to(saved, target_is_directory=True)
        self.assertFalse(self.aggregate()[0])
