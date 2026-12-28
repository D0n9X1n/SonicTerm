"""Compare SonicTerm performance between two Git refs with the perf_scenarios harness.

`--base <ref> --head <ref>` builds each ref in its own worktree and target
directory with the head's harness overlaid, runs every selected scenario in
alternating A B B A order until each side has `--runs` valid runs, and prints
the comparison table, the host block, both SHAs and the harness hash.
`--smoke` is the `macos-perf-smoke` gate step: a debug build of the current
tree, short S1 and S3 runs and one S1 run ended the way a step deadline ends
it, checking the result schema, focus safety and cleanup, with no timing
assertion.

Every child process for a build, a harness run or a `footprint` sample goes
through local-gate.py's `run_step`, which bounds it and reaps its process
tree. PTY sessions leave that tree through `setsid`, so each run's sessions
are cleaned through the anchor records the scenario scripts write: the anchor
is revalidated, every live member of the recorded session is enumerated and
rechecked immediately before it is signalled, and the anchor is signalled
last. No pid that failed validation is ever signalled.

On Windows the gate's job object owns every process a run starts, so the
job's custody record, not anchor records, proves a run's teardown. Each role
program's record is acknowledged once its process is the harness's child,
runs the harness image and was created after the launch, and the deadline
case ends the harness with TerminateProcess after rechecking its image and
creation time.

The module imports on every host. POSIX-only calls (`os.getsid`,
`os.killpg`, `signal.SIGKILL`), the macOS libproc binding and the Windows
kernel32 binding are resolved inside the code paths that need them, so the
tests drive fakes everywhere.
"""

from __future__ import annotations
import argparse
import calendar
from collections import Counter
from dataclasses import asdict, dataclass, field
from fractions import Fraction
import errno
import hashlib
import importlib.util
import json
import math
import os
from pathlib import Path
import platform
import re
import shutil
import signal
import stat
import struct
import subprocess
import sys
import tempfile
import threading
import time
from typing import Callable, Iterable, Mapping, NamedTuple, Sequence

