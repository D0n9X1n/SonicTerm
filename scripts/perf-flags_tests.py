#!/usr/bin/env python3
"""Contracts of perf-flags.py: loading two runs' downloaded comparison artifacts and splitting their candidate
flags. Every artifact tree is built here; nothing calls GitHub."""

from __future__ import annotations

import contextlib
import importlib.util
import io
import json
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

import perf_linux_validation_tests as linux

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("perf_flags", HERE / "perf-flags.py")
try:
    flags = importlib.util.module_from_spec(SPEC)
    sys.modules[SPEC.name] = flags
    SPEC.loader.exec_module(flags)
except (FileNotFoundError, AttributeError) as error:
    # When: the script does not exist yet, every test fails by assertion rather than erroring at import.
    flags = None
    IMPORT_PROBLEM = str(error)

HARNESS = "ab" * 32
HEAD, OTHER_HEAD, BASE, OTHER_BASE = "1" * 40, "2" * 40, "3" * 40, "4" * 40
SETTINGS = {"short": True, "counters": False, "features": {"base": [], "head": []}, "profile": {}}
CAPABILITIES = {"latency_split_schema": 1, "phase_kinds": 1, "s10_attribution": None,
                "echo_timeline_schema": None, "guard_correlation_schema": None}
MACOS_PRESENTER = {"software_render_mode": "auto", "software_rendering": False, "software_render_degraded": False,
                   "windows_gdi": False}


def transition(completion_ms):
    """A complete transition phase of a phase-kinds harness, presenting one frame."""
    return {"name": "image", "kind": "transition", "endpoint": "image-registered-then-presented",
            "completion_ms": completion_ms, "start_unix_s": 10.0, "end_unix_s": 11.0, "presented_frames": 1,
            "redraw_requested": 1, "first_present_ms": 5.0, "last_present_ms": 5.0, "first_present_seq": 1,
            "last_present_seq": 1, "nonpresenting_redraws": 0}


def sustained(frames):
    """A complete sustained phase presenting `frames` frames over 60 s."""
    return {"name": "workload", "kind": "sustained", "presented_frames": frames, "redraw_requested": frames,
            "start_unix_s": 10.0, "end_unix_s": 70.0, "present_interval_ms": [16.6], "first_present_ms": 1.0,
            "last_present_ms": 59_000.0, "first_present_seq": 1, "last_present_seq": frames,
            "nonpresenting_redraws": 0}


def write_json(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value), encoding="utf-8")


class ArtifactTree:
    """One downloaded run: artifacts named under `root`, each with its identity, set inventory and attempts."""

    def __init__(self, root):
        self.root = root
        self.identities = {}

    def artifact(self, name, *, head=HEAD, base=BASE, version=None, attempt=1, platform="macos", harness=HARNESS,
                 settings=None, capabilities=None, guard_api=None):
        directory = self.root / name
        self.identities[directory] = {
            "schema_version": 1, "run_id": "500", "run_attempt": attempt, "platform": platform, "base_sha": base,
            "head_sha": head, "harness_hash": harness, "settings": SETTINGS if settings is None else settings,
            "flag_metrics_version": flags.FLAG_METRICS_VERSION if version is None else version, "sets": [],
            "capabilities": CAPABILITIES if capabilities is None else capabilities, "guard_api": guard_api}
        self.save(directory)
        return directory

    def save(self, artifact):
        write_json(artifact / "run-identity.json", self.identities[artifact])

    def entry(self, artifact, label, dataset):
        """The artifact's inventory entry for one set, created empty when it has none yet."""
        for entry in self.identities[artifact]["sets"]:
            if (entry["label"], entry["dataset"]) == (label, dataset):
                return entry
        entry = {"label": label, "dataset": dataset, "base": {"status": "", "accepted": []},
                 "head": {"status": "", "accepted": []}}
        self.identities[artifact]["sets"].append(entry)
        return entry

    def run(self, artifact, scenario, variant, index, side, phases, *, kind="valid", dataset="timed",
            classification="same", accepted=None, result_fields=None, outcome_fields=None, classification_side=None):
        """One attempt. `classification` is its final kind (`same` as the outcome's) or None for no file;
        `accepted` lists it in the inventory (by default exactly when the final kind is valid)."""
        directory = artifact / "runs" / f"{scenario}-{variant}" / dataset / f"{index:02d}-{side}"
        write_json(directory / "outcome.json", {"kind": kind, "side": side, "scenario": scenario, "variant": variant,
                                                "exit_code": 0, **(outcome_fields or {})})
        final = kind if classification == "same" else classification
        if classification is not None:
            write_json(directory / "classification.json",
                       {"side": classification_side or side, "kind": final, "reasons": []})
        # A result that passes perf-compare's own validator, so each test breaks exactly one thing.
        result = {"schema_version": 1, "harness_hash": HARNESS, "status": "valid", "exit_code": 0,
                  "scenario": scenario, "variant": variant, "managed": True, "short": True,
                  "frame_counters": "on" if dataset == "counters" else "unsupported",
                  "grid": {"columns": 250, "rows": 70}, "phases": phases, "latency": None, "throughput": None,
                  "uncover_ms": None, "scrollback_rows_retained": None,
                  "checkpoints": [{"index": 0, "label": "end", "unix_s": 70.0, "footprint_file": None}],
                  "finish_session_settled": True, "notes": [], "presenter": dict(MACOS_PRESENTER)}
        result.update(result_fields or {})
        write_json(directory / "scratch" / "result.json", result)
        entry = self.entry(artifact, f"{scenario}/{variant}", dataset)
        if final == "valid" if accepted is None else accepted:
            entry[side]["accepted"].append(directory.name)
        self.save(artifact)
        return directory

    def side_status(self, artifact, label, dataset, side, status):
        """Mark one side of a set blocked or failed, as the comparison's final inventory records it."""
        self.entry(artifact, label, dataset)[side]["status"] = status
        self.save(artifact)


