"""Offline contracts for the opt-in pane snapshot workflow and its evidence inventory."""

from __future__ import annotations

import contextlib
import copy
import io
import json
import math
import os
from pathlib import Path
import re
import shutil
import sys
import tempfile
import unittest
from unittest import mock

import perf_arguments
import perf_expression_fixture as expressions
import perf_harness_sources
import perf_pane_driver_tests as driver_fixture
import perf_pane_matrix as matrix
import perf_pane_matrix_tests as receipts
import perf_scenarios
import perf_settings
import perf_workflow_fixture as fixture
import perf_workflow_tests


WORKFLOW = fixture.PERF_WORKFLOW.with_name("pane-snapshot.yml")
SCRIPT = perf_settings.ROOT / "scripts/perf_pane_workflow.py"
LABEL = "perf-pane-snapshot"
BASE = "21ab89c918ee73d1e8cf8426e62b000ffba46f90"
HEAD = "b" * 40
COUNTS = (1, 2, 4, 8, 16, 32)
RUNNERS = {"macos": "macos-15", "windows": "windows-latest", "linux": "ubuntu-latest"}


def workflow():
    return fixture.WorkflowYaml.parse(WORKFLOW.read_text(encoding="utf-8"))


def context():
    github = fixture.pull_request_github("labeled", [LABEL], LABEL)["github"]
    github.update(repository="owner/project", ref="refs/pull/1575/merge")
    github["event"]["number"] = 1575
    pull = github["event"]["pull_request"]
    pull["head"].update(sha=HEAD, repo={"full_name": github["repository"]})
    pull["base"]["repo"] = {"full_name": github["repository"]}
    return {"github": github}


