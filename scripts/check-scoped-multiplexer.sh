#!/usr/bin/env bash
# Refuse a tmux or rmux call in tracked tooling or tests without its own `-L` or `-S` server: one
# that names neither reaches the user's default server, and its `kill-server` ends every session
# they have. The checker's contract tests run first, so a pattern regression cannot pass the scan.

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
  "$PY" check-scoped-multiplexer_tests.py
)
"$PY" "$ROOT/scripts/check-scoped-multiplexer.py" --root "$ROOT"
