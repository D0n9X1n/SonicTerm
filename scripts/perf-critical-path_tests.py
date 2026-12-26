#!/usr/bin/env python3
"""Contracts of the performance comparison's critical-path accounting, driven by recorded and synthetic runs.

No test calls GitHub: the recorded fixture run (two attempts, its Windows S9-S10 shard rerun) is a
fixture copied from `gh api`, with steps kept for the jobs its critical paths use, and every other run
is built here.
"""

from __future__ import annotations

import calendar
import contextlib
import copy
import importlib.util
import io
import json
import os
import signal
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

SPEC = importlib.util.spec_from_file_location("perf_critical_path", Path(__file__).with_name("perf-critical-path.py"))
assert SPEC and SPEC.loader
accounting = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = accounting
SPEC.loader.exec_module(accounting)

FIXTURE = Path(__file__).with_name("perf-critical-path_fixture.json")
# Synthetic runs start here; every synthetic time below is seconds after it.
ORIGIN_S = calendar.timegm((2026, 10, 3, 12, 0, 0))
RUN_ID = 99
SHA = "c" * 40
PRODUCER = "macOS perf binaries (base and head)"
PLAN = "Plan the comparison"
RESULT = "Performance comparison result"
LINUX = "Linux before/after comparison (full-software)"


def stamp(offset_s):
    """The UTC timestamp `offset_s` seconds after the synthetic origin, as GitHub writes it."""
    return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(ORIGIN_S + offset_s))


def step(name, started, completed, number, conclusion="success"):
    """One job step between two synthetic offsets."""
    return {"name": name, "status": "completed", "conclusion": conclusion, "number": number,
            "started_at": stamp(started), "completed_at": stamp(completed)}


def quiet_steps(started, completed):
    """A job that only set up: its compare step skipped, so it has no evidence to bind."""
    return [step("Set up job", started, completed, 1), step("Compare the base and the head", completed, completed, 2,
                                                             "skipped")]


def job(name, created, started, completed, attempt=1, steps=None, conclusion="success", runner=None):
    """One job row of a synthetic run, with GitHub's fields that the accounting reads."""
    job.next_id = getattr(job, "next_id", 1000) + 1
    return {"id": job.next_id, "name": name, "run_attempt": attempt, "created_at": stamp(created),
            "started_at": stamp(started), "completed_at": stamp(completed), "conclusion": conclusion,
            "status": "completed", "runner_id": runner if runner is not None else job.next_id,
            "labels": ["macos-15"] if "macOS" in name else ["windows-latest"],
            "steps": quiet_steps(started, completed) if steps is None else steps}


def synthetic(rows, end, artifacts=(), timing=None):
    """A single-attempt run created at the origin whose attempt ends at `end`."""
    attempt = {"id": RUN_ID, "run_attempt": 1, "created_at": stamp(0), "run_started_at": stamp(0),
               "updated_at": stamp(end)}
    return {"run": dict(attempt), "attempts": {"1": attempt}, "jobs": {"1": list(rows)},
            "artifacts": list(artifacts), "timing": dict(timing or {})}


def artifact(name, created):
    """One artifact of a synthetic run."""
    return {"id": abs(hash(name)) % 10_000_000, "name": name, "created_at": stamp(created), "size_in_bytes": 1}


def recorded():
    """A fresh copy of the recorded two-attempt run."""
    return json.loads(FIXTURE.read_text(encoding="utf-8"))


def no_timing(name):
    """A historical run never reads timing.json; reaching this fails the test."""
    raise AssertionError(f"read timing.json of {name}")


def three_attempts():
    """The recorded run plus a synthetic attempt 3 that reruns macOS S7 alone.

    Attempt 3 starts at 12:00:00 and ends at 12:20:00; S7 runs 12:00:05-12:18:40 on a new runner. The
    other nine rows are copied with new ids, attempt 3 and creation 12:00:02, keeping their executed
    origin's times, runner and steps, as GitHub lists them.
    """
    record = recorded()
    attempt = dict(record["attempts"]["2"], run_attempt=3, created_at="2026-10-03T12:00:01Z",
                   run_started_at="2026-10-03T12:00:00Z", updated_at="2026-10-03T12:20:00Z")
    record["attempts"]["3"] = attempt
    record["run"].update(run_attempt=3, run_started_at=attempt["run_started_at"], updated_at=attempt["updated_at"])
    rows = []
    for row in record["jobs"]["2"]:
        copied = dict(copy.deepcopy(row), id=row["id"] + 1_000_000, run_attempt=3, created_at="2026-10-03T12:00:02Z")
        if row["name"] == "macOS before/after comparison (S7)":
            copied.update(started_at="2026-10-03T12:00:05Z", completed_at="2026-10-03T12:18:40Z", runner_id=1000099,
                          steps=[{"name": "Set up job", "status": "completed", "conclusion": "success", "number": 1,
                                  "started_at": "2026-10-03T12:00:05Z", "completed_at": "2026-10-03T12:18:40Z"}])
        rows.append(copied)
    record["jobs"]["3"] = rows
    record["artifacts"].append({"id": 1, "name": "perf-comparison-1569-0e83fc0993bfcb2c4add474c5850484d08d1a8ce-macOS-S7",
                                "created_at": "2026-10-03T12:18:30Z", "size_in_bytes": 1})
    return record


def segment(path, name):
    """The segment of a path that a job contributes."""
    return next(part for part in path.segments if part.name == name)


