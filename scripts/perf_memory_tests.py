"""Perf memory tests."""

from __future__ import annotations
from copy import deepcopy
from pathlib import Path
import tempfile
import unittest

import perf_font_diagnostics
import perf_memory
import perf_processes_tests


def memory_line(stamp=perf_processes_tests.STAMP, resident="123", renderer="456", session="789", prefix="memory: ",
                grid=""):
    """One `memory snapshot` line as the file layer writes it; `grid` adds the grid fields."""
    return (f"{stamp}  INFO {prefix}memory snapshot process_private_committed_bytes=unsupported "
            f"process_resident_bytes={resident} process_virtual_bytes=unsupported "
            f"session_total_bytes={session} {grid}renderer_total_bytes={renderer} renderers=[main warm] "
            f"allocator_state=unsupported")


GRID_FIELDS = ("grid_visible_bytes=3000000 grid_history_bytes=6000000 grid_alternate_bytes=0 "
               "panes_total=3 panes_sampled=3 panes_contended=0 ")


FOOTPRINT = "physical_footprint_bytes"
TARGET = dict(expected_pid=4321, expected_start="1700000000.000042", workload_start_ms=130_000, workload_end_ms=160_000)
PRE = [101, 98, 99, 103, 100, 102, 100]
POST = [126, 122, 124, 125, 128, 123, 127]


def footprint_trace():
    """One decoded Darwin target trace. Only an independent caller can attest the run and quiet periods."""
    # At ten seconds per tick: pre 6..12, load 13..15, post 22..28. Larger neighbors expose window drift.
    values = [900] * 6 + PRE + [180, 200, 190] + [800] * 6 + POST + [700]
    samples = [dict(tick=tick, elapsed_ms=tick * 10_000 + 37, pid=4321, start="1700000000.000042",
                    physical_footprint_bytes=value, rss_bytes=9000, thread_count=4, private_bytes=None,
                    handle_or_fd_count=None, gpu_estimate_bytes=None, process_count=None, ledger_value=None)
               for tick, value in enumerate(values)]
    return dict(schema_version="soak-harness/3", status="ok", error=None, stop_reason=None, data_source="target",
                scenario="control", environment=dict(platform="darwin"), sample_count=len(samples), samples=samples,
                params=dict(target_pid=4321, target_start="1700000000.000042", cadence=10_000, duration=len(samples), warmup=0),
                capabilities=dict(physical_footprint_bytes=True, rss_bytes=True, thread_count=True))


def footprint_pair():
    """Two external launches. Caller metadata attests provenance, quiet periods and fixed layout per run."""
    smaller = dict(TARGET, pane_count=2, revision="a" * 40, runner="mac-host", workload="typing",
                   config="fixed-grid", window_count=1, trial=1, attested=True)
    larger = dict(smaller, expected_pid=5432, expected_start="1700000500.000043", pane_count=4)
    other = footprint_trace()
    other["params"].update(target_pid=5432, target_start="1700000500.000043")
    for sample in other["samples"]:
        sample.update(pid=5432, start="1700000500.000043")
    return footprint_trace(), other, smaller, larger


