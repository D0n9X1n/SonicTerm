"""Run one hosted pane-count shard. Only a complete shard is eligible for offline aggregation."""

from __future__ import annotations

from collections import deque
from contextlib import nullcontext
import json
import os
import re
from pathlib import Path, PurePath, PurePosixPath, PureWindowsPath
import sys

import perf_driver
import perf_execution
import perf_focus
import perf_font_diagnostics
import perf_linux_focus
import perf_scenarios
from perf_guard_release import _require, _unique
import perf_harness_sources
import perf_inventory
import perf_linux_display
import perf_outcomes
import perf_pane_matrix as matrix
import perf_report
import perf_result_schema
import perf_sets
import perf_settings
import perf_signals
import perf_smoke
import perf_watcher


SHARD = "pane-matrix.json"
FEATURE = "perf-presented-echo"
# The native program supplies observations, never the scheduler's identity or cleanup verdict.
OBSERVED = ("schema_version", "cell", "status", "exit_code", "proof_source", "go_ns", "end_ns", "cpu_s",
            "peak_rss_bytes", "foreground", "roles", "samples", "credited", "omitted", "p95_ns", "p99_ns")


def read_object(file: Path) -> dict:
    """Reject missing, nonregular or ambiguous JSON rather than trusting the last repeated field."""
    _require(file.is_file() and not file.is_symlink(), f"missing or unsafe {file}")
    data = json.loads(file.read_text(encoding="utf-8"), object_pairs_hook=_unique)
    _require(isinstance(data, dict), f"{file} is not an object")
    return data


def check_native(raw: dict, cell: str, side: str, digest: str, pid: int | None) -> None:
    """Check native provenance before ordinary outcome classification sees a success."""
    _require(raw.get("cell") == cell and raw.get("managed") is True
             and raw.get("harness_hash") == digest and type(raw.get("harness_pid")) is int
             and raw["harness_pid"] == pid and raw.get("proof_source") == matrix.PROOF_SOURCE[side],
             "wrong matrix cell, managed launch, harness, PID or presentation source")
    reserved = {"identity", "base_sha", "head_sha", "platform", "backend", "run_id", "run_attempt", "side", "sha",
                "slot", "settings", "cleanup", "runs"}
    _require(not reserved.intersection(raw),
             "native result cannot supply scheduler facts")
    _require(all(raw.get(key, False) is False for key in ("short", "counters", "alloc", "alloc_counting", "laps")),
             "unexpected matrix measurement mode")
    _require(isinstance(raw.get("notes", []), list), "invalid notes")
    if "linux" in raw:
        receipt = raw["linux"]
        _require(isinstance(receipt, dict) and all(type(receipt.get(key)) is int and receipt[key] == raw.get(key)
                                                   for key in ("go_ns", "end_ns")), "Linux interval differs")
        _require(not {"samples", "renderer", "xvfb_pid", "wm_pid", "settled", "problems", "icd"}.intersection(receipt),
                 "native result cannot supply the display observer's facts")


def _recorded_path(value: str) -> PurePath:
    """A runner path is evidence, never a file to resolve or open on the aggregation host."""
    _require(isinstance(value, str) and not any(char in value for char in "\0\r\n"), "invalid runner path")
    path = PureWindowsPath(value) if PureWindowsPath(value).is_absolute() else PurePosixPath(value)
    _require(path.is_absolute() and ".." not in path.parts and str(path) == value, "ambiguous runner path")
    return path