class PathAccountingTests(unittest.TestCase):
    """How one attempt's time splits along each chain of needs into waits, queue and runtime."""

    def two_needs(self, result_created=0, result_started=110):
        """Two Windows shards finishing at 50 and 100, and perf-result needing both."""
        rows = [job("Windows before/after comparison (S1)", 0, 0, 50),
                job("Windows before/after comparison (S2)", 0, 0, 100),
                job(RESULT, result_created, result_started, 120)]
        return accounting.account(synthetic(rows, 121), no_timing).attempts[0]

    def test_precreated_job_keeps_full_dependency_wait(self):
        # Created at 0, the job waits for its slower need (100) before it can queue: 50 + 0 + 10 from its path's 50.
        attempt = self.two_needs()
        path = next(path for path in attempt.paths if path.names[0] == "Windows before/after comparison (S1)")
        result = segment(path, RESULT)
        self.assertEqual((result.sibling_wait_s, result.creation_wait_s, result.runner_queue_s), (50, 0, 10))
        self.assertEqual(result.sibling_wait_s + result.creation_wait_s + result.runner_queue_s, 110 - 50)

    def test_unequal_dependency_finishes_put_slack_on_the_earlier_path(self):
        # The path through the shard that finished at 50 waits 50 s on its sibling; the other path has none.
        attempt = self.two_needs()
        slack = {path.names[0]: path.slack_s for path in attempt.paths}
        self.assertEqual(slack, {"Windows before/after comparison (S1)": 50,
                                 "Windows before/after comparison (S2)": 0})
        self.assertEqual(attempt.critical.names, ["Windows before/after comparison (S2)", RESULT])

    def test_created_after_ready_counts_creation_wait(self):
        # Created at 105, five seconds after its needs finished: 5 s waiting to exist, then 5 s in the queue.
        result = segment(self.two_needs(result_created=105).critical, RESULT)
        self.assertEqual((result.creation_wait_s, result.runner_queue_s), (5, 5))

    def test_negative_runner_queue_fails(self):
        # A job that started before its needs finished means the needs or rows are wrong, so nothing is reported.
        with self.assertRaisesRegex(accounting.AccountingError, "runner_queue"):
            self.two_needs(result_started=90)

    def test_delayed_producer_is_producer_queue_not_consumer_queue(self):
        # A producer that waited 300 s for a runner shows that wait; the shard queued only after it finished.
        rows = [job(PRODUCER, 0, 300, 600), job("macOS before/after comparison (S7)", 0, 610, 1000),
                job(RESULT, 0, 1005, 1010)]
        path = accounting.account(synthetic(rows, 1011), no_timing).attempts[0].critical
        self.assertEqual(path.names, [PRODUCER, "macOS before/after comparison (S7)", RESULT])
        self.assertEqual(segment(path, PRODUCER).runner_queue_s, 300)
        shard = segment(path, "macOS before/after comparison (S7)")
        self.assertEqual((shard.sibling_wait_s, shard.creation_wait_s, shard.runner_queue_s), (0, 0, 10))

    def evidence_run(self, marks=None, timing_overrides=None, read=None):
        """A Windows shard whose compare step runs 10-500 and whose evidence upload takes 300 s."""
        name = "Windows before/after comparison (S7)"
        steps = [step("Set up job", 0, 10, 1), step("Compare the base and the head", 10, 500, 2),
                 step("Upload the comparison evidence", 500, 800, 3), step("Complete job", 800, 805, 4)]
        evidence = f"perf-comparison-1-{SHA}-Windows-S7-1"
        timing = {"schema_version": 1, "run_id": str(RUN_ID), "run_attempt": "1", "job": name, "shard": "S7",
                  "marks": {mark: ORIGIN_S + offset for mark, offset in (marks or {
                      "start": 12, "listed": 20, "measure_start": 22, "measure_end": 499,
                      "report_written": 500}).items()}}
        timing.update(timing_overrides or {})
        record = synthetic([job(name, 0, 0, 805, steps=steps)], 806, [artifact(evidence, 801)], {evidence: timing})
        return accounting.account(record, read or (lambda artifact_name: record["timing"].get(artifact_name)))

    def test_long_evidence_upload_is_evidence_not_scenarios(self):
        # A slow upload after the comparison is evidence time; the scenarios are only the measured window.
        classes = self.evidence_run().attempts[0].critical.segments[0].classes
        self.assertEqual((classes["evidence"], classes["compare"], classes["setup"], classes["teardown"]),
                         (300, 490, 10, 5))
        self.assertEqual(classes["gap"], 0)

    def test_timing_json_splits_prepare_and_scenarios(self):
        # start→listed is prepare, measure_start→measure_end the scenarios, measure_end→report_written the report.
        compare = self.evidence_run().attempts[0].critical.segments[0].compare
        self.assertEqual(compare, {"prepare": 8, "scenarios": 477, "report": 1, "other": 4})

    def test_every_path_reconciles_and_zero_slack_path_is_critical(self):
        # Every chain sums to the terminal's finish less A_k, and the walk back through the latest need has no slack.
        rows = [job(PRODUCER, 0, 5, 300), job("macOS before/after comparison (S7)", 0, 320, 1100),
                job("macOS before/after comparison (S9-S10)", 0, 310, 900),
                job("Windows before/after comparison (S7)", 0, 3, 1000), job(RESULT, 0, 1110, 1115)]
        attempt = accounting.account(synthetic(rows, 1120), no_timing).attempts[0]
        # perf-result needs the producer directly too, so producer→result is a fourth chain.
        self.assertEqual(len(attempt.paths), 4)
        for path in attempt.paths:
            self.assertEqual(path.total_s, 1115)
            self.assertEqual(path.total_s + attempt.tail_s, 1120)
        self.assertEqual(attempt.critical.slack_s, 0)
        self.assertEqual(attempt.critical.names, [PRODUCER, "macOS before/after comparison (S7)", RESULT])
        # Slack is each chain's waits on later siblings: Windows S7 100, macOS S9-S10 200, producer→result 800.
        self.assertEqual(sorted(path.slack_s for path in attempt.paths), [0, 100, 200, 800])


    def test_every_executed_job_prints_its_breakdown_once(self):
        # Producer, two macOS shards, a Windows shard and the result: each job's ready time, queue, runtime and
        # classes print once, including the Windows shard that is off the critical path.
        rows = [job(PRODUCER, 0, 5, 300, steps=[step("Set up job", 5, 100, 1), step("Build both refs once", 100, 300, 2)]),
                job("macOS before/after comparison (S7)", 0, 320, 1100, steps=[
                    step("Set up job", 320, 330, 1), step("Download the binaries", 330, 340, 2),
                    step("Unpack the binaries", 340, 345, 3),
                    step("Compare the base and the head", 1100, 1100, 4, "skipped")]),
                job("macOS before/after comparison (S9-S10)", 0, 310, 900),
                job("Windows before/after comparison (S7)", 0, 3, 1000), job(RESULT, 0, 1110, 1115)]
        report = accounting.account(synthetic(rows, 1120), no_timing)
        self.assertEqual(sorted(report.attempts[0].jobs), sorted(row["name"] for row in rows))
        text = accounting.render(report)
        for row in rows:
            self.assertEqual(text.count(f"{row['name']}: ready +"), 1, row["name"])
        self.assertIn("Windows before/after comparison (S7): ready +0 s, creation_wait 0 s, runner_queue 3 s, "
                      "runtime 997 s", text)
        self.assertIn("build 200 s", text)
        self.assertIn("download+extract 15 s", text)
        self.assertIn("macOS before/after comparison (S9-S10): ready +300 s, creation_wait 0 s, runner_queue 10 s", text)


