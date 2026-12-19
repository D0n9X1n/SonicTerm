"""Offline pane matrix receipts; all clocks, workloads and identities are synthetic."""

from __future__ import annotations

import math
import sys
import unittest

import perf_linux_validation_tests as linux
import perf_pane_matrix as matrix


BASE = "21ab89c918ee73d1e8cf8426e62b000ffba46f90"
BACKENDS = {"macos": "metal", "windows": "software", "linux": "lavapipe"}
ORDER = ("base", "head", "head", "base", "base", "head")
MILLISECOND = 1_000_000
INVALID_LOAD_BYTES = (True, -1, 2**64, 10**400, math.nan, math.inf)


def expected(platform="macos"):
    """Trusted workflow metadata, supplied independently of the measured artifact."""
    return dict(base_sha=BASE, head_sha="b" * 40, harness_hash="c" * 64, run_id="123", run_attempt=1,
                platform=platform, backend=BACKENDS[platform])


def trial(cell="4:one", slot=1, platform="macos", latency_ns=10_000_000, omitted=0):
    """Each busy role makes regular independent progress; only the foreground receives input."""
    panes, load = cell.split(":")
    count = int(panes)
    foreground = int(count > 1)
    background = [role for role in range(count) if role != foreground]
    busy = {"quiet": [], "one": background[:1], "multiple": background[:2], "all": list(range(count)),
            "control-S2": [], "control-S3": [0]}[load]
    side = ORDER[slot - 1]
    identity = expected(platform)
    proof = "legacy-guarded" if side == "base" else "committed"
    inputs = {"control-S2": 200, "control-S3": 0}.get(load, 600)
    start = slot * 100_000_000_000
    duration = (inputs or 100) * 100 * MILLISECOND
    record = dict(identity=identity, schema_version=1, cell=cell, slot=slot, side=side, sha=identity[side + "_sha"],
                  proof_source=proof,
                  settings=dict(short=False, counters=False, laps=False, alloc=False, managed=True, runs=3),
                  status="valid", exit_code=0, foreground=foreground, go_ns=start, end_ns=start + duration,
                  cpu_s=10, peak_rss_bytes=10000, roles=[], samples=[], cleanup=dict(settled=True, problems=[], survivors=[]))
    for role in range(count):
        active = role in busy
        size = 56_428_800 if load == "control-S3" else 10_000_000
        record["roles"].append(dict(role=role, pane=role + 10, cols=30, rows=5, loaded=active, alive=True,
                                    load_bytes=size if active else 0, max_gap_ns=500_000_000 if active else None,
                                    progress_ns=list(range(start + 500_000_000, start + duration, 500_000_000)) if active else []))
    for index in range(inputs):
        inject = start + index * 100 * MILLISECOND
        key = "abcdefghijklmnopqrstuvwxyz0123456789"[index % 36]
        sample = dict(index=index, pane=foreground + 10, input=key, inject_ns=inject, route="window-input")
        if index < omitted:
            sample.update(reason="no-candidate", echo=None, present=None)
        else:
            sample.update(reason="credited", echo=dict(index=index, pane=foreground + 10, character=key,
                                                       revision=index + 1, time_ns=inject + 1, source="pty"),
                          present=dict(index=index, pane=foreground + 10, revision=index + 1, seq=index + 2, source=proof,
                                       start_ns=inject + 2, time_ns=inject + latency_ns))
        record["samples"].append(sample)
    if inputs:
        record.update(credited=inputs - omitted, omitted=omitted, p95_ns=latency_ns, p99_ns=latency_ns)
    if platform == "linux":
        record["linux"] = dict(display=":91", xvfb_pid=21, wm_pid=22, settled=True, problems=[], scale=1,
                               window=dict(pid=23, xid=32, display=":91"), harness_pid=23,
                               renderer=linux.RENDERER.copy(), icd=linux.ICD, native_focused_at_go=True,
                               has_focus_at_go=True, focus_lost=False,
                               samples=[dict(start_ns=start, end_ns=start + 2, xid=32, pid=23, error=None)])
    return record


def trials(cell, platform="macos"):
    return [trial(cell, slot, platform) for slot in range(1, 7)]


