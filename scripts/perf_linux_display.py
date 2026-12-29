"""Private X11 session for a comparison on a hosted Linux runner."""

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
import perf_signals


ICD_DIR = Path("/usr/share/vulkan/icd.d")
START_TIMEOUT_S = 10
# Larger than any scenario's window with its frame, so the bottom right pixel stays outside every window.
SCREEN_WIDTH_PX, SCREEN_HEIGHT_PX = 3200, 2000
DISPLAY_FILE = "linux-display.json"
PACKAGES = ("xvfb", "openbox", "xdotool", "x11-utils", "mesa-vulkan-drivers", "zsh")
# The title probe_occlusion.rs gives the window S12 covers the terminal with.
COVER_TITLE = "perf_scenarios cover"
# Openbox focuses each new window. The cover must stay above the terminal without taking its focus, which would
# invalidate the run.
OPENBOX_CONFIG = f"""<?xml version="1.0" encoding="UTF-8"?>
<openbox_config xmlns="http://openbox.org/3.4/rc">
  <applications>
    <application title="{COVER_TITLE}">
      <focus>no</focus>
      <layer>above</layer>
    </application>
  </applications>
</openbox_config>
"""


class Unavailable(RuntimeError):
    """The runner cannot provide the X11 session a comparison needs."""


def _prerequisites(environ: Mapping[str, str]) -> Path:
    """The one lavapipe driver file to force, once the runner and every tool are there."""
    if perf_focus.has_user_session(environ):
        raise Unavailable("it needs a GitHub-hosted runner")
    # The role script runs /bin/zsh by this path, so a zsh elsewhere on PATH does not serve it.
    for name in ("/bin/zsh", "Xvfb", "openbox", "xdotool", "xdpyinfo", "dpkg-query"):
        if not shutil.which(name, path=environ.get("PATH")):
            raise Unavailable(f"missing {name}")
    # A multiarch image may also hold drivers for another architecture.
    for candidate in (ICD_DIR / f"lvp_icd.{platform.machine()}.json", ICD_DIR / "lvp_icd.json"):
        if candidate.is_file() and os.access(candidate, os.R_OK):
            return candidate
    raise Unavailable(f"missing the lavapipe driver file in {ICD_DIR}")


def _display_number(descriptor: int) -> str:
    """Read the display Xvfb chose; a pipe can hold only part of the line, so no read may block."""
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


def _early_exits(processes: Mapping[str, object]) -> list[str]:
    return [f"{name} pid {process.pid} exited early (exit {code})" for name, process in processes.items()
            if (code := process.poll()) is not None]


def _require_live(processes: Mapping[str, object]) -> None:
    if exited := _early_exits(processes):
        raise Unavailable("; ".join(exited))


def _query(run: Callable, argv: list[str], timeout_s: int, env: Mapping[str, str]) -> bytes:
    """One bounded command's output; a failure or a deadline (exit 124) makes the display unavailable."""
    completed = run(argv, perf_settings.ROOT, timeout_s, env)
    if completed.returncode:
        raise Unavailable(f"{' '.join(argv)} exit {completed.returncode}: {completed.stderr!r}")
    return completed.stdout


def _start(owned, run: Callable, env: dict[str, str], out: Path, record: dict, processes: dict) -> None:
    """Start Xvfb and Openbox, and point `env` at them; each started process enters `processes` at once."""
    listing = _query(run, ["dpkg-query", "-W", "-f=${Package}\t${Version}\n", *PACKAGES], 5, env)
    record["versions"] = dict(line.split("\t", 1) for line in listing.decode("utf-8", "replace").splitlines()
                              if "\t" in line)
    reader, writer = os.pipe()
    try:
        try:
            server = owned.launch(["Xvfb", "-displayfd", str(writer), "-screen", "0",
                                   f"{SCREEN_WIDTH_PX}x{SCREEN_HEIGHT_PX}x24", "-nolisten", "tcp"],
                                  env=env, pass_fds=(writer,)).process
            processes["Xvfb"] = server
            record["xvfb_pid"] = server.pid
        finally:
            os.close(writer)
        display = _display_number(reader)
    finally:
        os.close(reader)
    record["display"] = display
    env.update(DISPLAY=display, SONICTERM_PERF_X11_DISPLAY=display, SONICTERM_PERF_XVFB_PID=str(server.pid))
    _query(run, ["xdpyinfo"], 3, env)
    _require_live(processes)
    config = out / "openbox.xml"
    config.write_text(OPENBOX_CONFIG, encoding="utf-8")
    processes["openbox"] = owned.launch(["openbox", "--sm-disable", "--config-file", str(config)], env=env).process
    record["wm_pid"] = processes["openbox"].pid
    deadline = time.monotonic() + START_TIMEOUT_S
    while time.monotonic() < deadline:
        _require_live(processes)
        # A window manager answers for its desktop once it manages windows; a dead one's answer proves nothing.
        desktop = run(["xdotool", "get_desktop"], perf_settings.ROOT, 1, env)
        if not desktop.returncode and desktop.stdout.strip().isdigit():
            # The pointer starts at the screen's center, under the window. Uncovering that window would move it
            # onto the terminal again, which the harness refuses as physical input.
            _query(run, ["xdotool", "mousemove", str(SCREEN_WIDTH_PX - 1), str(SCREEN_HEIGHT_PX - 1)], 3, env)
            _require_live(processes)
            return
        time.sleep(0.1)
    raise Unavailable("openbox did not become ready")


@contextmanager
def owned_display(environ: Mapping[str, str], out: Path, run: Callable, owned=None):
    """Yield the environment a Linux harness run needs, on an Xvfb this comparison starts and always stops.

    The inherited display is never used. `linux-display.json` in `out` records the server, the window manager,
    the driver file and the package versions, and whether both processes ended with the comparison. A stop signal
    that arrives while the display starts or stops is held until every started process is registered or gone.
    """
    owned = mcp_smoke_process.Owned() if owned is None else owned
    env = {key: value for key, value in environ.items()
           if key not in ("DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET", "XAUTHORITY", "SONICTERM_PERF_X11_DISPLAY",
                          "SONICTERM_PERF_XVFB_PID")}
    record = dict(display="", xvfb_pid=0, wm_pid=0, icd="", versions={}, settled=False, problems=[])
    processes: dict[str, object] = {}
    with perf_signals.StopSignals() as signals:
        signals.hold()
        try:
            try:
                icd = str(_prerequisites(environ))
                record["icd"] = icd
                env.update(WINIT_X11_SCALE_FACTOR="1", WGPU_BACKEND="vulkan", VK_ICD_FILENAMES=icd, VK_DRIVER_FILES=icd,
                           XDG_SESSION_TYPE="x11")
                _start(owned, run, env, out, record, processes)
            except (Unavailable, OSError) as error:
                record["problems"].append(str(error))
                raise Unavailable(str(error)) from error
            signals.check()
            yield env
        finally:
            try:
                exited = _early_exits(processes)
            except OSError as error:
                exited = [f"cannot read a display process: {error}"]
            failures = owned.cleanup()
            record["settled"] = not failures
            record["problems"].extend(exited + failures)
            perf_outcomes._write_json(out / DISPLAY_FILE, record)
            if exited or failures:
                raise OSError("; ".join(exited + failures))
        signals.check()
