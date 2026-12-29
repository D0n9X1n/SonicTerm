"""Perf latency rows tests."""

from __future__ import annotations
import unittest

import perf_comparison_rows
import perf_latency_rows
import perf_metrics
import perf_report
from perf_comparison_tests import row_for, timed_outcome


def latency_side(matched_ms, unmatched_reasons=()):
    """A side with one run of `matched_ms` samples and one sample without a frame per reason."""
    samples = [{"latency_ms": value, "reason": None} for value in matched_ms]
    samples += [{"latency_ms": None, "reason": reason} for reason in unmatched_reasons]
    total = len(samples)
    latency = {"samples": samples, "attributed": len(matched_ms), "total": total, "coverage": len(matched_ms) / total}
    return perf_metrics.SideRuns([timed_outcome([1.0], latency=latency)])


def rows_of(base, head):
    return perf_comparison_rows.comparison_rows("S2/default", base, head)


ONE_TO_HUNDRED_MS = [float(value) for value in range(1, 101)]


class LatencyTailTests(unittest.TestCase):
    def test_a_fully_matched_side_has_one_p99(self):
        # Without unmatched samples both assumptions name the same observed sample.
        self.assertEqual(perf_latency_rows.latency_tail(ONE_TO_HUNDRED_MS, 0), (99.0, 99.0, 100.0))
        self.assertEqual(perf_latency_rows.latency_tail([7.0], 0), (7.0, 7.0, 7.0))

    def test_unmatched_samples_widen_the_p99(self):
        # Of 201 samples the 199th is the p99: the fastest-first order holds one unknown before it.
        matched_ms = [float(value) for value in range(1, 201)]
        self.assertEqual(perf_latency_rows.latency_tail(matched_ms, 1), (198.0, 199.0, 200.0))

    def test_a_p99_among_the_unmatched_has_no_upper_figure(self):
        # Beyond one unmatched sample in a hundred, the slowest matched sample says nothing about the p99.
        self.assertEqual(perf_latency_rows.latency_tail(ONE_TO_HUNDRED_MS, 3), (99.0, None, 100.0))
        # Almost only unmatched samples: the p99 can be one of them in the fastest order as well.
        self.assertEqual(perf_latency_rows.latency_tail([5.0], 300), (0.0, None, 5.0))

    def test_a_side_without_matched_samples_has_no_tail(self):
        self.assertIsNone(perf_latency_rows.latency_tail([], 4))


class LatencyRowsTests(unittest.TestCase):
    def test_rows_show_p99_maximum_and_reasons(self):
        base = latency_side(ONE_TO_HUNDRED_MS)
        head = latency_side([value * 2 for value in ONE_TO_HUNDRED_MS], ["no-candidate", "lock-busy", "no-candidate"])
        rows = rows_of(base, head)
        self.assertEqual(row_for(rows, "keypress-to-present latency p99 (ms)")[2:],
                         ["99.00", "198.00 to over 200.00", "slower"])
        self.assertEqual(row_for(rows, "keypress-to-present latency maximum (ms)")[2:], ["100.00", "200.00", "+100.0%"])
        self.assertEqual(row_for(rows, "key presses without a frame (count by reason)")[2:],
                         ["0", "no-candidate 2, lock-busy 1", ""])

    def test_overlapping_ranges_stay_open(self):
        # The head may be faster or slower, depending on what its unmatched key presses took.
        verdict = row_for(rows_of(latency_side(ONE_TO_HUNDRED_MS), latency_side(ONE_TO_HUNDRED_MS, ["lock-busy"] * 3)),
                          "keypress-to-present latency p99 (ms)")[4]
        self.assertTrue(verdict.startswith("open"), verdict)

    def test_matched_sides_compare_their_p99(self):
        rows = rows_of(latency_side(ONE_TO_HUNDRED_MS), latency_side([value / 2 for value in ONE_TO_HUNDRED_MS]))
        self.assertEqual(row_for(rows, "keypress-to-present latency p99 (ms)")[4], "-50.0%")

    def test_a_faster_head_is_named_when_even_its_slowest_reading_is_faster(self):
        rows = rows_of(latency_side([value * 9 for value in ONE_TO_HUNDRED_MS], ["lock-busy"] * 3),
                       latency_side([float(value) for value in range(1, 201)], ["lock-busy"]))
        self.assertEqual(row_for(rows, "keypress-to-present latency p99 (ms)")[4], "faster")

    def test_numeric_samples_of_an_older_harness_still_count(self):
        # A plain number carries no reason, and every such sample is matched.
        latency = {"samples": [5.0, 6.0], "attributed": 2, "total": 2, "coverage": 1.0}
        side = perf_metrics.SideRuns([timed_outcome([1.0], latency=latency)])
        self.assertEqual(row_for(rows_of(side, side), "keypress-to-present latency p99 (ms)")[2], "6.00")

    def test_a_scenario_without_latency_has_no_tail_rows(self):
        side = perf_metrics.SideRuns([timed_outcome([1.0])])
        self.assertFalse([row for row in rows_of(side, side) if "latency" in row[1] or "key presses" in row[1]])


class OpenChecksTests(unittest.TestCase):
    def test_open_checks_are_listed_apart_and_the_measured_end_is_named(self):
        # A reader must not have to find an undecided check among the passed ones.
        rows = rows_of(latency_side(ONE_TO_HUNDRED_MS), latency_side(ONE_TO_HUNDRED_MS, ["lock-busy"] * 3))
        document = perf_report.comparison_document(rows, [], [], ["host"], ["detail"])
        section = document.split("### Open checks\n", 1)[1].split("###", 1)[0]
        self.assertIn("- S2/default, keypress-to-present latency p99 (ms): depends on", section)
        self.assertNotIn("coverage", section)
        self.assertIn(perf_latency_rows.NOTE, document)

    def test_a_report_without_latency_or_open_checks_has_neither_text(self):
        side = perf_metrics.SideRuns([timed_outcome([1.0])])
        document = perf_report.comparison_document(rows_of(side, side), [], [], ["host"], ["detail"])
        self.assertNotIn("### Open checks", document)
        self.assertNotIn(perf_latency_rows.NOTE, document)


if __name__ == "__main__":
    unittest.main(verbosity=2)
