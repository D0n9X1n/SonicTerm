"""Pins S13's frozen verdict rule: its thresholds, the no-verdict gaps, and the counterexample in which
budget-expired misses alone break `unchanged`."""

from __future__ import annotations

import unittest

import perf_contention_verdict as verdict_rule


def run(samples, collections=1_000, parser=0, images=0, budget=0, flood=(8 << 20, 8 << 20), gap_ms=100,
        grids=((120, 10), (120, 10)), watched=("typing", "tail")):
    """One counters result: `samples` latencies, its typing window's misses, per-phase flood bytes, each
    watched phase's longest unprogressed stretch, and the flooding and typing panes' grids."""
    counts = [0] * 16
    counts[0] = collections
    window = {"contention_parser": parser, "contention_images": images, "contention_budget_expired": budget,
              "parser_lock_wait_us": {"unit": "us", "bounds": [], "counts": counts, "sum_us": 0}}
    phases = [{"name": "typing", "frame_counters": {"window": window, "vt": {"parse_bytes": flood[0]}}},
              {"name": "tail", "frame_counters": {"window": {}, "vt": {"parse_bytes": flood[1]}}}]
    flood_phases = [{"name": name, "duration_ms": 30_000, "looks": 300, "busy": 0, "longest_gap_ms": gap_ms}
                    for name in watched]
    contention = {"role_grids": [list(grid) for grid in grids], "max_flood_gap_ms": 1_000,
                  "flood": {"phases": flood_phases}}
    return {"latency": {"samples": [{"latency_ms": value} for value in samples]}, "phases": phases,
            "contention": contention}


def evidence(*results):
    return verdict_rule.variant_evidence(results)


def typing_window(result):
    return result["phases"][0]["frame_counters"]["window"]


def snapshot(result, collections=1_000, pending=0):
    """A snapshot run still emits the raw guarded histogram, with no window lock attempts."""
    typing_window(result).update(snapshot_collections=collections, snapshot_pending=pending, snapshot_image_misses=0,
                                 parser_lock_wait_us=CounterColumnTests.histogram([0] * 7))
    return result


def invalid_windows(published):
    """One broken typing record per case; all other evidence is valid, including flood progress."""
    def trial():
        result = run([10.0] * 200)
        typing_window(result)["parser_lock_wait_us"] = CounterColumnTests.histogram([1_000] + [0] * 6)
        if published:
            snapshot(result)
        else:
            typing_window(result).update(snapshot_collections=0, snapshot_pending=0, snapshot_image_misses=0)
        return result

    wait = "parser_lock_wait_us"
    pair = ("snapshot_collections", "snapshot_pending", "snapshot_image_misses")
    for field in (*pair, *verdict_rule.FAILURE_FIELDS, wait):
        result = trial()
        del typing_window(result)[field]
        yield f"missing {field}", result
    for field in (*pair, *verdict_rule.FAILURE_FIELDS, "sum_us", "bucket"):
        for value in (None, False, True, -1, 2 ** 64, 0.0, "0"):
            result = trial()
            window = typing_window(result)
            if field == "bucket":
                window[wait]["counts"][-1] = value
            elif field == "sum_us":
                window[wait][field] = value
            else:
                window[field] = value
            yield f"{field}={value!r}", result
    for field in ("counts", "sum_us"):
        result = trial()
        del typing_window(result)[wait][field]
        yield f"missing {field}", result
    for malformed in (None, [], "0"):
        result = trial()
        typing_window(result)[wait] = malformed
        yield f"histogram={malformed!r}", result
    for counts in ([], None, [0, -1, 1, 0, 0, 0, 0]):
        result = trial()
        typing_window(result)[wait]["counts"] = counts
        yield f"counts={counts!r}", result
    result = trial()
    typing_window(result)["snapshot_pending"] = 1_001
    yield "pending exceeds collections", result
    if published:
        for field in verdict_rule.FAILURE_FIELDS:
            result = trial()
            typing_window(result)[field] = 1
            yield f"guarded miss: {field}", result
        result = trial()
        typing_window(result)[wait]["counts"][-1] = 1
        yield "guarded attempt with zero duration", result
        result = trial()
        typing_window(result)[wait]["sum_us"] = 1
        yield "wait time without attempts", result
    else:
        result = trial()
        typing_window(result)["snapshot_collections"] = 1_000
        yield "both methods have attempts", result
        result = trial()
        typing_window(result)[wait]["counts"][0] = 0
        yield "no collections", result
        yield "no legacy collections", run([10.0] * 200, collections=0)