def _windows_phase(start: str, end: str, step, build: bool) -> tuple[str, dict]:
    """Verify the actual job command and its original process count, not just eventual settlement."""
    prefix = f"[local-gate] phase=execution policy={step.windows_policy.value} argv="
    suffix = f" env_overrides={json.dumps(step.env)}"
    _require(start.startswith(prefix) and start.endswith(suffix), "wrong Windows execution phase")
    command = json.loads(start[len(prefix):-len(suffix)])
    _require(isinstance(command, list) and command and isinstance(command[0], str)
             and command[1:] == list(step.argv[1:]) and (
                 PureWindowsPath(command[0]).name.lower() == "cargo.exe" if build else command[0] == step.argv[0]),
             "wrong Windows execution command")
    result = re.fullmatch(r"\[local-gate\] phase=execution result=(PASS|CLEANED_NOT_NATURAL) exit=0 custody=(.+)", end)
    _require(result is not None, "missing successful Windows job result")
    status = result[1]
    custody = json.loads(result[2], object_pairs_hook=_unique)
    _require(isinstance(custody, dict) and perf_outcomes.custody_verified(custody), "unverified Windows custody")
    active = perf_outcomes.windows_leftover_processes(custody, deadline_case=False)
    if status == "PASS":
        _require(active == 0 and custody.get("cleanup") == "none", "Windows job did not exit naturally")
    else:
        # Only a reviewed compilation may need the gate to end a lingering linker helper.
        _require(build and active is not None and active >= 0 and custody.get("cleanup") == "terminated",
                 "unexpected forced cleanup")
    return status, custody


def _gate_log(file: Path, step, windows: bool, *, build: bool = False):
    """One gate launch, with both target and outer verdicts for a cfg-scoped build."""
    _require(file.is_file() and not file.is_symlink(), f"missing or unsafe {file}")
    lines = [line for line in file.read_text(encoding="utf-8").splitlines() if line.strip()]
    # Only output between the launch and its verdict belongs to this step. The outer
    # target launcher appends its own footer, never more compiler output.
    start = 5 if windows else 4
    end = len(lines) - 1 - int(build) - int(windows)
    _require(start <= end and not any(line.startswith("[local-gate]") for line in lines[start:end]),
             f"missing or repeated gate records in {file}")
    header = f"[local-gate] step={step.id} evidence={step.evidence} timeout="
    timeout = lines[0].removeprefix(header).removesuffix("s")
    # The target inherits the time remaining on the whole build, not the full outer timeout.
    _require(lines[0] == header + timeout + "s" and re.fullmatch(r"[0-9]+(?:\.[0-9]+)?", timeout)
             and (0 < float(timeout) <= step.timeout_s if build else timeout == str(step.timeout_s))
             and lines[1] == f"[local-gate] command={perf_settings.load_gate().command_text(step)}"
             and lines[2] == f"[local-gate] argv={json.dumps(step.argv)}" and lines[3].startswith("[local-gate] cwd="),
             f"wrong gate command in {file}")
    root = _recorded_path(lines[3].removeprefix("[local-gate] cwd="))
    status, custody = "PASS", None
    detail = ""
    if windows:
        status, custody = _windows_phase(lines[4], lines[end], step, build)
        active = custody["before_cleanup"]["active_processes"]
        detail = (f" leftover_processes={active}" if active else "") + f" detail=execution={status}"
        if status != "PASS":
            detail += " (; owned job required forced cleanup)"
    footer = rf"\[local-gate\] result={status} exit=0 elapsed=[0-9]+\.[0-9]+s"
    _require(re.fullmatch(footer + re.escape(detail), lines[-2 if build else -1])
             and (not build or re.fullmatch(footer, lines[-1])), f"unsuccessful gate step in {file}")
    return root, lines[start:end], custody


def _reviewed_build(gate, side, cfgs, features):
    example = perf_settings.HARNESS_EXAMPLE
    expected = gate.PERF_FEATURES + ((FEATURE,) if side == "head" else ())
    _require(cfgs == gate.HARNESS_API_CFG_NAMES and features == expected, f"wrong matrix cfgs or features for {side}")
    step = gate.PERF_CFG_BUILDS.get((cfgs, features), {}).get(f"build-{side}-{example}")
    _require(step is not None and step.argv == perf_scenarios.build_argv(example, True, features=features),
             f"no reviewed matrix build for {side} with {features}")
    target, = gate.target_compile_steps(step)
    return target