# The names the command line and the tests read; implementation modules own their state.
from perf_settings import (
    ROOT,
    SCHEMA_VERSION,
    SIDES,
    DEFAULT_RUNS,
    RETRY_LIMIT,
    HARNESS_EXAMPLE,
    ALLOC_EXAMPLE,
    HARNESS_DIRECTORY,
    APP_MANIFEST,
    HARNESS_VALID,
    HARNESS_REFUSED,
    HARNESS_INVALID,
    HARNESS_TIMEOUT,
    HARNESS_BLOCKED,
    NOT_EXERCISED,
    EXIT_PASS,
    EXIT_FAIL,
    EXIT_BLOCKED,
    load_gate,
)
from perf_statistics import (
    median,
    percentile_95,
    frame_summary,
    run_summary,
    AbbaSchedule,
)
from perf_focus import (
    FRONT_ARGV,
    FRONT_SAMPLE_INTERVAL_S,
    CommandRecord,
    FrontReading,
    front_pid_argv,
    _command_failure,
    classify_front,
    FocusVerdict,
    has_user_session,
    focus_rule_line,
    judge_focus,
    append_front_samples,
    describe_sample,
    bounded_command,
    sample_front,
    classify_foreground,
    sample_foreground,
    judge_foreground,
)
from perf_sessions import (
    CLEANUP_BOUND_S,
    START_TOLERANCE_S,
    ProcessUnreadable,
    ProcessInfo,
    SessionRecord,
    AckedSession,
    parse_session_record,
    validate_session,
    session_members,
    ProgramRecord,
    AckedProgram,
    parse_program_record,
    validate_program,
    CleanupResult,
    cleanup_sessions,
)
from perf_processes import (
    BSDINFO_FORMAT,
    BSDINFO_SIZE,
    PROC_PIDTBSDINFO,
    decode_bsdinfo,
    MacProcessTable,
    parse_proc_stat,
    LinuxProcessTable,
    send_kill,
    PROCESS_TERMINATE,
    PROCESS_QUERY_LIMITED_INFORMATION,
    SYNCHRONIZE,
    WINDOWS_KILL_EXIT_CODE,
    Kernel32,
    WindowsProcessTable,
    make_process_table,
)
from perf_memory import (
    _STAMP,
    MEMORY_MARKER,
    RENDER_TIMING_MARKER,
    _LAP,
    parse_utc_stamp,
    _field,
    MemorySample,
    _optional_count,
    GlyphAtlasFacts,
    parse_memory_line,
    checkpoint_memory,
    _log_lines,
    read_memory_samples,
    PresentLine,
    parse_present_line,
    read_present_lines,
)
from perf_font_diagnostics import (
    RenderTimingSample,
    parse_render_timing,
    read_render_timing,
    FallbackLog,
    parse_fallback_log,
    read_fallback_log,
    parse_adapter_line,
    read_renderer,
    describe_renderer,
)
from perf_latency_schema import (
    _is_int,
    _is_number,
    _numbers,
    latency_values,
    SPLIT_REASONS,
    NOT_CREDITED,
    SPLIT_PARTS,
    SPLIT_SUM_TOLERANCE_MS,
    _finite_nonnegative,
    latency_split_problems,
)
from perf_timeline_schema import (
    ECHO_TIMELINE_SCHEMAS,
    TIMELINE_SCOPE,
    TIMELINE_PART_NAMES,
    TIMELINE_KEYS,
    TIMELINE_POPULATIONS,
    TIMELINE_COVERAGE_GATE,
    TIMELINE_COVERAGE_GAP,
    _within,
    _bounded_number,
    TIMELINE_RULES,
    _timeline_problem,
    _timeline_ordered,
    _timeline_in_m4,
    _timeline_in_m3,
    timeline_coverage,
    echo_timeline_problems,
)
from perf_result_schema import (
    _monitor_ok,
    _finite_non_negative,
    _checkpoint_ok,
    _COMPLETENESS_COUNTS,
    _COMPLETENESS_DIMENSIONS,
    SLOW_DISPATCH_LIMIT,
    _PHASE_FIELDS,
    HOVER_COUNTER_FIELDS,
    FRAME_COUNTER_FIELDS,
    HISTOGRAM_BOUNDS,
    MICROSECONDS_PER_UNIT,
    frame_counter_state,
    _count_ok,
    frame_counter_problems,
    COUNTERS_ONLY_VARIANTS,
    HARNESS_CFG_VARIANTS,
    ATLAS_RECOVERY_FRAMES,
    variant_sets,
    counters_only_problem,
    atlas_recovery_problem,
    PHASE_KINDS,
    validate_result,
)
from perf_attribution_schema import (
    U64_MAX,
    _is_count,
    _armed_record_shaped,
    armed_record_contradictions,
    attribution_problems,
    occlusion_invalidated,
)
from perf_home import (
    HomeSnapshotUnresolved,
    snapshot_home,
    home_violations,
    sonicterm_home,
    other_instance_alive,
)
from perf_harness_sources import (
    HARNESS_EXAMPLES,
    harness_entries,
    overlay_manifest,
    harness_hash,
    COUNTERS_FEATURE,
    FRAME_TEXTURE_FEATURE,
    CHECKPOINT_MEMORY_FEATURE,
    ECHO_TRACE_FEATURE,
    TRIM_HOOK_FEATURE,
    PERF_FEATURES,
    APP_SOURCE_DIRECTORY,
    HOOK_METHODS,
    declares_perf_counters,
    LOGGING_LIB,
    tree_supports_counters,
    rust_code_only,
    tree_supports_hook,
    tree_features,
    tree_harness_hash,
    harness_cfg_decision,
    overlay_harness,
)
from perf_scenarios import (
    RUN_MARGIN_S,
    LIST_TIMEOUT_S,
    GIT_TIMEOUT_S,
    Scenario,
    capped_runs,
    build_argv,
    build_passed,
    artifact_executable,
    read_log,
    log_tail,
    HARNESS_CAPABILITIES,
    parse_scenario_list,
    select_scenarios,
    select_laps_scenarios,
    select_counters_scenarios,
    harness_argv,
    harness_environment,
    new_scratch_path,
    run_timeout_s,
    LINUX_SHARED_ASSETS,
    asset_problem,
    FOOTPRINT_BINARY,
)
from perf_watcher import (
    FOOTPRINT_TIMEOUT_S,
    RUN_STEP_REAP_BOUND_S,
    WATCH_INTERVAL_S,
    FOOTPRINT_KEYS,
    footprint_bytes,
    validate_harness_leader,
    RunContext,
    RunWatcher,
    FrontSampler,
    run_periodically,
)
from perf_outcomes import (
    _NOT_EXERCISED,
    deadline_exit_code,
    RunPlan,
    Host,
    RunOutcome,
    UNCOUNTED_STOP,
    classify_outcome,
    presenter_blocked,
    smoke_verdict,
    compare_verdict,
    primary_font_errors,
    custody_cleanup,
    windows_leftover_processes,
    custody_member_text,
    _write_json,
)
from perf_guard_schema import (
    GUARD_SIDECAR_DIR,
    GUARD_WINDOW_LABEL,
    GUARD_U64_MAX,
    guard_field_problems,
    _guard_field_ok,
    guard_availability,
    guard_availability_problem,
    guard_overlap,
    guard_correlation_verdicts,
    format_guard_verdict,
)
from perf_execution import (
    SPECIAL_FILES_RECORD,
    _keep_scratch,
    execute_run,
    MIB,
    TABLE_HEADER,
    LATENCY_MIN_PERCENT,
    LATENCY_MAX_GAP_POINTS,
)
from perf_metrics import (
    SideRuns,
    NotAvailable,
    PartialValue,
    CHECKPOINT_MEMORY_STATES,
    TRIM_HOOK_OUTCOMES,
    TRIM_EXPERIMENT,
    trim_experiment_run,
    CHECKPOINT_SAMPLING_STATES,
    run_metrics,
    lap_metrics,
    percent_change,
    _missing_cell,
    _status_cell,
    _rows,
    latency_coverage,
    latency_acceptance,
    presenter_text,
    presenter_rows,
    grid_rows,
    windows_na_rows,
    DELIVERY_FILE,
    DELIVERY_TEXT_FILE,
    DELIVERY_SCHEMA_VERSION,
    DELIVERY_SCHEMA_VERSIONS,
    DELIVERY_SCENARIOS,
    DELIVERY_NOTE,
    DELIVERY_ATTEMPT_LIMIT,
    RETRYABLE_DELIVERY_CHECK,
    UNSEEN_MARKER_LIMIT,
    FRAME_DETAIL,
    DELIVERY_TEXT_LIMIT_BYTES,
)
from perf_delivery import (
    REPLAY_RETRIED_ENV,
    REPLAY_ATTEMPT_FILE,
    DeliveryOutcome,
    delivery_replayed,
    capture_delivery_argv,
    read_delivery,
    delivery_rows,
    retryable_delivery,
    run_delivery_replay,
)
from perf_comparison_rows import (
    blocked_set_results,
    FLAG_METRICS_VERSION,
    FLAG_DIRECTIONS,
    FlagCheck,
    unclassified_result,
    flag_checks,
    COUNTERS_ONLY_NOTE,
    UNCLASSIFIED_NOTE,
    FLAG_HEADER,
    FLAG_NOTE,
    flag_rows,
    comparison_rows,
    GLYPH_ATLAS_ROW_FACTS,
)
from perf_atlas_rows import (
    logical_renderers,
    glyph_atlas_rows,
    _reconcile_run,
    glyph_atlas_reconciliation_rows,
    laps_rows,
)
from perf_fallback_rows import (
    FALLBACK_VERDICTS,
    fallback_run_verdict,
    fallback_side_verdict,
    fallback_rows,
    COUNTERS_HEADER,
)
from perf_counter_rows import (
    COUNTERS_HEAD_ONLY,
    OVERHEAD_HEADER,
    OVERHEAD_NOTE,
    COUNTERS_UNSUPPORTED,
    overhead_applies,
    _figure,
    _counter_phases,
    attempt_split,
    presenter_counter_notes,
    counter_rows,
    SPLIT_ROWS,
    split_rows,
    TIMELINE_LABELS,
    TIMELINE_ROWS,
    timeline_coverage_verdict,
    timeline_rows,
    _assembly_means,
    attempt_split_details,
)
from perf_inventory import (
    CLASSIFICATION_FILE,
    host_platform,
    RUN_IDENTITY_FILE,
    RUN_IDENTITY_SCHEMA,
    listed_capabilities,
    run_inventory,
    run_identity_document,
    render_table,
)
from perf_smoke import (
    SmokeCase,
    SMOKE_CASES,
    smoke_case_list,
    case_verdict,
    smoke_cases,
    list_scenarios,
    production_host,
    run_smoke,
    smoke_main,
)
from perf_sets import (
    display_of,
    describe_display,
    DisplayReference,
    StopComparison,
    SetResult,
    grid_size,
    grid_text,
    run_set,
    strict_problems,
    capped_label,
    comparison_exit,
)
from perf_worktrees import (
    work_directory,
    Worktrees,
    build_error,
    HOST_COMMANDS,
)
from perf_host_info import (
    HOST_COMMAND_TIMEOUT_S,
    host_block,
    POWERCFG_ARGV,
    WINDOWS_REGISTRY_VALUES,
    windows_host_outputs,
    host_block_windows,
    RECOVERY_HEADER,
    RECOVERY_NOTE,
)
from perf_attribution_report import (
    atlas_recovery_rows,
    ATTRIBUTION_FILE,
    ATTRIBUTION_CFG,
    GUARD_SPANS_CFG,
    ATTRIBUTION_HEADER,
    ATTRIBUTION_NOTE,
    AttributionRun,
    attribution_run,
    timed_excess,
    attribution_verdict,
    attribution_report,
)
from perf_report import (
    COMPLETENESS_SOURCES,
    COMPLETENESS_FILE,
    completeness_rows,
    completeness_lines,
    comparison_document,
    EXIT_USAGE,
    _SHA,
    RUN_PLATFORMS,
)
from perf_build_policy import (
    gate_hosts,
    gate_problem,
    _resolve_sha,
    _allocation_metric,
    release_profile_overrides,
    comparison_command,
    comparison_renderer,
    release_lto,
    TIMING_FILE,
    TIMING_MARKS,
)
from perf_driver import (
    build_sides,
    _compare,
)
from perf_cli import (
    compare_main,
    positive_int,
)
from perf_echo_analysis import (
    ECHO_CONTROL_NAMES,
    ECHO_LABEL,
    ECHO_DATASET,
    ECHO_PLATFORMS,
    ECHO_CLASSIFICATION_KINDS,
    ECHO_IDENTITY_KEYS,
    EchoRun,
    EchoExecution,
    echo_identity_problems,
    echo_attribution,
    format_echo_attribution,
)
from perf_echo_loader import (
    load_echo_execution,
    echo_attribution_main,
)
from perf_arguments import (
    parse_args,
)
from perf_main import (
    use_utf8_output,
    main,
)
