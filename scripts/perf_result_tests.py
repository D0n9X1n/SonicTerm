"""Perf result tests."""

from __future__ import annotations
import unittest

import perf_attribution_schema
import perf_memory_tests
import perf_result_schema
import perf_watcher_tests


def without_presenter(result):
    """`result` with its presenter record removed, for a test of a run that recorded none."""
    result.pop("presenter", None)
    return result


# The presenter a macOS run on the hardware path records: wgpu, not degraded, never Windows GDI.
MACOS_PRESENTER = {"software_render_mode": "auto", "software_rendering": False, "software_render_degraded": False,
                   "windows_gdi": False}


def valid_result(**overrides):
    """A result.json body that satisfies the schema; overrides replace top-level keys. It carries the presenter a
    valid macOS result must record; a test of a run that recorded none removes it with `without_presenter`."""
    phase = {"name": "workload", "start_unix_s": 10.0, "end_unix_s": 70.0, "cpu_user_s": 1.5,
             "cpu_system_s": 0.5, "presented_frames": 120, "redraw_requested": 130,
             "dispatch_ms": [1.0, 2.0], "present_interval_ms": [16.6, 16.7], "allocations_per_frame": None}
    result = {"schema_version": 1, "managed": True, "harness_hash": perf_memory_tests.HARNESS_HASH, "status": "valid",
              "exit_code": 0, "grid": {"columns": 250, "rows": 70}, "phases": [phase],
              "latency": None, "throughput": {"bytes": 1000, "seconds": 2.0}, "uncover_ms": None,
              "scrollback_rows_retained": None,
              "checkpoints": [{"index": 0, "label": "end", "unix_s": 70.0, "footprint_file": None}],
              "finish_session_settled": True, "notes": [], "presenter": dict(MACOS_PRESENTER)}
    result.update(overrides)
    return result


def startup_result():
    """The tab shares its native owner. Warm tear-out and fresh creation must not share one."""
    cases = []
    for index, (kind, window) in enumerate((("cold", 7), ("tab", 7), ("warm", 8), ("window", 9))):
        start = index * 100_000_000
        seq = 10 * index + 2
        cases.append(dict(kind=kind, window=window, pane=index + 1, role=index, start_ns=start,
                          visible_ns=start + 1_000_000, shell_ns=start + 3_000_000,
                          content_ns=start + 5_000_000, inject_ns=start + 7_000_000, echo_ns=start + 9_000_000,
                          content_seq=seq, echo_seq=seq + 1, content_stamp=11, echo_stamp=12))
    trace = dict(origin_unix_ns=1_000_505_000_000, cases=cases, adopted_window=8,
                 existing=dict(window=7, pane=1, inject_ns=310_000_000, echo_ns=312_000_000, echo_seq=45, echo_stamp=13))
    return valid_result(scenario="S1", variant="startup", short=True, harness_pid=900, startup=trace,
                        laps=False, alloc_counting=False)


def startup_external():
    """Driver observations for the three distinct native windows in startup_result."""
    return dict(harness_pid=900, start="1000.500000", launch_unix_s=1000.0,
                visible_unix_ns={"7": 1_000_507_000_000, "8": 1_000_708_000_000, "9": 1_000_810_000_000})