class PaneMatrixTests(unittest.TestCase):
    def test_efficiency_isolation_compares_each_side_to_its_own_quiet_tails(self):
        # The foreground is not a writer. Its p99 changes independently of p95.
        for cell in ("4:one", "4:multiple"):
            quiet, busy = trials("4:quiet"), trials(cell)
            for record in busy:
                for sample in record["samples"][-12:]:
                    sample["present"]["time_ns"] = sample["inject_ns"] + 30 * MILLISECOND
                record["p99_ns"] = 30 * MILLISECOND
            for slot in (1, 4, 5):
                quiet[slot - 1] = trial("4:quiet", slot, latency_ns=5 * MILLISECOND)
            report = matrix.compare_cell(busy, expected(), cell, quiet=quiet)
            self.assertTrue(report["passed"])
            self.assertEqual(report.get("isolation_p95_ratio"), {"base": 2, "head": 1})
            self.assertEqual(report.get("isolation_p99_ratio"), {"base": 6, "head": 3})
            for wrong in (trials("2:quiet"), quiet[:-1], trials("4:quiet", "windows")):
                with self.assertRaises(ValueError):
                    matrix.compare_cell(busy, expected(), cell, quiet=wrong)
        duplex = matrix.compare_cell(trials("4:all"), expected(), "4:all", quiet=trials("4:quiet"))
        self.assertNotIn("isolation_p95_ratio", duplex)

    def test_efficiency_marginal_footprint_pairs_adjacent_quiet_slots_only(self):
        # The median paired difference is not the difference of medians. Negative growth is kept.
        compare = getattr(matrix, "marginal_bytes", None)
        self.assertIsNotNone(compare)
        for panes in (1, 2, 4, 8, 16):
            small, large = trials(f"{panes}:quiet"), trials(f"{2 * panes}:quiet")
            for group, count, values in ((small, panes, [100, 120, 200]), (large, panes * 2, [150, 100, 210])):
                for index, record in enumerate(group):
                    pid = count * 100 + index
                    record.update(harness_pid=pid, harness_start="1000.500000",
                                  efficiency=dict(pid=pid, start_us=1_000_500_000, phase="typing",
                                                  panes=[role["pane"] for role in record["roles"]],
                                                  end_bytes=values[ORDER[:index].count(record["side"])]))
            result = compare(small, large, expected(), panes)
            self.assertEqual(result["head"], dict(median=10 / panes, minimum=-20 / panes,
                                                  maximum=50 / panes, runs=3))
            self.assertEqual(compare(small, large, expected(), panes * 2), {})
            self.assertEqual(compare(small, large, expected("windows"), panes), {})
            receipt = large[1]["efficiency"]
            for field, bad in (("pid", True), ("start_us", 123), ("panes", [10]), ("phase", "idle"),
                               ("end_bytes", None), ("end_bytes", 0)):
                large[1]["efficiency"] = dict(receipt, **{field: bad})
                result = compare(small, large, expected(), panes)
                self.assertNotIn("head", result)
                self.assertIn("base", result)
            large[1]["efficiency"] = receipt
            large[1]["harness_pid"] = receipt["pid"] = small[1]["harness_pid"]
            self.assertNotIn("head", compare(small, large, expected(), panes))
            self.assertEqual(compare(small, large[:-1], expected(), panes), {})

    def test_trial_recomputes_nearest_ranks_from_credited_echo_present_pairs(self):
        # With 480 credits, ranks 456 and 476 straddle two different tails; omissions are not zero latency.
        record = trial(omitted=120)
        for sample in record["samples"][120:]:
            rank = sample["index"] - 119
            sample["present"]["time_ns"] = sample["inject_ns"] + rank * 1000
        record.update(p95_ns=456000, p99_ns=476000)
        result = matrix.validate_trial(record, expected(), "4:one", 1)
        self.assertEqual((result["p95_ns"], result["p99_ns"], result["credited"]), (456000, 476000, 480))
        for key in ("p95_ns", "p99_ns", "omitted", "credited"):
            with self.subTest(key=key), self.assertRaises(ValueError):
                matrix.validate_trial(dict(record, **{key: record[key] + 1}), expected(), "4:one", 1)

    def test_malformed_or_stale_identity_cannot_choose_an_easier_verdict(self):
        # Neither the recorded platform nor a malformed trusted caller may move the pinned baseline or change a slot.
        record = trial()
        for key, value in (("base_sha", "a" * 40), ("head_sha", "d" * 40), ("harness_hash", "0" * 64),
                           ("run_id", "124"), ("run_attempt", 2), ("run_attempt", True), ("platform", "linux"),
                           ("backend", "software")):
            with self.subTest(key=key), self.assertRaises(ValueError):
                matrix.validate_trial(dict(record, identity=dict(expected(), **{key: value})), expected(), "4:one", 1)
        for key, value in (("base_sha", "a" * 40), ("head_sha", "not-a-sha"), ("head_sha", BASE), ("run_id", "0"),
                           ("harness_hash", "g" * 64), ("run_attempt", 0), ("backend", "software")):
            invalid = dict(expected(), **{key: value})
            with self.subTest(expected=key), self.assertRaises(ValueError):
                matrix.validate_trial(dict(record, identity=invalid), invalid, "4:one", 1)
        for key, value in (("cell", "4:quiet"), ("side", "head"), ("slot", True), ("sha", "b" * 40),
                           ("schema_version", True), ("status", "blocked"), ("exit_code", False), ("foreground", 0)):
            with self.subTest(key=key), self.assertRaises(ValueError):
                matrix.validate_trial(dict(record, **{key: value}), expected(), "4:one", 1)
        for key in record["settings"]:
            with self.subTest(setting=key), self.assertRaises(ValueError):
                matrix.validate_trial(dict(record, settings=dict(record["settings"], **{key: 0})), expected(), "4:one", 1)

    def test_proof_source_is_fixed_by_the_scheduled_side_not_the_receipt(self):
        # A head cannot fall back to a legacy frame proof, even when all samples agree on the lie.
        for slot, source, wrong in [(1, "legacy-guarded", "committed"), (2, "committed", "legacy-guarded")]:
            record = trial(slot=slot)
            matrix.validate_trial(record, expected(), "4:one", slot)
            for value in (wrong, None):
                record["proof_source"] = value
                with self.subTest(slot=slot, source=value), self.assertRaises(ValueError):
                    matrix.validate_trial(record, expected(), "4:one", slot)
                record["proof_source"] = source
                record["samples"][0]["present"]["source"] = value
                with self.subTest(slot=slot, present=value), self.assertRaises(ValueError):
                    matrix.validate_trial(record, expected(), "4:one", slot)
                record["samples"][0]["present"]["source"] = source

    def test_each_sample_needs_a_distinct_real_input_echo_and_matching_present(self):
        # A stale frame, wrong pane or reordered event cannot receive the credit of a different injection.
        for field, value in (("index", 0), ("input", "x"), ("pane", 10), ("inject_ns", False), ("reason", "lock-busy"),
                             ("route", "synthetic"), ("echo.source", "local"), ("present.start_ns", 0),
                             ("echo", None), ("echo.index", 0), ("echo.character", "z"), ("echo.pane", 10),
                             ("echo.time_ns", 1), ("present.revision", 3), ("present.seq", 2), ("present.index", 2),
                             ("present.pane", 10), ("present.time_ns", 0), ("present.time_ns", 1 << 66)):
            record = trial()
            sample = record["samples"][1]
            parent, _, key = field.rpartition(".")
            (sample[parent] if parent else sample)[key] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                matrix.validate_trial(record, expected(), "4:one", 1)
        for samples in (None, [], trial()["samples"][:-1], [None] * 600):
            with self.assertRaises(ValueError):
                matrix.validate_trial(dict(trial(), samples=samples), expected(), "4:one", 1)
        with self.assertRaises(ValueError):
            matrix.validate_trial(trial(omitted=121), expected(), "4:one", 1)

    def test_role_liveness_load_shape_and_grid_must_be_proven(self):
        # Two background writers must be distinct and active. All also needs a live foreground writer.
        for load, index, key, value in (("multiple", 2, "load_bytes", 0), ("one", 0, "max_gap_ns", 1_000_000_001),
                                        ("one", 0, "max_gap_ns", None), ("all", 1, "loaded", False),
                                        ("quiet", 2, "load_bytes", 1), ("quiet", 3, "alive", False),
                                        ("multiple", 2, "role", 0), ("one", 2, "pane", 10), ("all", 1, "cols", 0),
                                        ("quiet", 0, "rows", True)):
            cell = "4:" + load
            record = trial(cell)
            record["roles"][index][key] = value
            with self.subTest(load=load, key=key), self.assertRaises(ValueError):
                matrix.validate_trial(record, expected(), cell, 1)
        for roles in (None, [], trial()["roles"][:-1], [None] * 4):
            with self.assertRaises(ValueError):
                matrix.validate_trial(dict(trial(), roles=roles), expected(), "4:one", 1)

    def test_liveness_requires_distinct_progress_through_the_whole_workload(self):
        # A writer's reported maximum is not proof. Include the initial and final unobserved stretches.
        for field, value in (("load_bytes", 1), ("max_gap_ns", 0), ("progress_ns", []), ("progress_ns", [False]),
                             ("progress_ns", None), ("max_gap_ns", 400_000_000)):
            record = trial()
            record["roles"][0][field] = value
            with self.subTest(field=field, value=value), self.assertRaises(ValueError):
                matrix.validate_trial(record, expected(), "4:one", 1)
        for position in (0, 50, 117):
            record = trial()
            progress = record["roles"][0]["progress_ns"]
            del progress[position:position + 2]
            with self.subTest(position=position), self.assertRaises(ValueError):
                matrix.validate_trial(record, expected(), "4:one", 1)

    def test_bad_metrics_or_unsettled_trials_never_become_zero_cost(self):
        # Reject missing fields, JSON booleans, non-finite figures and unrepresentable denominators.
        for key in ("cpu_s", "peak_rss_bytes", "p95_ns", "p99_ns", "end_ns"):
            record = trial()
            del record[key]
            with self.assertRaises(ValueError):
                matrix.validate_trial(record, expected(), "4:one", 1)
            for value in (None, 0, -1, True, float("nan"), float("inf"), 10 ** 400):
                with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                    matrix.validate_trial(dict(record, **{key: value}), expected(), "4:one", 1)
        with self.assertRaises(ValueError):
            matrix.validate_trial(dict(trial(), cleanup={}), expected(), "4:one", 1)

    def test_linux_rejudges_owned_display_focus_renderer_and_cleanup(self):
        # A success label alone proves neither X11 focus nor lavapipe nor a settled teardown.
        for key, value in (("display", ":0"), ("settled", False), ("wm_pid", 21), ("scale", True), ("samples", []),
                           ("focus_lost", True), ("native_focused_at_go", False), ("harness_pid", 42), ("renderer", {}),
                           ("icd", "/vendor.json"), ("window", None), ("samples", [None]), ("problems", ["survivor"])):
            record = trial(platform="linux")
            record["linux"][key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                matrix.validate_trial(record, expected("linux"), "4:one", 1)
        record = trial(platform="linux")
        record["linux"]["samples"][0]["xid"] += 1
        with self.assertRaises(ValueError):
            matrix.validate_trial(record, expected("linux"), "4:one", 1)

    def test_linux_fresh_displays_keep_the_same_renderer_and_nonoverlapping_clock(self):
        # Xvfb numbers are private to each trial. A fresh display cannot excuse an adapter change or clock overlap.
        records = trials("4:quiet", "linux")
        for number, record in enumerate(records, 1):
            receipt = record["linux"]
            receipt["display"] = receipt["window"]["display"] = f":{number}"
        identity = expected("linux")
        self.assertTrue(matrix.compare_cell(records, identity, "4:quiet")["passed"])
        receipt = records[1]["linux"]
        for key, value in (("name", "llvmpipe (different adapter)"), ("driver", "Mesa other")):
            with self.subTest(key=key), self.assertRaises(ValueError):
                original = receipt["renderer"][key]
                receipt["renderer"][key] = value
                matrix.compare_cell(records, identity, "4:quiet")
            receipt["renderer"][key] = original
        # Keep all six slots and receipts valid separately. Only the first trial's end overlaps the next GO.
        records[0]["end_ns"] = records[1]["go_ns"] + 1
        for slot, record in enumerate(records, 1):
            matrix.validate_trial(record, identity, "4:quiet", slot)
        with self.assertRaisesRegex(ValueError, "overlapping"):
            matrix.compare_cell(records, identity, "4:quiet")

    def test_efficiency_matrix_adjacent_and_overlapping_launches_use_exact_nanoseconds(self):
        # All individual trials remain valid. Only a one-nanosecond overlap changes the verdict.
        for platform in ("macos", "windows"):
            records = trials("1:quiet", platform)
            identity = expected(platform)
            records[0]["end_ns"] = records[1]["go_ns"]
            self.assertTrue(matrix.compare_cell(records, identity, "1:quiet")["passed"])
            records[0]["end_ns"] += 1
            matrix.validate_trial(records[0], identity, "1:quiet", 1)
            with self.assertRaisesRegex(ValueError, "overlapping"):
                matrix.compare_cell(records, identity, "1:quiet")

    def test_cell_uses_three_trial_medians_and_ranges_not_a_pool(self):
        # A single slow trial dominates a pooled tail but cannot move the median of three p95s.
        cell = "32:quiet"
        records = trials(cell)
        records[1] = trial(cell, 2, latency_ns=40_000_000)
        report = matrix.compare_cell(records, expected(), cell)
        self.assertEqual(report["failures"], [])
        self.assertEqual(report["head"]["p95_ns"], dict(median=10_000_000, minimum=10_000_000, maximum=40_000_000, runs=3))
        self.assertTrue(report["passed"])
        for index in (2, 5):
            records[index] = trial(cell, index + 1, latency_ns=34_000_000)
        report = matrix.compare_cell(records, expected(), cell)
        self.assertEqual(set(report["failures"]), {"p95_ns", "p99_ns"})
        self.assertFalse(report["passed"])

    def test_cpu_per_mb_summarizes_verified_trial_ratios_without_a_gate(self):
        # Unequal role sizes include the foreground writer, never its typing echo. Dividing
        # medians gives 4 and 8 instead of 2 and 4. The CPU gate still sees equal medians.
        records = trials("4:all")
        for slots, sizes in (((1, 4, 5), (1_000_000, 2_000_000, 8_000_000)),
                             ((2, 3, 6), (500_000, 1_000_000, 4_000_000))):
            for slot, size, seconds in zip(slots, sizes, (2, 12, 8)):
                record = records[slot - 1]
                record.update(cpu_s=seconds, cpu_s_per_mb=999, load_bytes=1)
                for weight, role in enumerate(record["roles"], 1):
                    role["load_bytes"] = weight * (size // 10)
        report = matrix.compare_cell(records, expected(), "4:all", quiet=trials("4:quiet"))
        self.assertTrue(report["passed"])
        self.assertEqual(report["failures"], [])
        for side, scale in (("base", 1), ("head", 2)):
            self.assertEqual(report[side]["cpu_s"], dict(median=8, minimum=2, maximum=12, runs=3))
            self.assertEqual(report[side]["cpu_s_per_mb"],
                             dict(median=2 * scale, minimum=scale, maximum=6 * scale, runs=3))
        # A supplied diagnostic cannot rescue a missing writer receipt.
        del records[-1]["roles"][1]["load_bytes"]
        with self.assertRaises(ValueError):
            matrix.compare_cell(records, expected(), "4:all", quiet=trials("4:quiet"))

    def test_cpu_per_mb_uses_decimal_parsed_load_including_s3_but_not_typing_only(self):
        # The S3 control has no latency samples, but its complete flood has a known byte count.
        for cell, delivered in (("4:one", 10_000_000), ("4:multiple", 20_000_000),
                                ("1:control-S3", 56_428_800), ("1:quiet", 0), ("1:control-S2", 0)):
            with self.subTest(cell=cell):
                quiet = trials("4:quiet") if cell.startswith("4:") else None
                report = matrix.compare_cell(trials(cell), expected(), cell, quiet=quiet)
                for side in ("base", "head"):
                    if delivered:
                        summary = report[side]["cpu_s_per_mb"]
                        self.assertEqual(summary["runs"], 3)
                        for statistic in ("median", "minimum", "maximum"):
                            self.assertAlmostEqual(summary[statistic], 10 * 1_000_000 / delivered)
                    else:
                        self.assertNotIn("cpu_s_per_mb", report[side])
                if quiet is None:
                    self.assertNotIn("loaded_p95_change_pct", report)

    def test_nonloaded_typing_and_s3_ignore_supplied_quiet_reference(self):
        # Inventory supplies the same-count quiet reference even for quiet and both controls.
        quiet = trials("1:quiet")
        for cell in ("1:quiet", "1:control-S2", "1:control-S3"):
            with self.subTest(cell=cell):
                records = quiet if cell == "1:quiet" else trials(cell)
                report = matrix.compare_cell(records, expected(), cell, quiet=quiet)
                self.assertNotIn("loaded_p95_change_pct", report)

    def test_invalid_writer_bytes_reject_the_whole_cell(self):
        # A malformed last writer receipt invalidates the raw evidence, not just its ratio.
        records = trials("4:one")
        quiet = trials("4:quiet")
        for value in INVALID_LOAD_BYTES:
            records[-1]["roles"][0]["load_bytes"] = value
            with self.subTest(value=value), self.assertRaises(ValueError):
                matrix.compare_cell(records, expected(), "4:one", quiet=quiet)

    def test_cpu_per_mb_preserves_finite_results_and_requires_three_representable_trials(self):
        # Multiplying CPU seconds by a million first would overflow even for a finite quotient.
        quiet = trials("4:quiet")
        with self.subTest(case="finite"):
            records = trials("4:one")
            records[-1]["cpu_s"] = sys.float_info.max
            report = matrix.compare_cell(records, expected(), "4:one", quiet=quiet)
            self.assertTrue(report["passed"])
            summary = report["head"]["cpu_s_per_mb"]
            self.assertEqual(summary["runs"], 3)
            self.assertTrue(math.isclose(summary["maximum"], sys.float_info.max / 10))
        # A single outlier leaves the raw medians intact. Never summarize just the two other ratios.
        for slot, seconds, size, affected, intact in ((6, sys.float_info.max, 500_000, "head", "base"),
                                                      (5, math.ulp(0.0), 2**64 - 1, "base", "head")):
            with self.subTest(side=affected):
                records = trials("4:one")
                records[slot - 1]["cpu_s"] = seconds
                records[slot - 1]["roles"][0]["load_bytes"] = size
                report = matrix.compare_cell(records, expected(), "4:one", quiet=quiet)
                self.assertTrue(report["passed"])
                self.assertEqual(report["failures"], [])
                self.assertEqual(report[affected]["cpu_s"]["runs"], 3)
                self.assertEqual(report[affected]["throughput_bps"]["runs"], 3)
                self.assertNotIn("cpu_s_per_mb", report[affected])
                self.assertEqual(report[intact]["cpu_s_per_mb"], dict(median=1, minimum=1, maximum=1, runs=3))

    def test_loaded_p95_change_uses_matched_head_medians_and_valid_quiet_evidence(self):
        # The median of per-slot changes is -10%, not the -20% change between head medians.
        # Neither the loaded base nor the quiet base is the reference for this diagnostic.
        records = trials("4:multiple")
        quiet = trials("4:quiet")
        for slot, loaded_ms, quiet_ms in ((2, 8, 8), (3, 9, 10), (6, 7, 16)):
            records[slot - 1] = trial("4:multiple", slot, latency_ns=loaded_ms * MILLISECOND)
            quiet[slot - 1] = trial("4:quiet", slot, latency_ns=quiet_ms * MILLISECOND)
        for slot in (1, 4, 5):
            records[slot - 1] = trial("4:multiple", slot, latency_ns=12 * MILLISECOND)
            quiet[slot - 1] = trial("4:quiet", slot, latency_ns=5 * MILLISECOND)
        report = matrix.compare_cell(records, expected(), "4:multiple", quiet=quiet)
        self.assertAlmostEqual(report["loaded_p95_change_pct"], -20.0)
        self.assertTrue(report["passed"])
        # Invalid receipts are not a zero-cost reference or a partial comparison.
        for broken in (dict(quiet[1], p95_ns=0), dict(quiet[1], identity=expected("windows")),
                       trial("4:quiet", 2, omitted=61)):
            with self.assertRaises(ValueError):
                matrix.compare_cell(records, expected(), "4:multiple", quiet=[quiet[0], broken, *quiet[2:]])

    def test_missing_duplicate_reordered_or_noncomparable_pairs_are_refused(self):
        # Coverage is paired by trial ordinal, never averaged across the healthy slots.
        records = trials("4:one")
        quiet = trials("4:quiet")
        for broken in (records[:-1], records + records[:1], [records[1], records[0], *records[2:]],
                       [records[0]] * 6, None, [None] * 6):
            with self.assertRaises(ValueError):
                matrix.compare_cell(broken, expected(), "4:one", quiet=quiet)
        records[0] = trial(omitted=60)
        self.assertTrue(matrix.compare_cell(records, expected(), "4:one", quiet=quiet)["passed"])
        records[0] = trial(omitted=61)
        with self.assertRaises(ValueError):
            matrix.compare_cell(records, expected(), "4:one", quiet=quiet)
        records[0] = trial()
        records[-1]["roles"][0]["cols"] += 1
        with self.assertRaises(ValueError):
            matrix.compare_cell(records, expected(), "4:one", quiet=quiet)

    def test_mac_loaded_requires_same_layout_quiet_head_and_exact_limits(self):
        # 115% is inclusive, and the quiet baseline is the head rather than the base.
        quiet = trials("32:quiet")
        records = trials("32:all")
        for index, side in enumerate(ORDER):
            if side == "head":
                records[index] = trial("32:all", index + 1, latency_ns=11_500_000)
            else:
                quiet[index] = trial("32:quiet", index + 1, latency_ns=5_000_000)
        with self.assertRaises(ValueError):
            matrix.compare_cell(records, expected(), "32:all")
        boundary = matrix.compare_cell(records, expected(), "32:all", quiet=quiet)
        self.assertTrue(boundary["passed"])
        self.assertAlmostEqual(boundary["loaded_p95_change_pct"], 15.0)
        for index in (1, 2):
            records[index] = trial("32:all", index + 1, latency_ns=11_500_001)
        over = matrix.compare_cell(records, expected(), "32:all", quiet=quiet)
        self.assertEqual(over["failures"], ["loaded_p95_ns"])
        self.assertAlmostEqual(over["loaded_p95_change_pct"], 15.00001)
        for item in quiet:
            item["roles"][0]["cols"] += 1
        with self.assertRaises(ValueError):
            matrix.compare_cell(records, expected(), "32:all", quiet=quiet)

    def test_loaded_typing_always_needs_the_same_pane_count_quiet_head(self):
        # Equal loaded sides isolate the quiet comparison from the single-pane base and absolute macOS limits.
        for platform, cell in (("macos", "2:one"), ("windows", "8:multiple"), ("linux", "1:all")):
            with self.subTest(platform=platform, cell=cell):
                records = [trial(cell, slot, platform, latency_ns=11_500_001) for slot in range(1, 7)]
                identity = expected(platform)
                quiet = trials(cell.split(":")[0] + ":quiet", platform)
                report = matrix.compare_cell(records, identity, cell, quiet=quiet)
                self.assertEqual(report["failures"], ["loaded_p95_ns"])
                with self.assertRaises(ValueError):
                    matrix.compare_cell(records, identity, cell)
                with self.assertRaises(ValueError):
                    matrix.compare_cell(records, identity, cell, quiet=trials("32:quiet", platform))

    def test_single_pane_controls_and_resource_thresholds_are_inclusive(self):
        # Full S2 uses its own 200 inputs. Full S3 measures its fixed delivered byte count per elapsed second.
        for cell in ("1:quiet", "1:all", "1:control-S2", "1:control-S3", "8:multiple"):
            records = trials(cell, "windows")
            quiet = trials(cell.split(":")[0] + ":quiet", "windows") if cell in ("1:all", "8:multiple") else None
            for index, side in enumerate(ORDER):
                if side == "head":
                    records[index] = trial(cell, index + 1, "windows", latency_ns=10_200_000)
                    records[index].update(cpu_s=10.5, peak_rss_bytes=11000)
            self.assertTrue(matrix.compare_cell(records, expected("windows"), cell, quiet=quiet)["passed"])
            for index in (1, 2):
                records[index] = trial(cell, index + 1, "windows", latency_ns=10_200_001)
                records[index].update(cpu_s=10.5001, peak_rss_bytes=11001)
                if cell == "1:control-S3":
                    records[index]["end_ns"] += 300 * MILLISECOND
                    records[index]["roles"][0]["max_gap_ns"] = 800 * MILLISECOND
                if cell == "1:all":
                    records[index]["roles"][0]["load_bytes"] = 9_799_999
            failures = {"cpu_s", "peak_rss_bytes"}
            if cell in ("1:quiet", "1:all", "1:control-S2"):
                failures.update(("p95_ns", "p99_ns"))
            if cell in ("1:all", "1:control-S3"):
                failures.add("throughput_bps")
            with self.subTest(cell=cell):
                self.assertEqual(set(matrix.compare_cell(records, expected("windows"), cell, quiet=quiet)["failures"]), failures)
        record = trial("1:control-S3")
        record["roles"][0]["load_bytes"] = 5_642_880
        with self.assertRaises(ValueError):
            matrix.validate_trial(record, expected(), "1:control-S3", 1)

    def test_exact_throughput_floor_is_not_rounded_below_98_percent(self):
        # Division by 60 gives repeating decimals; the ratio of the raw counts is exactly 98 percent.
        records = trials("1:all")
        quiet = trials("1:quiet")
        for record in records:
            record["roles"][0]["load_bytes"] = 10_000_100 if record["side"] == "base" else 9_800_098
        self.assertTrue(matrix.compare_cell(records, expected(), "1:all", quiet=quiet)["passed"])
        for record in records:
            if record["side"] == "head":
                record["roles"][0]["load_bytes"] -= 1
        self.assertEqual(matrix.compare_cell(records, expected(), "1:all", quiet=quiet)["failures"], ["throughput_bps"])

    def test_complete_inventory_requires_every_distinct_cell_and_control_on_each_platform(self):
        # Build the independent domain, not the reader's own list, so accidental omissions cannot self-validate.
        cells = [f"{count}:{load}" for count in (1, 2, 4, 8, 16, 32) for load in ("quiet", "one", "multiple", "all")
                 if not (count == 1 and load in ("one", "multiple") or count == 2 and load == "multiple")]
        cells += ["1:control-S2", "1:control-S3"]
        metadata = {platform: expected(platform) for platform in BACKENDS}
        inventory = {platform: [dict(cell=cell, trials=trials(cell, platform)) for cell in cells] for platform in BACKENDS}
        result = matrix.validate_inventory(inventory, metadata)
        self.assertEqual(len(result["cells"]), 69)
        self.assertTrue(result["passed"])
        # Make every quiet head faster without changing the loaded base/head pairs. Only loaded typing fails.
        for platform, entries in inventory.items():
            for entry in entries:
                if entry["cell"].endswith(":quiet"):
                    for index in (1, 2):
                        entry["trials"][index] = trial(entry["cell"], index + 1, platform, latency_ns=8_000_000)
        result = matrix.validate_inventory(inventory, metadata)
        self.assertFalse(result["passed"])
        with self.subTest(gate="loaded typing"):
            self.assertEqual({name: report["failures"] for name, report in result["cells"].items() if report["failures"]},
                             {f"{platform}:{cell}": ["loaded_p95_ns"] for platform in BACKENDS for cell in cells
                              if cell.endswith((":one", ":multiple", ":all"))})
        # Each platform's receipts match its own metadata, but only a single workflow attempt can form a matrix.
        for key, value in (("run_id", "124"), ("run_attempt", 2)):
            mixed = dict(metadata, windows=dict(metadata["windows"], **{key: value}))
            for entry in inventory["windows"]:
                for record in entry["trials"]:
                    record["identity"] = mixed["windows"]
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, "mixed matrix identities"):
                matrix.validate_inventory(inventory, mixed)
        for entry in inventory["windows"]:
            for record in entry["trials"]:
                record["identity"] = metadata["windows"]
        entries = inventory["macos"]
        for broken in (entries[:-1], entries + entries[:1], entries[:-1] + entries[:1],
                       entries[:-1] + [dict(cell="1:one", trials=[])], [None] * 23):
            with self.assertRaises(ValueError):
                matrix.validate_inventory(dict(inventory, macos=broken), metadata)
        with self.assertRaises(ValueError):
            matrix.validate_inventory({"macos": entries}, {"macos": expected()})
        with self.assertRaises(ValueError):
            matrix.validate_inventory(inventory, dict(metadata, linux=expected("windows")))
        entries[0]["trials"][0]["identity"]["run_attempt"] += 1
        with self.assertRaises(ValueError):
            matrix.validate_inventory(inventory, metadata)
