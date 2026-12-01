#!/usr/bin/env bash
# Fail on any multiplexer program name written in tracked code outside its helper modules: a
# multiplexer that names no private server reaches the user's default one, and killing that
# server ends every session they have. The checker is deny by default, reads no call forms, and
# allows only the reasoned entries in its own ALLOWLIST. The helper's and the checker's contract
# tests run first, so a regression cannot pass the scan.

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