class AttemptResolutionTests(unittest.TestCase):
    """Rows of a rerun: each is skipped, executed in its attempt, or inherited from one executed origin."""

    def test_inherited_rows_map_to_their_attempt_1_origin(self):
        # Attempt 2 reran Windows S9-S10 only; its nine other rows carry attempt 1's times, runner and steps.
        rows = accounting.resolve_rows(recorded())[2]
        executed = [row.name for row in rows if row.kind == "executed"]
        self.assertEqual(executed, ["Windows before/after comparison (S9-S10)"])
        inherited = [row for row in rows if row.kind == "inherited"]
        self.assertEqual(len(inherited), 9)
        attempt_1_ids = {row["id"] for row in recorded()["jobs"]["1"]}
        for row in inherited:
            self.assertEqual(row.origin.attempt, 1)
            self.assertIn(row.origin.data["id"], attempt_1_ids)
            self.assertEqual(row.origin.name, row.name)

    def test_three_attempts_resolve_each_row_to_one_executed_origin(self):
        # Eight rows go back to attempt 1, Windows S9-S10 to attempt 2, and macOS S7 executed in attempt 3.
        rows = accounting.resolve_rows(three_attempts())[3]
        origins = {row.name: (row.kind, row.origin.attempt) for row in rows}
        self.assertEqual(origins.pop("Windows before/after comparison (S9-S10)"), ("inherited", 2))
        self.assertEqual(origins.pop("macOS before/after comparison (S7)"), ("executed", 3))
        self.assertEqual(set(origins.values()), {("inherited", 1)})
        self.assertEqual(len(origins), 8)

    def test_inherited_copies_are_never_candidates(self):
        # Attempt 2's copy of Windows S7 has the same fingerprint as attempt 1's row; only the executed one matches.
        record = three_attempts()
        copies = [row for attempt in ("1", "2") for row in record["jobs"][attempt]
                  if row["name"] == "Windows before/after comparison (S7)"]
        self.assertEqual(len({accounting.fingerprint(row) for row in copies}), 1)
        row = next(row for row in accounting.resolve_rows(record)[3]
                   if row.name == "Windows before/after comparison (S7)")
        self.assertEqual((row.kind, row.origin.attempt), ("inherited", 1))

    def test_missing_or_duplicate_executed_origin_fails(self):
        # No executed match, or two, is an error; the report never falls back to a guess.
        record = recorded()
        moved = next(row for row in record["jobs"]["2"] if row["name"] == "Windows before/after comparison (S7)")
        moved["started_at"] = "2026-10-03T10:56:40Z"
        with self.assertRaisesRegex(accounting.AccountingError, "no executed origin"):
            accounting.resolve_rows(record)
        record = recorded()
        original = next(row for row in record["jobs"]["1"] if row["name"] == "Windows before/after comparison (S7)")
        record["jobs"]["1"].append(dict(original, id=original["id"] + 1))
        with self.assertRaisesRegex(accounting.AccountingError, "2 executed origins"):
            accounting.resolve_rows(record)

    def test_skipped_row_is_outside_paths_and_ordering(self):
        # A skipped row lists a start one second after its completion; it is neither checked nor on any path.
        record = recorded()
        record["jobs"]["1"].append({"id": 1, "name": PRODUCER, "run_attempt": 1, "conclusion": "skipped",
                                    "status": "completed", "created_at": "2026-10-03T10:56:39Z",
                                    "started_at": "2026-10-03T10:56:41Z", "completed_at": "2026-10-03T10:56:40Z",
                                    "runner_id": 0, "steps": [], "labels": []})
        report = accounting.account(record, no_timing)
        self.assertIn(("skipped", PRODUCER), [(row.kind, row.name) for row in accounting.resolve_rows(record)[1]])
        for attempt in report.attempts:
            for path in attempt.paths:
                self.assertNotIn(PRODUCER, path.names)

    def test_inherited_created_after_completed_is_accepted(self):
        # An inherited row is created by its rerun but keeps its origin's times, so its creation is not checked.
        row = next(row for row in accounting.resolve_rows(recorded())[2]
                   if row.name == "macOS before/after comparison (S2-S10sync)")
        self.assertEqual(row.kind, "inherited")
        self.assertGreater(accounting.parse_time(row.data["created_at"]), accounting.parse_time(row.data["completed_at"]))


class BudgetTests(unittest.TestCase):
    """A run's elapsed time runs from its creation to its last attempt's finish, reruns included; the budget is
    the comparison profile's."""

    def test_budget_from_original_creation_to_final_finish(self):
        # Two attempts: 2524 s = 1413 + 48 + 1063; three: 5001 s = 1413 + 48 + 1063 + 1277 + 1200.
        two = accounting.budget(recorded())
        self.assertEqual((two.elapsed_s, two.spans_s, two.rerun_waits_s, two.first_wait_s), (2524, [1413, 1063], [48], 0))
        three = accounting.budget(three_attempts())
        self.assertEqual((three.elapsed_s, three.spans_s, three.rerun_waits_s), (5001, [1413, 1063, 1200], [48, 1277]))
        self.assertGreater(two.elapsed_s, accounting.PROFILE_BUDGETS_S["core"])

    def test_each_profile_has_its_budget_and_a_manual_run_is_a_release(self):
        # Only core has a reporting budget. Full is unbounded, since its macOS partitions take turns; a manual run,
        # or a recorded tag push, defaults to the unbounded release profile.
        pull_request = {"run": {"event": "pull_request"}, "jobs": {}}
        self.assertEqual(accounting.report_budget_s(pull_request, "core"), 25 * 60)
        self.assertIsNone(accounting.report_budget_s(pull_request, "full"))
        for event in ("workflow_dispatch", "push"):
            self.assertIsNone(accounting.report_budget_s({"run": {"event": event}}, None))


    @staticmethod
    def comparison(elapsed_s, *partitions):
        """A pull request's run whose comparison jobs, the last one ending near `elapsed_s`, are `partitions`."""
        rows = [job(PLAN, 0, 1, 20)]
        rows += [job(LINUX if name == "full-software" else f"Windows before/after comparison ({name})", 20, 25, 1000)
                 for name in partitions]
        record = synthetic([*rows, job(RESULT, 1000, 1001, 1005)], elapsed_s)
        record["run"]["event"] = "pull_request"
        return record

    def exit_code(self, record, *arguments):
        """`main`'s exit code for `record`, with its report discarded."""
        with mock.patch.object(accounting, "fetch_record", return_value=record), \
                contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            return accounting.main(["--run", str(RUN_ID), *arguments])

    def test_a_pull_requests_own_jobs_choose_its_budget(self):
        # The core limit is inclusive. A full run has none, also when a rerun lists only some of its jobs.
        for elapsed_s, partitions, expected in ((1500, ["core-1"], 0), (1501, ["core-1", "core-2"], 1),
                                                (2702, ["full-1", "full-software"], 0), (2702, ["full-software"], 0)):
            with self.subTest(elapsed_s=elapsed_s, partitions=partitions):
                self.assertEqual(self.exit_code(self.comparison(elapsed_s, *partitions)), expected)
        # A core run also lists the full profile's Linux job, skipped, and is still held to the core budget.
        core = self.comparison(1501, "core-1", "full-software")
        for rows in core["jobs"].values():
            for row in rows:
                if row["name"] == LINUX:
                    row["conclusion"] = "skipped"
        self.assertEqual(self.exit_code(core), 1)
        # An explicit profile wins over the jobs' names.
        self.assertEqual(self.exit_code(self.comparison(2702, "full-1"), "--profile", "core"), 1)

    def test_an_unclear_profile_asks_for_one(self):
        # No comparison job, one from an older naming, or two profiles in one run identify no budget.
        for partitions in ((), ("S7",), ("core-1", "full-1")):
            record = self.comparison(1500, *partitions)
            with self.subTest(partitions=partitions):
                with self.assertRaisesRegex(accounting.AccountingError, "pass --profile"):
                    accounting.report_budget_s(record, None)
                self.assertEqual(self.exit_code(record), 2)


