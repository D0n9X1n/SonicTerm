#!/usr/bin/env bash
# Run the checker contract tests before enforcing the repository policy so a
# parser regression cannot turn an empty or misclassified scan into a green gate.
# The local-gate runner and parity tests run here too, so every CI job that runs
# this script also checks the gate table against ci.yml, CLAUDE.md, and both
# wiki files. The tests of the scripts that import local-gate.py's launcher, the
# native selection smoke and the performance comparison, also run here, so they
# run on macOS, Windows, and Linux, as do the MCP smoke's helper tests, the critical-path accounting's tests and
# the pinned-tool installer's tests (which skip on Windows, where it never runs).

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
if command -v python3 >/dev/null 2>&1; then
  PY=python3
elif command -v python >/dev/null 2>&1; then
  PY=python
else
  printf 'python3 or python is required for the workflow supply-chain checker\n' >&2
  exit 1
fi

"$PY" -m py_compile \
  "$ROOT/scripts/check-workflow-supply-chain.py" \
  "$ROOT/scripts/check-workflow-supply-chain_tests.py" \
  "$ROOT/scripts/local-gate.py" \
  "$ROOT/scripts/local-gate_tests.py" \
  "$ROOT/scripts/main-ci-scope.py" \
  "$ROOT/scripts/main-ci-scope_tests.py" \
  "$ROOT/scripts/windows-process-job.py" \
  "$ROOT/scripts/windows-process-bootstrap.py" \
  "$ROOT/scripts/native-selection-smoke.py" \
  "$ROOT/scripts/native-selection-smoke_tests.py" \
  "$ROOT/scripts/mcp-smoke.py" \
  "$ROOT/scripts/mcp-smoke_tests.py" \
  "$ROOT/scripts/mcp_smoke_process.py" \
  "$ROOT/scripts/mcp_smoke_process_tests.py" \
  "$ROOT/scripts/perf-compare.py" \
  "$ROOT/scripts/perf-compare_tests.py" \
  "$ROOT/scripts/terminal-compare.py" \
  "$ROOT/scripts/terminal-compare_tests.py" \
  "$ROOT/scripts/terminal_compare_release.py" \
  "$ROOT/scripts/terminal_compare_report.py" \
  "$ROOT/scripts/terminal_compare_windows.py" \
  "$ROOT/scripts/terminal_compare_windows_tests.py" \
  "$ROOT/scripts/terminal_compare_workflow_tests.py" \
  "$ROOT/scripts/terminal_compare_workload.py" \
  "$ROOT/scripts/terminal_compare_workload_tests.py" \
  "$ROOT/scripts/upstream-bench.py" \
  "$ROOT/scripts/upstream-bench_tests.py" \
  "$ROOT/scripts/perf-critical-path.py" \
  "$ROOT/scripts/perf-critical-path_tests.py" \
  "$ROOT/scripts/perf-flags.py" \
  "$ROOT/scripts/perf-flags_tests.py" \
  "$ROOT/scripts/install-pinned-tool_tests.py" \
  "$ROOT/scripts/setup-windows-conpty.py" \
  "$ROOT/scripts/setup-windows-conpty_tests.py" \
  "$ROOT/scripts/setup-macos-native.py" \
  "$ROOT/scripts/setup-macos-native_tests.py" \
  "$ROOT/scripts/verify-windows-conpty.py" \
  "$ROOT/scripts/verify-windows-conpty_tests.py" \
  "$ROOT/scripts/windows_conpty_contract_tests.py"

(
  cd "$ROOT/scripts"
  "$PY" check-workflow-supply-chain_tests.py
  "$PY" local-gate_tests.py
  "$PY" main-ci-scope_tests.py
  "$PY" glyph-oracle_tests.py
  "$PY" harness-target_tests.py
  "$PY" native-selection-smoke_tests.py
  "$PY" mcp-smoke_tests.py
  "$PY" mcp_smoke_process_tests.py
  "$PY" perf-compare_tests.py
  "$PY" perf-critical-path_tests.py
  "$PY" terminal-compare_tests.py
  "$PY" terminal_compare_windows_tests.py
  "$PY" terminal_compare_workflow_tests.py
  "$PY" terminal_compare_workload_tests.py
  "$PY" upstream-bench_tests.py
  "$PY" perf-flags_tests.py
  "$PY" install-pinned-tool_tests.py
  "$PY" -I setup-windows-conpty_tests.py
  "$PY" -I setup-macos-native_tests.py
  "$PY" -I verify-windows-conpty_tests.py
  "$PY" -I windows_conpty_contract_tests.py
)

# The mandatory workflow-syntax step installs actionlint in CI's tooling job. Also check here whenever
# available locally or on another host, without requiring a second platform-specific installer.
if command -v actionlint >/dev/null 2>&1; then
  actionlint -shellcheck= -pyflakes= "$ROOT/.github/workflows/ci.yml" "$ROOT/.github/workflows/main-ci.yml" \
    "$ROOT/.github/workflows/perf.yml" \
    "$ROOT/.github/workflows/terminal-comparison.yml" "$ROOT/.github/workflows/upstream-benchmarks.yml"
fi

exec "$PY" "$ROOT/scripts/check-workflow-supply-chain.py" --root "$ROOT"
