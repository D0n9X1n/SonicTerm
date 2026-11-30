#!/usr/bin/env bash
# Refuse any tmux or rmux started from tracked tooling or tests other than through its helper,
# which names the private server first: a call that names no server reaches the user's default
# one, and killing that server ends every session they have. The checker reads structure
# (Python ast, Rust literals, shell command position), so prose is never a finding. The
# helper's and the checker's contract tests run first, so a regression cannot pass the scan.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
if command -v python3 >/dev/null 2>&1; then
  PY=python3
elif command -v python >/dev/null 2>&1; then
  PY=python
else
  printf 'python3 or python is required for the multiplexer scope checker\n' >&2
  exit 1
fi

(
  cd "$ROOT/scripts"
  "$PY" multiplexer_tests.py
  "$PY" check-scoped-multiplexer_tests.py
)
"$PY" "$ROOT/scripts/check-scoped-multiplexer.py" --root "$ROOT"