class EvidenceTests(unittest.TestCase):
    """Which artifact is a job's evidence, and when its timing.json is required."""

    def test_historical_run_reconciles_without_timing_json(self):
        # The recorded run predates timing.json: it reconciles from the rows alone and says the split is unavailable.
        report = accounting.account(recorded(), no_timing)
        self.assertEqual(report.mode, "historical")
        first, second = report.attempts
        self.assertEqual(first.critical.names, ["Windows before/after comparison (S7)"])
        windows_s7 = first.critical.segments[0]
        self.assertEqual((windows_s7.creation_wait_s, windows_s7.runner_queue_s, windows_s7.runtime_s, first.tail_s),
                         (0, 13, 1399, 1))
        self.assertEqual(second.critical.names, ["Windows before/after comparison (S9-S10)"])
        rerun = second.critical.segments[0]
        self.assertEqual((rerun.creation_wait_s, rerun.runner_queue_s, rerun.runtime_s, second.tail_s), (2, 4, 1056, 1))
        text = accounting.render(report)
        for expected in ("2524 s", "rerun_wait 1→2: 48 s", "attempt_tail: 1 s",
                         "unavailable (historical run: no timing.json)"):
            self.assertIn(expected, text)

    def test_historical_evidence_binds_by_window(self):
        # Both attempts' Windows S9-S10 artifacts share a name; each binds to the one created inside its row.
        report = accounting.account(recorded(), no_timing)
        names = {(attempt, name): evidence["created_at"] for (attempt, name), evidence in report.evidence.items()}
        self.assertEqual(names[(1, "Windows before/after comparison (S9-S10)")], "2026-10-03T11:11:56Z")
        self.assertEqual(names[(2, "Windows before/after comparison (S9-S10)")], "2026-10-03T11:38:37Z")

    def test_mode_is_new_design_when_result_row_listed(self):
        # The result job's row, even skipped, marks the new layout.
        record = recorded()
        record["jobs"]["1"].append({"id": 2, "name": RESULT, "run_attempt": 1, "conclusion": "skipped",
                                    "status": "completed", "steps": []})
        self.assertEqual(accounting.evidence_mode(record), "new-design")

    def test_mode_is_new_design_when_the_not_run_result_row_is_listed(self):
        # An ineligible run names its skipped result job "(not run)"; that row marks the new layout too.
        record = recorded()
        record["jobs"]["1"].append({"id": 4, "name": f"{RESULT} (not run)", "run_attempt": 1,
                                    "conclusion": "skipped", "status": "completed", "steps": []})
        self.assertEqual(accounting.evidence_mode(record), "new-design")

    def test_mode_is_new_design_when_the_skipped_result_row_shows_its_name_expression(self):
        # GitHub never evaluates a skipped job's name, so an ineligible run lists the raw expression; it still marks the new layout.
        record = recorded()
        raw_name = ("(github.event_name == 'push' || (contains(github.event.pull_request.labels.*.name, 'perf') && "
                    "(github.event.action != 'labeled' || github.event.label.name == 'perf'))) && "
                    "'Performance comparison result' || 'Performance comparison result (not run)'")
        record["jobs"]["1"].append({"id": 5, "name": raw_name, "run_attempt": 1,
                                    "conclusion": "skipped", "status": "completed", "steps": []})
        self.assertEqual(accounting.evidence_mode(record), "new-design")

    def test_unrelated_row_naming_the_result_in_prose_does_not_mark_the_new_layout(self):
        # Only the result job's own names count; a job that merely mentions the result elsewhere does not.
        record = recorded()
        record["jobs"]["1"].append({"id": 6, "name": "Summarize Performance comparison result notes", "run_attempt": 1,
                                    "conclusion": "success", "status": "completed", "steps": []})
        self.assertEqual(accounting.evidence_mode(record), "historical")

    def test_mode_is_new_design_when_attempt_suffixed_artifact_exists(self):
        # An evidence name ending in its attempt marks the new layout too.
        record = recorded()
        self.assertEqual(accounting.evidence_mode(record), "historical")
        record["artifacts"].append({"id": 3, "name": f"perf-comparison-1-{SHA}-macOS-S7-1",
                                    "created_at": "2026-10-03T11:00:00Z"})
        self.assertEqual(accounting.evidence_mode(record), "new-design")

    def test_a_stopped_comparison_without_timing_json_reports_one_compare_class(self):
        # A stopped comparison uploads its partial table but no timing.json: the job is still accounted, its compare
        # step one class with a note, rather than the whole report stopping.
        report = PathAccountingTests.evidence_run(PathAccountingTests(), read=lambda name: None)
        segment_part = report.attempts[0].critical.segments[0]
        self.assertIsNone(segment_part.compare)
        self.assertIn("stopped before writing timing.json", segment_part.compare_note)

    def test_new_design_timing_json_wrong_run_attempt_or_shard_fails(self):
        # timing.json must name this run, this attempt and this shard (and its job).
        for override in ({"run_id": "98"}, {"run_attempt": "2"}, {"shard": "S9-S10"},
                         {"job": "macOS before/after comparison (S7)"}):
            with self.subTest(override=override), self.assertRaisesRegex(accounting.AccountingError, "timing.json"):
                PathAccountingTests.evidence_run(PathAccountingTests(), timing_overrides=override)

    def test_new_design_timing_marks_outside_compare_step_fail(self):
        # Marks outside the compare step, or out of order, describe another step's time.
        for marks in ({"start": 5, "listed": 20, "measure_start": 22, "measure_end": 499, "report_written": 500},
                      {"start": 12, "listed": 20, "measure_start": 22, "measure_end": 499, "report_written": 520},
                      {"start": 12, "listed": 30, "measure_start": 22, "measure_end": 499, "report_written": 500}):
            with self.subTest(marks=marks), self.assertRaisesRegex(accounting.AccountingError, "marks"):
                PathAccountingTests.evidence_run(PathAccountingTests(), marks=marks)


    def test_non_finite_boolean_or_text_marks_fail(self):
        # NaN slips through sorting, so a NaN mark followed by one 100 s before the step must still be refused;
        # so must infinity, a boolean and a string.
        valid = {"start": ORIGIN_S + 12, "listed": ORIGIN_S + 20, "measure_start": ORIGIN_S + 22,
                 "measure_end": ORIGIN_S + 499, "report_written": ORIGIN_S + 500}
        cases = (dict(valid, listed=float("nan"), measure_start=ORIGIN_S - 90),
                 dict(valid, report_written=float("inf")), dict(valid, listed=True), dict(valid, measure_end="499"))
        for marks in cases:
            with self.subTest(marks=marks), self.assertRaisesRegex(accounting.AccountingError, "marks"):
                PathAccountingTests.evidence_run(PathAccountingTests(), timing_overrides={"marks": marks})

    def test_each_mark_is_checked_inside_the_step(self):
        # Every mark, not only the first and last, must lie inside the compare step and after the one before it.
        valid = {"start": ORIGIN_S + 12, "listed": ORIGIN_S + 20, "measure_start": ORIGIN_S + 22,
                 "measure_end": ORIGIN_S + 499, "report_written": ORIGIN_S + 500}
        for marks in (dict(valid, measure_start=ORIGIN_S + 600), dict(valid, listed=ORIGIN_S + 5)):
            with self.subTest(marks=marks), self.assertRaisesRegex(accounting.AccountingError, "marks"):
                PathAccountingTests.evidence_run(PathAccountingTests(), timing_overrides={"marks": marks})