class ContentionVerdictTests(unittest.TestCase):
    def test_the_thresholds_are_frozen(self):
        # Changing any of them changes what an S13 run proves, so they are pinned here.
        self.assertEqual((verdict_rule.MIN_SAMPLES, verdict_rule.P95_TOLERANCE, verdict_rule.FAILURE_LIMIT),
                         (200, 0.10, 0.01))
        self.assertEqual(verdict_rule.FAILURE_FIELDS,
                         ("contention_parser", "contention_images", "contention_budget_expired"))

    def test_a_close_p95_with_few_failures_is_unchanged(self):
        two = evidence(run([10.0] * 300))
        four = evidence(run([10.5] * 300, parser=3, images=2, budget=4))
        self.assertEqual(verdict_rule.verdict(two, four)[0], verdict_rule.UNCHANGED)

    def test_budget_expired_misses_alone_are_not_unchanged(self):
        # The counterexample fixed with the rule: 100 budget-expired failures in 1,000 collections, no parser
        # or image miss and an acceptable p95 must not read as unchanged.
        two = evidence(run([10.0] * 300))
        four = evidence(run([10.0] * 300, collections=1_000, budget=100))
        outcome, why = verdict_rule.verdict(two, four)
        self.assertEqual(outcome, verdict_rule.NOT_UNCHANGED)
        self.assertIn("100 of 1000", why)

    def test_a_p95_beyond_ten_percent_is_not_unchanged(self):
        two = evidence(run([10.0] * 300))
        self.assertEqual(verdict_rule.verdict(two, evidence(run([11.0] * 300)))[0], verdict_rule.UNCHANGED)
        self.assertEqual(verdict_rule.verdict(two, evidence(run([11.2] * 300)))[0], verdict_rule.NOT_UNCHANGED)

    def test_the_failure_fraction_counts_every_kind_against_collections(self):
        two = evidence(run([10.0] * 300))
        # 4 + 3 + 3 = 10 of 1,000 is exactly 1%: not under the limit.
        at_limit = evidence(run([10.0] * 300, parser=4, images=3, budget=3))
        self.assertEqual(verdict_rule.verdict(two, at_limit)[0], verdict_rule.NOT_UNCHANGED)
        below = evidence(run([10.0] * 300, parser=4, images=3, budget=2))
        self.assertEqual(verdict_rule.verdict(two, below)[0], verdict_rule.UNCHANGED)

    def test_samples_pool_across_runs_and_too_few_give_no_verdict(self):
        two = evidence(run([10.0] * 150), run([10.0] * 150))
        self.assertEqual(len(two["samples"]), 300)
        thin = evidence(run([10.0] * 199))
        outcome, why = verdict_rule.verdict(two, thin)
        self.assertEqual(outcome, verdict_rule.NO_VERDICT)
        self.assertIn("199 samples", why)

    def test_missing_attribution_or_a_stopped_flood_gives_no_verdict(self):
        two = evidence(run([10.0] * 300))
        unattributed = run([10.0] * 300)
        del unattributed["phases"][0]["frame_counters"]["window"]["contention_budget_expired"]
        self.assertEqual(verdict_rule.verdict(two, evidence(unattributed))[0], verdict_rule.NO_VERDICT)
        stopped = evidence(run([10.0] * 300, flood=(8 << 20, 1_000)))
        outcome, why = verdict_rule.verdict(two, stopped)
        self.assertEqual(outcome, verdict_rule.NO_VERDICT)
        self.assertIn("flood stopped", why)
        self.assertEqual(verdict_rule.verdict(two, evidence())[0], verdict_rule.NO_VERDICT)

    def test_a_flood_without_progress_for_over_a_second_gives_no_verdict(self):
        # The harness accounts each phase from its start to its end, so a stall, an unobserved prefix
        # or suffix, or busy-only looks all arrive here as one long gap, and none supports a verdict.
        two = evidence(run([10.0] * 300))
        stalled = evidence(run([10.0] * 300, gap_ms=4_000))
        outcome, why = verdict_rule.verdict(two, stalled)
        self.assertEqual(outcome, verdict_rule.NO_VERDICT)
        self.assertIn("no progress for 4000 ms", why)
        unrecorded = run([10.0] * 300)
        del unrecorded["contention"]
        self.assertEqual(verdict_rule.verdict(two, evidence(unrecorded))[0], verdict_rule.NO_VERDICT)

    def test_each_measured_phase_must_be_watched(self):
        # A run whose monitor never covered `tail` cannot show the flood was alive there.
        two = evidence(run([10.0] * 300))
        half = evidence(run([10.0] * 300, watched=("typing",)))
        outcome, why = verdict_rule.verdict(two, half)
        self.assertEqual(outcome, verdict_rule.NO_VERDICT)
        self.assertIn("did not watch the flood through tail", why)

    def test_pane_grids_must_match_up_to_split_rounding(self):
        # Pane count must be the only difference between the variants. One cell is a split's rounding
        # (a macOS runner gave stacked panes 8 and 7 rows in a 17-row window); any more leaves no verdict.
        two = evidence(run([10.0] * 300, grids=((125, 8), (125, 7))))
        rounded = evidence(run([10.0] * 300, grids=((125, 8), (125, 8))))
        self.assertEqual(verdict_rule.verdict(two, rounded)[0], verdict_rule.UNCHANGED)
        two = evidence(run([10.0] * 300, grids=((120, 10), (120, 10))))
        for grids in (((120, 20), (120, 20)), ((110, 10), (110, 10)), ((120, 12), (120, 12))):
            other = evidence(run([10.0] * 300, grids=grids))
            outcome, why = verdict_rule.verdict(two, other)
            self.assertEqual(outcome, verdict_rule.NO_VERDICT, grids)
            self.assertIn("pane grids differ", why)
        self.assertEqual(verdict_rule.verdict(two, evidence(run([10.0] * 300)))[0], verdict_rule.UNCHANGED)

    def test_rows_appear_only_when_s13_ran(self):
        self.assertEqual(verdict_rule.verdict_rows({}), [])
        rows = verdict_rule.verdict_rows({verdict_rule.TWO_PANES: [run([10.0] * 300)],
                                          verdict_rule.FOUR_PANES: [run([10.0] * 300, budget=1)]})
        self.assertEqual([row[0] for row in rows], [verdict_rule.TWO_PANES, verdict_rule.FOUR_PANES, "Verdict"])
        self.assertEqual(rows[1][4], "0/0/1")
        self.assertEqual(rows[2][1], verdict_rule.UNCHANGED)
        self.assertTrue(all(len(row) == len(verdict_rule.COLUMNS) for row in rows))

    def test_zero_snapshot_pair_and_absent_pair_pool_as_guarded_runs(self):
        # Count every wait bucket, not elapsed microseconds, credited samples or the VT histogram.
        legacy = run([10.0] * 120, collections=300, parser=3)
        guarded = run([10.0] * 120, images=2, budget=4)
        typing_window(guarded).update(snapshot_collections=0, snapshot_pending=0, snapshot_image_misses=0,
                                      parser_lock_wait_us=CounterColumnTests.histogram([100, 600, 0, 0, 0, 0, 0]))
        typing_window(guarded)["parser_lock_wait_us"]["sum_us"] = 15_000
        pooled = evidence(legacy, guarded)
        self.assertEqual(pooled["collections"], 1_000)
        self.assertEqual(verdict_rule.verdict(evidence(run([10.0] * 200)), pooled)[0], verdict_rule.UNCHANGED)
        row = verdict_rule._row(verdict_rule.FOUR_PANES, pooled)
        self.assertEqual(row[4:6], ["3/2/4", "0.90%"])
        # The same guarded evidence must still fail at exactly one percent.
        typing_window(guarded)["contention_images"] += 1
        self.assertEqual(verdict_rule.verdict(pooled, evidence(legacy, guarded))[0], verdict_rule.NOT_UNCHANGED)
        # Even a complete two-pane latency trace cannot replace a missing collection denominator.
        empty = evidence(run([10.0] * 200, collections=0))
        self.assertEqual(verdict_rule.verdict(empty, pooled)[0], verdict_rule.NO_VERDICT)

    def test_snapshot_pending_is_a_subset_not_an_extra_attempt_or_guarded_miss(self):
        # Weight unequal runs by whole-window attempts, not an average of their failure rates.
        two = snapshot(run([10.0] * 200), collections=400, pending=20)
        first = snapshot(run([11.0] * 100), collections=100, pending=9)
        second = snapshot(run([11.0] * 100), collections=900)
        for pending, expected in [(0, verdict_rule.UNCHANGED), (1, verdict_rule.NOT_UNCHANGED)]:
            typing_window(second)["snapshot_pending"] = pending
            pooled = evidence(first, second)
            self.assertEqual(pooled["collections"], 1_000)
            self.assertEqual([pooled["failures"][name] for name in verdict_rule.FAILURE_FIELDS], [0, 0, 0])
            self.assertEqual(verdict_rule.verdict(evidence(two), pooled)[0], expected)
        # All attempts can be pending. That is a failing measurement, not missing evidence.
        failed = snapshot(run([10.0] * 200), collections=200, pending=200)
        self.assertEqual(verdict_rule.verdict(evidence(two), evidence(failed))[0], verdict_rule.NOT_UNCHANGED)

    def test_one_percent_cutoff_does_not_round_up_a_valid_u64_count(self):
        # One below the limit and exactly at it have the same floating-point percentage.
        limit = (2 ** 64 - 1) // 100
        two = evidence(snapshot(run([10.0] * 200), collections=2 ** 64 - 1))
        for pending, expected in [(limit - 1, verdict_rule.UNCHANGED), (limit, verdict_rule.NOT_UNCHANGED)]:
            four = evidence(snapshot(run([10.0] * 200), collections=100 * limit, pending=pending))
            self.assertEqual(verdict_rule.verdict(two, four)[0], expected)

    def test_snapshot_report_names_the_denominator_and_attributes_pending_separately(self):
        # VT still takes parser locks. Neither those events nor a tail collection is a typing attempt.
        two = snapshot(run([10.0] * 300))
        four = snapshot(run([10.0] * 300), collections=800, pending=8)
        four["phases"][0]["frame_counters"]["vt"]["parser_lock_wait_us"] = CounterColumnTests.histogram(
            [0, 50, 0, 0, 0, 0, 0])
        four["phases"][1]["frame_counters"]["window"] = typing_window(run([], collections=900))
        rows = verdict_rule.verdict_rows({verdict_rule.TWO_PANES: [two], verdict_rule.FOUR_PANES: [four]})
        self.assertEqual(rows[2][1], verdict_rule.NOT_UNCHANGED)
        self.assertTrue(all(len(row) == len(verdict_rule.COLUMNS) for row in rows))
        self.assertRegex(rows[1][3], r"\b800\b")
        self.assertRegex(rows[1][4], r"\b8\b")
        self.assertNotIn(rows[1][4], ("8/0/0", "0/8/0", "0/0/8"))
        self.assertEqual(rows[1][5], "1.00%")
        self.assertEqual(rows[1][7:], ["≤50 µs", "n/a"])
        explanation = (verdict_rule.NOTE + verdict_rule.HEADER).lower()
        for term in ("snapshot", "pending", "parser", "image", "budget"):
            self.assertIn(term, explanation)
        self.assertIn("snapshot", " ".join(rows[1]).lower())

    def test_snapshot_image_misses_share_the_denominator_but_not_the_pending_count(self):
        # Pending and busy-store failures are disjoint. Nine plus one hits the exact cutoff.
        two = evidence(snapshot(run([10.0] * 200)))
        four = snapshot(run([10.0] * 200), pending=9)
        window = typing_window(four)
        window["snapshot_image_misses"] = 1
        measured = evidence(four)
        self.assertEqual(verdict_rule.verdict(two, measured)[0], verdict_rule.NOT_UNCHANGED)
        self.assertEqual(measured["collections"], 1_000)
        self.assertEqual(measured["failures"]["snapshot_image_misses"], 1)
        self.assertEqual(measured["failures"]["snapshot_pending"], 9)
        self.assertEqual(verdict_rule._row("four", measured)[4:6], ["9 pending / 1 images", "1.00%"])
        window["snapshot_image_misses"] = 992
        self.assertEqual(verdict_rule.verdict(two, evidence(four))[0], verdict_rule.NO_VERDICT)
        del window["snapshot_image_misses"]
        self.assertEqual(verdict_rule.verdict(two, evidence(four))[0], verdict_rule.NO_VERDICT)

    def test_snapshot_denominator_preserves_latency_flood_sample_and_grid_gates(self):
        two = evidence(snapshot(run([10.0] * 200)))
        slower = evidence(snapshot(run([11.1] * 200)))
        self.assertEqual(verdict_rule.verdict(two, slower)[0], verdict_rule.NOT_UNCHANGED)
        for invalid in (run([10.0] * 199), run([10.0] * 200, gap_ms=1_001),
                        run([10.0] * 200, watched=("typing",)), run([10.0] * 200, flood=(1, 8 << 20)),
                        run([10.0] * 200, grids=((120, 10), (120, 12)))):
            self.assertEqual(verdict_rule.verdict(two, evidence(snapshot(invalid)))[0], verdict_rule.NO_VERDICT)

    def test_methods_cannot_mix_between_trials_or_between_compared_variants(self):
        guarded = run([10.0] * 200)
        published = snapshot(run([10.0] * 200))
        for first, second in ((guarded, published), (published, guarded)):
            mixed = evidence(first, second)
            self.assertTrue(mixed["problems"], "a pooled run must have one collection method")
            self.assertEqual(verdict_rule.verdict(evidence(first), mixed)[0], verdict_rule.NO_VERDICT)
            self.assertEqual(verdict_rule.verdict(evidence(first), evidence(second))[0], verdict_rule.NO_VERDICT)

    def test_every_run_requires_a_complete_consistent_window_record(self):
        # A second, sound trial must not supply a missing denominator or hide a malformed trial.
        # Exercise both sides: the two-pane denominator is required even though only four is gated.
        for published in (False, True):
            good = snapshot(run([10.0] * 200)) if published else run([10.0] * 200)
            reference = evidence(good)
            for label, broken in invalid_windows(published):
                with self.subTest(snapshot=published, defect=label):
                    pooled = evidence(good, broken)
                    self.assertEqual(verdict_rule.verdict(reference, pooled)[0], verdict_rule.NO_VERDICT)
                    self.assertEqual(verdict_rule.verdict(pooled, reference)[0], verdict_rule.NO_VERDICT)
                    self.assertTrue(pooled["problems"])