class PaneWorkflowTests(unittest.TestCase):
    def test_only_matching_same_repository_pull_requests_enter_and_publish(self):
        # An unrelated label must not publish a second verdict or displace an eligible comparison.
        document = workflow()
        self.assertEqual(document["on"], {"pull_request": {"types": ["labeled", "synchronize"]}})
        self.assertEqual(set(document["jobs"]), {"plan", "measure", "aggregate"})
        eligible = context()
        update = copy.deepcopy(eligible)
        update["github"]["event"].update(action="synchronize", after=HEAD)
        stale = copy.deepcopy(update)
        stale["github"]["event"]["after"] = "c" * 40
        cases = [(eligible, True), (update, True), (stale, False), (fixture.manual_github(), False)]
        for field, value in [("event.action", "opened"), ("event.label.name", "other"), ("event.pull_request.labels", []),
                             ("event.pull_request.head.repo.full_name", "fork/project"), ("event.number", 42),
                             ("ref", "refs/tags/v1.5.8"), ("event.pull_request.base.repo.full_name", "other/project")]:
            changed = copy.deepcopy(eligible)
            target = changed["github"]
            for part in field.split(".")[:-1]:
                target = target[part]
            target[field.split(".")[-1]] = value
            cases.append((changed, False))
        for name in ("plan", "aggregate"):
            condition = document["jobs"][name]["if"]
            for event, expected in cases:
                with self.subTest(job=name, event=event):
                    tree = expressions._ExpressionParser(condition).parse()
                    observed = expressions.evaluate_expression(tree, dict(event, status={"always": True}),
                                                               expressions.VALUE_REFERENCES)
                    self.assertEqual(bool(observed), expected)
        aggregate = document["jobs"]["aggregate"]
        self.assertIn("always()", aggregate["if"])
        self.assertEqual(aggregate["needs"], ["plan", "measure"])
        self.assertIn("${{", aggregate["name"])
        self.assertEqual(document["jobs"]["measure"]["needs"], "plan")

    def test_workflow_security_and_attempt_isolation(self):
        # The only downloads are current-run raw evidence in separate artifact directories, outside the checkout.
        document = workflow()
        self.assertEqual(document["permissions"], {"contents": "read"})
        text = WORKFLOW.read_text(encoding="utf-8")
        self.assertNotRegex(text, r"(?i)secrets\b|github\.token|timeout-minutes|continue-on-error|pull_request_target|self-hosted")
        self.assertEqual(text.count("permissions:"), 1)
        known = fixture.PERF_WORKFLOW.read_text() + WORKFLOW.with_name("release.yml").read_text()
        uses = re.findall(r"uses: (\S+)", text)
        self.assertEqual({action.split("@")[0] for action in uses}, {"actions/checkout", "dtolnay/rust-toolchain",
                                                                   "actions/upload-artifact", "actions/download-artifact"})
        for action in uses:
            self.assertRegex(action, r"@[0-9a-f]{40}$")
            self.assertIn("uses: " + action, known)
        for name, job in document["jobs"].items():
            checkout = job["steps"][0]
            self.assertTrue(checkout["uses"].startswith("actions/checkout@"))
            self.assertEqual(checkout["with"]["persist-credentials"], "false")
            if name == "measure":
                self.assertEqual(checkout["with"]["ref"], "${{ needs.plan.outputs.head }}")
            else:
                self.assertEqual(checkout["with"]["ref"], "refs/pull/${{ github.event.pull_request.number }}/head")
            if name != "aggregate":
                self.assertEqual(checkout["with"]["fetch-depth"], "0")
        measure = document["jobs"]["measure"]
        record, upload = measure["steps"][-2:]
        self.assertEqual(record["if"], "always()")
        self.assertIn("${{ job.status }}", record["env"].values())
        self.assertIn("job-status.txt", record["run"])
        self.assertEqual(upload["if"], "always()")
        self.assertEqual(upload["with"]["path"], "${{ runner.temp }}/pane-evidence")
        self.assertEqual(upload["with"]["if-no-files-found"], "error")
        aggregate = document["jobs"]["aggregate"]
        download, report = aggregate["steps"][-2:]
        self.assertEqual(set(download["with"]), {"pattern", "path", "merge-multiple"})
        self.assertEqual(download["with"]["merge-multiple"], "false")
        self.assertEqual(download["with"]["path"], "${{ runner.temp }}/pane-downloads")
        self.assertEqual(report["if"], "always() && steps.verify.outcome == 'success'")
        self.assertEqual(aggregate["steps"][1]["id"], "verify")
        self.assertEqual(download["id"], "download")
        self.assertIn("mkdir", aggregate["steps"][1]["run"])
        self.assertIn("$RUNNER_TEMP/pane-downloads", aggregate["steps"][1]["run"])
        self.assertIn("python3 -I scripts/perf_pane_workflow.py aggregate", report["run"])
        self.assertIn('"$RUNNER_TEMP/pane-downloads"', report["run"])
        self.assertIn('>>"$GITHUB_STEP_SUMMARY"', report["run"])
        self.assertEqual(report["env"]["MEASURE_RESULT"], "${{ needs.measure.result }}")
        self.assertEqual(report["env"]["DOWNLOAD_RESULT"], "${{ steps.download.outcome }}")
        for key in ("base", "head", "harness_hash"):
            self.assertEqual(report["env"][key.upper()], "${{ needs.plan.outputs." + key + " }}")
        for attempt in ("1", "2"):
            values = dict(context(), needs={"plan": {"outputs": {"base": BASE, "head": HEAD}}},
                          matrix={"platform": "windows", "panes": 8})
            values["github"]["run_attempt"] = attempt
            prefix = f"pane-70-{attempt}-{BASE}-{HEAD}-"
            self.assertEqual(expressions.substitute(upload["with"]["name"], values), prefix + "windows-8")
            self.assertEqual(expressions.substitute(download["with"]["pattern"], values), prefix + "*")
        supply = (SCRIPT.parent / "check-workflow-supply-chain.sh").read_text()
        self.assertIn('"$ROOT/.github/workflows/pane-snapshot.yml"', supply)
        self.assertIn('"$ROOT/scripts/perf_pane_workflow_tests.py"', supply)
        self.assertIn('"$ROOT/scripts/perf_pane_workflow.py"', supply)

    @unittest.skipIf(os.name == "nt" or not shutil.which("bash"), "workflow shell fixtures require POSIX bash")
    def test_plan_pins_release_and_live_pull_head_then_rechecks_drift(self):
        # Exercise the real shell conditions with local git responses. No network, checkout or build is performed.
        jobs = workflow()["jobs"]
        plan = jobs["plan"]["steps"][1]
        self.assertEqual(plan["env"]["PR_HEAD"], "${{ github.event.pull_request.head.sha }}")
        for key in ("base", "head", "harness_hash", "shards"):
            self.assertEqual(jobs["plan"]["outputs"][key], "${{ steps.refs.outputs." + key + " }}")
        git = '''#!/usr/bin/env bash
case "$*" in
  'rev-parse --verify refs/tags/v1.5.8^{commit}') printf '%s\\n' "$RELEASE" ;;
  'rev-parse --verify HEAD^{commit}') printf '%s\\n' "$OBSERVED" ;;
  "merge-base --is-ancestor $RELEASE $OBSERVED") exit "$ANCESTRY" ;;
  *) exit 97 ;;
esac
'''
        self.assertIn('python3 -I scripts/perf_pane_workflow.py plan', plan["run"])
        tools = {"git": git, "python3": '#!/usr/bin/env bash\nexec "$PYTHON" -B -I "$SCRIPT" plan\n'}
        environment = dict(PYTHON=sys.executable, SCRIPT=str(SCRIPT), RELEASE=BASE, OBSERVED=HEAD, PR_HEAD=HEAD, ANCESTRY="0")
        result = perf_workflow_tests.run_bash_step(plan["run"], environment, tools)
        self.assertEqual(result.code, 0, result.stderr)
        self.assertEqual(result.outputs["head"], HEAD)
        self.assertEqual(result.outputs["base"], BASE)
        self.assertEqual(result.outputs["harness_hash"], perf_harness_sources.tree_harness_hash(perf_settings.ROOT))
        self.assertEqual(len(json.loads(result.outputs["shards"])), 18)
        for bad in (dict(RELEASE="f" * 40), dict(OBSERVED="d" * 40), dict(ANCESTRY="1"),
                    dict(OBSERVED="bogus", PR_HEAD="bogus"), dict(OBSERVED=BASE, PR_HEAD=BASE)):
            with self.subTest(bad=bad):
                result = perf_workflow_tests.run_bash_step(plan["run"], dict(environment, **bad), tools)
                self.assertNotEqual(result.code, 0)
                self.assertFalse(result.outputs)
        for job in ("measure", "aggregate"):
            step = jobs[job]["steps"][1]
            self.assertEqual(step["env"]["HEAD_SHA"], "${{ needs.plan.outputs.head }}")
            self.assertEqual(step["env"]["PR_HEAD"], "${{ github.event.pull_request.head.sha }}")
            valid = dict(environment, HEAD_SHA=HEAD, PLAN_RESULT="success")
            self.assertEqual(perf_workflow_tests.run_bash_step(step["run"], valid, tools).code, 0)
            for bad in (dict(OBSERVED="c" * 40), dict(PR_HEAD="c" * 40), dict(HEAD_SHA="")):
                with self.subTest(job=job, bad=bad):
                    self.assertNotEqual(perf_workflow_tests.run_bash_step(step["run"], dict(valid, **bad), tools).code, 0)
        self.assertIn("${{ needs.plan.result }}", jobs["aggregate"]["steps"][1]["env"].values())
        for state in ("skipped", "failure", "cancelled"):
            self.assertNotEqual(perf_workflow_tests.run_bash_step(step["run"], dict(valid, PLAN_RESULT=state), tools).code, 0)

    def test_one_hosted_job_per_count_runs_all_and_only_its_feasible_cells(self):
        # Derive the independent domain, including both controls and all impossible combinations.
        import perf_pane_workflow as flow
        job = workflow()["jobs"]["measure"]
        strategy = job["strategy"]
        self.assertEqual(strategy["fail-fast"], "false")
        self.assertEqual(strategy["max-parallel"], "3")
        rows = expressions.evaluate_value(strategy["matrix"]["include"], {"needs": {"plan": {"outputs": {
            "shards": json.dumps(flow.shards())}}}})
        self.assertEqual(len(rows), 18)
        observed = []
        for row in rows:
            platform, count = row["platform"], row["panes"]
            self.assertEqual(expressions.evaluate_value(job["runs-on"], {"matrix": row}), RUNNERS[platform])
            cells = [f"{count}:{load}" for load in ("quiet", "one", "multiple", "all")
                     if (count, load) not in ((1, "one"), (1, "multiple"), (2, "multiple"))]
            if count == 1:
                cells += ["1:control-S2", "1:control-S3"]
            args = perf_arguments.parse_args(["--base", BASE, "--head", HEAD, "--require-base", "--runs", "3",
                                              *row["selection"].split()])
            self.assertEqual(args.pane_matrix, cells)
            observed.extend((platform, cell) for cell in cells)
        self.assertCountEqual(observed, [(platform, cell) for platform in RUNNERS for cell in matrix.CELLS])
        self.assertEqual(len(observed), 69)
        self.assertEqual({row["panes"] for row in rows}, set(COUNTS))
        run = expressions.job_step(workflow(), "measure", "Measure this pane count")
        self.assertEqual(run["env"]["SELECTION"], "${{ matrix.selection }}")
        self.assertEqual(run["env"]["BASE_SHA"], "${{ needs.plan.outputs.base }}")
        self.assertEqual(run["env"]["HEAD_SHA"], "${{ needs.plan.outputs.head }}")
        self.assertEqual(run["run"].count("scripts/perf-compare.py"), 1)
        self.assertIn('--base "$BASE_SHA" --head "$HEAD_SHA" --require-base --runs 3', run["run"])
        self.assertIn('"${selection[@]}" --out "$RUNNER_TEMP/pane-evidence"', run["run"])
        self.assertIn('read -ra selection <<<"$SELECTION"', run["run"])
        self.assertNotRegex(run["run"], r"--short|--counters|--laps|--alloc|--scenario|\beval\b")
        for token in ("brew install cairo pkg-config", "setup-windows-cairo.ps1", "libxkbcommon-x11-0",
                      "mesa-vulkan-drivers", "libvulkan1", "xvfb", "openbox", "xdotool", "zsh", "fonts-dejavu-core"):
            self.assertIn(token, WORKFLOW.read_text())

    def test_shard_deadlines_fit_the_hosted_job_limit(self):
        # Read actual full-run bounds and the reviewed compile steps. Keep an hour for installation and teardown.
        import perf_pane_workflow as flow
        source = fixture.SCENARIO_CATALOGUE.read_text(encoding="utf-8")
        bounds = {name: int(seconds) for name, seconds in re.findall(
            r'spec\(\s*"(S2|S3|S13)",\s*"[^"]*",\s*&\[[^\]]+\],\s*(\d+),', source)}
        self.assertEqual(set(bounds), {"S2", "S3", "S13"})
        gate = perf_settings.load_gate()
        builds = sum(gate.PERF_CFG_BUILDS[gate.HARNESS_API_CFG_NAMES, features][f"build-{side}-perf_scenarios"].timeout_s
                     for side, features in (("base", gate.PERF_FEATURES), ("head", (*gate.PERF_FEATURES, "perf-presented-echo"))))
        for row in flow.shards():
            seconds = builds + 2 * perf_scenarios.LIST_TIMEOUT_S
            for cell in row["selection"].split()[1::2]:
                name = cell.split("-")[-1] if "control" in cell else "S13"
                seconds += len(matrix.ORDER) * (bounds[name] + perf_scenarios.RUN_MARGIN_S)
            self.assertLessEqual(seconds, 5 * 3600)

    def test_attempt_replay_rejects_incomplete_failed_and_tampered_raw_shards(self):
        # Use actual retained gate, session and native files from the offline driver, not a summary stand-in.
        import perf_pane_workflow as flow
        producer = driver_fixture.PaneDriverTests()
        producer.setUp()
        self.addCleanup(producer.doCleanups)
        folder = producer.root / "downloads"
        folder.mkdir()
        producer.out = folder / f"pane-123-1-{BASE}-{HEAD}-macos-1"
        cells = ("1:quiet", "1:all", "1:control-S2", "1:control-S3")
        self.assertEqual(producer.compare(*cells), 0, producer.output.getvalue())
        status = producer.out / "job-status.txt"
        status.write_text("success\n", encoding="utf-8")
        identity = dict(receipts.expected(), harness_hash=producer.gate.steps[-1].argv[-2])
        expected = {platform: dict(identity, platform=platform, backend=backend)
                    for platform, backend in receipts.BACKENDS.items()}
        passed, table = flow.aggregate(folder, expected, "success", "success")
        self.assertFalse(passed)
        self.assertIn("| macos | 1:control-S3 | throughput_bps |", table)
        self.assertRegex(table, r"\| macos \| 1:quiet \| p95_ns \| [0-9]+")
        self.assertIn("| linux | 32:multiple | loaded_p95_ns | — | — | MISSING |", table)
        self.assertIn("| windows | 1:control-S3 | throughput_bps | — | — | MISSING |", table)
        for impossible in ("1:one", "1:multiple", "2:multiple"):
            self.assertNotIn(f"| {impossible} |", table)
        self.assertIn("| 32:multiple |", table)
        for state in ("failure", "cancelled", "skipped", ""):
            status.write_text(state + "\n", encoding="utf-8")
            with self.subTest(state=state):
                passed, table = flow.aggregate(folder, expected, "success", "success")
                self.assertFalse(passed)
                self.assertIn("| macos | 1:quiet | p95_ns | — | — | MISSING |", table)
        status.write_text("success\n", encoding="utf-8")
        for key, altered in (("run_id", "124"), ("run_attempt", 2), ("head_sha", "d" * 40), ("harness_hash", "a" * 64)):
            with self.subTest(key=key):
                stale = {platform: dict(item, **{key: altered}) for platform, item in expected.items()}
                passed, table = flow.aggregate(folder, stale, "success", "success")
                self.assertFalse(passed)
                self.assertIn("| macos | 1:quiet | p95_ns | — | — | MISSING |", table)
        raw = producer.out / "1-control-S2/01-base/scratch/result.json"
        raw.write_text('{"status":"valid","status":"valid"}', encoding="utf-8")
        passed, table = flow.aggregate(folder, expected, "success", "success")
        self.assertFalse(passed)
        self.assertIn("| macos | 1:control-S2 | p99_ns | — | — | MISSING |", table)
        self.assertNotIn(str(folder), table)

    def test_efficiency_aggregate_renders_all_five_margins_without_gating_missing_samples(self):
        import perf_pane_workflow as flow
        expected = {platform: receipts.expected(platform) for platform in RUNNERS}
        inventory = {platform: [dict(cell=cell, trials=receipts.trials(cell, platform)) for cell in matrix.CELLS]
                     for platform in RUNNERS}
        quiet = {int(entry["cell"].split(":")[0]): entry["trials"] for entry in inventory["macos"]
                 if entry["cell"].endswith(":quiet")}
        for count, records in quiet.items():
            for record in records:
                pid = count * 100 + record["slot"]
                record.update(harness_pid=pid, harness_start="1000.500000",
                              efficiency=dict(pid=pid, start_us=1_000_500_000, phase="typing",
                                              panes=[role["pane"] for role in record["roles"]],
                                              end_bytes=700 + 42 * count))
        passed, table = flow.verdict(inventory, expected, [])
        self.assertTrue(passed)
        self.assertEqual(table.count("| marginal_phys_footprint_bytes_per_pane |"), 5)
        self.assertIn("| 16→32 | marginal_phys_footprint_bytes_per_pane | 42.00", table)
        self.assertEqual(table.count("| isolation_p99_ratio |"), 27)
        del quiet[32][1]["efficiency"]
        passed, table = flow.verdict(inventory, expected, [])
        self.assertTrue(passed)
        self.assertRegex(table, r"16→32 \| marginal_phys_footprint_bytes_per_pane \| 42.00[^|]*\| n/a \|")

    def test_strict_verdict_reports_median_ranges_and_every_failing_metric(self):
        # Keep the full three-platform inventory so neither a missing control nor a failed gate can pass.
        import perf_pane_workflow as flow
        expected = {platform: receipts.expected(platform) for platform in RUNNERS}
        inventory = {platform: [dict(cell=cell, trials=receipts.trials(cell, platform)) for cell in matrix.CELLS]
                     for platform in RUNNERS}
        passed, table = flow.verdict(inventory, expected, [])
        self.assertTrue(passed)
        self.assertIn("| macos | 1:quiet | p95_ns | 10000000 [10000000, 10000000] |", table)
        self.assertEqual(table.count("| cpu_s |"), 69)
        self.assertEqual(table.count("| throughput_bps |"), 48)
        self.assertEqual(table.count("| loaded_p95_ns |"), 45)
        # Informational metrics have their own rows and must not replace a resource or gate row.
        self.assertEqual(table.count("| peak_rss_bytes |"), 69)
        self.assertEqual(table.count("| cpu_s_per_mb |"), 48)
        self.assertEqual(table.count("| loaded_p95_change_pct |"), 45)
        # Nine background-only cells per platform, six quiet footprints, five margins and six S3 readings.
        self.assertEqual(table.count("| isolation_p95_ratio |"), 27)
        self.assertEqual(table.count("| isolation_p99_ratio |"), 27)
        self.assertEqual(table.count("| phys_footprint_end_bytes |"), 7)
        self.assertEqual(table.count("| INFO |"), 48 + 45 + 2 * 27 + 6 + 5 + 6)
        self.assertEqual(table.count("| OK |"), 495)
        self.assertLess(len((table + "\n").encode("utf-8")), 1 << 20, "GitHub step summary byte limit")
        for line in table.splitlines():
            if "| cpu_s_per_mb |" in line or "| loaded_p95_change_pct |" in line:
                self.assertTrue(line.endswith("| INFO |"), line)
                self.assertNotRegex(line, r":(?:quiet|control-S2) \|")
            if "| loaded_p95_change_pct |" in line:
                self.assertNotIn(":control-S3 |", line)
        self.assertIn(BASE, table)
        self.assertIn(HEAD, table)
        self.assertIn("c" * 64, table)
        self.assertNotIn("MISSING", table)
        self.assertFalse(flow.verdict(inventory, expected, ["failed measurement job"])[0])
        item = next(entry for entry in inventory["macos"] if entry["cell"] == "32:all")
        for slot in (2, 3):
            item["trials"][slot - 1] = dict(receipts.trial("32:all", slot, latency_ns=34_000_000), cpu_s=11)
        passed, table = flow.verdict(inventory, expected, [])
        self.assertFalse(passed)
        for metric in ("cpu_s", "p95_ns", "p99_ns", "loaded_p95_ns"):
            self.assertRegex(table, rf"\| macos \| 32:all \| {metric} \| .*\| FAIL \|")
        # Quiet and loaded cells can be valid separately and incomparable together.
        for record in item["trials"]:
            record["roles"][0]["cols"] += 1
        passed, table = flow.verdict(inventory, expected, [])
        self.assertFalse(passed)
        self.assertIn("| macos | 32:all | loaded_p95_ns | — | — | MISSING |", table)
        self.assertIn("| macos | 32:all | cpu_s_per_mb | — | — | MISSING |", table)
        self.assertIn("| macos | 32:all | loaded_p95_change_pct | — | — | MISSING |", table)
        self.assertIn("| windows | 1:control-S2 | p99_ns | 10000000", table)

    def test_unrepresentable_cpu_ratios_do_not_fail_a_complete_inventory(self):
        # Only the derived value is unavailable. Exercise both sides without changing a raw median.
        import perf_pane_workflow as flow
        expected = {platform: receipts.expected(platform) for platform in RUNNERS}
        inventory = {platform: [dict(cell=cell, trials=receipts.trials(cell, platform)) for cell in matrix.CELLS]
                     for platform in RUNNERS}
        cells = {entry["cell"]: entry["trials"] for entry in inventory["macos"]}
        for cell, slot, seconds, size in (("4:one", 6, sys.float_info.max, 500_000),
                                          ("2:one", 5, math.ulp(0.0), 2**64 - 1)):
            record = cells[cell][slot - 1]
            record["cpu_s"] = seconds
            record["roles"][0]["load_bytes"] = size
        passed, table = flow.verdict(inventory, expected, [])
        self.assertTrue(passed)
        self.assertEqual(table.count("| OK |"), 495)
        self.assertEqual(table.count("| MISSING |"), 2)
        self.assertRegex(table, r"\| macos \| 4:one \| cpu_s_per_mb \| 1(?:\.0+)? \[1(?:\.0+)?, 1(?:\.0+)?\] \| — \| MISSING \|")
        self.assertRegex(table, r"\| macos \| 2:one \| cpu_s_per_mb \| — \| 1(?:\.0+)? \[1(?:\.0+)?, 1(?:\.0+)?\] \| MISSING \|")
        self.assertRegex(table, r"\| macos \| 4:one \| loaded_p95_change_pct \| [^|]+ \| \+0(?:\.0+)?% \| INFO \|")

    def test_invalid_load_bytes_leave_raw_and_diagnostic_rows_missing(self):
        # A corrupt writer must not be salvaged as a comparable cell with just one unavailable ratio.
        import perf_pane_workflow as flow
        expected = {platform: receipts.expected(platform) for platform in RUNNERS}
        records = receipts.trials("4:one")
        cells = [dict(cell="4:quiet", trials=receipts.trials("4:quiet")), dict(cell="4:one", trials=records)]
        for value in receipts.INVALID_LOAD_BYTES:
            with self.subTest(value=value):
                records[-1]["roles"][0]["load_bytes"] = value
                passed, table = flow.verdict({"macos": cells}, expected, [])
                self.assertFalse(passed)
                for metric in ("cpu_s", "throughput_bps", "loaded_p95_ns", "cpu_s_per_mb", "loaded_p95_change_pct"):
                    self.assertIn(f"| macos | 4:one | {metric} | — | — | MISSING |", table)

    def test_ratio_diagnostics_are_signed_and_do_not_rescue_partial_evidence(self):
        # Missing shards leave the verdict red. Valid cells still show actual per-side CPU
        # ranges and a single signed change, even when the original loaded p95 gate fails.
        import perf_pane_workflow as flow
        expected = {platform: receipts.expected(platform) for platform in RUNNERS}
        quiet = receipts.trials("4:quiet")
        cells = [dict(cell="4:quiet", trials=quiet)]
        for cell, latency in (("4:one", 8_000_000), ("4:multiple", 12_000_000)):
            records = receipts.trials(cell)
            for slot, seconds in ((2, 5), (3, 10), (6, 15)):
                records[slot - 1] = dict(receipts.trial(cell, slot, latency_ns=latency), cpu_s=seconds)
            cells.append(dict(cell=cell, trials=records))
        passed, table = flow.verdict({"macos": cells}, expected, [])
        self.assertFalse(passed)
        self.assertIn("## Pane snapshot: FAIL", table)
        rows = {line.split(" | ")[2]: line for line in table.splitlines() if line.startswith("| macos | 4:one |")}
        self.assertRegex(rows["cpu_s_per_mb"], r"\| 1(?:\.0+)? \[1(?:\.0+)?, 1(?:\.0+)?\] \| 1(?:\.0+)? \[0\.50*, 1\.50*\] \| INFO \|")
        self.assertRegex(rows["loaded_p95_change_pct"], r"\| -20(?:\.0+)?% \| INFO \|$")
        slower = next(line for line in table.splitlines() if line.startswith("| macos | 4:multiple | loaded_p95_change_pct |"))
        self.assertRegex(slower, r"\| \+20(?:\.0+)?% \| INFO \|$")
        self.assertRegex(table, r"\| macos \| 4:multiple \| loaded_p95_ns \| .*\| FAIL \|")
        self.assertIn("| linux | 1:control-S3 | cpu_s_per_mb | — | — | MISSING |", table)
        # A zero reference is invalid raw evidence. No diagnostic may turn it into 0% or infinity.
        quiet[1]["p95_ns"] = 0
        passed, table = flow.verdict({"macos": cells}, expected, [])
        self.assertFalse(passed)
        self.assertIn("| macos | 4:one | loaded_p95_change_pct | — | — | MISSING |", table)

    def test_aggregate_isolated_cli_refuses_missing_jobs_and_recomputed_hash_drift(self):
        # Evidence paths cannot supply a Python module, the trusted checkout hash, or a successful job result.
        import perf_pane_workflow as flow
        digest = perf_harness_sources.tree_harness_hash(perf_settings.ROOT)
        environ = dict(BASE=BASE, HEAD=HEAD, HARNESS_HASH=digest, GITHUB_RUN_ID="123", GITHUB_RUN_ATTEMPT="2",
                       MEASURE_RESULT="success", DOWNLOAD_RESULT="success")
        expected = flow.identities(environ)
        self.assertEqual(expected["linux"], dict(receipts.expected("linux"), harness_hash=digest, run_attempt=2))
        for key, bad in (("BASE", "a" * 40), ("HEAD", BASE), ("HEAD", "tag"), ("HARNESS_HASH", "a" * 64),
                         ("GITHUB_RUN_ID", "0"), ("GITHUB_RUN_ATTEMPT", "01")):
            with self.subTest(key=key), self.assertRaises(ValueError):
                flow.identities(dict(environ, **{key: bad}))
        with tempfile.TemporaryDirectory() as temporary:
            folder = Path(temporary) / "downloads"
            folder.mkdir()
            (folder / "perf_pane_driver.py").write_text('raise AssertionError("imported evidence")', encoding="utf-8")
            for measure, download in (("failure", "success"), ("success", "failure"), ("skipped", "cancelled")):
                passed, table = flow.aggregate(folder, expected, measure, download)
                self.assertFalse(passed)
                self.assertIn("Unexpected evidence", table)
                self.assertIn("MISSING", table)
                self.assertIn("measurement jobs" if measure != "success" else "download", table)
            self.assertFalse(flow.aggregate(folder.parent / "absent", expected, "success", "success")[0])

    def test_isolated_aggregate_process_rejects_missing_invalid_and_stale_evidence(self):
        # Only the trusted absolute script may supply imports. The cwd and PYTHONPATH contain inert shadows.
        runner = perf_settings.load_gate().SMOKE_RUNNER
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            folder = root / "downloads"
            folder.mkdir()
            (root / "argparse.py").write_text('SENTINEL = "not the standard library"\n', encoding="utf-8")
            digest = perf_harness_sources.tree_harness_hash(perf_settings.ROOT)
            environment = {key: os.environ[key] for key in ("PATH", "SYSTEMROOT", "TEMP", "TMP") if key in os.environ}
            environment.update(PYTHONPATH=str(root), BASE=BASE, HEAD=HEAD, HARNESS_HASH=digest, GITHUB_RUN_ID="123",
                               GITHUB_RUN_ATTEMPT="2", MEASURE_RESULT="success", DOWNLOAD_RESULT="success")
            command = [sys.executable, "-I", "-B", "-X", "utf8", str(SCRIPT), "aggregate", str(folder)]
            for case, changes in (("missing", {}), ("invalid", {}), ("stale", {"GITHUB_RUN_ATTEMPT": "3"}),
                                  ("measure", {"MEASURE_RESULT": "failure"}), ("download", {"DOWNLOAD_RESULT": "failure"})):
                if case == "invalid":
                    artifact = folder / f"pane-123-2-{BASE}-{HEAD}-linux-4"
                    artifact.mkdir()
                    (artifact / "job-status.txt").write_text("success\n", encoding="utf-8")
                    (artifact / "pane-matrix.json").write_text("{", encoding="utf-8")
                with self.subTest(case=case):
                    result = runner.run_command(command, root, 30, dict(environment, **changes))
                    self.assertEqual((result.returncode, result.stderr), (1, b""))
                    # The runner captures bytes; Windows writes CRLF even with Python's UTF-8 mode.
                    summary = result.stdout.decode("utf-8").replace("\r\n", "\n")
                    attempt = 3 if case == "stale" else 2
                    self.assertIn(f"## Pane snapshot: FAIL\n\nRun 123, attempt {attempt}. Base `{BASE}`, head `{HEAD}`.", summary)
                    self.assertIn(f"Harness `{digest}`", summary)
                    # Missing diagnostics must not hide missing original evidence or imply success.
                    self.assertEqual(summary.count("| MISSING |"), 495 + 48 + 45)
                    self.assertEqual(summary.count("| cpu_s_per_mb | — | — | MISSING |"), 48)
                    self.assertEqual(summary.count("| loaded_p95_change_pct | — | — | MISSING |"), 45)
                    self.assertNotIn("| INFO |", summary)
                    self.assertIn("linux, 4 panes: missing, failed or invalid shard.", summary)
                    self.assertEqual("Unexpected evidence" in summary, case == "stale")
                    self.assertEqual("measurement jobs did not succeed" in summary, case == "measure")
                    self.assertEqual("download did not succeed" in summary, case == "download")
            # A changed checkout hash fails before any rows can be attributed to this attempt.
            result = runner.run_command(command, root, 30, dict(environment, HARNESS_HASH="0" * 64))
            self.assertEqual((result.returncode, result.stdout), (1, b""))
            self.assertIn(b"wrong checkout hash or run attempt", result.stderr)

    def test_complete_attempt_cli_and_each_independent_aggregation_failure(self):
        # Substitute only the raw file decoder. Actual directories, status records, inventory validation,
        # metric gates, argument parsing and summary reporting must all succeed together first.
        import perf_pane_workflow as flow
        digest = perf_harness_sources.tree_harness_hash(perf_settings.ROOT)
        environment = dict(BASE=BASE, HEAD=HEAD, HARNESS_HASH=digest, GITHUB_RUN_ID="123", GITHUB_RUN_ATTEMPT="1",
                           MEASURE_RESULT="success", DOWNLOAD_RESULT="success")
        expected = {platform: dict(receipts.expected(platform), harness_hash=digest) for platform in RUNNERS}
        inventory = {platform: [] for platform in RUNNERS}
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            folder = root / "downloads"
            folder.mkdir()
            artifacts = {}
            for platform in RUNNERS:
                for count in COUNTS:
                    artifact = folder / f"pane-123-1-{BASE}-{HEAD}-{platform}-{count}"
                    artifact.mkdir()
                    (artifact / "job-status.txt").write_text("success\n", encoding="utf-8")
                    entries = []
                    for cell in matrix.CELLS:
                        if cell.startswith(f"{count}:"):
                            trials = receipts.trials(cell, platform)
                            for trial in trials:
                                trial["identity"] = expected[platform]
                            entries.append(dict(cell=cell, trials=trials))
                    artifacts[artifact] = (platform, entries)
                    inventory[platform].extend(entries)
            passed, table = flow.verdict(inventory, expected, [])
            self.assertTrue(passed)
            self.assertEqual(table.count("| OK |"), 495)
            loaded = []

            def replay(directory, identity, cells):
                platform, entries = artifacts[directory]
                self.assertEqual(identity, expected[platform])
                self.assertEqual(cells, [entry["cell"] for entry in entries])
                loaded.append(directory)
                return entries

            with mock.patch.object(flow.driver, "load_shard", replay), mock.patch.dict(os.environ, environment), \
                    mock.patch.object(sys, "argv", [str(SCRIPT), "aggregate", str(folder)]), \
                    contextlib.redirect_stdout(io.StringIO()) as output:
                self.assertEqual(flow.main(), 0)
                self.assertEqual(output.getvalue(), table + "\n")
                self.assertCountEqual(loaded, list(artifacts))
                self.assertEqual(len(loaded), 18)
                for key, message in (("MEASURE_RESULT", "measurement jobs"), ("DOWNLOAD_RESULT", "download")):
                    with self.subTest(key=key), mock.patch.dict(os.environ, {key: "failure"}), \
                            contextlib.redirect_stdout(io.StringIO()) as failed:
                        self.assertEqual(flow.main(), 1)
                        self.assertIn(message, failed.getvalue())
                        self.assertEqual(failed.getvalue().count("| OK |"), 495)
                extra = folder / "unplanned"
                extra.mkdir()
                passed, summary = flow.aggregate(folder, expected, "success", "success")
                self.assertFalse(passed)
                self.assertIn("Unexpected evidence", summary)
                self.assertEqual(summary.count("| OK |"), 495)
                extra.rmdir()
                # A link to otherwise valid data must be rejected before calling the decoder.
                selected = next(iter(artifacts))
                for original in (folder, selected, selected / "job-status.txt"):
                    with self.subTest(link=original.name):
                        saved = root / "original"
                        original.rename(saved)
                        try:
                            try:
                                original.symlink_to(saved, target_is_directory=saved.is_dir())
                            except OSError:
                                self.skipTest("this host cannot create a symlink")
                            loaded.clear()
                            passed, summary = flow.aggregate(folder, expected, "success", "success")
                            self.assertFalse(passed)
                            self.assertNotIn(selected, loaded)
                            self.assertEqual(len(loaded), 0 if original == folder else 17)
                            self.assertIn("| macos | 1:quiet | p95_ns | — | — | MISSING |", summary)
                        finally:
                            if original.is_symlink():
                                original.unlink()
                            saved.rename(original)