# A child that sleeps far past every bound these tests set.
SLEEPER = [sys.executable, "-c", "import time; time.sleep(60)"]
# A child that starts a grandchild in its own session, so no group kill reaches it, which inherits the
# child's stdout and stderr; the grandchild's pid goes to argv[1].
GRANDCHILD_HOLDER = ("import subprocess, sys, time\n"
                     "grandchild = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'],\n"
                     "                              start_new_session=True)\n"
                     "open(sys.argv[1], 'w').write(str(grandchild.pid))\n"
                     "time.sleep(60)\n")


class BoundedCleanupTests(unittest.TestCase):
    """run_bounded always kills and reaps the command it started, with real processes and real files."""

    def setUp(self):
        self.started = []
        self.options = {}
        self.addCleanup(self.kill_started)

    def kill_started(self):
        """Kill and reap anything a test left running."""
        for process in self.started:
            if process.poll() is None:
                # The base class's kill, so a child whose kill() the test disabled still dies here.
                subprocess.Popen.kill(process)
                process.wait(timeout=10)

    def popen(self, argv, **options):
        """Start a real child, dropping the other platform's option so either code path runs on this host."""
        self.options = dict(options)
        if os.name == "nt":
            options.pop("start_new_session", None)
        else:
            options.pop("creationflags", None)
        process = subprocess.Popen(argv, **options)
        self.started.append(process)
        return process

    def timed_out(self, argv=None, **kwargs):
        """Run a child into its deadline; return the error message and the child."""
        with self.assertRaises(accounting.AccountingError) as raised:
            accounting.run_bounded(argv or SLEEPER, timeout_s=1, popen=kwargs.pop("popen", self.popen), **kwargs)
        self.assertIn("timed out", str(raised.exception))
        return str(raised.exception), self.started[0]

    @unittest.skipIf(os.name == "nt", "signals a POSIX process group")
    def test_the_posix_kill_signals_the_group_then_kills_and_reaps_the_child(self):
        # The deadline kills the child's whole session with SIGKILL, then the child is reaped.
        signalled = []

        def killpg(pid, number):
            signalled.append((pid, number))
            os.killpg(pid, number)
        _message, child = self.timed_out(windows=False, killpg=killpg)
        self.assertTrue(self.options["start_new_session"])
        self.assertEqual(signalled, [(child.pid, accounting.KILL_SIGNAL)])
        self.assertIsNotNone(child.poll())

    def test_a_group_that_already_exited_still_has_its_child_reaped(self):
        # killpg finding no group is not a reason to skip killing and reaping the child.
        def gone(*_args):
            raise ProcessLookupError()
        message, child = self.timed_out(windows=False, killpg=gone)
        self.assertNotIn("killpg failed", message)
        self.assertIsNotNone(child.poll())

    def test_a_windows_taskkill_that_times_out_or_cannot_start_still_kills_and_reaps(self):
        # taskkill's failure is reported, and the child is still killed and reaped.
        for failure in (subprocess.TimeoutExpired("taskkill", 10), FileNotFoundError("taskkill")):
            with self.subTest(failure=type(failure).__name__):
                self.started = []

                def run(*_args, failure=failure, **_kwargs):
                    raise failure
                message, child = self.timed_out(windows=True, run=run)
                self.assertIn("taskkill failed", message)
                self.assertIn("creationflags", self.options)
                self.assertIsNotNone(child.poll())

    def test_a_nonzero_taskkill_exit_names_its_stderr(self):
        # An access-denied taskkill exits 1; its stderr is the diagnostic, and the child is still reaped.
        denied = b"ERROR: The process with PID 4242 could not be terminated.\r\nReason: Access is denied.\r\n"

        def run(argv, **_kwargs):
            return subprocess.CompletedProcess(argv, 1, b"", denied)
        message, child = self.timed_out(windows=True, run=run)
        self.assertIn("taskkill exited 1", message)
        self.assertIn("Access is denied.", message)
        self.assertIsNotNone(child.poll())

    @unittest.skipIf(os.name == "nt", "starts a grandchild in its own POSIX session")
    def test_a_grandchild_holding_the_output_cannot_hold_up_cleanup(self):
        # The grandchild escapes the group kill and keeps the child's stdout and stderr open. Output goes to
        # files, not pipes, so cleanup waits only for the child and returns well inside the cleanup bound.
        with tempfile.TemporaryDirectory() as temp:
            pid_file = Path(temp) / "grandchild.pid"
            try:
                with mock.patch.object(accounting, "CLEANUP_TIMEOUT_S", 5):
                    started = time.monotonic()
                    _message, child = self.timed_out([sys.executable, "-c", GRANDCHILD_HOLDER, str(pid_file)],
                                                     windows=False)
                    elapsed = time.monotonic() - started
                self.assertLess(elapsed, 1 + 2.5, "cleanup waited on the grandchild's open output")
                self.assertIsNotNone(child.poll())
                for stream in ("stdout", "stderr"):
                    self.assertIsNot(self.options[stream], subprocess.PIPE, stream)
                    self.assertTrue(hasattr(self.options[stream], "fileno"), stream)
                grandchild_pid = int(pid_file.read_text(encoding="utf-8"))
                # The grandchild really outlived the cleanup, so the test exercised the case it names.
                os.kill(grandchild_pid, 0)
            finally:
                if pid_file.exists():
                    try:
                        os.kill(int(pid_file.read_text(encoding="utf-8")), signal.SIGKILL)
                    except ProcessLookupError:
                        pass  # Already gone.

    def test_a_child_that_survives_its_kill_is_named(self):
        # A child still alive after the bounded wait is an error that names it, not a wait without end.
        class Stubborn(subprocess.Popen):
            def kill(self):
                pass  # Refuses to die until the test's cleanup kills it.

        def popen(argv, **options):
            options.pop("creationflags", None)
            if os.name == "nt":
                options.pop("start_new_session", None)
            process = Stubborn(argv, **options)
            self.started.append(process)
            return process
        with mock.patch.object(accounting, "CLEANUP_TIMEOUT_S", 1):
            message, child = self.timed_out(windows=False, killpg=lambda *_args: None, popen=popen)
        self.assertIn(f"pid {child.pid} is still running", message)

    def test_output_is_read_from_the_finished_child(self):
        # A finished child's stdout is returned; a failed one's stderr is the error.
        printer = [sys.executable, "-c", "import sys; sys.stdout.write('out'); sys.stderr.write('err')"]
        self.assertEqual(accounting.run_bounded(printer, timeout_s=30, popen=self.popen), b"out")
        failing = [sys.executable, "-c", "import sys; sys.stderr.write('bad request'); sys.exit(4)"]
        with self.assertRaisesRegex(accounting.AccountingError, "exited 4: bad request"):
            accounting.run_bounded(failing, timeout_s=30, popen=self.popen)

    def test_a_command_that_cannot_start_is_an_accounting_error(self):
        # A missing `gh` stops the report with the reason rather than a traceback.
        def popen(*_args, **_kwargs):
            raise FileNotFoundError("gh")
        with self.assertRaisesRegex(accounting.AccountingError, "could not start"):
            accounting.run_bounded(["gh"], timeout_s=1, popen=popen)