class PerfFlagsTests(unittest.TestCase):
    def setUp(self):
        if flags is None:
            self.fail(f"perf-flags.py cannot be loaded: {IMPORT_PROBLEM}")
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.first = ArtifactTree(Path(self.temporary.name) / "first")
        self.second = ArtifactTree(Path(self.temporary.name) / "second")
        self.cases = 0

    def startup_attempt(self, dataset="timed"):
        """Replay actual encoded files under the capabilities of the startup schema fixture."""
        from perf_result_tests import startup_external, startup_result
        result = startup_result()
        result.update(laps=dataset == "laps", alloc_counting=dataset == "alloc")
        outcome = dict(startup_external(), kind="valid", side="head", scenario="S1", variant="startup", exit_code=0)
        identity = dict(settings=SETTINGS, harness_hash=result["harness_hash"], platform="macos",
                        capabilities=dict.fromkeys(CAPABILITIES))

        def replay(duplicate=None):
            files = {"outcome.json": json.dumps(outcome).encode(), "scratch/result.json": json.dumps(result).encode()}
            if duplicate:
                # Identical duplicate values keep the rest of the record valid under a last-key-wins reader.
                key = b'"harness_pid": 900'
                self.assertIn(key, files[duplicate])
                files[duplicate] = files[duplicate].replace(key, key + b", " + key, 1)
            return flags._accepted_result("attempt", identity, "S1/startup", dataset, "head", files)

        return result, outcome, replay

    def test_startup_replay_rejects_duplicate_keys_in_either_file(self):
        result, _, replay = self.startup_attempt()
        self.assertEqual(replay(), result)
        for filename in ("outcome.json", "scratch/result.json"):
            with self.subTest(filename=filename), self.assertRaisesRegex(flags.NotComparable, "duplicate field"):
                replay(filename)

    def test_startup_replay_requires_the_exact_instrumentation_for_each_set(self):
        for dataset in ("timed", "laps", "alloc"):
            result, _, replay = self.startup_attempt(dataset)
            self.assertEqual(replay(), result)
            for field in ("laps", "alloc_counting"):
                original = result[field]
                for wrong in (not original, int(original), None):
                    with self.subTest(dataset=dataset, field=field, wrong=wrong):
                        result[field] = wrong
                        with self.assertRaisesRegex(flags.NotComparable, "wrong startup instrumentation"):
                            replay()
                result[field] = original

    def test_startup_replay_binds_process_and_visibility_to_the_native_trace(self):
        result, outcome, replay = self.startup_attempt()
        self.assertEqual(replay(), result)
        outcome["harness_pid"] += 1
        with self.assertRaisesRegex(flags.NotComparable, "invalid startup process identity"):
            replay()
        outcome["harness_pid"] = result["harness_pid"]
        outcome["visible_unix_ns"]["8"] = result["startup"]["origin_unix_ns"]
        with self.assertRaisesRegex(flags.NotComparable, "missing or stale startup window observation"):
            replay()

    def fresh_tree(self):
        """A new empty run directory, for a subtest that must not see another's artifacts."""
        self.cases += 1
        return ArtifactTree(Path(self.temporary.name) / f"case-{self.cases}")

    def late_image(self, tree, artifact, head_ms=90.0):
        tree.run(artifact, "S11", "release", 1, "base", [transition(40.0)])
        return tree.run(artifact, "S11", "release", 2, "head", [transition(head_ms)])

    def compare(self, allow_different_heads=False):
        return flags.compare_runs(flags.load_run(self.first.root), flags.load_run(self.second.root),
                                  allow_different_heads=allow_different_heads)

    def completion_checks(self, tree):
        checks = flags.load_run(tree.root).checks
        return [(check.base_samples, check.head_samples, check.head_value)
                for key, check in checks.items() if key[4] == "completion"]

    def linux_artifact(self, tree, attempt=1):
        """One Linux shard. X may reuse a window number, but each process has its own identity."""
        artifact = tree.artifact(f"linux-{attempt}", platform="linux", attempt=attempt)
        write_json(artifact / "linux-display.json", dict(display=":91", xvfb_pid=101, wm_pid=102, icd=linux.ICD,
                                                          versions={"xvfb": "1.2"}, settled=True, problems=[]))
        for scenario_index, scenario in enumerate(("S2", "S3", "S7")):
            for index, side in enumerate(("base", "head", "head", "base"), 1):
                pid = 200 + scenario_index * 10 + index
                result = linux.linux_result(scenario, pid=pid)
                result["harness_hash"] = HARNESS
                outcome = dict(harness_pid=pid, renderer=linux.RENDERER, status="PASS", reasons=[], focus_problems=[],
                               watcher_problems=[], schema_problems=[])
                directory = tree.run(artifact, scenario, "default", index, side, result["phases"],
                                     outcome_fields=outcome, result_fields=result)
                window = result["linux"]["window"]
                write_json(directory / "scratch/linux-window.json", window)
                for mark in ("go", "end"):
                    write_json(directory / f"scratch/linux-{mark}.json", dict(pid=pid, xid=window["xid"],
                               monotonic_ns=result["linux"][mark + "_ns"]))
                sample = dict(start_ns=110, end_ns=140, pid=pid, xid=window["xid"], error=None)
                write_json(directory / "linux-focus.json", {"samples": [sample]})
                write_json(directory / "cleanup.json", dict(settled=True, survivors=[], problems=[]))
        return artifact

    def test_linux_only_loads_complete_evidence_and_replays_each_companion(self):
        # Every accepted run needs each independent record, without imposing any on macOS or Windows.
        artifact = self.linux_artifact(self.first)
        for platform in ("macos", "windows"):
            self.late_image(self.first, self.first.artifact(platform, platform=platform))
        self.assertEqual(set(flags.load_run(self.first.root).settings), {"macos", "windows", "linux"})
        directory = artifact / "runs/S3-default/timed/01-base"
        for record in [artifact / "linux-display.json", *(directory / name for name in (
                "linux-focus.json", "cleanup.json", "scratch/linux-window.json", "scratch/linux-go.json",
                "scratch/linux-end.json", "outcome.json", "classification.json", "scratch/result.json"))]:
            saved = record.read_bytes()
            for invalid in (None, b"[]", b"{"):
                with self.subTest(record=record.name, invalid=invalid):
                    if invalid is None:
                        record.unlink()
                    else:
                        record.write_bytes(invalid)
                    with self.assertRaises(flags.NotComparable):
                        flags.load_evidence(self.first.root)
                record.write_bytes(saved)
        self.assertEqual(flags.VALIDATOR_PLATFORMS.get("linux"), "linux")

    def test_linux_rejects_contradictory_companions_and_reused_attempts(self):
        # Even a self-declared valid classification cannot override a mismatched process, display or receipt.
        artifact = self.linux_artifact(self.first)
        directory = artifact / "runs/S3-default/timed/01-base"
        sample = dict(start_ns=110, end_ns=140, pid=211, xid=456, error=None)
        for name, changes in (
                ("linux-display.json", (dict(display=":92"), dict(xvfb_pid=True), dict(wm_pid=101), dict(icd="bad"),
                                        dict(versions={}), dict(versions={"xvfb": 1}), dict(settled=1), dict(problems=["exit"]))),
                ("linux-focus.json", (dict(samples=[]), dict(samples=[dict(sample, start_ns=90)]),
                                      dict(samples=[dict(sample, xid=455)]), dict(samples=[dict(sample, pid=212)]),
                                      dict(samples=[sample, dict(sample, start_ns=80, end_ns=101, error="failed")]),
                                      dict(samples=[sample, dict(sample, start_ns=499, end_ns=510, xid=455)]))),
                ("cleanup.json", (dict(survivors=[123]), dict(settled=False), dict(problems=["failed"]))),
                ("scratch/linux-window.json", (dict(display=":90"), dict(pid=212), dict(xid=456.0))),
                ("scratch/linux-go.json", (dict(pid=212), dict(xid=455), dict(monotonic_ns=100.0))),
                ("scratch/linux-end.json", (dict(pid=212), dict(xid=455), dict(monotonic_ns=499))),
                ("outcome.json", (dict(harness_pid=212), dict(renderer=None), dict(renderer=dict(linux.RENDERER, driver="Mesa")),
                                  dict(status="FAIL"), dict(focus_problems=["focus"]), dict(watcher_problems=["session"]),
                                  dict(schema_problems=["bad"]), dict(reasons=["invalid"]))),
                ("classification.json", (dict(reasons=["focus"]),)),
                ("scratch/result.json", (dict(harness_pid=212), dict(grid=dict(cols=81, rows=25)),
                                         dict(presenter=dict(linux.linux_result()["presenter"], software_render_mode="off")),
                                         dict(monitor=dict(name="other", scale_factor=1, refresh_rate_millihertz=None))))):
            record = (artifact if name == "linux-display.json" else directory) / name
            saved = json.loads(record.read_bytes())
            for change in changes:
                with self.subTest(name=name, change=change):
                    write_json(record, {**saved, **change})
                    with self.assertRaises(flags.NotComparable):
                        flags.load_evidence(self.first.root)
            write_json(record, saved)
        shutil.copytree(directory, directory.parent / "04-base", dirs_exist_ok=True)
        with self.assertRaises(flags.NotComparable):
            flags.load_evidence(self.first.root)

    def test_linux_rerun_needs_its_own_identity_and_cannot_hide_under_another_platform(self):
        # A failed rerun can leave a display receipt but no inventory. Do not revive the successful first run.
        self.linux_artifact(self.first)
        rerun = self.linux_artifact(self.first, attempt=2)
        self.assertTrue(all(found.artifact == rerun for found in flags.load_evidence(self.first.root).sets.values()))
        for platform in ("macos", "windows", "Linux", None):
            with self.subTest(platform=platform):
                if platform is None:
                    (rerun / "run-identity.json").unlink()
                else:
                    self.first.identities[rerun]["platform"] = platform
                    self.first.save(rerun)
                with self.assertRaises(flags.NotComparable):
                    flags.load_evidence(self.first.root)

    def test_linux_attempt_numbers_are_unique_and_a_display_process_is_not_the_harness(self):
        # A set numbers attempts across sides. Neither the display server nor its WM can be the measured harness.
        artifact = self.linux_artifact(self.first)
        record = artifact / "linux-display.json"
        display = json.loads(record.read_bytes())
        write_json(record, dict(display, wm_pid=201))
        with self.subTest(reason="pid"), self.assertRaises(flags.NotComparable):
            flags.load_evidence(self.first.root)
        write_json(record, display)
        directory = artifact / "runs/S2-default/timed"
        (directory / "02-head").rename(directory / "01-head")
        self.first.identities[artifact]["sets"][0]["head"]["accepted"][0] = "01-head"
        self.first.save(artifact)
        with self.subTest(reason="number"), self.assertRaises(flags.NotComparable):
            flags.load_evidence(self.first.root)

    def test_linux_evidence_binds_the_identity_and_attempt_files_without_aliases(self):
        # An identity link cannot borrow another shard's trusted labels. Scratch inputs must also be regular files.
        artifact = self.linux_artifact(self.first)
        directory = artifact / "runs/S2-default/timed/01-base"
        for record in (artifact / "run-identity.json", artifact / "linux-display.json", directory / "linux-focus.json",
                       directory / "cleanup.json", directory / "scratch/linux-go.json"):
            with self.subTest(record=record.name):
                target = record.rename(record.with_suffix(".copy"))
                try:
                    record.symlink_to(target)
                except OSError as error:
                    self.skipTest(f"symbolic links unavailable: {error}")
                try:
                    with self.assertRaises(flags.NotComparable):
                        flags.load_evidence(self.first.root)
                finally:
                    record.unlink()
                    target.rename(record)

    def test_linux_duplicate_copies_must_match_even_when_individually_valid(self):
        # Byte differences in newly required companions count even if they decode to the same object.
        artifact = self.linux_artifact(self.first)
        copy = shutil.copytree(artifact, self.first.root / "copy")
        self.assertEqual(len(flags.load_evidence(self.first.root).sets), 3)
        directory = copy / "runs/S7-default/timed/02-head"
        for record in [copy / "linux-display.json", *(directory / name for name in (
                "linux-focus.json", "cleanup.json", "scratch/linux-window.json", "scratch/linux-go.json",
                "scratch/linux-end.json"))]:
            saved = record.read_bytes()
            with self.subTest(record=record.name):
                record.write_bytes(saved + b" ")
                with self.assertRaises(flags.NotComparable):
                    flags.load_evidence(self.first.root)
            record.write_bytes(saved)

    def test_latest_linux_inventory_must_be_complete_without_borrowing_earlier_runs(self):
        # One shard owns all three timed sets. A partial rerun must not inherit missing sets or accepted runs.
        self.linux_artifact(self.first)
        for issue in ("missing", "blocked", "short", "counters", "extra", "one", "empty", "schema"):
            with self.subTest(issue=issue):
                artifact = self.linux_artifact(self.first, attempt=2)
                identity = self.first.identities[artifact]
                if issue == "missing":
                    identity["sets"].pop()
                    shutil.rmtree(artifact / "runs/S7-default")
                elif issue == "blocked":
                    identity["sets"][0]["head"] = dict(status="failed", accepted=[])
                elif issue in ("short", "counters"):
                    identity["settings"] = dict(SETTINGS, **{issue: issue == "counters"})
                elif issue == "extra":
                    self.first.entry(artifact, "S2/default", "laps")
                elif issue == "one":
                    identity["sets"][0]["head"]["accepted"].pop()
                    shutil.rmtree(artifact / "runs/S2-default/timed/03-head")
                elif issue == "schema":
                    identity["schema_version"] = True
                else:
                    identity["sets"].clear()
                    shutil.rmtree(artifact / "runs")
                self.first.save(artifact)
                with self.assertRaises(flags.NotComparable):
                    flags.load_evidence(self.first.root)
            shutil.rmtree(artifact)

    def test_flags_split_into_both_runs_one_run_and_missing_evidence(self):
        # A flag in both runs, a flag in one run whose other run checked it unflagged, and a flag whose other run
        # has no such check: the last is missing evidence, never a valid unflagged result.
        first = self.first.artifact("perf-macos-a")
        self.late_image(self.first, first)
        self.first.run(first, "S2", "default", 1, "base", [sustained(120)])
        self.first.run(first, "S2", "default", 2, "head", [sustained(60)])
        self.first.run(first, "S10", "default", 1, "base", [sustained(120)])
        self.first.run(first, "S10", "default", 2, "head", [sustained(60)])
        second = self.second.artifact("perf-macos-b")
        self.late_image(self.second, second)
        self.second.run(second, "S2", "default", 1, "base", [sustained(120)])
        self.second.run(second, "S2", "default", 2, "head", [sustained(120)])
        split = self.compare()
        keys = {name: {(key[1], key[4]) for key in split[name]} for name in ("both", "one", "missing")}
        self.assertEqual(keys["both"], {("S11/release", "completion")})
        self.assertEqual(keys["one"], {("S2/default", "fps")})
        self.assertEqual(keys["missing"], {("S10/default", "fps")})
        self.assertEqual(split["one"][next(iter(split["one"]))], ("flagged", "not flagged"))
        self.assertEqual(split["missing"][next(iter(split["missing"]))], ("flagged", "not checked"))

    def test_different_heads_are_refused_unless_allowed_and_then_listed_side_by_side(self):
        # Flags of different heads are not the same claim, so the split is refused by default.
        self.late_image(self.first, self.first.artifact("perf-macos-a"))
        self.late_image(self.second, self.second.artifact("perf-macos-b", head=OTHER_HEAD, base=OTHER_BASE))
        with self.assertRaises(flags.NotComparable):
            self.compare()
        listed = self.compare(allow_different_heads=True)
        self.assertEqual(set(listed), {"side_by_side"})
        self.assertEqual([len(run_flags) for run_flags in listed["side_by_side"]], [1, 1])
        printed = io.StringIO()
        with contextlib.redirect_stdout(printed), contextlib.redirect_stderr(io.StringIO()):
            code = flags.main([str(self.first.root), str(self.second.root)])
        self.assertEqual(code, flags.EXIT_NOT_COMPARABLE)

    def test_incompatible_metric_versions_and_inconsistent_runs_are_refused(self):
        # A run whose flag metrics differ, or whose artifacts name different heads, cannot be compared.
        self.late_image(self.first, self.first.artifact("perf-macos-a"))
        self.late_image(self.second, self.second.artifact("perf-macos-b", version=flags.FLAG_METRICS_VERSION + 1))
        with self.assertRaises(flags.NotComparable):
            self.compare()
        self.late_image(self.first, self.first.artifact("perf-windows-a", head=OTHER_HEAD, platform="windows"))
        with self.assertRaises(flags.NotComparable):
            flags.load_run(self.first.root)

    def test_an_unsupported_metric_version_is_refused_even_when_both_runs_declare_it(self):
        # Two runs that agree on a version this script does not implement still cannot be read by its rules.
        for tree in (self.first, self.second):
            self.late_image(tree, tree.artifact("perf-macos", version=999))
        with self.assertRaises(flags.NotComparable):
            self.compare()

    def test_a_same_head_comparison_needs_the_same_base_harness_and_settings(self):
        # Same-head runs measured against different bases, by different harnesses or with different dataset
        # settings are not repeats of one comparison, so their flags are not split.
        variants = {"base": {"base": OTHER_BASE}, "harness": {"harness": "cd" * 32},
                    "settings": {"settings": dict(SETTINGS, short=False)}}
        for name, changes in variants.items():
            with self.subTest(differs=name):
                first, second = self.fresh_tree(), self.fresh_tree()
                self.late_image(first, first.artifact("perf-macos"))
                artifact = second.artifact("perf-macos", **changes)
                result_fields = {"harness_hash": changes["harness"]} if "harness" in changes else {}
                result_fields.update({"short": False} if "settings" in changes else {})
                second.run(artifact, "S11", "release", 1, "base", [transition(40.0)], result_fields=result_fields)
                second.run(artifact, "S11", "release", 2, "head", [transition(90.0)], result_fields=result_fields)
                with self.assertRaises(flags.NotComparable):
                    flags.compare_runs(flags.load_run(first.root), flags.load_run(second.root))

    def test_allowing_different_heads_never_waives_the_metric_contract(self):
        # Different heads may be listed side by side, but only under the same flag metrics and dataset settings.
        self.late_image(self.first, self.first.artifact("perf-macos-a"))
        artifact = self.second.artifact("perf-macos-b", head=OTHER_HEAD, settings=dict(SETTINGS, short=False))
        self.second.run(artifact, "S11", "release", 1, "base", [transition(40.0)], result_fields={"short": False})
        self.second.run(artifact, "S11", "release", 2, "head", [transition(90.0)], result_fields={"short": False})
        with self.assertRaises(flags.NotComparable):
            self.compare(allow_different_heads=True)

    def test_identities_and_settings_are_typed_and_agree_within_a_platform(self):
        # An untyped setting or head, or two artifacts of one platform with different settings, is refused before
        # any flag is computed.
        broken = {"untyped counters": {"settings": dict(SETTINGS, counters="yes")},
                  "settings without features": {"settings": {"short": True, "counters": False}},
                  "short head": {"head": "123"}}
        for name, changes in broken.items():
            with self.subTest(identity=name):
                tree = self.fresh_tree()
                self.late_image(tree, tree.artifact("perf-macos", **changes))
                with self.assertRaises(flags.NotComparable):
                    flags.load_run(tree.root)
        tree = self.fresh_tree()
        self.late_image(tree, tree.artifact("perf-macos-a"))
        tree.artifact("perf-macos-b", settings=dict(SETTINGS, counters=True))
        with self.assertRaises(flags.NotComparable):
            flags.load_run(tree.root)

    def test_duplicate_artifacts_and_superseded_attempts_count_once(self):
        # The same artifact downloaded twice contributes its runs once; a rerun attempt replaces the earlier one.
        first = self.first.artifact("perf-macos-a")
        self.late_image(self.first, first)
        shutil.copytree(first, self.first.root / "perf-macos-a-copy")
        self.assertEqual(self.completion_checks(self.first), [(1, 1, 90.0)])
        rerun = self.first.artifact("perf-macos-a-attempt2", attempt=2)
        self.late_image(self.first, rerun, head_ms=30.0)
        self.assertEqual(self.completion_checks(self.first), [(1, 1, 30.0)])
        # Two copies of one attempt whose inventories disagree are not a duplicate, and are refused.
        tree = self.fresh_tree()
        artifact = tree.artifact("perf-macos-a")
        self.late_image(tree, artifact)
        copy = tree.root / "perf-macos-a-copy"
        shutil.copytree(artifact, copy)
        identity = json.loads((copy / "run-identity.json").read_text(encoding="utf-8"))
        identity["sets"][0]["head"]["accepted"] = []
        write_json(copy / "run-identity.json", identity)
        with self.assertRaises(flags.NotComparable):
            flags.load_run(tree.root)

    def test_a_rerun_that_accepted_nothing_leaves_the_evidence_missing(self):
        # The rerun's inventory replaces the earlier attempt's even when it accepted no run: its values are
        # missing, never the superseded measurements.
        self.late_image(self.first, self.first.artifact("perf-macos-a"))
        rerun = self.first.artifact("perf-macos-a-attempt2", attempt=2)
        self.first.run(rerun, "S11", "release", 1, "base", [transition(40.0)], kind="focus")
        self.first.run(rerun, "S11", "release", 2, "head", [transition(90.0)], kind="focus")
        self.assertEqual(self.completion_checks(self.first), [])

    def test_every_set_on_disk_needs_its_inventory_entry(self):
        # A rerun whose identity leaves out a set it ran cannot fall back to the superseded attempt's values: an
        # attempt directory of a set the inventory does not list is refused. A set listed blocked on both sides
        # that never created a directory still loads.
        tree = self.fresh_tree()
        self.late_image(tree, tree.artifact("perf-macos-a"))
        rerun = tree.artifact("perf-macos-a-attempt2", attempt=2)
        tree.run(rerun, "S11", "release", 1, "base", [transition(40.0)], kind="focus")
        tree.run(rerun, "S11", "release", 2, "head", [transition(90.0)], kind="focus")
        tree.identities[rerun]["sets"].clear()
        tree.save(rerun)
        self.assert_refused(tree, "a physical set missing from its inventory")
        # A set is its label and its dataset: a listed timed set does not explain a counters directory beside it.
        tree = self.fresh_tree()
        artifact = tree.artifact("perf-macos")
        self.late_image(tree, artifact)
        tree.run(artifact, "S11", "release", 3, "head", [transition(90.0)], dataset="counters", kind="focus")
        tree.identities[artifact]["sets"] = [entry for entry in tree.identities[artifact]["sets"]
                                             if entry["dataset"] == "timed"]
        tree.save(artifact)
        self.assert_refused(tree, "a dataset directory its inventory does not list")
        tree = self.fresh_tree()
        artifact = tree.artifact("perf-macos")
        self.late_image(tree, artifact)
        tree.entry(artifact, "S2/default", "timed")
        for side_name in ("base", "head"):
            tree.side_status(artifact, "S2/default", "timed", side_name, "the harness did not build")
        self.assertEqual(self.completion_checks(tree), [(1, 1, 90.0)])

    def test_a_side_that_failed_contributes_none_of_its_valid_attempts(self):
        # A side the comparison ended failed or blocked discards its valid attempts, even with their files present;
        # an inventory that both fails a side and accepts its runs is refused.
        artifact = self.first.artifact("perf-macos-a")
        self.late_image(self.first, artifact)
        self.first.entry(artifact, "S11/release", "timed")["head"]["accepted"].clear()
        self.first.side_status(artifact, "S11/release", "timed", "head", "no 1 valid runs after 3 retries")
        self.assertEqual(self.completion_checks(self.first), [])
        tree = self.fresh_tree()
        artifact = tree.artifact("perf-macos")
        self.late_image(tree, artifact)
        tree.side_status(artifact, "S11/release", "timed", "head", "no 1 valid runs after 3 retries")
        with self.assertRaises(flags.NotComparable):
            flags.load_run(tree.root)

    def test_an_accepted_execution_must_carry_matching_accepted_evidence(self):
        # Each accepted attempt is bound to its final classification, outcome and result: any of them naming
        # another run, side, status, mode, dataset or a broken phase schema is refused, never counted or skipped.
        cases = {
            "result status": {"result_fields": {"status": "invalid"}},
            "result scenario": {"result_fields": {"scenario": "S2"}},
            "result variant": {"result_fields": {"variant": "default"}},
            "unmanaged result": {"result_fields": {"managed": False}},
            "managed as a number": {"result_fields": {"managed": 1}},
            "result length": {"result_fields": {"short": False}},
            "counter gate on a timed run": {"result_fields": {"frame_counters": "on"}},
            "another harness": {"result_fields": {"harness_hash": "cd" * 32}},
            "phase schema": {"result_fields": {"phases": [dict(transition(90.0), completion_ms=-1.0)]}},
            "classification side": {"classification_side": "base"},
            "no classification": {"classification": None, "accepted": True},
            "classified focus": {"classification": "focus", "accepted": True},
            "outcome focus": {"kind": "focus", "classification": "valid", "accepted": True},
            "outcome scenario": {"outcome_fields": {"scenario": "S2"}},
        }
        for name, changes in cases.items():
            with self.subTest(evidence=name):
                tree = self.fresh_tree()
                artifact = tree.artifact("perf-macos")
                tree.run(artifact, "S11", "release", 1, "base", [transition(40.0)])
                tree.run(artifact, "S11", "release", 2, "head", [transition(90.0)], **changes)
                with self.assertRaises(flags.NotComparable):
                    flags.load_run(tree.root)
        tree = self.fresh_tree()
        artifact = tree.artifact("perf-macos")
        self.late_image(tree, artifact)
        tree.entry(artifact, "S11/release", "timed")["head"]["accepted"].append("09-head")
        tree.save(artifact)
        with self.subTest(evidence="accepted attempt without files"), self.assertRaises(flags.NotComparable):
            flags.load_run(tree.root)

    def test_attempts_the_comparison_rejected_contribute_nothing(self):
        # An attempt whose final classification is not valid is not evidence, whatever its result says.
        artifact = self.first.artifact("perf-macos-a")
        self.late_image(self.first, artifact)
        self.first.run(artifact, "S11", "release", 4, "head", [transition(5000.0)], kind="focus")
        self.assertEqual(self.completion_checks(self.first), [(1, 1, 90.0)])

    def assert_refused(self, tree, why):
        """`tree` loads as not comparable, and main exits 2 for it rather than raising."""
        try:
            with self.assertRaises(flags.NotComparable, msg=why):
                flags.load_run(tree.root)
            with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                code = flags.main([str(tree.root), str(tree.root)])
        except Exception as error:  # noqa: BLE001 - any other exception is the failure under test
            # When: the loader raised something other than NotComparable, malformed evidence escaped as a crash.
            self.fail(f"{why}: {type(error).__name__}: {error}")
        self.assertEqual(code, flags.EXIT_NOT_COMPARABLE, why)

    def test_the_inventory_must_equal_the_valid_attempts_on_disk(self):
        # A healthy side's accepted list is exactly the attempts whose final classification is valid: an omitted
        # valid attempt, an alias of another attempt, or one that escapes the artifact is refused.
        tree = self.fresh_tree()
        artifact = tree.artifact("perf-macos")
        self.late_image(tree, artifact)
        tree.run(artifact, "S11", "release", 3, "head", [transition(100.0)], accepted=False)
        self.assert_refused(tree, "a valid attempt left out of the inventory")
        tree = self.fresh_tree()
        artifact = tree.artifact("perf-macos")
        real = self.late_image(tree, artifact, head_ms=10.0)
        tree.run(artifact, "S11", "release", 3, "head", [transition(100.0)])
        (real.parent / "04-head").symlink_to(real, target_is_directory=True)
        tree.entry(artifact, "S11/release", "timed")["head"]["accepted"].append("04-head")
        tree.save(artifact)
        self.assert_refused(tree, "an alias of another attempt")
        tree = self.fresh_tree()
        artifact = tree.artifact("perf-macos")
        self.late_image(tree, artifact)
        outside = self.fresh_tree()
        elsewhere = outside.run(outside.artifact("elsewhere"), "S11", "release", 9, "head", [transition(1.0)])
        (artifact / "runs" / "S11-release" / "timed" / "05-head").symlink_to(elsewhere, target_is_directory=True)
        tree.entry(artifact, "S11/release", "timed")["head"]["accepted"].append("05-head")
        tree.save(artifact)
        self.assert_refused(tree, "an attempt outside the artifact")
        tree = self.fresh_tree()
        artifact = tree.artifact("perf-macos")
        head = self.late_image(tree, artifact)
        (head / "scratch" / "result.json").unlink()
        (head / "scratch" / "result.json").symlink_to(head.parent / "01-base" / "scratch" / "result.json")
        self.assert_refused(tree, "a result linked from another attempt")

    def test_conflicting_duplicates_are_refused_whatever_their_order(self):
        # Two copies of one attempt whose evidence differs are not a duplicate, whichever name sorts first.
        for copy_name in ("000-copy", "z-copy"):
            with self.subTest(copy=copy_name):
                tree = self.fresh_tree()
                artifact = tree.artifact("perf-macos-a")
                self.late_image(tree, artifact)
                copy = tree.root / copy_name
                shutil.copytree(artifact, copy)
                result_path = copy / "runs" / "S11-release" / "timed" / "02-head" / "scratch" / "result.json"
                result = json.loads(result_path.read_text(encoding="utf-8"))
                result["phases"][0]["completion_ms"] = 10.0
                write_json(result_path, result)
                self.assert_refused(tree, f"a conflicting copy named {copy_name}")

    def test_an_accepted_result_must_pass_the_full_result_schema(self):
        # The loader validates each accepted result as perf-compare does, under the harness's capabilities;
        # malformed evidence is refused with exit 2, never read and never a traceback.
        cases = {
            "unknown counter state": {"result_fields": {"frame_counters": "banana"}},
            "another schema version": {"result_fields": {"schema_version": 999}},
            "a failing exit": {"result_fields": {"exit_code": 4}},
            "untyped dispatches": {"result_fields": {"phases": [dict(transition(90.0), dispatch_ms="bad")]}},
            "untyped start": {"result_fields": {"phases": [dict(transition(90.0), start_unix_s="bad")]}},
            "a null phase": {"result_fields": {"phases": [transition(90.0), None]}},
            "a process that did not exit 0": {"outcome_fields": {"exit_code": 4}},
        }
        for name, changes in cases.items():
            with self.subTest(evidence=name):
                tree = self.fresh_tree()
                artifact = tree.artifact("perf-macos")
                tree.run(artifact, "S11", "release", 1, "base", [transition(40.0)])
                tree.run(artifact, "S11", "release", 2, "head", [transition(90.0)], **changes)
                self.assert_refused(tree, name)
        with self.subTest(evidence="kinds without the capability"):
            tree = self.fresh_tree()
            self.late_image(tree, tree.artifact("perf-macos",
                                                capabilities=dict(CAPABILITIES, phase_kinds=None)))
            self.assert_refused(tree, "kinded phases from a harness that declares none")
        with self.subTest(evidence="attribution without the capability"):
            tree = self.fresh_tree()
            artifact = tree.artifact("perf-macos")
            tree.run(artifact, "S11", "release", 1, "base", [transition(40.0)])
            unavailable = {"state": "unavailable", "reason": "api-disabled"}
            tree.run(artifact, "S11", "release", 2, "head", [dict(transition(90.0), s10_attribution=unavailable)])
            self.assert_refused(tree, "an attribution record from a harness that declares none")
        with self.subTest(evidence="attribution capability without the recorded build"):
            # Under a declared schema the validator runs as perf-compare does: the result must say whether its
            # build calls the attribution API.
            tree = self.fresh_tree()
            artifact = tree.artifact("perf-macos", capabilities=dict(CAPABILITIES, s10_attribution=1))
            tree.run(artifact, "S11", "release", 1, "base", [transition(40.0)])
            tree.run(artifact, "S11", "release", 2, "head", [transition(90.0)])
            self.assert_refused(tree, "a result with no s10_attribution_api under the declared schema")
        # An S2/default result under the declared echo-timeline schema: a credited sample whose timeline is an
        # unavailable object is accepted; the same sample with a null timeline, or a timeline from a harness that
        # declares none, is refused.
        unavailable = {key: None for key in flags.compare.TIMELINE_KEYS}
        unavailable.update(schema=1, availability="unavailable", unavailable_reason="cfg-off")

        def timeline_latency(echo_timeline, coverage):
            sample = {"inject_unix_s": 1.0, "latency_ms": 8.0, "attributed": True, "reason": "credited",
                      "split": None, "split_reason": "unsupported", "echo_timeline": echo_timeline}
            return {"samples": [sample], "attributed": 1, "total": 1, "coverage": 1.0, "split_schema": 1,
                    "split_count": 0, "split_reasons": {"unsupported": 1}, "split_coverage": 0.0,
                    "echo_timeline_coverage": coverage}

        declared = dict(CAPABILITIES, echo_timeline_schema=1)
        honest = timeline_latency(unavailable, flags.compare.timeline_coverage([unavailable]))
        for name, capabilities, latency, refused in (
                ("an unavailable timeline under the declared schema", declared, honest, False),
                ("a credited S2 sample with no timeline object", declared, timeline_latency(None, None), True),
                ("a timeline from a harness that declares none", CAPABILITIES, honest, True)):
            with self.subTest(evidence=name):
                tree = self.fresh_tree()
                artifact = tree.artifact("perf-macos", capabilities=capabilities)
                for index, side in ((1, "base"), (2, "head")):
                    tree.run(artifact, "S2", "default", index, side, [sustained(120)],
                             result_fields={"latency": latency})
                if refused:
                    self.assert_refused(tree, name)
                else:
                    flags.load_run(tree.root)
        # Without the split schema the latency is the legacy shape; a timeline then needs its own declaration, and
        # that declaration needs the split schema it depends on.
        legacy_sample = {"inject_unix_s": 1.0, "latency_ms": 8.0, "attributed": True, "reason": "credited",
                         "echo_timeline": unavailable}
        legacy_latency = {"samples": [legacy_sample], "attributed": 1, "total": 1, "coverage": 1.0,
                          "echo_timeline_coverage": flags.compare.timeline_coverage([unavailable])}
        undeclared = dict(CAPABILITIES, latency_split_schema=None, phase_kinds=None)
        # The identity alone is refused: the timeline schema extends the split schema it is declared without.
        self.assertEqual(flags._capabilities_problem(dict(undeclared, echo_timeline_schema=1)),
                         "capability echo_timeline_schema is declared without latency_split_schema")
        self.assertIsNone(flags._capabilities_problem(dict(CAPABILITIES, echo_timeline_schema=1)))
        for name, capabilities in (
                ("a timeline declared without the split schema", dict(undeclared, echo_timeline_schema=1)),
                ("a timeline from a harness that declares neither", undeclared)):
            with self.subTest(evidence=name):
                tree = self.fresh_tree()
                artifact = tree.artifact("perf-macos", capabilities=capabilities)
                for index, side in ((1, "base"), (2, "head")):
                    phase = {key: value for key, value in sustained(120).items()
                             if key not in ("kind", "first_present_ms", "last_present_ms", "first_present_seq",
                                            "last_present_seq", "nonpresenting_redraws")}
                    tree.run(artifact, "S2", "default", index, side, [phase], result_fields={"latency": legacy_latency})
                self.assert_refused(tree, name)
        # An unrepresentable instant through the artifact reader: the chain form with a valid split is accepted;
        # readiness without the split, with or without a flood interval, and a publication flag are refused.
        readiness = {"outcome": "native_request", "loop_seq": 4, "site": "output_service"}
        late = {key: None for key in flags.compare.TIMELINE_KEYS}
        late.update(schema=1, availability="recorded", overflow=False, read_stamp="stamped", ordering="clock-order",
                    ordering_reason="unrepresentable-instant", readiness=readiness, credited_dispatch_seq=3,
                    admission="fallback", permit_identity="none", tick_qualified=False, token=7, window=1, pane=2)
        split = {"input_to_parse_ms": 2.0, "parse_to_publication_ms": 3.0, "publication_to_present_ms": 5.0,
                 "delivery_lag_us": 40.0, "delivery": "sent", "coalesced": False, "sync_open": False,
                 "echo_generation": 3}

        def split_timeline_latency(entry, split_reason):
            sample = {"inject_unix_s": 1.0, "latency_ms": 10.0, "attributed": True, "reason": "credited",
                      "split": split if split_reason == "split" else None, "split_reason": split_reason,
                      "echo_timeline": entry}
            return {"samples": [sample], "attributed": 1, "total": 1, "coverage": 1.0, "split_schema": 1,
                    "split_count": int(split_reason == "split"), "split_reasons": {split_reason: 1},
                    "split_coverage": float(split_reason == "split"),
                    "echo_timeline_coverage": flags.compare.timeline_coverage([entry])}

        for name, entry, split_reason, refused in (
                ("a late unrepresentable instant with its split", late, "split", False),
                ("readiness without the split", late, "pane-not-shown", True),
                ("readiness and a flood interval without the split", dict(late, flood_services=4, m3_complete=True),
                 "pane-not-shown", True),
                ("a publication flag on an unrepresentable instant", dict(late, ready_before_publication=True),
                 "split", True)):
            with self.subTest(evidence=name):
                tree = self.fresh_tree()
                artifact = tree.artifact("perf-macos", capabilities=declared)
                for index, side in ((1, "base"), (2, "head")):
                    tree.run(artifact, "S2", "default", index, side, [sustained(120)],
                             result_fields={"latency": split_timeline_latency(entry, split_reason)})
                if refused:
                    self.assert_refused(tree, name)
                else:
                    flags.load_run(tree.root)
        with self.subTest(evidence="a capability map missing a known key"):
            tree = self.fresh_tree()
            self.late_image(tree, tree.artifact("perf-macos",
                                                capabilities={"latency_split_schema": 1, "phase_kinds": 1}))
            self.assert_refused(tree, "capabilities without the attribution key")
        with self.subTest(evidence="untyped capabilities"):
            tree = self.fresh_tree()
            self.late_image(tree, tree.artifact("perf-macos", capabilities={"phase_kinds": "yes"}))
            self.assert_refused(tree, "capabilities that are not the known map")
        with self.subTest(evidence="an unsupported capability value"):
            tree = self.fresh_tree()
            self.late_image(tree, tree.artifact("perf-macos",
                                                capabilities=dict(CAPABILITIES, phase_kinds=7)))
            self.assert_refused(tree, "a phase-kinds schema this script cannot validate")

    def test_a_pre_change_identity_still_decodes(self):
        # An unmodified run-identity.json written before guard_correlation_schema existed (four capability keys,
        # no guard_api) decodes with only that key normalized to null; an unknown key or a malformed value is
        # still refused, and so is a map missing any older key.
        fixture = Path(__file__).with_name("perf-flags_prechange_identity_fixture.json")
        raw = json.loads(fixture.read_text(encoding="utf-8"))
        self.assertNotIn("guard_correlation_schema", raw["capabilities"])
        self.assertNotIn("guard_api", raw)
        try:
            identity = flags._identity(fixture)
        except flags.NotComparable as error:
            self.fail(f"an unmodified pre-change identity is refused: {error}")
        self.assertEqual(identity["capabilities"], {**raw["capabilities"], "guard_correlation_schema": None})
        self.assertIsNone(identity["guard_api"])
        for label, capabilities in (("unknown key", dict(raw["capabilities"], future_schema=1)),
                                    ("malformed value", dict(raw["capabilities"], echo_timeline_schema=True)),
                                    ("older key missing", {key: value for key, value in raw["capabilities"].items()
                                                           if key != "echo_timeline_schema"})):
            decoded, problem = flags.decode_capabilities(capabilities)
            self.assertIsNone(decoded, label)
            self.assertIsNotNone(problem, label)

    def test_one_run_records_one_guard_cfg_decision(self):
        # Every artifact of one run shares its decoded guard_api: conflicting decisions are refused whether the
        # artifacts are duplicate copies of one attempt (where the second copy would otherwise be dropped unread)
        # or separate shards, in both filename orders; two legacy identities (no guard_api, read as null) and a
        # genuine cfg-off run recording false throughout are accepted.
        def guard_phase(status):
            return dict(transition(40.0), guard_correlation={
                "status": status, "file": None, "take_seq": None, "bytes": None, "sha256": None,
                "window": {"label": "phase start to counter-end observation", "start_ns": 1, "end_ns": 2}},
                guard_correlation_transport_ns=5)

        def build(decisions, shards, capabilities, legacy=False):
            tree = self.fresh_tree()
            for position, (name, guard_api) in enumerate(decisions):
                artifact = tree.artifact(name, capabilities=capabilities, guard_api=guard_api)
                if legacy:
                    del tree.identities[artifact]["guard_api"]
                    tree.save(artifact)
                label = ("S11", "release") if not shards or position == 0 else ("S9", "default")
                status = "unavailable" if guard_api is False else "gate_off"
                if not shards:
                    status = "unavailable"
                # A legacy harness never wrote the guard fields, so its phases carry none.
                phases = [transition(40.0)] if legacy else [guard_phase(status)]
                for index, side in ((1, "base"), (2, "head")):
                    tree.run(artifact, *label, index, side, phases)
            return tree

        guard = dict(CAPABILITIES, guard_correlation_schema=1)
        for shards in (False, True):
            for order in ((("perf-a", False), ("perf-b", True)), (("perf-a", True), ("perf-b", False))):
                with self.subTest(shards=shards, order=order):
                    self.assert_refused(build(order, shards, guard), f"conflicting guard_api {shards} {order}")
        def accepted(tree, why):
            # A refusal here is the defect under test, so it fails by assertion, never as an error.
            try:
                return flags.load_run(tree.root)
            except flags.NotComparable as error:
                self.fail(f"{why} is refused: {error}")

        with self.subTest(case="legacy identities"):
            loaded = accepted(build((("perf-a", None), ("perf-b", None)), False, CAPABILITIES, legacy=True),
                              "two legacy identities")
            # The run's shared identity carries the decision, so a missing key fails here by assertion.
            self.assertIsNone(loaded.identity.get("guard_api", "not shared"))
        with self.subTest(case="genuine cfg-off run"):
            loaded = accepted(build((("perf-a", False), ("perf-b", False)), True, guard), "a genuine cfg-off run")
            self.assertIs(loaded.identity.get("guard_api", "not shared"), False)

    def test_guard_availability_is_bound_to_the_build(self):
        # The artifact reader applies the live join's availability rule to each accepted result, against the
        # recorded guard_api and the result's counter gate: a mix of classes and a counters-on gate_off are
        # refused; a genuine cfg-off base reading unavailable is accepted; a declared contract without a recorded
        # guard_api is refused rather than inferred from the statuses.
        guard = dict(CAPABILITIES, guard_correlation_schema=1)
        counts, histograms = {}, {}
        sections = {}
        for section, (count_names, histogram_names) in flags.compare.FRAME_COUNTER_FIELDS.items():
            body = {name: 0 for name in count_names}
            for name in histogram_names:
                unit = name.rsplit("_", 1)[1]
                bounds = flags.compare.HISTOGRAM_BOUNDS[unit]
                body[name] = {"unit": unit, "bounds": list(bounds), "counts": [0] * (len(bounds) + 1), "sum_us": 0}
            sections[section] = body

        def phase(status, counters):
            body = dict(transition(40.0), guard_correlation={
                "status": status, "file": None, "take_seq": None, "bytes": None, "sha256": None,
                "window": {"label": "phase start to counter-end observation", "start_ns": 1, "end_ns": 2}},
                guard_correlation_transport_ns=5)
            if counters:
                body["frame_counters"] = sections
            return body

        cases = (
            ("mixed classes", True, "timed", ["gate_off", "unavailable"], True),
            ("counters-on gate_off", True, "counters", ["gate_off"], True),
            ("genuine cfg-off base", False, "timed", ["unavailable"], False),
            ("genuine cfg-off counters", False, "counters", ["unavailable"], False),
            ("gate-off timed run", True, "timed", ["gate_off"], False),
            ("no recorded guard_api", None, "timed", ["unavailable"], True),
        )
        # The shared rule itself: a mix of classes is refused even when nothing decided the run's availability.
        mixed = [phase("gate_off", False)["guard_correlation"], phase("unavailable", False)["guard_correlation"]]
        self.assertIsNotNone(flags.compare.guard_availability_problem(mixed, None))
        self.assertIsNone(flags.compare.guard_availability_problem(mixed[:1], None))
        for label, guard_api, dataset, statuses, refused in cases:
            with self.subTest(case=label):
                tree = self.fresh_tree()
                settings = dict(SETTINGS, counters=dataset == "counters")
                artifact = tree.artifact("perf-macos", capabilities=guard, guard_api=guard_api, settings=settings)
                phases = [phase(status, dataset == "counters") for status in statuses]
                for index, side in ((1, "base"), (2, "head")):
                    tree.run(artifact, "S11", "release", index, side, phases, dataset=dataset)
                if refused:
                    self.assert_refused(tree, label)
                else:
                    flags.load_run(tree.root)

    def test_a_result_the_validator_cannot_read_is_refused_not_raised(self):
        # A result shape the validator itself fails on is malformed evidence: refused with exit 2, never a
        # traceback. The validator is made to fail directly, since no known shape makes it raise today.
        tree = self.fresh_tree()
        self.late_image(tree, tree.artifact("perf-macos"))

        def unreadable(*_args, **_kwargs):
            raise TypeError("unhashable type: 'list'")
        original = flags.compare.validate_result
        flags.compare.validate_result = unreadable
        try:
            self.assert_refused(tree, "a result the validator cannot read")
        finally:
            flags.compare.validate_result = original

    def test_the_report_prints_each_runs_identity_and_the_split(self):
        # The text names both runs' heads, bases and harness hashes, and each section, with exit 0.
        self.late_image(self.first, self.first.artifact("perf-macos-a"))
        self.late_image(self.second, self.second.artifact("perf-macos-b"))
        printed = io.StringIO()
        with contextlib.redirect_stdout(printed):
            code = flags.main([str(self.first.root), str(self.second.root)])
        self.assertEqual(code, 0)
        text = printed.getvalue()
        for expected in (f"head {HEAD}", f"base {BASE}", f"harness {HARNESS}", "Flagged in both runs",
                         "Flagged in one run", "Evidence missing", "macos S11/release timed image completion median"):
            self.assertIn(expected, text)


if __name__ == "__main__":
    unittest.main(verbosity=2)
