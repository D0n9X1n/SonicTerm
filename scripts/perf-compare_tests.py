#!/usr/bin/env python3
"""Contracts of the performance comparison script.

The checkout test runs Git in a temporary repository. The comparison tests
use fake process tables, host commands, gate steps and clocks rather than
building or running the benchmark.
"""

from __future__ import annotations
import contextlib
import copy
import dataclasses
import hashlib
import importlib.util
import inspect
import io
import json
import os
import re
import shutil
from pathlib import Path
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest import mock

# Keep the existing script import surface; implementation modules own their state.
from perf_test_fixture import (
    SPEC,
    perf,
)
from perf_statistics_tests import (
    StatisticsTests,
    AbbaScheduleTests,
    FailureStreakTests,
)
from perf_signals_tests import (
    StopSignalTests,
)
from perf_focus_tests import (
    command,
    FRONT_ARGV,
    FrontApplicationTests,
    reading,
    FocusTheftTests,
)
from perf_linux_display_tests import LinuxDisplayTests
from perf_linux_focus_tests import LinuxFocusTests
from perf_linux_validation_tests import LinuxValidationTests
from perf_adjacent_tests import AdjacentTests
from perf_adjacent_evidence_tests import AdjacentEvidenceTests
from perf_adjacent_workflow_tests import AdjacentWorkflowTests
from perf_pane_matrix_tests import PaneMatrixTests
from perf_pane_driver_tests import PaneDriverTests
from perf_pane_workflow_tests import PaneWorkflowTests
from perf_processes_tests import (
    FakeProcess,
    FakeTable,
    FakeClock,
    LAUNCH_UNIX_S,
    RECORD_TEXT,
    leader,
    anchor,
    ACKED,
    SessionRecordTests,
    SessionValidationTests,
    SessionCleanupTests,
    ProcessTableDecodingTests,
    LiveProcessTableTests,
    STAMP,
    STAMP_UNIX_S,
)
from perf_memory_tests import (
    memory_line,
    GRID_FIELDS,
    MemoryLineTests,
    RenderTimingTests,
    HARNESS_HASH,
)
from perf_result_tests import (
    without_presenter,
    MACOS_PRESENTER,
    valid_result,
    ResultSchemaTests,
)
from perf_home_tests import (
    HomeWriteTests,
    SELECTION_TABLE,
    HARNESS_TABLES,
    PACKAGE,
    DEPENDENCIES,
    HEAD_MANIFEST,
    BASE_MANIFEST,
)
from perf_build_tests import (
    CargoOverlayTests,
    HarnessHashTests,
    LIST_JSON,
    BuildAndListTests,
    REAL_GATE,
)
from perf_watcher_tests import (
    FakeGate,
    HARNESS_PID,
    write_atlas_retry_api,
    harness_process,
    RunWatcherTests,
    FrontSamplerTests,
    IDLE_SCENARIO,
    STARTUP_OCCLUSION_REASON,
    UNCOUNTED_STOP,
)
from perf_outcomes_tests import (
    WINDOWS_ADAPTER_LINE,
    make_outcome,
    ClassificationTests,
)
from perf_execution_tests import (
    wait_for,
    ExecuteRunTests,
)
from perf_comparison_tests import (
    timed_outcome,
    row_for,
    ComparisonTableTests,
)
from perf_smoke_tests import (
    outcome_of,
    SmokeTests,
    WideReceiptTests,
)
from perf_sets_tests import (
    RunSetTests,
    VariantFailureTests,
)
from perf_host_tests import (
    FakeGit,
    WorktreeTests,
    HostBlockTests,
    CliTests,
    RUSTC_VV,
)
from perf_driver_tests import (
    CompareHarness,
    CompareDriverTests,
    StrictBaseTests,
    FailureDriverTests,
    PreparingReportTests,
    BuildingComparisonRecordTests,
)
from perf_shards_tests import (
    minimal_document,
    ShardLoaderTests,
    PartitionArgumentTests,
    ShardCommandTests,
)
from perf_display_tests import (
    display_run,
    no_display,
    DisplayCheckTests,
    AssetCheckTests,
    SmokeSetupTests,
    HomeSymlinkTests,
)
from perf_workflow_fixture import (
    PERF_WORKFLOW,
    SCENARIO_CATALOGUE,
    ELIGIBILITY,
    PERF_JOBS,
    COMPARISON_JOBS,
    COMPARISON_PLATFORMS,
    COMPARISON_RUNNERS,
    COMPARISON_OUTPUTS,
    PLAN_NAME,
    REF_STEP,
    PARTITION_STEP,
    PROFILE_STEP,
    COMPARE_STEP,
    SUMMARY_STEP,
    EVIDENCE_STEP,
    RESULT_STEP,
    RESULT_NAME,
    RESULT_NOT_RUN,
    JOB_RESULTS,
    PLATFORM_ONLY,
    RELEASE_ONLY,
    NOT_COMPARED,
    CORE_VARIANTS,
    RELEASE_COUNTERS,
    SHARED_PARTITION,
    FAKE_GIT,
    PR_HEAD_SHA,
    pull_request_github,
    manual_github,
    harness_catalogue,
    _YAML_ENTRY,
    _indent,
    _strip_yaml_comment,
    _flow_items,
    _yaml_scalar,
    WorkflowYaml,
    load_perf_workflow,
)
from perf_expression_fixture import (
    job_step,
    UnsupportedExpression,
    _EXPRESSION_TOKEN,
    STATUS_FUNCTIONS,
    IF_REFERENCES,
    VALUE_REFERENCES,
    _ExpressionParser,
    _truthy,
    _uses_status,
    evaluate_expression,
    _lookup,
    condition_holds,
    evaluate_value,
    substitute,
    read_key_values,
)
from perf_workflow_tests import (
    RECORD_ARGV,
    UNEXPECTED_COMMAND,
    FAKE_PYTHON,
    run_bash_step,
    PushSimulator,
    step_states,
    WorkflowModelTests,
    FirstReleaseWorkflowTests,
    ComparisonRunTests,
    PerfResultJobTests,
    EligibilityTests,
)
from perf_workflow_identity_tests import (
    ELIGIBILITY_CASES,
    ResultIdentityTests,
    ProfileStepTests,
    PlanJobTests,
    ComparisonJobTests,
    EvidenceArtifactTests,
    ReleaseRefSelectionTests,
    ShardProfileTests,
)
from perf_counter_schema_tests import (
    COUNTER_CONTRACT,
    CONTRACT_FIELD_COUNT,
    MILLISECOND_BOUNDS,
    MICROSECOND_BOUNDS,
    frame_counters,
    counters_result,
    FEATURES_TABLE,
    COUNTERS_MANIFEST,
    BASE_COUNTERS_MANIFEST,
    LOGGING_LIB,
    LOGGING_WITH_FILTER,
    LOGGING_WITHOUT_FILTER,
    MISSING,
    FrameCounterSchemaTests,
    GUARD_COUNTERS,
    GuardCounterTests,
    CounterBuildTests,
    CounterCliTests,
)
from perf_counter_rows_tests import (
    counters_side,
    CounterTableTests,
)
from perf_windows_tests import (
    PROGRAM_PID,
    PROGRAM_TEXT,
    FILETIME_EPOCH_OFFSET_S,
    filetime,
    program_table,
    custody,
    member,
    FakeKernel,
    KERNEL_ROWS,
    KERNEL_CREATED,
    WindowsProcessTableTests,
    ProgramRecordTests,
    CustodyCleanupTests,
    LiveWindowsTests,
    PANE_EXIT_REASON,
)
from perf_foreground_tests import (
    HARDWARE_RENDERER,
    WGPU_PRESENTER,
    macos_run,
    windows_run,
    foreground,
    ForegroundTests,
    checkpoint_outcome,
    WindowsTableTests,
)
from perf_delivery_tests import (
    delivery_record,
    unseen_check,
    unseen_record,
    DeliveryResultTests,
    VERIFIED,
    DeliveryReplayTests,
)
from perf_variants_tests import (
    FRAME_TEXTURE_TABLE,
    BOTH_FEATURES_TABLE,
    FRAME_MANIFEST,
    BOTH_MANIFEST,
    CAPPED_LISTING,
    RunCapListTests,
    RunCapCompareTests,
    memory_sample,
    MemoryFreshnessTests,
    GridBytesPerPaneRowTests,
    FrameTextureRowTests,
    FrameTextureFeatureTests,
)
from perf_fallback_tests import (
    FALLBACK_EPOCH_S,
    fallback_stamp,
    font_line,
    receive_enter,
    receive_return,
    dispatch_phase,
    COUNTEREXAMPLE,
    counterexample_lines,
    counterexample_result,
    LapsSelectionTests,
    FallbackLogTests,
    FallbackVerdictTests,
    HOOK_SOURCE,
    HOOK_TABLE,
    HOOK_MANIFEST,
)
from perf_atlas_tests import (
    TRIM_SOURCE,
    TRIM_MANIFEST,
    ALL_FEATURES_TABLE,
    FOUR_FEATURES_MANIFEST,
    FIVE_FEATURES_MANIFEST,
    COUNTERS_HOOK_MANIFEST,
    CHECKPOINT_FIXTURE,
    ATTEMPT_FIXTURE,
    fixture_run,
    fixture_outcome,
    tagged_sample,
    CheckpointMemoryTests,
    atlas_facts,
    atlas_outcome,
    GlyphAtlasReportTests,
    CheckpointFixtureTests,
    CheckpointConflictTests,
)
from perf_hook_tests import (
    HookSourceScanTests,
    CheckpointMemoryFeatureTests,
    CELL_MIB,
)
from perf_row_cache_tests import (
    RowGlyphCacheReportTests,
)
from perf_latency_tests import (
    split_sample,
    reason_sample,
    split_latency,
    split_problems,
    LIST_WITH_SPLIT,
    split_side,
    LIST_WITH_KINDS,
    DROP,
    kind_phase,
    PhaseKindTests,
    LatencySplitTests,
)
from perf_trim_tests import (
    TrimHookFeatureTests,
    TrimHookResultTests,
    trim_run,
    covered_sample,
    TRIMMED_RENDERER_ENTRY,
    renderer_entries,
    formatted_covered_line,
    TrimExperimentTests,
    ATLAS_RETRY_LIST,
)
from perf_atlas_retry_tests import (
    recovery_records,
    recovery_result,
    AtlasRetryVariantTests,
    PhaseDurationTests,
    CountersOnlyKindTests,
    EntryPointTests,
)
from perf_kind_tests import (
    kind_outcome,
    transition_phase,
    side_with,
    require,
    PhaseKindReportTests,
    flag_result,
    sustained_with,
    CandidateFlagTests,
    RunIdentityTests,
    PhaseKindCoverageTests,
)
from perf_cfg_tests import (
    HarnessCfgDetectionTests,
    TaskbarProgressCfgTests,
    AtlasRetryAvailabilityTests,
    PreviousReleaseCheckTests,
)
from perf_attribution_tests import (
    present_line,
    armed_outcome,
    complete_lines,
    S10AttributionCfgTests,
    attributed_result,
    ARMED_RECORD,
    S10AttributionResultTests,
    S10AttributionLineTests,
    S10AttributionAnalysisTests,
    PRESENT_TEXT,
    S10AttributionConsistencyTests,
    CERTIFIED,
)
from perf_completeness_tests import (
    end_point,
    CompletenessCheckpointTests,
)
from perf_timeline_tests import (
    TIMELINE_PARTS,
    TIMELINE_NULLS,
    TIMELINE_READINESS,
    TIMELINE_FALLBACK_PAIR,
    OWN_REASON,
    timeline,
    timeline_sample,
    LAST_FIVE_SPLIT,
    timeline_latency,
    timeline_problems,
    timeline_side,
    producer_split_reason,
    TIMELINE_RULE_CASES,
    population,
    EchoTimelineTests,
    GUARD_NONCE,
    GUARD_HASH,
)
from perf_guard_tests import (
    guard_pane,
    guard_batch,
    guard_run,
    guard_phases,
    guard_rewrite,
    guard_status,
    GuardCorrelationTests,
)
from perf_echo_tests import (
    ECHO_BASE_PARTS,
    ECHO_BASE_SHA,
    ECHO_HEAD_SHA,
    ECHO_SETTINGS,
    ECHO_CAPABILITIES,
    echo_identity,
    control_head,
    echo_entry,
    echo_sample,
    echo_run,
    echo_run_id,
    echo_execution,
    echo_replay,
    echo_control,
    ECHO_BASE,
    ECHO_RENDER,
    EchoAttributionTests,
)
from perf_echo_loader_tests import (
    write_echo_artifact,
    write_json,
    ECHO_ATTEMPTS,
    EchoAttributionLoaderTests,
    ScratchKeepingTests,
    OutputDiagnosticTests,
)

from perf_contention_verdict_tests import (
    ContentionVerdictTests,
    CounterColumnTests,
    WideScalingTests,
)

if __name__ == "__main__":
    unittest.main(verbosity=2)