class CurrentLayoutTests(unittest.TestCase):
    """Runs of the current layout: a plan job every comparison needs, and reruns whose earlier artifacts are gone."""

    def test_the_plan_job_starts_every_chain(self):
        # Every comparison and the result need the plan job, so it is first on the critical path.
        rows = [job(PLAN, 0, 2, 30), job("macOS before/after comparison (core-1)", 30, 35, 900),
                job("Windows before/after comparison (core-1)", 30, 33, 1000), job(RESULT, 1000, 1004, 1010)]
        attempt = accounting.account(synthetic(rows, 1011), no_timing).attempts[0]
        self.assertEqual(attempt.critical.names, [PLAN, "Windows before/after comparison (core-1)", RESULT])
        self.assertTrue(all(path.names[0] == PLAN for path in attempt.paths))

    def test_a_rerun_whose_first_attempt_artifacts_are_gone_still_reports(self):
        # GitHub keeps only the newest attempt's artifacts: attempt 1's job has none, so its compare step stays one
        # class with a note, and attempt 2's job is still split by its timing.json.
        name = "Windows before/after comparison (core-1)"
        steps_one = [step("Set up job", 0, 10, 1), step("Compare the base and the head", 10, 500, 2),
                     step("Complete job", 500, 505, 3)]
        steps_two = [step("Set up job", 600, 610, 1), step("Compare the base and the head", 610, 1100, 2),
                     step("Complete job", 1100, 1105, 3)]
        attempt_one = {"id": RUN_ID, "run_attempt": 1, "created_at": stamp(0), "run_started_at": stamp(0),
                       "updated_at": stamp(510)}
        attempt_two = {"id": RUN_ID, "run_attempt": 2, "created_at": stamp(590), "run_started_at": stamp(590),
                       "updated_at": stamp(1110)}
        evidence = f"perf-comparison-1-{SHA}-Windows-core-1-2"
        timing = {"schema_version": 1, "run_id": str(RUN_ID), "run_attempt": "2", "job": name, "shard": "core-1",
                  "marks": {mark: ORIGIN_S + offset for mark, offset in (
                      ("start", 612), ("listed", 620), ("measure_start", 622), ("measure_end", 1099),
                      ("report_written", 1100))}}
        record = {"run": dict(attempt_two, created_at=stamp(0)), "attempts": {"1": attempt_one, "2": attempt_two},
                  "jobs": {"1": [job(name, 0, 0, 505, steps=steps_one, conclusion="failure")],
                           "2": [job(name, 595, 600, 1105, attempt=2, steps=steps_two)]},
                  "artifacts": [artifact(evidence, 1101)], "timing": {evidence: timing}}
        report = accounting.account(record, lambda artifact_name: record["timing"].get(artifact_name))
        first, second = (attempt.critical.segments[0] for attempt in report.attempts)
        self.assertIsNone(first.compare)
        self.assertIn("scenario split unavailable", first.compare_note)
        self.assertEqual(second.compare["scenarios"], 477)

    def test_an_artifact_that_disagrees_still_stops_the_report(self):
        # Only a missing artifact is tolerated; one whose timing.json names another attempt is refused.
        with self.assertRaisesRegex(accounting.AccountingError, "timing.json"):
            PathAccountingTests.evidence_run(PathAccountingTests(), timing_overrides={"run_attempt": "2"})


class UnassignedComparisonTests(unittest.TestCase):
    """A cancelled comparison can have a clock interval but no runner, steps or timing evidence."""

    mac = "macOS before/after comparison (full-1)"

    def unassigned(self, name, created, finished):
        """GitHub stamps the apparent start at creation even though no runner acquired the job."""
        return dict(job(name, created, created, finished, runner=0, steps=[], conclusion="cancelled"), runner_name="")

    def test_cancelled_wait_stays_on_the_path_without_inventing_execution(self):
        # Creation can precede readiness. Only the interval after the plan finishes is runner wait.
        waiting = self.unassigned(self.mac, 4, 90)
        rows = [job(PLAN, 0, 1, 10), waiting, job(RESULT, 90, 92, 100, conclusion="failure")]
        record = synthetic(rows, 101)
        original = copy.deepcopy(record)
        report = accounting.account(record, no_timing)
        self.assertEqual(record, original)
        attempt = report.attempts[0]
        self.assertEqual(attempt.critical.names, [PLAN, self.mac, RESULT])
        part = segment(attempt.critical, self.mac)
        self.assertEqual((part.creation_wait_s, part.runner_queue_s, part.runtime_s), (0, 80, 0))
        self.assertEqual((part.classes, part.compare), ({}, None))
        self.assertIn("cancelled before runner assignment", accounting.render(report))
        self.assertEqual(attempt.critical.total_s + attempt.tail_s, report.budget.elapsed_s)
        self.assertEqual(accounting.macos_timeline([record]), [])

    def test_retry_binds_only_its_own_timing_and_keeps_the_first_wait(self):
        # The plan is inherited, not rerun. The assigned retry alone occupies a macOS runner.
        plan = job(PLAN, 0, 1, 10)
        record = synthetic([plan, self.unassigned(self.mac, 12, 90), job(RESULT, 90, 92, 100, conclusion="failure")], 101)
        record["attempts"]["2"] = {"run_started_at": stamp(110), "updated_at": stamp(211)}
        compare = step(accounting.COMPARE_STEP, 130, 190, 1)
        record["jobs"]["2"] = [dict(plan, run_attempt=2, created_at=stamp(111)),
                               job(self.mac, 112, 120, 200, attempt=2, steps=[compare]),
                               job(RESULT, 200, 201, 210, attempt=2)]
        evidence = f"perf-comparison-1-{SHA}-macOS-full-1-2"
        record["artifacts"].append(artifact(evidence, 195))
        timing = {"run_id": str(RUN_ID), "run_attempt": "2", "job": self.mac, "shard": "full-1",
                  "marks": {mark: ORIGIN_S + offset for mark, offset in zip(accounting.TIMING_MARKS, (130, 132, 135, 185, 190))}}
        report = accounting.account(record, {evidence: timing}.__getitem__)
        first, retry = report.attempts
        self.assertEqual(first.jobs[self.mac].runner_queue_s, 78)
        self.assertEqual(retry.critical.names, [self.mac, RESULT])
        self.assertEqual(retry.jobs[self.mac].compare["scenarios"], 50)
        self.assertEqual((report.budget.elapsed_s, report.budget.rerun_waits_s), (211, [9]))
        self.assertEqual([moment - ORIGIN_S for moment, _, _ in accounting.macos_timeline([record])], [120, 200])

    def test_inherited_wait_never_occupies_a_runner(self):
        # An inherited row has a new creation time; only the original row can prove nonassignment.
        waiting = self.unassigned(self.mac, 0, 90)
        record = synthetic([waiting, job(RESULT, 90, 92, 100, conclusion="failure")], 101)
        record["attempts"]["2"] = {"run_started_at": stamp(110), "updated_at": stamp(150)}
        record["jobs"]["2"] = [dict(waiting, run_attempt=2, created_at=stamp(111)),
                               job(RESULT, 112, 115, 149, attempt=2, conclusion="failure")]
        report = accounting.account(record, no_timing)
        self.assertNotIn(self.mac, report.attempts[1].jobs)
        record["jobs"] = dict(reversed(record["jobs"].items()))
        self.assertEqual(accounting.macos_timeline([record]), [])

    def test_unassigned_independent_job_keeps_its_note_off_the_path(self):
        # Linux need not be a dependency of the aggregate for its queue interval to matter.
        rows = [job(PLAN, 0, 1, 10), self.unassigned(LINUX, 15, 35), job(RESULT, 10, 11, 40)]
        attempt = accounting.account(synthetic(rows, 41), no_timing).attempts[0]
        self.assertEqual(attempt.critical.names, [PLAN, RESULT])
        part = attempt.jobs[LINUX]
        self.assertEqual((part.creation_wait_s, part.runner_queue_s, part.runtime_s), (5, 20, 0))
        self.assertIn("cancelled before runner assignment", part.compare_note)

    def test_ambiguous_rows_and_contradictory_artifacts_still_fail(self):
        # Falsy IDs, incomplete metadata and an actual setup step are not evidence of nonexecution.
        waiting = self.unassigned(self.mac, 10, 90)
        for change in ({"runner_id": False}, {"runner_id": 0.0}, {"runner_id": 12}, {"runner_name": "assigned"},
                       {"status": "queued"}, {"conclusion": "success"}, {"conclusion": "failure"},
                       {"steps": None}, {"steps": [step("Set up job", 10, 11, 1)]}, {"started_at": stamp(11)}):
            with self.subTest(change=change), self.assertRaises(accounting.AccountingError):
                accounting.account(synthetic([dict(waiting, **change), job(RESULT, 90, 92, 100)], 101), no_timing)
        for key in ("steps", "runner_name", "runner_id"):
            incomplete = waiting.copy()
            del incomplete[key]
            with self.subTest(key=key), self.assertRaises(accounting.AccountingError):
                accounting.account(synthetic([incomplete, job(RESULT, 90, 92, 100)], 101), no_timing)
        with self.assertRaisesRegex(accounting.AccountingError, "artifact"):
            accounting.account(synthetic([waiting], 91, [artifact(f"perf-comparison-1-{SHA}-macOS-full-1-1", 89)]), no_timing)
        # A historical job still needs its window-bound evidence; a cancellation cannot predate a need.
        with self.assertRaisesRegex(accounting.AccountingError, "artifacts"):
            accounting.account(synthetic([waiting], 91), no_timing)
        with self.assertRaisesRegex(accounting.AccountingError, "runner_queue"):
            accounting.account(synthetic([job(PLAN, 0, 1, 95), waiting, job(RESULT, 95, 96, 100)], 101), no_timing)

    def test_exit_code_measures_the_budget_not_workflow_success(self):
        # Cancellation cannot reset the clock or silently convert an over-budget run to a pass.
        for profile, elapsed, expected in (("core", 1500, 0), ("core", 1501, 1), ("full", 1501, 0), ("full", 90000, 0)):
            # Keep a genuine runner queue in every case; even one second over the inclusive limit fails.
            finish = min(elapsed, 1500)
            record = synthetic([self.unassigned(self.mac, 0, finish - 10),
                                job(RESULT, finish - 10, finish - 9, finish, conclusion="failure")], elapsed)
            output = io.StringIO()
            with mock.patch.object(accounting, "fetch_record", return_value=record), contextlib.redirect_stdout(output):
                self.assertEqual(accounting.main(["--run", str(RUN_ID), "--profile", profile]), expected)
            self.assertIn("cancelled before runner assignment", output.getvalue())