class MemoryLineTests(unittest.TestCase):
    def test_snapshot_line_parses_byte_counts_and_unsupported_values(self):
        # Process fields may read `unsupported`; extra fields are tolerated.
        sample = perf_memory.parse_memory_line(memory_line(resident="unsupported"))
        self.assertIsNone(sample.process_resident_bytes)
        self.assertEqual((sample.renderer_total_bytes, sample.session_total_bytes), (456, 789))
        self.assertAlmostEqual(sample.unix_s, perf_processes_tests.STAMP_UNIX_S, places=5)
        self.assertEqual(perf_memory.parse_memory_line(memory_line()).process_resident_bytes, 123)

    def test_a_span_may_precede_the_target(self):
        # The line is found by its message, wherever a span puts the target.
        line = memory_line(prefix="run{scenario=S1}: memory: ")
        self.assertEqual(perf_memory.parse_memory_line(line).renderer_total_bytes, 456)

    def test_other_memory_events_and_malformed_lines_are_ignored(self):
        # Other events share the `memory` target; required totals must be integers.
        for line in (f"{perf_processes_tests.STAMP}  INFO memory: reclaimed renderer_total_bytes=5 session_total_bytes=1",
                     f"{perf_processes_tests.STAMP} DEBUG memory: pane snapshot renderer_total_bytes=5",
                     memory_line(renderer="unsupported"), memory_line(session=""),
                     memory_line(stamp="yesterday"), ""):
            with self.subTest(line=line):
                self.assertIsNone(perf_memory.parse_memory_line(line))

    def test_grid_fields_parse_and_give_bytes_per_pane(self):
        # Visible + history + alternate over the panes sampled is the per-pane grid figure.
        sample = perf_memory.parse_memory_line(memory_line(grid=GRID_FIELDS))
        self.assertEqual((sample.grid_visible_bytes, sample.grid_history_bytes,
                          sample.grid_alternate_bytes, sample.panes_sampled), (3000000, 6000000, 0, 3))
        self.assertEqual(sample.grid_bytes_per_pane(), 3000000)

    def test_missing_grid_fields_or_no_sampled_pane_give_no_per_pane_figure(self):
        # An older line without the fields, a malformed field, or zero sampled panes reads unavailable.
        for grid in ("", GRID_FIELDS.replace("grid_history_bytes=6000000", "grid_history_bytes=x"),
                     GRID_FIELDS.replace("panes_sampled=3", "panes_sampled=0")):
            with self.subTest(grid=grid):
                sample = perf_memory.parse_memory_line(memory_line(grid=grid))
                self.assertIsNotNone(sample, "the required totals still parse")
                self.assertIsNone(sample.grid_bytes_per_pane())

    def test_each_renderers_glyph_atlas_facts_parse_in_order_with_every_fit_label(self):
        # The renderer breakdown carries six glyph atlas facts per renderer under its identity; every fit
        # label parses, an older line without them gives no facts, and an unknown fit label is not a fact.
        def facts(dim, fit):
            return (f"glyph_atlas_dim={dim} glyph_atlas_packed_pixels=4000 glyph_atlas_growths=1 "
                    f"glyph_atlas_evictions=0 glyph_atlas_fit={fit} glyph_atlas_max_tile=25x16")
        for fit in ("256", "512", "1024", "2048", "no_headroom", "does_not_fit", "evicted"):
            with self.subTest(fit=fit):
                line = memory_line().replace(
                    "renderers=[main warm]",
                    f'renderers="main[1] total=9/1 {facts(512, fit)}; warm[0] total=1/1 {facts(256, "256")}"')
                atlases = perf_memory.parse_memory_line(line).glyph_atlases
                # Each renderer's facts carry its `role[label]` identity from the breakdown.
                self.assertEqual(atlases, (perf_memory.GlyphAtlasFacts("main[1]", 512, 4000, 1, 0, fit, (25, 16)),
                                           perf_memory.GlyphAtlasFacts("warm[0]", 256, 4000, 1, 0, "256", (25, 16))))
        self.assertEqual(perf_memory.parse_memory_line(memory_line()).glyph_atlases, ())
        unknown = memory_line().replace("renderers=[main warm]", f"renderers={facts(512, 'tiny')}")
        self.assertEqual(perf_memory.parse_memory_line(unknown).glyph_atlases, ())

    def test_log_directory_reads_every_rolled_file_but_not_breadcrumbs(self):
        # Rolled daily files are all read; subdirectories such as breadcrumbs are not.
        with tempfile.TemporaryDirectory() as temporary:
            logs = Path(temporary)
            (logs / "sonicterm.log.2026-10-03").write_text(
                memory_line(stamp="2026-10-03T00:00:01Z", renderer="2") + "\n", encoding="utf-8")
            (logs / "sonicterm.log.2026-10-02").write_text(memory_line() + "\nnoise\n", encoding="utf-8")
            (logs / "breadcrumbs").mkdir()
            (logs / "breadcrumbs" / "breadcrumbs-1-2-3.log").write_text(memory_line(renderer="9"), encoding="utf-8")
            samples = perf_memory.read_memory_samples(logs)
        self.assertEqual([sample.renderer_total_bytes for sample in samples], [456, 2])
        self.assertEqual(perf_memory.read_memory_samples(Path(temporary) / "missing"), [])

    def assert_no_recovery(self, trace, status, **overrides):
        # A rejected reading keeps a reason and the source evidence, not an inferred recovery time.
        original = deepcopy(trace)
        report = perf_memory.footprint_recovery(trace, **dict(TARGET, **overrides))
        self.assertEqual(trace, original)
        self.assertEqual(report["status"], status)
        self.assertIsInstance(report["reason"], str)
        self.assertTrue(report["reason"].strip())
        for field in ("residual_bytes", "recovered_fraction", "stable_from_ms", "confirmed_ms"):
            self.assertIsNone(report.get(field), field)
        return report

    def test_footprint_recovery_uses_fixed_windows_and_observed_workload_peak(self):
        # The last pre reading can finish just before start, never at start. The post window
        # starts at end + 60 s; its seventh observation confirms stability, not its first.
        trace = footprint_trace()
        trace["samples"][12]["elapsed_ms"] = 129_999
        trace["samples"][22]["elapsed_ms"] = 220_000
        trace["samples"][28]["elapsed_ms"] = 289_999
        original = deepcopy(trace)
        report = perf_memory.footprint_recovery(trace, **TARGET)
        self.assertEqual(trace, original)
        self.assertEqual(report["status"], "ok")
        for name, values, median, spread in (("pre", PRE, 100, 5), ("post", POST, 125, 6)):
            self.assertEqual(report[name]["values_bytes"], values)
            self.assertEqual(report[name]["median_bytes"], median)
            self.assertEqual(report[name]["spread_bytes"], spread)
        self.assertEqual(report["peak_bytes"], 200)
        self.assertEqual(report["residual_bytes"], 25)
        self.assertEqual(report["recovered_fraction"], 0.75)
        self.assertEqual((report["stable_from_ms"], report["confirmed_ms"]), (220_000, 289_999))
        self.assertNotIn("bytes_per_pane", report)

    def test_footprint_recovery_uses_supplied_bounds_and_does_not_clip_signed_results(self):
        # Moving both boundaries changes the window indices. A one-tick workload includes
        # the start but not the end. The process can settle below pre or above the observed peak.
        for peak, post, fraction in ((200, 75, 1.25), (200, 225, -0.25), (100, 75, None), (90, 75, None)):
            with self.subTest(peak=peak, post=post):
                trace = footprint_trace()
                samples = trace["samples"]
                for sample in samples[7:14]:
                    sample[FOOTPRINT] = 100
                samples[14].update(physical_footprint_bytes=peak, elapsed_ms=140_000)
                samples[15].update(physical_footprint_bytes=999, elapsed_ms=150_000)
                for sample in samples[21:28]:
                    sample[FOOTPRINT] = post
                bounds = dict(TARGET, workload_start_ms=140_000, workload_end_ms=150_000)
                report = perf_memory.footprint_recovery(trace, **bounds)
                self.assertEqual(report["status"], "ok")
                self.assertEqual(report["peak_bytes"], peak)
                self.assertEqual(report["residual_bytes"], post - 100)
                self.assertEqual(report["recovered_fraction"], fraction)
                self.assertEqual((report["stable_from_ms"], report["confirmed_ms"]), (210_037, 270_037))

    def test_footprint_stability_uses_exact_unsigned_spread_in_both_windows(self):
        # The inclusive five-percent boundary and one byte above it round to the same float.
        median = 17_000_000_000_000_000_000
        limit = median // 20
        for name, first in (("pre", 6), ("post", 22)):
            with self.subTest(window=name):
                trace = footprint_trace()
                samples = trace["samples"]
                for sample in samples[first:first + 7]:
                    sample[FOOTPRINT] = median
                samples[first][FOOTPRINT] += limit
                report = perf_memory.footprint_recovery(trace, **TARGET)
                self.assertEqual(report["status"], "ok")
                self.assertEqual(report[name]["spread_bytes"], limit)
                samples[first][FOOTPRINT] += 1
                report = self.assert_no_recovery(trace, "unstable")
                self.assertEqual(report[name]["median_bytes"], median)
                self.assertEqual(report[name]["spread_bytes"], limit + 1)
                self.assertEqual(report["peak_bytes"], 200)
                for window, offset in (("pre", 6), ("post", 22)):
                    self.assertEqual(report[window]["values_bytes"],
                                     [sample[FOOTPRINT] for sample in samples[offset:offset + 7]])

    def test_footprint_recovery_requires_one_external_darwin_identity(self):
        # A target label alone cannot bind the trace. Check even the ticks outside the selected windows.
        for field, value in (("schema_version", "soak-harness/1"), ("schema_version", "soak-harness/2"),
                             ("schema_version", "soak-harness/4"), ("data_source", "synthetic"),
                             ("data_source", "live"), ("environment", dict(platform="linux"))):
            with self.subTest(field=field, value=value):
                self.assert_no_recovery(dict(footprint_trace(), **{field: value}), "invalid")
        for field, value in (("pid", 4322), ("start", "1700000000.000043")):
            with self.subTest(expected=field):
                self.assert_no_recovery(footprint_trace(), "invalid", **{"expected_" + field: value})
            trace = footprint_trace()
            trace["params"]["target_" + field] = value
            with self.subTest(params=field):
                self.assert_no_recovery(trace, "invalid")
            for tick in (0, 6, 14, 21, 28, 29):
                with self.subTest(field=field, tick=tick):
                    trace = footprint_trace()
                    trace["samples"][tick][field] = value
                    self.assert_no_recovery(trace, "invalid")
        # Internally consistent but impossible Darwin identities are not independent evidence.
        for field, value in (("pid", True), ("pid", 1), ("pid", 2**31), ("start", "1700000000"), ("start", "")):
            with self.subTest(field=field, value=value):
                trace = footprint_trace()
                trace["params"]["target_" + field] = value
                for sample in trace["samples"]:
                    sample[field] = value
                self.assert_no_recovery(trace, "invalid", **{"expected_" + field: value})

    def test_footprint_recovery_rejects_invalid_bounds_and_samples_outside_their_tick(self):
        # No rounding or sliding: the first pre tick must follow at least 60 s of prior quiet.
        for start, end in ((120_000, 160_000), (130_001, 160_000), (130_000, 159_999), (130_000, 130_000),
                           (140_000, 130_000), (True, 160_000), (130_000, 160_000.0), (130_000, 2**64)):
            with self.subTest(start=start, end=end):
                self.assert_no_recovery(footprint_trace(), "invalid", workload_start_ms=start, workload_end_ms=end)
        for tick, elapsed in ((0, False), (6, 59_999), (12, 130_000), (14, 150_000), (22, 219_999),
                              (28, 290_000), (29, 290_001.0)):
            with self.subTest(tick=tick, elapsed=elapsed):
                trace = footprint_trace()
                trace["samples"][tick]["elapsed_ms"] = elapsed
                self.assert_no_recovery(trace, "invalid")
        for field, value in (("cadence", 9999), ("cadence", 10_000.0), ("duration", True)):
            with self.subTest(field=field, value=value):
                trace = footprint_trace()
                trace["params"][field] = value
                self.assert_no_recovery(trace, "invalid")
        for tick, value in ((0, False), (1, True), (6, 6.0)):
            with self.subTest(tick=tick, value=value):
                trace = footprint_trace()
                trace["samples"][tick]["tick"] = value
                self.assert_no_recovery(trace, "invalid")

    def test_footprint_recovery_never_repairs_partial_or_out_of_order_traces(self):
        # Neither another tick nor a complete-looking prefix may replace a missing observation.
        for tick in (6, 14, 22):
            with self.subTest(tick=tick):
                trace = footprint_trace()
                samples = trace["samples"]
                samples[tick], samples[tick + 1] = samples[tick + 1], samples[tick]
                self.assert_no_recovery(trace, "invalid")
                samples[tick] = samples[tick + 1].copy()
                self.assert_no_recovery(trace, "invalid")
                trace = footprint_trace()
                del trace["samples"][tick]
                trace["sample_count"] -= 1
                self.assert_no_recovery(trace, "incomplete")
                # Matching lengths still cannot legitimize a hole in the middle of the schedule.
                trace["params"]["duration"] -= 1
                self.assert_no_recovery(trace, "invalid")
        for status in (dict(status="hard_stop", stop_reason="max_samples"), dict(status="error", error="lost target")):
            with self.subTest(status=status):
                self.assert_no_recovery(dict(footprint_trace(), **status), "incomplete")
        trace = footprint_trace()
        trace["sample_count"] -= 1
        self.assert_no_recovery(trace, "incomplete")
        # A successful shorter collection still lacks the seventh post sample.
        trace["samples"] = trace["samples"][:28]
        trace["params"]["duration"] = trace["sample_count"] = 28
        self.assert_no_recovery(trace, "incomplete")

    def test_footprint_recovery_never_substitutes_rss_or_peak_for_missing_measurements(self):
        # A valid target may lack footprint support. A changing capability or invalid number is corrupt.
        trace = footprint_trace()
        trace["capabilities"][FOOTPRINT] = False
        for sample in trace["samples"]:
            sample.update(physical_footprint_bytes=None, peak_rss_bytes=99_999)
        self.assert_no_recovery(trace, "unavailable")
        trace = footprint_trace()
        trace["capabilities"][FOOTPRINT] = False
        self.assert_no_recovery(trace, "invalid")
        for field in (FOOTPRINT, "rss_bytes", "thread_count"):
            for value in (None, True, 0, -1, 1.5, 2**64):
                with self.subTest(field=field, value=value):
                    trace = footprint_trace()
                    trace["samples"][14][field] = value
                    self.assert_no_recovery(trace, "invalid")
        trace = footprint_trace()
        del trace["samples"][22][FOOTPRINT]
        self.assert_no_recovery(trace, "invalid")

    def assert_no_marginal(self, first, second, smaller, larger):
        # An invalid comparison is not a zero-byte result, even with two readable traces.
        report = perf_memory.marginal_footprint(first, second, smaller=smaller, larger=larger)
        self.assertEqual(report["status"], "invalid")
        self.assertIsInstance(report["reason"], str)
        self.assertTrue(report["reason"].strip())
        self.assertIsNone(report.get("pre_mib_per_pane"))
        self.assertIsNone(report.get("post_mib_per_pane"))
        return report

    def test_marginal_footprint_uses_signed_median_deltas_per_added_pane(self):
        # All supported doublings use the difference in pane counts. Large odd deltas lose
        # bytes if either median is scaled first. RSS and the workload peak move independently.
        first, second, smaller, larger = footprint_pair()
        baseline = 2**60
        for trace, before, after, peak in ((first, baseline, baseline, 2**61),
                                           (second, baseline + 3 * 2**20 + 1, baseline - 7, 2**62)):
            for sample in trace["samples"]:
                tick = sample["tick"]
                if 6 <= tick <= 12:
                    sample[FOOTPRINT] = before + PRE[tick - 6] - 100
                elif 22 <= tick <= 28:
                    sample[FOOTPRINT] = after + POST[tick - 22] - 125
                elif tick == 14:
                    sample[FOOTPRINT] = peak
                sample["rss_bytes"] = peak // 2
        # Move the larger trace's extremes without moving either median.
        second["samples"][6][FOOTPRINT] += 500
        second["samples"][28][FOOTPRINT] += 900
        for panes in (1, 2, 4, 8, 16):
            with self.subTest(panes=panes):
                smaller["pane_count"], larger["pane_count"] = panes, 2 * panes
                report = perf_memory.marginal_footprint(first, second, smaller=smaller, larger=larger)
                self.assertEqual(report["status"], "ok")
                self.assertEqual(report["pre_mib_per_pane"], (3 * 2**20 + 1) / (panes * 2**20))
                self.assertEqual(report["post_mib_per_pane"], -7 / (panes * 2**20))
                for side, trace, metadata in (("smaller", first, smaller), ("larger", second, larger)):
                    expected = perf_memory.footprint_recovery(trace, **{key: metadata[key] for key in TARGET})
                    self.assertEqual(report[side], expected)

    def test_marginal_footprint_distinguishes_reused_pid_from_reused_launch(self):
        # The same PID can name a later launch. Equal footprints then give two measured zeros.
        first, second, smaller, larger = footprint_pair()
        larger["expected_pid"] = second["params"]["target_pid"] = smaller["expected_pid"]
        for sample in second["samples"]:
            sample["pid"] = smaller["expected_pid"]
        report = perf_memory.marginal_footprint(first, second, smaller=smaller, larger=larger)
        self.assertEqual(report["status"], "ok")
        self.assertEqual((report["pre_mib_per_pane"], report["post_mib_per_pane"]), (0, 0))
        self.assert_no_marginal(first, first, smaller, larger)
        # A copied trace with a changed measurement is still the same process identity.
        larger["expected_start"] = smaller["expected_start"]
        copied = deepcopy(first)
        copied["samples"][14][FOOTPRINT] += 1
        self.assert_no_marginal(first, copied, smaller, larger)

    def test_marginal_footprint_requires_increasing_adjacent_integer_pane_counts(self):
        # Doubling alone admits unsupported layouts; numeric equality admits booleans and floats.
        first, second, smaller, larger = footprint_pair()
        for low, high in ((1, 1), (4, 2), (1, 4), (2, 8), (3, 6), (32, 64), (0, 1), (True, 2),
                          (1, True), (False, 1), (1.0, 2), (2, 4.0), ("2", 4), (2, [4])):
            with self.subTest(low=low, high=high):
                self.assert_no_marginal(first, second, dict(smaller, pane_count=low), dict(larger, pane_count=high))

    def test_marginal_footprint_requires_independently_attested_matching_context(self):
        # Neither a trace's annotations nor agreement between malformed declarations is provenance.
        first, second, smaller, larger = footprint_pair()
        for side in ("smaller", "larger"):
            for key in smaller:
                with self.subTest(side=side, missing=key):
                    metadata = dict(smaller=smaller.copy(), larger=larger.copy())
                    del metadata[side][key]
                    self.assert_no_marginal(first, second, **metadata)
            for value in (None, [], ""):
                with self.subTest(side=side, metadata=value):
                    metadata = dict(smaller=smaller, larger=larger)
                    metadata[side] = value
                    self.assert_no_marginal(first, second, **metadata)
        for key, value in (("revision", "b" * 40), ("runner", "other-host"), ("workload", "flood"),
                           ("config", "other-grid"), ("window_count", 2), ("trial", 2), ("attested", False),
                           ("expected_pid", 4321), ("expected_start", smaller["expected_start"])):
            with self.subTest(mismatch=key):
                self.assert_no_marginal(first, second, smaller, dict(larger, **{key: value}))
        for key, value in (("revision", "bad"), ("revision", "g" * 40), ("runner", " "), ("workload", ""),
                           ("config", []), ("window_count", 0), ("trial", -1), ("attested", 1), ("attested", False)):
            with self.subTest(malformed=key, value=value):
                self.assert_no_marginal(first, second, dict(smaller, **{key: value}), dict(larger, **{key: value}))
        for side in ("smaller", "larger"):
            for key in ("window_count", "trial", "expected_pid", "workload_start_ms", "workload_end_ms"):
                metadata = dict(smaller=smaller.copy(), larger=larger.copy())
                for value in (True, float(metadata[side][key])):
                    with self.subTest(side=side, key=key, value=value):
                        metadata[side][key] = value
                        self.assert_no_marginal(first, second, **metadata)

    def test_marginal_footprint_requires_same_schedule_even_when_each_reading_is_valid(self):
        # Flat values make either window choice stable. Different bounds cannot be rejected
        # just because a shifted window happened to include a workload outlier.
        for key, value in (("workload_start_ms", 140_000), ("workload_end_ms", 170_000), ("warmup", 1), ("duration", 29)):
            with self.subTest(key=key):
                first, second, smaller, larger = footprint_pair()
                for sample in second["samples"]:
                    sample[FOOTPRINT] = 100
                if key in TARGET:
                    larger[key] = value
                else:
                    second["params"][key] = value
                    if key == "duration":
                        second["samples"].pop()
                        second["sample_count"] = value
                reading = perf_memory.footprint_recovery(second, **{name: larger[name] for name in TARGET})
                self.assertEqual(reading["status"], "ok")
                self.assert_no_marginal(first, second, smaller, larger)

    def test_marginal_footprint_keeps_each_reading_and_never_salvages_one_bad_side(self):
        # Preserve both recovery results, including an unstable window's seven values. A valid
        # RSS, a complete partner or a different PID outside the windows cannot repair evidence.
        for side in ("smaller", "larger"):
            for problem in ("unstable", "unavailable", "incomplete", "identity", "schema", "cadence", "source", "params"):
                with self.subTest(side=side, problem=problem):
                    first, second, smaller, larger = footprint_pair()
                    trace = first if side == "smaller" else second
                    if problem == "unstable":
                        trace["samples"][28][FOOTPRINT] = 200
                    elif problem == "unavailable":
                        trace["capabilities"][FOOTPRINT] = False
                        for sample in trace["samples"]:
                            sample[FOOTPRINT] = None
                    elif problem == "incomplete":
                        trace["samples"].pop()
                    elif problem == "identity":
                        trace["samples"][0]["pid"] = 9999
                    elif problem == "schema":
                        trace["schema_version"] = "soak-harness/2"
                    elif problem == "cadence":
                        trace["samples"][12]["elapsed_ms"] = 130_000
                    elif problem == "params":
                        trace["params"] = []
                    else:
                        trace["data_source"] = "live"
                    expected = {name: perf_memory.footprint_recovery(source, **{key: meta[key] for key in TARGET})
                                for name, source, meta in (("smaller", first, smaller), ("larger", second, larger))}
                    self.assertNotEqual(expected[side]["status"], "ok")
                    report = self.assert_no_marginal(first, second, smaller, larger)
                    for name in expected:
                        self.assertEqual(report[name], expected[name])


class RenderTimingTests(unittest.TestCase):
    LINE = ("2026-10-02T11:24:16.5Z DEBUG render_timing: line=[render_timing] window=main "
            "total=4.20ms prepare=1.00ms present=3.00ms tail=0.20ms")

    def test_render_timing_field_parses_every_lap(self):
        # The fmt layer writes the text as the `line` field; every lap and the total are kept.
        sample = perf_font_diagnostics.parse_render_timing(self.LINE)
        self.assertEqual(sample.window, "main")
        self.assertEqual(sample.laps, {"total": 4.2, "prepare": 1.0, "present": 3.0, "tail": 0.2})

    def test_malformed_or_unrelated_lines_are_ignored(self):
        # A lap without a millisecond value would shift every later lap, so the line is dropped.
        for line in (self.LINE.replace("prepare=1.00ms", "prepare=fast"),
                     self.LINE.replace("window=main ", ""), memory_line(), ""):
            with self.subTest(line=line):
                self.assertIsNone(perf_font_diagnostics.parse_render_timing(line))


HARNESS_HASH = "ab" * 32