def _build_evidence(out, targets, windows):
    """Bind each reviewed compile to its own tree, feature set and single release executable."""
    example = perf_settings.HARNESS_EXAMPLE
    binaries = {}
    for index, side in enumerate(("head", "base"), 1):
        target = targets[side]
        file = out / f"{index:02d}-build-{side}-{example}.log"
        root, lines, _ = _gate_log(file, target, windows, build=True)
        executable = root.parent / f"target-{side}" / "release" / "examples" / (example + (".exe" if windows else ""))
        features = target.argv[target.argv.index("--features") + 1].split(",")
        found = finished = False
        for line in lines:
            if not line.lstrip().startswith("{"):
                continue
            message = json.loads(line, object_pairs_hook=_unique)
            if message.get("reason") == "build-finished":
                _require(found and not finished and message.get("success") is True, f"failed or repeated {side} build")
                finished = True
            elif message.get("reason") == "compiler-artifact":
                _require(isinstance(message.get("target"), dict), f"malformed {side} compiler target")
                if message["target"].get("name") != example:
                    continue
                enabled = message.get("features")
                _require(not found and message["target"].get("kind") == ["example"] and isinstance(enabled, list)
                         and all(isinstance(name, str) for name in enabled)
                         and sorted(name for name in enabled if name.startswith("perf-")) == sorted(features)
                         and message.get("executable") == str(executable), f"invalid or repeated {side} executable")
                found = True
        _require(root.name == side and finished, f"missing successful {side} artifact")
        binaries[side] = executable
    _require(binaries["head"].parents[3] == binaries["base"].parents[3] and binaries["head"] != binaries["base"],
             "matrix builds do not form a distinct pair")
    return binaries


def _catalogs(out, gate, binaries, platform):
    """A pair must have run --list once per side, from the same original evidence directory."""
    _require(len(list(out.glob("[0-9]*-*.log"))) == 4, "wrong matrix build or list inventory")
    catalogs = []
    roots = []
    for index, side in enumerate(perf_settings.SIDES, 3):
        step = gate.Step("list-scenarios", (str(binaries[side]), "--list"), (platform,), perf_scenarios.LIST_TIMEOUT_S,
                         "local", (), ())
        root, lines, _ = _gate_log(out / f"{index:02d}-list-scenarios.log", step, platform == "windows")
        roots.append(root)
        payloads = [line for line in lines if line.lstrip().startswith("{")]
        _require(len(payloads) == 1, f"missing or duplicate {side} scenario list")
        catalogs.append(json.loads(payloads[0], object_pairs_hook=_unique))
        scenarios = perf_scenarios.parse_scenario_list(payloads[0])
    _require(roots[0] == roots[1] and catalogs[0] == catalogs[1], "pane matrix build catalogs differ")
    return roots[0], {scenario.id: scenario for scenario in scenarios}


def _prepare(args, gate, out, work, worktrees, host_run):
    """The pinned base uses guarded observations; only the head builds the committed-echo feature."""
    shas, trees, digest = perf_driver.prepare_trees(args, worktrees, host_run)
    _require(shas == {"base": args.base, "head": args.head}, "resolved pane matrix SHAs differ from the request")
    platform = perf_inventory.host_platform(sys.platform)
    identity = dict(platform=platform, backend=matrix.BACKENDS[platform], base_sha=shas["base"], head_sha=shas["head"],
                    harness_hash=digest, run_id=os.environ["GITHUB_RUN_ID"], run_attempt=int(os.environ["GITHUB_RUN_ATTEMPT"]))
    matrix._identity(identity)
    cfgs, _per_tree = perf_harness_sources.harness_cfg_decision(trees, gate.HARNESS_API_CFGS)
    gate.compose_harness_rustflags(os.environ, cfgs)
    base_manifest = (trees["base"] / perf_settings.APP_MANIFEST).read_text(encoding="utf-8")
    _require(not perf_harness_sources.declares_feature(base_manifest, FEATURE)
             and perf_harness_sources.tree_supports_presented_echo(trees["head"]),
             f"{FEATURE} requires both App hooks on the head and no feature on the base")
    example = perf_settings.HARNESS_EXAMPLE
    features = {side: perf_harness_sources.tree_features(tree) + ((FEATURE,) if side == "head" else ())
                for side, tree in trees.items()}
    targets = {side: _reviewed_build(gate, side, cfgs, features[side]) for side in trees}
    builds, index = perf_driver.build_sides(args, gate, trees, features, (example,), out, work, cfgs)
    recorded = _build_evidence(out, targets, platform == "windows")
    binaries = {side: builds[side][example] for side in perf_settings.SIDES}
    for side, binary in binaries.items():
        _require(isinstance(binary, Path) and binary == recorded[side] and binary.is_file() and not binary.is_symlink()
                 and binary.resolve().is_relative_to((work / f"target-{side}").resolve()), f"invalid {side} binary")
        _require(perf_harness_sources.tree_harness_hash(trees[side]) == digest, f"{side} harness changed during build")
        index += 1
        perf_smoke.list_scenarios(gate, binary, out, index)
    root, catalog = _catalogs(out, gate, binaries, platform)
    _require(root == out, "wrong matrix output directory")
    perf_report.write_json_atomically(out / "build-pair.json", dict(identity=identity, features=features, cfgs=cfgs))
    return identity, trees, binaries, catalog