class LinuxComparisonTests(unittest.TestCase):
    """The independent Linux job shares the plan and the elapsed budget, not the result's dependency chain."""

    def test_later_terminal_wins_and_ties_favor_result(self):
        # Linux can finish during the result's queue or after it runs; neither changes the result's readiness.
        windows = "Windows before/after comparison (full-1)"
        for finish, terminal in ((95, RESULT), (110, RESULT), (2701, LINUX), (3599, LINUX), (3600, LINUX)):
            with self.subTest(finish=finish):
                rows = [job(PLAN, 5, 8, 20), job(windows, 20, 24, 90), job(LINUX, 22, 30, finish),
                        job(RESULT, 90, 100, 110)]
                record = synthetic(rows, max(finish, 110) + 1)
                record["attempts"]["1"]["run_started_at"] = stamp(5)
                report = accounting.account(record, no_timing)
                attempt = report.attempts[0]
                self.assertEqual(attempt.critical.names, [PLAN, LINUX] if terminal == LINUX else [PLAN, windows, RESULT])
                self.assertFalse(any(LINUX in path.names and RESULT in path.names for path in attempt.paths))
                self.assertEqual(attempt.jobs[RESULT].runner_queue_s, 10)
                self.assertEqual(attempt.jobs[LINUX].runner_queue_s, 8)
                self.assertEqual(attempt.tail_s, 1)
                self.assertEqual(report.budget.elapsed_s, 5 + attempt.critical.total_s + 1)
                self.assertEqual(accounting.report_budget_s(record, "core"), 1500)
                self.assertIsNone(accounting.report_budget_s(record, "full"))

    def test_without_result_the_last_executed_shard_can_finish_after_linux(self):
        # A rerun can omit the aggregate. A longer matrix job is elapsed work, not a tail after Linux.
        windows = "Windows before/after comparison (full-1)"
        rows = [job(PLAN, 0, 1, 20), job(LINUX, 20, 22, 300), job(windows, 20, 25, 1800)]
        report = accounting.account(synthetic(rows, 1801), no_timing)
        attempt = report.attempts[0]
        self.assertEqual(attempt.critical.names, [PLAN, windows])
        self.assertEqual((attempt.critical.total_s, attempt.tail_s), (1800, 1))
        self.assertIn("finished 1500 s before the terminal job", accounting.render(report))

    def test_skipped_linux_is_off_the_graph_and_no_other_linux_shard_is_valid(self):
        # The fixed name alone is recognized. Skips have no clock and cannot count as an executed terminal.
        rows = [job(PLAN, 0, 1, 5), job(RESULT, 5, 6, 10), {"name": LINUX, "conclusion": "skipped"}]
        attempt = accounting.account(synthetic(rows, 11), no_timing).attempts[0]
        self.assertEqual(attempt.critical.names, [PLAN, RESULT])
        self.assertNotIn(LINUX, attempt.jobs)
        self.assertEqual(accounting.needs_of(LINUX, "new-design"), ("plan",))
        with self.assertRaisesRegex(accounting.AccountingError, "unknown job"):
            accounting.needs_of("Linux before/after comparison (full-1)", "new-design")

    def test_rerunning_either_terminal_does_not_reexecute_the_other(self):
        # Inherited jobs retain their timestamps, but only this attempt's executed jobs contribute to its paths.
        for rerun, inherited in ((LINUX, RESULT), (RESULT, LINUX)):
            with self.subTest(rerun=rerun):
                rows = [job(PLAN, 0, 2, 10), job(inherited, 10, 12, 50), job(rerun, 10, 15, 40, conclusion="failure")]
                record = synthetic(rows, 51)
                record["attempts"]["2"] = {"run_started_at": stamp(60), "updated_at": stamp(101)}
                record["jobs"]["2"] = [dict(row, run_attempt=2, created_at=stamp(61)) for row in rows[:2]]
                record["jobs"]["2"].append(job(rerun, 61, 65, 100, attempt=2))
                report = accounting.account(record, no_timing)
                self.assertEqual(report.attempts[1].critical.names, [rerun])
                self.assertEqual(report.attempts[1].jobs[rerun].runner_queue_s, 4)
                self.assertEqual(report.budget.elapsed_s, 101)

    def test_linux_timing_is_bound_even_when_the_result_finishes_later(self):
        # The off-path step still needs its own attempt's unique artifact, exact identity and in-step marks.
        evidence = f"perf-comparison-1-{SHA}-Linux-full-software-1"
        timing = {"run_id": str(RUN_ID), "run_attempt": "1", "job": LINUX, "shard": "full-software",
                  "marks": {mark: ORIGIN_S + offset for mark, offset in (
                      ("start", 12), ("listed", 20), ("measure_start", 22), ("measure_end", 49), ("report_written", 50))}}
        compare = step("Compare the base and the head", 10, 50, 1)
        rows = [job(LINUX, 0, 5, 55, steps=[compare]), job(RESULT, 0, 35, 60)]
        record = synthetic(rows, 61, [artifact(evidence, 51)], {evidence: timing})
        report = accounting.account(record, record["timing"].get)
        self.assertEqual(report.attempts[0].jobs[LINUX].compare["scenarios"], 27)
        for override in ({"run_attempt": "2"}, {"shard": "full-1"}, {"job": RESULT},
                         {"marks": dict(timing["marks"], start=ORIGIN_S)}):
            with self.subTest(override=override), self.assertRaisesRegex(accounting.AccountingError, "timing.json"):
                accounting.account(record, {evidence: dict(timing, **override)}.get)
        record["artifacts"].append(artifact(evidence, 52))
        with self.assertRaisesRegex(accounting.AccountingError, "2 evidence artifacts"):
            accounting.account(record, no_timing)
        rows[0]["steps"].append(step("Compare the base and the head", 51, 53, 2))
        with self.assertRaisesRegex(accounting.AccountingError, "2 compare steps"):
            accounting.account(record, no_timing)

    def test_linux_only_attempt_with_missing_evidence_keeps_the_compare_time(self):
        # A stopped Linux run cannot be a historical comparison, even without a result row or artifact.
        row = job(LINUX, 0, 2, 30, steps=[step("Compare the base and the head", 5, 25, 1)])
        report = accounting.account(synthetic([row], 31), no_timing)
        part = report.attempts[0].jobs[LINUX]
        self.assertEqual(part.classes["compare"], 20)
        self.assertIn("scenario split unavailable", part.compare_note)

    def test_duplicate_linux_rows_cannot_silently_replace_a_terminal(self):
        # Indexing two jobs under one fixed name would lose one job's times.
        rows = [job(RESULT, 0, 1, 10), job(LINUX, 0, 2, 30), job(LINUX, 0, 3, 20)]
        with self.assertRaisesRegex(accounting.AccountingError, "duplicate.*Linux"):
            accounting.account(synthetic(rows, 31), no_timing)


