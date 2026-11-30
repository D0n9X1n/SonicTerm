#!/usr/bin/env bash
# scoped-mux-begin: the header comment of this gate step; the script runs only python3
# Refuse any tmux or rmux word in tracked tooling or tests not followed at once by `-L <name>`,
# `-S <path>` or `-V`, and any `kill-server` without such a call before it, unless the line
# carries a `scoped-mux:` allow comment saying why: a call that names no server reaches the
# user's default one, and its `kill-server` ends every session they have. The checker's
# contract tests run first, so a pattern regression cannot pass the scan.
# scoped-mux-end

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
