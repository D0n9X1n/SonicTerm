"""Private X11 session for a hosted Linux comparison."""

from __future__ import annotations

from contextlib import contextmanager
import os
from pathlib import Path
import platform
import re
import select
import shutil
import time
from typing import Callable, Mapping

import mcp_smoke_process
import perf_focus
import perf_outcomes
import perf_settings


ICD_DIR = Path("/usr/share/vulkan/icd.d")
START_TIMEOUT_S = 10


class Unavailable(RuntimeError):
    """The runner cannot provide the prescribed X11 environment."""


def _prerequisites(environ: Mapping[str, str]) -> Path:
    if perf_focus.has_user_session(environ):
        raise Unavailable("requires a GitHub-hosted runner")
    for name in ("/bin/zsh", "Xvfb", "openbox", "xdotool", "xdpyinfo", "dpkg-query"):
        if not shutil.which(name, path=environ.get("PATH")):
            raise Unavailable(f"missing {name}")
    # A multiarch image may also contain ICDs for incompatible Vulkan loaders.
    for candidate in (ICD_DIR / f"lvp_icd.{platform.machine()}.json", ICD_DIR / "lvp_icd.json"):
        if candidate.is_file() and os.access(candidate, os.R_OK):
            return candidate
    raise Unavailable(f"missing lavapipe ICD in {ICD_DIR}")


def _display_number(descriptor: int) -> str:
    # A readable descriptor can hold only part of a line. Never block on a second read.
    deadline = time.monotonic() + START_TIMEOUT_S
    raw = b""
    while b"\n" not in raw and len(raw) < 8:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([descriptor], [], [], remaining)[0]:
            raise Unavailable("Xvfb -displayfd timed out")
        chunk = os.read(descriptor, 32)
        if not chunk:
            break
        raw += chunk
    if not re.fullmatch(rb"[0-9]{1,5}\n", raw):
        raise Unavailable(f"invalid Xvfb display number: {raw!r}")
    return ":" + raw[:-1].decode("ascii")


def _early_exits(processes: dict) -> list[str]:
    return [f"{name} pid {process.pid} exited early (exit {code})" for name, process in processes.items()
            if (code := process.poll()) is not None]


def _require_live(processes: dict) -> None:
    if exited := _early_exits(processes):
        raise Unavailable("; ".join(exited))


def _start(owned, run: Callable, env: dict[str, str], record: dict) -> dict:
    packages = ("xvfb", "openbox", "xdotool", "x11-utils", "mesa-vulkan-drivers", "zsh")
    versions = run(["dpkg-query", "-W", "-f=${Package}\t${Version}\n", *packages], perf_settings.ROOT, 5, env)
    if versions.returncode:
        raise Unavailable(f"dpkg-query exit {versions.returncode}: {versions.stderr!r}")
    for line in versions.stdout.decode("utf-8", "replace").splitlines():
        package, _, version = line.partition("\t")
        if not package or not version:
            raise Unavailable(f"invalid dpkg-query record: {line!r}")
        record["versions"][package] = version
    if not record["versions"]:
        raise Unavailable("dpkg-query returned no versions")

    reader, writer = os.pipe()
    try:
        try:
            server = owned.launch(["Xvfb", "-displayfd", str(writer), "-screen", "0", "3200x2000x24", "-nolisten", "tcp"],
                                  env=env, pass_fds=(writer,)).process
            record["xvfb_pid"] = server.pid
        finally:
            os.close(writer)
        display = _display_number(reader)
    finally:
        os.close(reader)
    record["display"] = display
    env.update(DISPLAY=display, SONICTERM_PERF_X11_DISPLAY=display, SONICTERM_PERF_XVFB_PID=str(server.pid))
    processes = {"Xvfb": server}
    info = run(["xdpyinfo"], perf_settings.ROOT, 3, env)
    if info.returncode:
        raise Unavailable(f"xdpyinfo exit {info.returncode} for {display}: {info.stderr!r}")
    _require_live(processes)
    processes["openbox"] = owned.launch(["openbox", "--sm-disable"], env=env).process
    record["wm_pid"] = processes["openbox"].pid
    # The EWMH desktop reply proves WM readiness only if both processes survived the query.
    deadline = time.monotonic() + START_TIMEOUT_S
    while time.monotonic() < deadline:
        _require_live(processes)
        desktop = run(["xdotool", "get_desktop"], perf_settings.ROOT, 1, env)
        if not desktop.returncode and desktop.stdout.strip().isdigit():
            _require_live(processes)
            return processes
        time.sleep(0.1)
    raise Unavailable("openbox did not become ready")


@contextmanager
def owned_display(environ: Mapping[str, str], out: Path, run: Callable | None = None, owned=None):
    """Yield a scoped environment; only the registry's own children may be stopped."""
    if owned is None:
        owned = mcp_smoke_process.Owned()
    env = dict(environ)
    for key in ("DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET", "XAUTHORITY", "SONICTERM_PERF_X11_DISPLAY",
                "SONICTERM_PERF_XVFB_PID"):
        env.pop(key, None)
    record = dict(display="", xvfb_pid=0, wm_pid=0, icd="", versions={}, settled=False, problems=[])
    processes = {}
    try:
        try:
            icd = str(_prerequisites(environ))
            record["icd"] = icd
            env.update(WINIT_X11_SCALE_FACTOR="1", WGPU_BACKEND="vulkan", VK_ICD_FILENAMES=icd, VK_DRIVER_FILES=icd,
                       XDG_SESSION_TYPE="x11", XDG_CONFIG_HOME=str(out / "config"),
                       SONICTERM_CONFIG_DIR=str(out / "config" / "sonicterm"), SONICTERM_LOG_DIR=str(out / "logs"))
            if run is None:
                run = perf_settings.load_gate().SMOKE_RUNNER.run_command
            processes = _start(owned, run, env, record)
        except (Unavailable, OSError) as error:
            record["problems"].append(str(error))
            raise Unavailable(str(error)) from error
        yield env
    finally:
        try:
            exited = _early_exits(processes)
        except OSError as error:
            exited = [f"cannot verify display process: {error}"]
        finally:
            failures = owned.cleanup()
        record["settled"] = not failures
        record["problems"].extend(exited + failures)
        perf_outcomes._write_json(out / "linux-display.json", record)
        if exited or failures:
            raise OSError("; ".join(exited + failures))