class CommandLineTests(unittest.TestCase):
    """The command's exit codes, its GitHub reads and its bounded child process."""

    def test_the_recorded_run_is_over_budget(self):
        # Exit 1 when the pull request run took longer than its profile's budget; the report still prints.
        printed = io.StringIO()
        with contextlib.redirect_stdout(printed):
            self.assertEqual(accounting.main(["--fixture", str(FIXTURE), "--profile", "core"]), 1)
        self.assertIn("OVER", printed.getvalue())

    def test_an_unreconciled_run_exits_2(self):
        # An accounting error prints the reason and exits 2, never a partial report.
        record = recorded()
        record["jobs"]["2"][0]["started_at"] = "2026-10-03T10:56:40Z"
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "run.json"
            path.write_text(json.dumps(record), encoding="utf-8")
            with contextlib.redirect_stderr(io.StringIO()), contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(accounting.main(["--fixture", str(path)]), 2)

    def test_fetch_reads_every_attempt_and_page(self):
        # Each attempt's jobs and the artifacts are read page by page until a short page.
        calls = []
        pages = {"jobs": [[{"id": number} for number in range(100)], [{"id": 100}]]}

        def runner(argv):
            calls.append(argv[-1])
            path = argv[-1]
            if path.endswith("runs/5"):
                return json.dumps({"id": 5, "run_attempt": 2}).encode()
            if "/attempts/" in path and "/jobs" not in path:
                return json.dumps({"run_attempt": int(path.rsplit("/", 1)[1])}).encode()
            if "/jobs" in path:
                page = int(path.rsplit("page=", 1)[1])
                return json.dumps({"jobs": pages["jobs"][page - 1]}).encode()
            return json.dumps({"artifacts": []}).encode()
        record = accounting.fetch_record("owner/repo", "5", runner)
        self.assertEqual(sorted(record["attempts"]), ["1", "2"])
        self.assertEqual(len(record["jobs"]["1"]), 101)
        self.assertIn("repos/owner/repo/actions/runs/5/attempts/2/jobs?per_page=100&page=2", calls)

    @unittest.skipIf(os.name == "nt", "checks POSIX process-group reaping")
    def test_a_hung_command_is_killed_with_its_children(self):
        # A `gh` that hangs is stopped at its bound with every process it started, and the error says so.
        with tempfile.TemporaryDirectory() as temp:
            pid_file = Path(temp) / "child.pid"
            script = ("import subprocess, sys, time\n"
                      "child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'])\n"
                      f"open({str(pid_file)!r}, 'w').write(str(child.pid))\n"
                      "time.sleep(60)\n")
            started = time.monotonic()
            with self.assertRaisesRegex(accounting.AccountingError, "timed out"):
                accounting.run_bounded([sys.executable, "-c", script], timeout_s=2)
            self.assertLess(time.monotonic() - started, 20)
            child_pid = int(pid_file.read_text(encoding="utf-8"))
            deadline = time.monotonic() + 5
            while time.monotonic() < deadline:
                try:
                    os.kill(child_pid, 0)
                except ProcessLookupError:
                    break
                # When: the killed child has not been reaped by init yet, it can still be signalled briefly.
                if subprocess.run(["ps", "-o", "stat=", "-p", str(child_pid)], capture_output=True,
                                  text=True, check=False).stdout.strip().startswith("Z"):
                    break
                time.sleep(0.1)
            else:
                self.fail(f"child {child_pid} survived the bound")

    def test_the_macos_timeline_counts_concurrent_jobs(self):
        # Across the perf and CI runs, the timeline shows how many macOS jobs ran at once.
        rows = [job("macOS before/after comparison (S7)", 0, 0, 100), job("macos-core", 0, 50, 150),
                job("Windows before/after comparison (S7)", 0, 0, 200)]
        rows[1]["labels"] = ["macos-15"]
        record = synthetic(rows, 201)
        timeline = accounting.macos_timeline([record])
        self.assertEqual(max(count for _time, count, _event in timeline), 2)
        self.assertEqual(len(timeline), 4)


if __name__ == "__main__":
    unittest.main(verbosity=2)
