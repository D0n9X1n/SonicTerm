#!/usr/bin/env python3
"""Prove that long compiler commands reach the toolchain's own driver through an @argfile.

Windows refuses a command line over 32,767 characters (os error 206), and Cargo 1.100's
build-dir layout gives every dependency its own `-L dependency=` entry, so the cfg-on harness
lints are over 30,000 characters on Windows. Cargo retries such a command through an @argfile,
which only the program Cargo starts reads, so the lint's wrapper is the toolchain's own
clippy-driver. This step proves that two ways:

- The cfg-on harness lint plans run with Cargo forced to use an argfile. A recording wrapper in
  front of the real driver must see an `@file` argument, or the step fails. It also reports
  every compiler command's length, and warns above 30,000.
- The toolchain's own rustc and clippy-driver each compile a trivial crate from a generated
  argfile of over 40,000 characters, without Cargo.
"""
from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
import time
from collections import Counter
from pathlib import Path
from typing import Mapping

# A command over this many characters is reported as a warning; Windows refuses one over 32,767 inline.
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


def verdict(*, warnings: list[str], argfile_seen: bool, direct_ok: bool) -> int:
    """The step's exit code: a long command only warns; a missed argfile or a driver that cannot read one fails."""
    del warnings
    return 0 if argfile_seen and direct_ok else 1


def argfile_used(recorded: list[list[str]]) -> bool:
    """Whether any recorded compiler invocation received its arguments as one `@file`."""
    return any(len(argv) == 2 and argv[1].startswith("@") for argv in recorded)


def long_argfile_lines(source: Path, out_dir: Path) -> list[str]:
    """Arguments that compile `source` to metadata in `out_dir`, padded with harmless `--cfg` flags to over
    40,000 characters."""
    lines = ["--crate-name", "argfile_probe", "--crate-type", "lib", "--edition=2021", "--emit=metadata",
             "--out-dir", str(out_dir)]
    padding = 0
    while sum(len(line) + 1 for line in lines) <= 40_000:
        lines += ["--cfg", f"sonicterm_argfile_padding_{padding:05d}_{'x' * 40}"]
        padding += 1
    return [*lines, str(source)]


def direct_argfile_check(environ: Mapping[str, str]) -> bool:
    """Compile a trivial crate with the toolchain's own rustc and clippy-driver from a 40,000+ character argfile."""
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import gate_harness
    import tempfile
    sysroot = subprocess.run(["rustc", "--print", "sysroot"], capture_output=True, text=True, check=True,
                             env=dict(environ)).stdout.strip()
    suffix = ".exe" if sys.platform == "win32" else ""
    rustc = Path(sysroot) / "bin" / f"rustc{suffix}"
    drivers = [("rustc", [str(rustc)]),
               ("clippy-driver", [gate_harness.toolchain_clippy_driver(environ), str(rustc)])]
    ok = True
    with tempfile.TemporaryDirectory(prefix="sonicterm-argfile-") as directory:
        root = Path(directory)
        source = root / "lib.rs"
        source.write_text("pub fn probe() -> u32 { 1 }\n", encoding="utf-8")
        argfile = root / "args.txt"
        argfile.write_text("\n".join(long_argfile_lines(source, root / "out")) + "\n", encoding="utf-8")
        for name, program in drivers:
            run = subprocess.run([*program, f"@{argfile}"], capture_output=True, text=True, errors="replace",
                                 env=dict(environ))
            size = argfile.stat().st_size
            if run.returncode == 0:
                print(f"check-command-length: {name} read a {size}-byte argfile and compiled")
            else:
                ok = False
                print(f"check-command-length: {name} failed on a {size}-byte argfile: {run.stderr[-2000:]}")
    return ok


_RECORDER = """import os, sys, subprocess
argv = sys.argv[1:]
with open(os.path.join(os.environ["SONICTERM_ARGV_RECORD"], f"{os.getpid()}.txt"), "w", encoding="utf-8") as out:
    out.write("\\n".join(argv))
sys.exit(subprocess.call([os.environ["SONICTERM_REAL_WRAPPER"], *argv]))
"""


def measure(cargo: list[str], environ: Mapping[str, str]) -> tuple[int, str, list[str]]:
    """Run one `cargo rustc` plan verbosely and uncoloured, rebuilding its final target, and return the exit
    code, the output and the compiler commands it ran."""
    # A fresh value each run makes Cargo rebuild the final target, so its command is printed
    # even when an earlier step already built it.
    probe = f"sonicterm_command_length_probe=\"{time.time_ns()}\""
    cargo = [*cargo, *([] if "--" in cargo else ["--"]), "--cfg", probe,
             "--check-cfg", "cfg(sonicterm_command_length_probe, values(any()))"]
    run = subprocess.run([*cargo[:2], "-v", "--color", "never", *cargo[2:]], capture_output=True, text=True,
                         errors="replace", env=dict(environ))
    output = run.stdout + run.stderr
    return run.returncode, output, commands(output)