class CounterColumnTests(unittest.TestCase):
    """The reported VT lock wait and parse columns, which never enter the verdict."""

    @staticmethod
    def histogram(counts):
        return {"unit": "us", "bounds": list(verdict_rule.US_BOUNDS), "counts": counts, "sum_us": 0}

    def test_the_columns_read_the_typing_phase(self):
        result = run([10.0] * 300)
        vt = result["phases"][0]["frame_counters"]["vt"]
        # 100 events: 90 within 10 µs, 10 within 500 µs, so the 95th falls in the 500 µs bucket.
        vt["parser_lock_wait_us"] = self.histogram([90, 0, 0, 10, 0, 0, 0])
        vt["parse_us"] = self.histogram([0, 100, 0, 0, 0, 0, 0])
        row = verdict_rule._row(verdict_rule.TWO_PANES, evidence(result))
        self.assertEqual(row[7:], ["≤500 µs", "≤50 µs"])

    def test_an_old_base_without_the_fields_reads_n_a(self):
        # A base older than these fields records none of them: each column is `n/a`, never an error.
        row = verdict_rule._row(verdict_rule.TWO_PANES, evidence(run([10.0] * 300)))
        self.assertEqual(row[7:], ["n/a", "n/a"])

    def test_the_bounds_match_the_schema(self):
        import perf_result_schema
        self.assertEqual(verdict_rule.US_BOUNDS, tuple(perf_result_schema.HISTOGRAM_BOUNDS["us"]))