def _actors(scratch: Path, cleanup: dict, cell: str, windows: bool) -> None:
    """Every measured role must bind to an acknowledged session or Windows program."""
    expected = {str(index) for index in range(int(cell.partition(":")[0]))}
    actors = cleanup.get("programs" if windows else "sessions")
    _require(isinstance(actors, list) and len(actors) == len(expected) and cleanup.get("unanchored") == [],
             "missing managed actors or unanchored sessions")
    observed = set()
    processes = set()
    for actor in actors:
        _require(isinstance(actor, dict) and isinstance(actor.get("role"), str) and actor["role"] in expected, "unknown managed actor")
        role = actor["role"]
        observed.add(role)
        ack = scratch / "acks" / role
        session = read_object(scratch / "sessions" / f"{role}.json")
        keys = ("program_pid",) if windows else ("leader_pid", "anchor_pid")
        _require(ack.is_file() and not ack.is_symlink() and str(session.get("role")) == role
                 and all(matrix._positive(session.get(key)) and type(actor.get(key)) is int
                         and session[key] == actor[key] for key in keys), f"unacknowledged or changed role {role}")
        for key in keys:
            _require(actor[key] not in processes, f"repeated process for role {role}")
            processes.add(actor[key])
    _require(observed == expected, "duplicate managed actor")


def _foreground(file: Path, windows: bool, outcome: dict) -> None:
    """Replay the raw commands in order; a Mac lookup must belong to the immediately preceding ASN."""
    _require(file.is_file() and not file.is_symlink(), "missing foreground samples")
    records = deque()
    seen = set()
    for line in file.read_text(encoding="utf-8").splitlines():
        sample = json.loads(line, object_pairs_hook=_unique)
        _require(isinstance(sample, dict) and set(sample) == {"unix_s", "argv", "exit_code", "stdout", "stderr", "timed_out"}
                 and matrix._is_number(sample["unix_s"]) and 0 < sample["unix_s"] <= sys.float_info.max
                 and isinstance(sample["argv"], list) and all(isinstance(word, str) for word in sample["argv"])
                 and isinstance(sample["stdout"], str) and isinstance(sample["stderr"], str)
                 and sample["timed_out"] is False and type(sample["exit_code"]) is int and sample["exit_code"] == 0,
                 "malformed or failed foreground command")
        sample["argv"] = tuple(sample["argv"])
        record = perf_focus.CommandRecord(**sample)
        _require(record not in seen, "duplicate foreground command")
        seen.add(record)
        records.append(record)
    _require(bool(records), "empty foreground log")

    def command(argv, _timeout_s):
        _require(records and records[0].argv == argv, "missing or wrong foreground command")
        return records.popleft()

    readings = []
    while records:
        if windows:
            record = records.popleft()
            match = re.fullmatch(r"hwnd=(0x[0-9a-f]+) pid=([0-9]+)\n", record.stdout)
            _require(match is not None, "malformed Windows foreground reading")
            hwnd, pid = int(match[1], 16), int(match[2])
            reading = perf_focus.classify_foreground(hwnd, pid, record.stderr, unix_s=record.unix_s)
            _require(reading.records == (record,) and (hwnd or not pid), "invalid Windows foreground command")
        else:
            reading = perf_focus.sample_front(command)
        readings.append(reading)
    verdict = (perf_focus.judge_foreground(readings, user_session=False) if windows else
               perf_focus.judge_focus(readings, outcome["harness_pid"], user_session=False))
    _require(verdict.passed and verdict.notes == outcome.get("focus_notes")
             and verdict.changes == outcome.get("foreground_changes"), "invalid or changed foreground evidence")


