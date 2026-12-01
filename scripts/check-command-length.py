#!/usr/bin/env python3
"""Fail when a compiler command Cargo builds for a workspace target nears Windows' length limit.

Windows refuses a command line over 32,767 characters (os error 206). Cargo retries such a
command through an @argfile, but only the program it starts reads that file, so a long command
must never depend on the retry. This reads the commands from `cargo ... -v` output (the
`Running` lines), measures each one, and fails above `LIMIT`, naming the target and what makes
it long.
"""
from __future__ import annotations

import argparse
import re
import subprocess
import sys
import time
from collections import Counter

# Below Windows' 32,767, with room for a path or toolchain that is longer than CI's.
LIMIT = 30_000

_RUNNING = re.compile(r"^\s*Running `(?P<command>.*)`\s*$")
# Cargo colours its status words when CARGO_TERM_COLOR=always, as CI sets it.
_ANSI = re.compile(r"\x1b\[[0-9;]*m")
_CRATE = re.compile(r"--crate-name (\S+)")


def commands(output: str) -> list[str]:
    """The compiler commands in Cargo's verbose `output`."""
    found = []
    for line in _ANSI.sub("", output).splitlines():
        match = _RUNNING.match(line)
        if match:
            found.append(match.group("command"))
    return found


def breakdown(command: str) -> str:
    """Which flags take the room in `command`, largest first."""
    sizes: Counter[str] = Counter()
    for flag, value in re.findall(r"(-L|--extern|--check-cfg|--cfg|-C) (\S+)", command):
        sizes[flag] += len(flag) + 1 + len(value)
    return ", ".join(f"{flag} {size}" for flag, size in sizes.most_common())


def too_long(output: str, limit: int = LIMIT) -> list[str]:
    """One message per compiler command in `output` longer than `limit` characters."""
    problems = []
    for command in commands(output):
        if len(command) > limit:
            crate = _CRATE.search(command)
            name = crate.group(1) if crate else "?"
            problems.append(f"{name}: {len(command)} characters, over {limit} ({breakdown(command)})")
    return problems


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cargo", nargs=argparse.REMAINDER,
                        help="a cargo command; -v is added and its compiler commands are measured")
    args = parser.parse_args(argv)
    cargo = args.cargo[1:] if args.cargo[:1] == ["--"] else args.cargo
    if not cargo or cargo[0] != "cargo":
        print("check-command-length: give a cargo command after --", file=sys.stderr)
        return 2
    if cargo[1] == "rustc":
        # A fresh value each run makes Cargo rebuild the final target, so its command is printed
        # even when an earlier step already built it.
        probe = f"sonicterm_command_length_probe=\"{time.time_ns()}\""
        cargo = [*cargo, *([] if "--" in cargo else ["--"]), "--cfg", probe,
                 "--check-cfg", "cfg(sonicterm_command_length_probe, values(any()))"]
    run = subprocess.run([*cargo[:2], "-v", "--color", "never", *cargo[2:]], capture_output=True, text=True,
                         errors="replace")
    output = run.stdout + run.stderr
    measured = commands(output)
    if run.returncode == 0 and not measured:
        print("check-command-length: Cargo ran no compiler command to measure", file=sys.stderr)
        return 1
    problems = too_long(output)
    for problem in problems:
        print(f"check-command-length: {problem}")
    longest = max((len(command) for command in measured), default=0)
    print(f"check-command-length: {'FAIL' if problems else 'PASS'}; {len(measured)} commands; "
          f"longest {longest} of {LIMIT}")
    if run.returncode != 0:
        print(output[-4000:], file=sys.stderr)
        return run.returncode
    return 1 if problems else 0


if __name__ == "__main__":
    raise SystemExit(main())