class WideScalingTests(unittest.TestCase):
    """The release-only scaling rule over S13's wide layouts."""

    def wide(self, p95s=(10.0, 10.5, 11.0), failed=(0, 0, 0), grid=(30, 5), collections=(1_000,) * 3):
        return {label: [run([value] * 300, parser=miss, grids=(grid,) * panes, collections=count)]
                for label, value, miss, panes, count
                in zip(verdict_rule.WIDE, p95s, failed, verdict_rule.WIDE_PANES, collections)}

    def snapshot_layouts(self, **options):
        heads = self.wide(**options)
        for results in heads.values():
            snapshot(results[0])
        return heads

    def test_snapshot_scaling_counts_pending_once_at_each_doubling(self):
        for label, limit in zip(verdict_rule.WIDE, (10, 20, (2 ** 64 - 1) // 100)):
            with self.subTest(layout=label):
                heads = self.snapshot_layouts(p95s=(10.0, 11.0, 12.1))
                window = typing_window(heads[label][0])
                window.update(snapshot_collections=limit * 100, snapshot_pending=limit - 1)
                self.assertEqual(self.scaling(heads)[1], verdict_rule.SCALES)
                window["snapshot_pending"] = limit
                rows = verdict_rule.verdict_rows(heads)
                self.assertEqual(rows[-1][1], verdict_rule.DOES_NOT_SCALE)
                self.assertIn(label, rows[-1][2])
                row = next(row for row in rows if row[0] == label)
                self.assertEqual(row[5], "1.00%")
                self.assertIn("snapshot", " ".join(row).lower())

    def test_snapshot_scaling_preserves_progress_latency_workload_and_role_gates(self):
        self.assertEqual(self.scaling(self.snapshot_layouts(p95s=(10.0, 10.5, 11.6)))[1],
                         verdict_rule.DOES_NOT_SCALE)
        for options in ({"gap_ms": 1_001}, {"flood": (8 << 20, 1)}, {"watched": ("tail",)},
                        {"grids": ((30, 5),) * 15}, {"grids": ((30, 5),) * 15 + ((30, 7),)}):
            with self.subTest(options=options):
                heads = self.snapshot_layouts()
                options.setdefault("grids", ((30, 5),) * 16)
                heads["S13/wide-16"] = [snapshot(run([10.0] * 300, **options))]
                self.assertEqual(self.scaling(heads)[1], verdict_rule.NO_VERDICT)

    def test_scaling_rejects_mixed_methods_even_when_every_layout_has_collections(self):
        for label in verdict_rule.WIDE:
            guarded, published = self.wide(), self.snapshot_layouts()
            for heads, other in ((guarded, published), (published, guarded)):
                for trials in (other[label], heads[label] + other[label]):
                    with self.subTest(layout=label, trials=len(trials), guarded=heads is guarded):
                        self.assertEqual(self.scaling({**heads, label: trials})[1], verdict_rule.NO_VERDICT)

    def test_scaling_rejects_a_bad_trial_even_beside_a_complete_layout(self):
        # Match all 16 roles so the role and workload checks cannot mask invalid counters.
        for published in (False, True):
            heads = self.snapshot_layouts() if published else self.wide()
            label = "S13/wide-16"
            for defect, broken in invalid_windows(published):
                with self.subTest(snapshot=published, defect=defect):
                    broken["contention"]["role_grids"] = [[30, 5] for _ in range(16)]
                    row = self.scaling({**heads, label: heads[label] + [broken]})
                    self.assertEqual(row[1], verdict_rule.NO_VERDICT)
                    self.assertIn(label, row[2])

    def test_a_layout_without_collections_gives_no_verdict(self):
        # Equal grids and enough samples, but one layout recorded no collection: no verdict, named,
        # for whichever layout it is, rather than a division by zero.
        for empty, label in enumerate(verdict_rule.WIDE):
            counts = tuple(0 if index == empty else 1_000 for index in range(3))
            row = self.scaling(self.wide(collections=counts))
            self.assertEqual(row[1], verdict_rule.NO_VERDICT, label)
            self.assertIn(f"{label}: no collection was recorded", row[2])

    def scaling(self, heads):
        rows = verdict_rule.verdict_rows(heads)
        return next(row for row in rows if row[0] == "Scaling")

    def test_steady_layouts_scale(self):
        # Within 10% per doubling and under 1% failed collections: the rule says it scales.
        self.assertEqual(self.scaling(self.wide())[1], verdict_rule.SCALES)

    def test_a_p95_jump_or_failed_collections_do_not_scale(self):
        # A 20% jump from 16 to 32 panes, or 1% failed collections in one layout, breaks the rule.
        self.assertEqual(self.scaling(self.wide(p95s=(10.0, 10.5, 12.6)))[1], verdict_rule.DOES_NOT_SCALE)
        self.assertEqual(self.scaling(self.wide(failed=(0, 10, 0)))[1], verdict_rule.DOES_NOT_SCALE)

    def test_unequal_workloads_or_a_missing_layout_give_no_verdict(self):
        # A host's own equal size for every layout (31x3 on one macOS host) is fine.
        self.assertEqual(self.scaling(self.wide(grid=(31, 3)))[1], verdict_rule.SCALES)
        # Shrinking panes as the count doubles is a different workload per pane, not scaling.
        heads = self.wide()
        heads["S13/wide-8"] = [run([10.0] * 300, grids=((120, 20),) * 8)]
        heads["S13/wide-16"] = [run([10.0] * 300, grids=((60, 10),) * 16)]
        self.assertEqual(self.scaling(heads)[1], verdict_rule.NO_VERDICT)
        # A layout that recorded fewer roles than its plan is not that layout.
        heads = self.wide()
        heads["S13/wide-32"] = [run([10.0] * 300, grids=((30, 5),) * 2)]
        self.assertEqual(self.scaling(heads)[1], verdict_rule.NO_VERDICT)
        # Panes unequal within a layout, or a missing layout, prove nothing.
        heads = self.wide()
        heads["S13/wide-16"] = [run([10.0] * 300, grids=((30, 5),) * 15 + ((15, 5),))]
        self.assertEqual(self.scaling(heads)[1], verdict_rule.NO_VERDICT)
        heads = self.wide()
        del heads["S13/wide-32"]
        self.assertEqual(self.scaling(heads)[1], verdict_rule.NO_VERDICT)

    def test_a_pr_run_without_wide_layouts_adds_no_scaling_rows(self):
        # The PR pipeline never runs them, so its S13 section is unchanged.
        heads = {verdict_rule.TWO_PANES: [run([10.0] * 300)], verdict_rule.FOUR_PANES: [run([10.0] * 300)]}
        self.assertFalse(any(row[0] == "Scaling" for row in verdict_rule.verdict_rows(heads)))

if __name__ == "__main__":
    unittest.main(verbosity=2)