def _scenario(catalog, cell):
    load = cell.partition(":")[2]
    name = {"control-S2": "S2", "control-S3": "S3"}.get(load, "S13")
    _require(name in catalog and "default" in catalog[name].variants, f"no full workload bound for {name}")
    return catalog[name]


def _trial(evidence: Path, identity: dict, cell: str, slot: int, binary: PurePath, scenario,
           output: PurePath, scratches: set) -> tuple[dict, tuple]:
    """Rebuild a scheduled trial from its retained observations, both live and after download."""
    side = matrix.ORDER[slot - 1]
    platform = identity["platform"]
    scratch = evidence / "scratch"
    raw = read_object(scratch / "result.json")
    outcome = read_object(evidence / "outcome.json")
    home = read_object(evidence / "home-check.json")
    pid = perf_watcher.read_pid_file(scratch / "harness.pid")
    check_native(raw, cell, side, identity["harness_hash"], pid)
    argv = outcome.get("argv")
    _require(raw.get("finish_session_settled") is True and outcome.get("status") == "PASS"
             and type(outcome.get("exit_code")) is int and outcome["exit_code"] == 0 and outcome.get("kind") == "valid"
             and outcome.get("side") == side and type(outcome.get("harness_pid")) is int and outcome["harness_pid"] == pid
             and all(outcome.get(key) == [] for key in ("reasons", "watcher_problems", "schema_problems", "focus_problems"))
             and outcome.get("scenario") == scenario.id and outcome.get("variant") == "default"
             and isinstance(argv, list) and len(argv) == 7
             and argv[:-1] == [str(binary), "--pane-matrix", cell, "--managed", "--harness-hash", identity["harness_hash"]]
             and home.get("unresolved") is False and home.get("violations") == [],
             f"invalid launch, home or outcome evidence for {cell} slot {slot}")
    # The retained scratch is a copy. Its original name must match this one gate invocation.
    launched = _recorded_path(argv[-1])
    _require(launched not in scratches and re.fullmatch(rf"sonicterm-perf-{scenario.id}-default-[0-9a-f]{{12}}", launched.name)
             and outcome.get("log") == str(output / evidence.parent.name / evidence.name / "01-harness.log"),
             "wrong scratch or attempt path")
    scratches.add(launched)
    step = perf_settings.load_gate().Step("harness", tuple(argv), (platform,), perf_scenarios.run_timeout_s(scenario, False),
                                         "local", (), ())
    _require(len(list(evidence.glob("*-harness.log"))) == 1, "missing or duplicate harness log")
    root, _, custody = _gate_log(evidence / "01-harness.log", step, platform == "windows")
    _require(root == binary.parents[3] / side, "wrong harness source tree")
    cleanup = read_object(evidence / "cleanup.json")
    if platform == "windows":
        _require(cleanup.get("cleanup") == custody["cleanup"]
                 and matrix._matches(cleanup.get("before_cleanup"), custody["before_cleanup"]),
                 "Windows cleanup differs from original custody")
    _actors(scratch, cleanup, cell, platform == "windows")
    renderer = perf_font_diagnostics.read_renderer(scratch / "logs")
    _require(isinstance(renderer, dict) and matrix._matches(outcome.get("renderer"), renderer)
             and renderer.get("software_rendering") is (platform != "macos"), "missing or incompatible renderer")
    if platform == "macos":
        _require(renderer.get("backend") == "Metal", "macOS matrix requires Metal")
    trial = {key: raw[key] for key in OBSERVED if key in raw}
    if "efficiency" in raw:
        trial.update(efficiency=raw["efficiency"], harness_pid=pid, harness_start=outcome.get("harness_start"))
    trial.update(identity=identity, slot=slot, side=side, sha=identity[side + "_sha"], settings=matrix.SETTINGS,
                 cleanup=cleanup)
    if platform == "linux":
        receipt = raw.get("linux")
        monitor = raw.get("monitor")
        _require(isinstance(receipt, dict) and isinstance(receipt.get("window"), dict)
                 and perf_result_schema._monitor_ok(monitor), "missing Linux window or monitor")
        problems = perf_linux_focus.companion_problems(scratch, receipt, receipt["window"].get("display"))
        _require(not problems, "; ".join(problems))
        trial["linux"] = dict(window=receipt["window"], harness_pid=pid, renderer=renderer,
                              scale=monitor["scale_factor"], samples=read_object(evidence / "linux-focus.json").get("samples"),
                              native_focused_at_go=receipt.get("native_focused_at_go"),
                              has_focus_at_go=receipt.get("has_focus_at_go"), focus_lost=receipt.get("focus_lost"))
    else:
        _foreground(evidence / "front-samples.log", platform == "windows", outcome)
    matrix.measured_facts(trial, cell, side)
    return trial, (perf_sets.renderer_identity(renderer, raw.get("presenter")), raw.get("monitor"), raw.get("presenter"))