def harness_lint_plans(environ: Mapping[str, str]) -> list[tuple[list[str], dict[str, str]]]:
    """The cfg-on lint plans the gate runs for every harness API step, each with the environment it runs in:
    the harness flags, and the toolchain's own clippy-driver as the workspace wrapper."""
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import gate_catalog
    import gate_harness
    plans = []
    for step in gate_catalog.STEPS:
        if step.harness_cfgs is None or step.argv[1:2] != ("clippy",):
            continue
        environment = gate_harness.harness_dependency_environment(environ, step.harness_cfgs)
        for plan in gate_harness.target_compile_steps(step):
            if plan.argv[1] != "rustc":
                # When: the plan is the cfg-off all-targets lint, which compiles no harness cfg.
                continue
            resolved = gate_harness.with_toolchain_clippy_driver(plan, environment)
            plans.append((list(resolved.argv), {**environment, **dict(resolved.env)}))
    return plans


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--harness-lints", action="store_true",
                        help="measure every cfg-on harness lint plan the gate runs, with its real wrapper")
    parser.add_argument("cargo", nargs=argparse.REMAINDER,
                        help="a cargo rustc command; -v is added and its compiler commands are measured")
    args = parser.parse_args(argv)
    cargo = args.cargo[1:] if args.cargo[:1] == ["--"] else args.cargo
    if args.harness_lints:
        plans = harness_lint_plans(os.environ)
    elif cargo[:2] == ["cargo", "rustc"]:
        plans = [(cargo, dict(os.environ))]
    else:
        print("check-command-length: give --harness-lints or a cargo rustc command after --", file=sys.stderr)
        return 2
    if not plans:
        print("check-command-length: no plan to measure", file=sys.stderr)
        return 1
    import tempfile
    warnings: list[str] = []
    measured: list[str] = []
    recorded: list[list[str]] = []
    with tempfile.TemporaryDirectory(prefix="sonicterm-argv-") as directory:
        record = Path(directory)
        recorder = record / "record.py"
        recorder.write_text(_RECORDER, encoding="utf-8")
        for plan, environment in plans:
            forced = dict(environment)
            real = forced.get("RUSTC_WORKSPACE_WRAPPER")
            if real:
                # The recorder sits in front of the real wrapper, so what Cargo hands it is what the driver gets.
                forced.update(SONICTERM_ARGV_RECORD=str(record), SONICTERM_REAL_WRAPPER=real)
                forced["RUSTC_WORKSPACE_WRAPPER"] = str(_wrapper_launcher(record, recorder))
            # Cargo's own switch to always take its argfile path; a missing argfile below fails the step.
            forced["__CARGO_TEST_FORCE_ARGFILE"] = "1"
            code, output, ran = measure(plan, forced)
            if code != 0:
                print(output[-4000:], file=sys.stderr)
                return code
            if not ran:
                print(f"check-command-length: Cargo ran no compiler command to measure for {' '.join(plan)}",
                      file=sys.stderr)
                return 1
            measured.extend(ran)
            warnings.extend(too_long(output))
        for entry in sorted(record.glob("*.txt")):
            recorded.append(entry.read_text(encoding="utf-8").split("\n"))
    for warning in warnings:
        print(f"check-command-length: warning: {warning}")
    seen = argfile_used(recorded)
    if not seen:
        print("check-command-length: Cargo handed the driver no @argfile, so the long-command path is unproved")
    direct = direct_argfile_check(os.environ)
    longest = max(len(command) for command in measured)
    code = verdict(warnings=warnings, argfile_seen=seen, direct_ok=direct)
    print(f"check-command-length: {'PASS' if code == 0 else 'FAIL'}; {len(plans)} plans; {len(measured)} commands; "
          f"longest {longest} ({'over' if longest > LIMIT else 'under'} {LIMIT}); argfile seen: {seen}; "
          f"direct argfile: {direct}")
    return code


def _wrapper_launcher(record: Path, recorder: Path) -> Path:
    """An executable that runs the recorder under this Python, as Cargo's workspace wrapper."""
    if sys.platform == "win32":
        launcher = record / "record.cmd"
        launcher.write_text(f'@"{sys.executable}" "{recorder}" %*\r\n', encoding="utf-8")
    else:
        launcher = record / "record.sh"
        launcher.write_text(f'#!/bin/sh\nexec "{sys.executable}" "{recorder}" "$@"\n', encoding="utf-8")
        launcher.chmod(0o755)
    return launcher


if __name__ == "__main__":
    raise SystemExit(main())