class ResultSchemaTests(unittest.TestCase):
    def test_startup_requires_all_owners_and_both_presentations_on_either_ref(self):
        # An early blank frame, a shell without input, a different pane, or an unproven reuse is not a win.
        for partial in (False, True):
            result = startup_result()
            trace = result["startup"]
            cold, tab, warm, window = trace["cases"]
            def check():
                return perf_result_schema.validate_result(result, perf_memory_tests.HARNESS_HASH, 0,
                                                          scope=("S1", "startup"), partial_counters=partial)
            self.assertEqual(check(), [])
            for record, field, bad in ((result, "startup", None), (result, "harness_pid", True),
                                        (trace, "cases", trace["cases"][:-1]), (trace, "adopted_window", 9),
                                        (cold, "visible_ns", None), (cold, "shell_ns", True), (cold, "content_seq", 0),
                                        (cold, "content_ns", 0), (cold, "echo_ns", 6_000_000),
                                        (cold, "echo_seq", 2), (cold, "echo_stamp", 11), (cold, "shell_ns", 8_000_000),
                                        (tab, "window", 10), (tab, "pane", 1), (tab, "start_ns", 5),
                                        (warm, "window", 7), (window, "window", 8), (window, "role", 2),
                                        (trace["existing"], "pane", 4), (trace["existing"], "echo_stamp", 12),
                                        (trace["existing"], "echo_seq", 3), (trace, "existing", None)):
                with self.subTest(field=field, bad=bad, partial=partial):
                    original = record[field]
                    record[field] = bad
                    self.assertTrue(check())
                    record[field] = original
            # The shell may take longer than the first confirmed terminal content.
            cold["shell_ns"] = 6_000_000
            self.assertEqual(check(), [])
            del result["startup"]
            self.assertTrue(check())
            result.update(status="invalid", exit_code=3)
            self.assertEqual(perf_result_schema.validate_result(result, perf_memory_tests.HARNESS_HASH, 3,
                                                               scope=("S1", "startup")), [])

    def test_startup_clock_and_visibility_are_bound_to_external_process_identity(self):
        # Exercise actual live/replay validation; the pre-watcher launch bound is not the creation time.
        import perf_result_schema
        bind = getattr(perf_result_schema, "bind_startup", None)
        self.assertIsNotNone(bind)
        result = startup_result()
        external = startup_external()
        self.assertEqual(bind(result, external), [])
        for field, bad in (("harness_pid", 901), ("start", None), ("start", "999.999999"),
                           ("start", "1000.507000"), ("launch_unix_s", float("nan")), ("visible_unix_ns", {}),
                           ("visible_unix_ns", dict(external["visible_unix_ns"], **{"8": 1_000_506_000_000}))):
            with self.subTest(field=field, bad=bad):
                self.assertTrue(bind(result, dict(external, **{field: bad})))

    def test_startup_reports_external_cold_and_action_relative_latencies_separately(self):
        # No elapsed time begins at the warm-pool barrier or substitutes zero for missing data.
        import perf_metrics
        import perf_outcomes_tests
        result = startup_result()
        result["startup_external"] = startup_external()
        metrics = perf_metrics.run_metrics(perf_outcomes_tests.make_outcome(result=result))
        for name, expected in (("cold visible", 7), ("cold content", 10), ("cold shell", 8), ("cold inject", 12),
                               ("cold echo", 14), ("tab content", 5), ("warm visible", 3), ("window shell", 3),
                               ("existing input to echo", 2)):
            self.assertEqual(metrics.get((name, "ms", "run")), expected, name)

    def test_startup_transition_keeps_only_bound_nonempty_frame_allocations(self):
        # Transition samples are not a sustained workload or a per-run total.
        import perf_metrics
        import perf_outcomes_tests
        result = startup_result()
        result["startup_external"] = startup_external()
        phase = dict(name="startup", kind="transition", allocations_per_frame=[7, 0, 23])
        result["phases"] = [phase]
        key = ("startup allocations per frame", "count", "frame")

        def metrics():
            return perf_metrics.run_metrics(perf_outcomes_tests.make_outcome(result=result))

        self.assertEqual(metrics().get(key), [7, 0, 23])
        for name, samples in (("startup", []), ("startup", None), ("other", [7])):
            phase.update(name=name, allocations_per_frame=samples)
            self.assertNotIn(key, metrics())
        phase.update(name="startup", allocations_per_frame=[7])
        del result["startup_external"]
        self.assertNotIn(key, metrics())

    def test_startup_checkpoint_p99_pools_credited_samples_and_ranges_run_tails(self):
        # Unequal runs put the pooled p99 below the maximum but above p95. Missing credits are not zeros.
        import perf_metrics
        import perf_outcomes_tests

        def side(*runs, **state):
            return perf_metrics.SideRuns(outcomes=[perf_outcomes_tests.make_outcome(
                result={"latency": {"samples": samples}}) for samples in runs], **state)

        missing = {"latency_ms": None}
        base = side([1] * 97 + [10, 20], [90])
        head = side([2] * 98 + [{"latency_ms": 15}, 80] + [missing] * 100)
        for label in ("S2/default", "S2/spawn"):
            self.assertEqual(perf_metrics.checkpoint_p99(label, base, head),
                             [label, "keypress-to-present latency p99 (ms)", "20.00 (20.00–90.00)",
                              "15.00 (15.00–15.00)", "-25.0%"])
            for unavailable, text in ((side([1], [missing]), "n/a"), (side(), "n/a"),
                                      (side([1], failed="exit"), "failed"), (side([1], blocked="build"), "blocked")):
                self.assertEqual(perf_metrics.checkpoint_p99(label, base, unavailable)[3:], [text, "n/a"])

    def test_linux_valid_requires_receipts_but_invalid_and_timeout_can_be_partial(self):
        # Early exits cannot always record a window or GO. Do not turn their evidence into a valid sample.
        for state, code in (("invalid", 3), ("timeout", 4), ("valid", 0)):
            result = valid_result(status=state, exit_code=code, scenario="S3", variant="default")
            problems = perf_result_schema.validate_result(result, perf_memory_tests.HARNESS_HASH, code,
                                                          platform_name="linux")
            self.assertEqual(bool(problems), state == "valid")

    def test_valid_result_passes(self):
        # The documented schema, with extra keys tolerated, has no problem.
        self.assertEqual(perf_result_schema.validate_result({**valid_result(), "scenario": "S1"}, perf_memory_tests.HARNESS_HASH, 0), [])

    def test_search_history_requires_exact_per_case_presentation_evidence_on_either_ref(self):
        # Correct counts with a stale sequence, a missing case or unbounded/raw fields cannot certify a run.
        counts = {"prime": 3, "edit-only": 2, "revision-only": 3, "reprime": 4, "revision-edit": 4}
        phases = [dict(name=name, kind="transition", start_unix_s=1, end_unix_s=2,
                       endpoint="correct-search-presented", completion_ms=10,
                       first_present_seq=index, last_present_seq=index, search_receipt={
                           "present_seq": index, "retained_rows": 2040, "matches": matches, "rows_scanned": 2048,
                           "full_scans": 1, "stimulus_to_present_ms": 4})
                  for index, (name, matches) in enumerate(counts.items(), 1)]
        check = lambda: perf_result_schema.validate_result(valid_result(phases=phases), perf_memory_tests.HARNESS_HASH,
                                                            0, scope=("S8", "history"), partial_counters=True)
        self.assertEqual(check(), [])
        for field, invalid in (("matches", 3), ("present_seq", 2), ("stimulus_to_present_ms", 11), ("text", "private")):
            with self.subTest(field=field):
                receipt = phases[-1]["search_receipt"]
                saved = receipt.copy()
                receipt[field] = invalid
                problems = check()
                self.assertTrue(problems)
                self.assertNotIn("private", str(problems))
                phases[-1]["search_receipt"] = saved
        phases.pop()
        self.assertTrue(check())

    def test_dense_search_requires_two_evictions_and_exact_match_progress(self):
        # A marker adds one match per burst; all evicted rows belonged to the dense seed.
        phases = []
        for index, (name, seeds, removed, markers) in enumerate([
                ("prime", 1046, 0, 0), ("edit-only", 1046, 0, 0), ("revision-only", 1040, 6, 1),
                ("reprime", 1040, 0, 1), ("revision-edit", 1034, 6, 2)], 1):
            receipt = dict(present_seq=index, retained_rows=1024, matches=seeds + markers, rows_scanned=1048,
                           full_scans=1, stimulus_to_present_ms=4, evicted_rows=removed, seed_matches=seeds,
                           rebased_matches=seeds + removed + markers - 1 if removed else 0)
            phases.append(dict(name=name, kind="transition", start_unix_s=1, end_unix_s=2,
                               endpoint="correct-search-presented", completion_ms=10,
                               first_present_seq=index, last_present_seq=index, search_receipt=receipt))
        for partial in (False, True):
            def problems(grid=None):
                result = valid_result(phases=phases, grid={"cols": 80, "rows": 24} if grid is None else grid)
                return perf_result_schema.validate_result(result, perf_memory_tests.HARNESS_HASH,
                                                          0, scope=("S8", "dense-stream"), partial_counters=partial)
            self.assertEqual(problems(), [])
            # A receipt cannot place the sentinel beyond the recorded screen or omit its height.
            for grid in ([], {}, {"cols": 90, "rows": 20}, {"cols": 102, "rows": True}):
                self.assertTrue(problems(grid), grid)
            for index, key, bad in [(0, "retained_rows", 1023), (1, "evicted_rows", 1), (2, "evicted_rows", 0),
                                    (2, "evicted_rows", 5), (3, "seed_matches", 1039), (4, "matches", 1035),
                                    (4, "present_seq", 4), (4, "rebased_matches", True), (4, "evicted_rows", 0)]:
                trial = phases[index]["search_receipt"]
                original, trial[key] = trial[key], bad
                self.assertTrue(problems(), (index, key))
                trial[key] = original
            final = phases.pop()
            self.assertTrue(problems())
            phases.append(final)

    def test_unmanaged_result_or_another_harness_fails(self):
        # A standalone run or a result from another harness can never enter a comparison.
        for overrides in ({"managed": False}, {"managed": None}, {"harness_hash": "cd" * 32}):
            with self.subTest(overrides=overrides):
                self.assertTrue(perf_result_schema.validate_result(valid_result(**overrides), perf_memory_tests.HARNESS_HASH, 0))
        missing = valid_result()
        del missing["managed"]
        self.assertTrue(perf_result_schema.validate_result(missing, perf_memory_tests.HARNESS_HASH, 0))

    def test_schema_version_must_be_one(self):
        # Another version or a string version means the parser cannot trust any field.
        for version in (2, "1", None, True):
            with self.subTest(version=version):
                self.assertTrue(perf_result_schema.validate_result(valid_result(schema_version=version), perf_memory_tests.HARNESS_HASH, 0))
        self.assertTrue(perf_result_schema.validate_result([], perf_memory_tests.HARNESS_HASH, 0))

    def test_field_types_are_checked(self):
        # Wrong types fail instead of reading as zero or as a missing metric.
        broken_phase = dict(valid_result()["phases"][0], dispatch_ms=[1.0, "slow"])
        for overrides in ({"phases": {}}, {"phases": [broken_phase]},
                          {"phases": [dict(broken_phase, dispatch_ms=[], presented_frames=None)]},
                          {"checkpoints": [{"index": 0, "unix_s": 1.0}]},
                          {"finish_session_settled": "yes"}, {"exit_code": True},
                          {"latency": {"samples": [], "attributed": 0, "total": 0}},
                          {"throughput": {"bytes": 1}}, {"notes": "none"}, {"grid": None}):
            with self.subTest(overrides=overrides):
                self.assertTrue(perf_result_schema.validate_result(valid_result(**overrides), perf_memory_tests.HARNESS_HASH, 0))

    def test_a_kitty_receipt_holds_exactly_its_three_counts(self):
        # S11/kitty-placeholders records each checked phase's images, placements, runs and whether the
        # placements are the planned ones; a missing, extra, negative or non-integer count, or a
        # non-boolean `exact`, is a broken result, not a receipt.
        phase = valid_result()["phases"][0]
        good = dict(phase, kitty_receipt={"images": 128, "placements": 512, "runs": 512, "exact": True})
        self.assertEqual(perf_result_schema.validate_result(valid_result(phases=[good]), perf_memory_tests.HARNESS_HASH, 0), [])
        for receipt in ({"images": 128, "placements": 512, "exact": True},
                        {"images": 128, "placements": 512, "runs": -1, "exact": True},
                        {"images": 128, "placements": 512, "runs": 1.5, "exact": True}, [128, 512, 512],
                        {"images": 128, "placements": 512, "runs": 512, "exact": "yes"},
                        {"images": 128, "placements": 512, "runs": 512},
                        {"images": 128, "placements": 512, "runs": 512, "exact": True, "extra": 0}):
            with self.subTest(receipt=receipt):
                broken = dict(phase, kitty_receipt=receipt)
                self.assertTrue(perf_result_schema.validate_result(valid_result(phases=[broken]), perf_memory_tests.HARNESS_HASH, 0))

    def test_partial_result_with_null_fields_passes(self):
        # A timed-out or early result writes null for what it never measured; that is not a schema failure.
        latency = {"samples": [{"inject_unix_s": 2.0, "latency_ms": None, "reason": "no-candidate"},
                               {"inject_unix_s": 3.0, "latency_ms": 7.5, "reason": None}],
                   "attributed": 1, "total": 2, "coverage": 0.5}
        early = valid_result(status="timeout", exit_code=4, grid=None, finish_session_settled=None,
                             latency=latency, invalid_reason=None, harness_pid=perf_watcher_tests.HARNESS_PID)
        self.assertEqual(perf_result_schema.validate_result(early, perf_memory_tests.HARNESS_HASH, 4), [])
        self.assertTrue(perf_result_schema.validate_result(valid_result(finish_session_settled="yes"), perf_memory_tests.HARNESS_HASH, 0))
        broken = dict(latency, samples=[{"latency_ms": "slow"}])
        self.assertTrue(perf_result_schema.validate_result(valid_result(latency=broken), perf_memory_tests.HARNESS_HASH, 0))

    def test_valid_result_ends_with_an_end_checkpoint(self):
        # Memory is reported for every checkpoint label, and a valid run always ends with `end`.
        other = [{"index": 0, "label": "idle", "unix_s": 50.0, "footprint_file": None}]
        self.assertTrue(perf_result_schema.validate_result(valid_result(checkpoints=other), perf_memory_tests.HARNESS_HASH, 0))
        invalid = valid_result(checkpoints=other, status="invalid", exit_code=3)
        self.assertEqual(perf_result_schema.validate_result(invalid, perf_memory_tests.HARNESS_HASH, 3), [])

    def test_recorded_exit_code_matches_the_process(self):
        # A result whose exit code disagrees with the process describes another run.
        self.assertTrue(perf_result_schema.validate_result(valid_result(), perf_memory_tests.HARNESS_HASH, 3))
        self.assertEqual(perf_result_schema.validate_result(valid_result(), perf_memory_tests.HARNESS_HASH, None), [])

    def test_occlusion_reason_marks_an_environmental_invalidation(self):
        # Only an occlusion is retried in the smoke; other invalidations are not environmental.
        self.assertTrue(perf_attribution_schema.occlusion_invalidated(
            valid_result(status="invalid", notes=["unrequested native occlusion change"])))
        self.assertFalse(perf_attribution_schema.occlusion_invalidated(
            valid_result(status="invalid", notes=["unexpected keyboard input"])))
        self.assertFalse(perf_attribution_schema.occlusion_invalidated(valid_result(notes=["occlusion synthetic"])))