def _finish(entries, identity, owned):
    """Only the display context's exit proves that the server and window manager were reaped."""
    for entry in entries:
        if owned is not None:
            for trial in entry["trials"]:
                trial["linux"].update({key: owned.get(key) for key in ("display", "icd", "xvfb_pid", "wm_pid", "settled", "problems")})
        matrix._summaries(entry["trials"], identity, entry["cell"])
    return entries


def load_shard(directory: Path, expected: dict, cells) -> list[dict]:
    """Verify one downloaded shard against independent workflow metadata and the exact cell list."""
    matrix._identity(expected)
    cells = list(cells)
    _require(cells and all(cell in matrix.CELLS for cell in cells) and len(set(cells)) == len(cells)
             and len({cell.partition(":")[0] for cell in cells}) == 1, "invalid shard selection")
    _require(not directory.is_symlink() and not any(item.is_symlink() for item in directory.rglob("*")),
             "symlink in matrix evidence")
    document = read_object(directory / SHARD)
    builds = read_object(directory / "build-pair.json")
    features = builds.get("features")
    _require(set(document) == {"schema_version", "identity", "entries"} and type(document["schema_version"]) is int
             and document["schema_version"] == 1 and matrix._matches(document["identity"], expected)
             and matrix._matches(builds.get("identity"), expected) and isinstance(features, dict)
             and set(features) == set(perf_settings.SIDES) and isinstance(builds.get("cfgs"), list)
             and all(isinstance(features[side], list) for side in features), "wrong shard identity or presentation builds")
    gate = perf_settings.load_gate()
    targets = {side: _reviewed_build(gate, side, tuple(builds["cfgs"]), tuple(features[side])) for side in features}
    binaries = _build_evidence(directory, targets, expected["platform"] == "windows")
    output, catalog = _catalogs(directory, gate, binaries, expected["platform"])
    scratches = set()
    actual = {item.name for item in directory.iterdir() if item.is_dir() and re.match(r"[0-9]+-", item.name)}
    _require(actual == {cell.replace(":", "-") for cell in cells}, "shard cell directories differ")
    owned = read_object(directory / "linux-display.json") if expected["platform"] == "linux" else None
    rebuilt = []
    reference = None
    for cell in cells:
        folder = directory / cell.replace(":", "-")
        scheduled = {f"{slot:02d}-{side}" for slot, side in enumerate(matrix.ORDER, 1)}
        _require({item.name for item in folder.iterdir()} == scheduled, f"unexpected attempts for {cell}")
        trials = []
        scenario = _scenario(catalog, cell)
        for slot, side in enumerate(matrix.ORDER, 1):
            trial, observed = _trial(folder / f"{slot:02d}-{side}", expected, cell, slot,
                                     binaries[side], scenario, output, scratches)
            _require(reference is None or reference == observed, "matrix adapter, monitor or presenter changed")
            reference = observed
            trials.append(trial)
        rebuilt.append(dict(cell=cell, trials=trials))
    _finish(rebuilt, expected, owned)
    # Ordinary Python equality would accept true for 1 or a floating-point timestamp for an integer.
    _require(json.dumps(document["entries"], sort_keys=True, allow_nan=False) == json.dumps(rebuilt, sort_keys=True, allow_nan=False),
             "shard inventory differs from retained evidence")
    return rebuilt


def measure(args, gate, out, work, worktrees, host_run, outer):
    """Collect one shard with bounded launches and no substitution for a failed scheduled slot."""
    linux = sys.platform == "linux"
    display = (perf_linux_display.owned_display(os.environ, out, gate.SMOKE_RUNNER.run_command)
               if linux else nullcontext(os.environ))
    entries = []
    reference = None
    with display as environ, perf_signals.StopSignals() as signals:
        outer.check()
        identity, trees, binaries, catalog = _prepare(args, gate, out, work, worktrees, host_run)
        host = perf_smoke.production_host(gate)
        host.environ = environ
        _require(host.platform == sys.platform and host.table is not None, "unavailable matrix process observer")
        scratches = set()
        for cell in args.pane_matrix:
            panes, load = cell.split(":")
            scenario = _scenario(catalog, cell)
            trials = []
            for slot, side in enumerate(matrix.ORDER, 1):
                signals.check()
                site = out / f"{panes}-{load}" / f"{slot:02d}-{side}"
                plan = perf_outcomes.RunPlan(scenario, "default", side, binaries[side], identity["harness_hash"],
                                             source_root=trees[side], pane_matrix=cell)
                outcome = perf_execution.execute_run(plan, host, site)
                signals.check()
                kind, reasons = perf_outcomes.classify_outcome(outcome)
                _require(kind == "valid" and not outcome.not_exercised and outcome.focus.passed and not outcome.focus.failed
                         and not outcome.focus.theft, f"{cell} slot {slot}: {kind}: {'; '.join(reasons)}")
                trial, observed = _trial(site, identity, cell, slot, binaries[side], scenario, out, scratches)
                _require(reference is None or reference == observed, "matrix adapter, monitor or presenter changed")
                reference = observed
                trials.append(trial)
            entries.append(dict(cell=cell, trials=trials))
    owned = None
    if linux:
        owned = read_object(out / "linux-display.json")
        _require(owned.get("display") == environ.get("DISPLAY") and owned.get("icd") == environ.get("VK_ICD_FILENAMES")
                 and str(owned.get("xvfb_pid")) == environ.get("SONICTERM_PERF_XVFB_PID"), "display identity changed")
    return dict(schema_version=1, identity=identity, entries=_finish(entries, identity, owned))


def efficiency_table(shards: list, reports: dict | None = None) -> str:
    """Only the workflow aggregate has both adjacent pane counts for a marginal comparison."""
    rows = [row for shard in shards for row in matrix.efficiency_rows(shard["entries"], shard["identity"], reports)]
    if not rows:
        return ""
    header = ("| Platform | Cell | Metric | Base | Head | Type |\n"
              "|---|---|---|---:|---:|---|\n")
    return ("### Pane efficiency (informational)\n\n"
            "Isolation = foreground latency / same-count quiet latency on each side. "
            "Ranges are trial minimum and maximum around the median.\n\n"
            + perf_inventory.render_table(rows, header))
