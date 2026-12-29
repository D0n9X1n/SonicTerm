#!/usr/bin/env python3
"""Compare SonicTerm with other terminals on one macOS or Windows machine.

`fetch` downloads the pinned builds in `terminal-compare.json` and unpacks them into a folder; nothing
is installed. `run` opens each terminal in turn with the same grid, font and requested history, runs
`probe` inside it, and records the terminal's own CPU time and memory from outside. `report` turns the
records into a Markdown table, and with `--require-lead` applies the rules of
`terminal_compare_release.py` for a release. A block is one run of every terminal; the order changes from block to
block, so no terminal always goes first. When the blocks suspect that SonicTerm got worse since its previous
release, `run` adds blocks of only those two builds. The first word of an app's name says which terminal it is, so
two builds of one can run together, as `SonicTerm` and `SonicTerm candidate`.

What the numbers mean: a probe time ends when the terminal answers a cursor-position query sent after
the output, so it covers reading and interpreting that output. It is not the time until the picture is
on the screen, and no key is pressed.

What only Windows does differently is in `terminal_compare_windows.py`; see `host`. The output itself is in
`terminal_compare_workload.py`, and the table in `terminal_compare_report.py`.
"""
import argparse
import ctypes
import functools
import hashlib
import importlib.util
import json
import math
import os
import platform
import plistlib
import re
import select
import shlex
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path

SCHEMA = "terminal-compare-5"
SYSTEM = "macOS"
PINS = Path(__file__).with_suffix(".json")
RELEASES = "https://github.com/D0n9X1n/SonicTerm/releases/download"
# SonicTerm caps a pane's cells, which at this grid leaves room for more history rows than these.
COLS, ROWS, HISTORY_ROWS, FONT, FONT_PT = 120, 32, 8_000, "Menlo", 13
# What a file states for the system it was measured on; `report` may run on another one.
FONT_LABELS = {"macOS": f"{FONT} {FONT_PT}", "Windows": "Consolas 14 px"}
# Ghostty limits history by bytes and has no row setting; this is far more than the rows need.
GHOSTTY_HISTORY_BYTES = 20_000_000
QUERY = b"\x1b[6n"
REPLY = re.compile(rb"\x1b\[(\d+);(\d+)R")
# The newest SonicTerm for macOS that takes no command and opens another grid than its config asks for.
LAST_SONICTERM_WITHOUT_COMMAND = (1, 6, 3)
# SonicTerm's cursor blinks for 15 s after the last output and then rests.
REST_AFTER_S = 16.0
REPLY_TIMEOUT_S, MARK_TIMEOUT_S, HELPER_TIMEOUT_S = 60, 5, 120
MIN_SAMPLES = 100
# A build of this name is SonicTerm's previous release, against which `report --require-lead` looks for losses.
# It is measured like any other terminal, but SonicTerm does not compete with itself for the best median.
PREVIOUS = "SonicTerm previous"


class Failed(Exception):
    """A run or a file that cannot be compared."""


@functools.lru_cache(maxsize=None)
def release_rules():
    """The module that decides whether a comparison lets a release go out."""
    return sibling("terminal_compare_release")


@functools.lru_cache(maxsize=None)
def table():
    """The module that checks a comparison's file and prints its table."""
    return sibling("terminal_compare_report")


def sibling(name):
    """A module beside this script, which an isolated interpreter does not find by itself."""
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(f"{name}.py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    module.core = sys.modules[__name__]
    return module


workload = sibling("terminal_compare_workload")


@functools.lru_cache(maxsize=None)
def host():
    """The module whose names fit this system: this one, or its Windows half."""
    if sys.platform != "win32":
        return sys.modules[__name__]
    return sibling("terminal_compare_windows")


def percentile(values, percent):
    """Nearest-rank percentile."""
    return sorted(values)[math.ceil(len(values) * percent / 100) - 1]


def helper(argv, timeout_s=HELPER_TIMEOUT_S):
    """Run a system tool to its end within a deadline and return its output."""
    try:
        return subprocess.run(argv, capture_output=True, text=True, check=True, timeout=timeout_s,
                              stdin=subprocess.DEVNULL).stdout
    except subprocess.CalledProcessError as error:
        raise Failed(f"{Path(argv[0]).name} failed: {(error.stderr or '').strip()}") from error
    except (OSError, subprocess.TimeoutExpired) as error:
        raise Failed(f"{Path(argv[0]).name} failed: {error}") from error


@functools.lru_cache(maxsize=None)
def payload_facts(case, mib):
    """The size and hash a valid run of `case` must report."""
    data = workload.payload(case, workload.size_bytes(case, mib))
    return len(data), hashlib.sha256(data).hexdigest()


# --- inside a terminal ---------------------------------------------------------------------------


class Console:
    """The terminal device the probe runs in, raw while entered."""
    resizes = 0

    def __enter__(self):
        import termios
        import tty
        self.saved = termios.tcgetattr(0)
        tty.setraw(0)
        return self

    def __exit__(self, *_failure):
        import termios
        termios.tcsetattr(0, termios.TCSANOW, self.saved)

    def write(self, data):
        view = memoryview(data)
        while view:
            view = view[os.write(1, view[:65536]):]

    def read(self, left_s):
        """The bytes that arrive within `left_s` seconds, or nothing."""
        return os.read(0, 256) if select.select([0], [], [], left_s)[0] else b""

    def drop_input(self):
        import termios
        termios.tcflush(0, termios.TCIFLUSH)

    def size(self):
        return tuple(os.get_terminal_size(1))

    def settled(self):
        """Whether the window has the common grid and told its size in pixels. A terminal may start the program
        before it knows that size, and the system reports it as one more resize."""
        import fcntl
        import termios
        rows, columns, width_px, height_px = struct.unpack("HHHH", fcntl.ioctl(1, termios.TIOCGWINSZ, bytes(8)))
        return (columns, rows) == (COLS, ROWS) and width_px > 0 and height_px > 0

    def request_grid(self):
        self.write(f"\x1b[8;{ROWS};{COLS}t".encode())

    def watch_resizes(self):
        def note(_number, _frame):
            self.resizes += 1
        signal.signal(signal.SIGWINCH, note)

    def resized(self):
        """Whether the window was resized since `watch_resizes`, even if it was put back."""
        return self.resizes > 0


class Queries:
    """Cursor queries whose answers cannot be confused: each asks at a cell the last one did not."""

    def __init__(self, console):
        self.console, self.count = console, 0

    def answered(self, payload):
        """Nanoseconds from the first byte of `payload` to the terminal's report of the cell after it."""
        self.count += 1
        cell = (self.count % 23 + 2, self.count % 67 + 3)
        # Assembled first, so the copy is not timed.
        message = payload + f"\x1b[{cell[0]};{cell[1]}H".encode() + QUERY
        # An answer that arrives late must not count for this query.
        self.console.drop_input()
        started = time.perf_counter_ns()
        self.console.write(message)
        reply = b""
        while not reply.endswith(b"R"):
            left_s = REPLY_TIMEOUT_S - (time.perf_counter_ns() - started) / 1e9
            arrived = self.console.read(left_s) if left_s > 0 else b""
            if not arrived:
                raise Failed("the terminal did not answer")
            reply += arrived
        elapsed_ns = time.perf_counter_ns() - started
        match = REPLY.fullmatch(reply)
        if not match or tuple(map(int, match.groups())) != cell:
            raise Failed(f"asked about cell {cell}, but read {reply!r}")
        return elapsed_ns


def check_grid(console):
    columns, lines = console.size()
    if console.resized():
        raise Failed(f"the grid changed during the run; it is now {columns}x{lines}")
    if (columns, lines) != (COLS, ROWS):
        raise Failed(f"the grid is {columns}x{lines}, not {COLS}x{ROWS}")


def wait_for_grid(console):
    """Ask for the common grid and wait until the window has it. A terminal that never tells its size in pixels
    is measured after the wait."""
    console.request_grid()
    deadline = time.monotonic() + 5
    while not console.settled() and time.monotonic() < deadline:
        time.sleep(0.05)


def mark(out, name):
    """Tell the launcher that a stage begins or ends, and wait until it sampled the terminal."""
    Path(f"{out}.{name}").touch()
    deadline = time.monotonic() + MARK_TIMEOUT_S
    while not Path(f"{out}.{name}.seen").exists():
        if time.monotonic() > deadline:
            raise Failed(f"the launcher did not sample {name} in time")
        time.sleep(0.002)


def measure_idle(args):
    """Let the launcher sample a terminal with nothing to do: right after the last output, and again once a cursor
    that stops blinking has stopped."""
    mark(args.out, "idle-start")
    time.sleep(args.idle_s)
    mark(args.out, "idle-end")
    time.sleep(max(0, args.rest_after_s - args.idle_s))
    mark(args.out, "rest-start")
    time.sleep(args.idle_s)
    mark(args.out, "rest-end")


def measure(args, console):
    """The probe's work, once the terminal is raw. The grid is checked after every stage."""
    began_unix_s = time.time()
    queries = Queries(console)
    wait_for_grid(console)
    time.sleep(args.settle_s)
    # A window may still settle before this; from here on, any resize spoils the run.
    console.watch_resizes()
    check_grid(console)
    queries.answered(b"warm up\r\n")
    replies_ns = []
    for _ in range(args.samples):
        replies_ns.append(queries.answered(b"."))
        time.sleep(0.004)
    check_grid(console)
    console.write(b"\x1b[2J\x1b[H")
    measure_idle(args)
    check_grid(console)
    cases = {}
    # The order differs between blocks and is the same for every terminal in one.
    turn = args.block % len(workload.CASES)
    for case in workload.CASES[turn:] + workload.CASES[:turn]:
        data = workload.payload(case, workload.size_bytes(case, args.mib))
        console.write(workload.enter(case))
        queries.answered(workload.payload(case, 1))
        mark(args.out, f"{case}-start")
        writes_ns = []
        for _ in range(workload.WRITES):
            console.write(b"\x1b[H")
            writes_ns.append(queries.answered(data))
        mark(args.out, f"{case}-end")
        console.write(workload.leave(case))
        check_grid(console)
        cases[case] = {"bytes": len(data), "writes_ns": writes_ns,
                       "sha256": hashlib.sha256(data).hexdigest()}
        time.sleep(args.settle_s * 0.4)
    time.sleep(args.settle_s)
    # The launcher reads the memory of the whole run here, so a resize until then spoils it too.
    mark(args.out, "memory-end")
    check_grid(console)
    return {"schema": SCHEMA, "began_unix_s": began_unix_s, "replies_ns": replies_ns, "cases": cases,
            "grid": list(console.size())}


def probe(args):
    hello = Path(f"{args.out}.hello")
    hello.write_text(str(os.getpid()))
    hello.rename(f"{args.out}.pid")
    result = {"schema": SCHEMA, "error": "the probe stopped early"}
    try:
        with host().Console() as console:
            result = measure(args, console)
    except (Failed, OSError) as error:
        result = {"schema": SCHEMA, "error": str(error)}
    finally:
        partial = Path(f"{args.out}.partial")
        partial.write_text(json.dumps(result))
        partial.rename(args.out)
    # Stay open until the launcher ends the terminal, so none closes itself early.
    time.sleep(args.linger_s)


# --- downloads -----------------------------------------------------------------------------------


def download(url, archive):
    """Save `url` over HTTPS, redirects included."""
    helper(["/usr/bin/curl", "--fail", "--silent", "--show-error", "--location", "--retry", "3",
            "--proto", "=https", "--max-time", "900", "--output", str(archive), url], timeout_s=1000)


def unpack(archive, app, target):
    """Copy the bundle at `app` inside `archive`, a disk image or a ZIP, to `target`."""
    folder = archive.parent / "unpacked"
    folder.mkdir()
    if archive.suffix == ".zip":
        helper(["/usr/bin/ditto", "-x", "-k", str(archive), str(folder)])
        shutil.move(folder / app, target)
        return
    helper(["/usr/bin/hdiutil", "attach", "-quiet", "-nobrowse", "-readonly", "-mountpoint", str(folder),
            str(archive)])
    try:
        helper(["/usr/bin/ditto", str(folder / app), str(target)])
    finally:
        helper(["/usr/bin/hdiutil", "detach", "-quiet", "-force", str(folder)])


def check_release(tag, sha256, archive):
    """Refuse a release that is not named exactly, or without the hash its download must have."""
    if not re.fullmatch(r"v\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.+-]+)?", tag) or not re.fullmatch(r"[0-9a-f]{64}", sha256 or ""):
        raise Failed(f"a release needs a tag such as v1.6.3 and the SHA-256 of its {archive}")


def target_of(into, name):
    return into / f"{name}.app"


def release_pin(tag, sha256):
    """The pin of a SonicTerm version's Apple Silicon DMG."""
    check_release(tag, sha256, "Apple Silicon DMG")
    return {"version": tag, "sha256": sha256, "app": "SonicTerm.app",
            "url": f"{RELEASES}/{tag}/SonicTerm-{tag}-mac-aarch64.dmg"}


def recorded_sha256(folder, tag):
    """The SHA-256 that the build of version `tag` recorded beside the package it left in `folder`."""
    records = list(folder.glob("*.asset.json"))
    if len(records) != 1:
        raise Failed(f"{folder} holds {len(records)} build records (*.asset.json), not one")
    record = json.loads(records[0].read_text(encoding="utf-8"))
    if record.get("tag") != tag:
        raise Failed(f"{records[0].name} is a record of {record.get('tag')}, not of {tag}")
    return record.get("asset", {}).get("sha256")


def fetch(args):
    """Get each pinned build, refuse one whose bytes changed, and unpack its app. SonicTerm's package comes
    from its published release, or from the folder `args.package`, which then also states its hash."""
    pins, packages = json.loads(host().PINS.read_text()), {}
    if args.package and not args.release:
        raise Failed("--package needs --release, the version of that package")
    if args.release:
        sha256 = recorded_sha256(args.package, args.release) if args.package else args.release_sha256
        pin = pins["SonicTerm"] = host().release_pin(args.release, sha256)
        if args.package:
            packages["SonicTerm"] = args.package / Path(pin["url"]).name
            if not packages["SonicTerm"].is_file():
                raise Failed(f"{args.package} has no {packages['SonicTerm'].name}")
    if args.into.exists() and any(args.into.iterdir()):
        raise Failed(f"{args.into} is not empty; an older build there could be measured instead")
    args.into.mkdir(parents=True, exist_ok=True)
    for name, pin in pins.items():
        with tempfile.TemporaryDirectory(prefix="terminal-fetch-") as folder:
            archive = Path(folder, Path(pin["url"]).name)
            if name in packages:
                shutil.copyfile(packages[name], archive)
            else:
                host().download(pin["url"], archive)
            digest = hashlib.sha256(archive.read_bytes()).hexdigest()
            if digest != pin["sha256"]:
                raise Failed(f"{name}: expected SHA-256 {pin['sha256']}, got {digest}")
            host().unpack(archive, pin["app"], host().target_of(args.into, name))
        print(name, pin["version"], "ready", flush=True)


def previous(args):
    """Refuse a release unless both systems compare it with SonicTerm `args.tag`, the newest published one.
    A pin left behind would hide what got worse since."""
    for pins in PINS, PINS.with_name("terminal_compare_windows.json"):
        pin = json.loads(pins.read_text())[PREVIOUS]
        if pin["version"] != args.tag:
            raise Failed(f"{pins.name} pins {PREVIOUS} {pin['version']}; the newest published release is {args.tag}")
        if not pin["url"].startswith(f"{RELEASES}/{args.tag}/"):
            raise Failed(f"{pins.name} calls {PREVIOUS} {args.tag} but downloads {pin['url']}")


# --- outside: processes --------------------------------------------------------------------------


class Usage(ctypes.Structure):
    """`rusage_info_v4`, as `proc_pid_rusage` fills it."""
    _fields_ = [("uuid", ctypes.c_uint8 * 16)] + [(name, ctypes.c_uint64) for name in (
        "user_time", "system_time", "pkg_idle_wkups", "interrupt_wkups", "pageins", "wired_size",
        "resident_size", "phys_footprint", "proc_start_abstime", "proc_exit_abstime",
        "child_user_time", "child_system_time", "child_pkg_idle_wkups", "child_interrupt_wkups",
        "child_pageins", "child_elapsed_abstime", "diskio_bytesread", "diskio_byteswritten",
        "cpu_time_qos_default", "cpu_time_qos_maintenance", "cpu_time_qos_background",
        "cpu_time_qos_utility", "cpu_time_qos_legacy", "cpu_time_qos_user_initiated",
        "cpu_time_qos_user_interactive", "billed_system_time", "serviced_system_time",
        "logical_writes", "lifetime_max_phys_footprint", "instructions", "cycles", "billed_energy",
        "serviced_energy", "interval_max_phys_footprint", "runnable_time")]


class Timebase(ctypes.Structure):
    _fields_ = [("numerator", ctypes.c_uint32), ("denominator", ctypes.c_uint32)]


def usage(pid):
    """`pid`'s CPU seconds, current and lifetime-peak footprint, and the start time that identifies it."""
    system = ctypes.CDLL("/usr/lib/libSystem.B.dylib", use_errno=True)
    info, base = Usage(), Timebase()
    if system.proc_pid_rusage(pid, 4, ctypes.byref(info)) != 0:
        raise Failed(f"process {pid} is gone")
    system.mach_timebase_info(ctypes.byref(base))
    ticks = info.user_time + info.system_time
    return {"cpu_s": ticks * base.numerator / base.denominator / 1e9, "at_s": time.monotonic(),
            "footprint_bytes": info.phys_footprint, "peak_bytes": info.lifetime_max_phys_footprint,
            "started": info.proc_start_abstime}


def sample(pid, started):
    """`usage` of the process that began at `started`; another one may hold its number by now."""
    values = host().usage(pid)
    if values["started"] != started:
        raise Failed("the terminal ended during the run")
    return values


def processes():
    """Every process as pid -> (parent pid, executable path)."""
    table = {}
    for line in helper(["/bin/ps", "-axo", "pid=,ppid=,comm="], timeout_s=20).splitlines():
        fields = line.split(None, 2)
        if len(fields) == 3:
            table[int(fields[0])] = (int(fields[1]), fields[2])
    return table


def owner_of(probe_pid, binary, table, before):
    """The terminal this run opened: an ancestor of the probe that runs `binary` and was not among the
    processes `before` the launch, so a terminal this tool itself runs in is never taken for it."""
    pid = probe_pid
    for _ in range(16):
        if pid not in table:
            break
        parent, executable = table[pid]
        if pid in before:
            break
        if os.path.normcase(executable) == os.path.normcase(binary):
            return pid
        pid = parent
    raise Failed(f"the probe does not run inside {binary}")


def end_process(pid, started):
    """End the process `pid` if it is still the one that began at `started`."""
    for number, wait_s in ((signal.SIGTERM, 2.0), (signal.SIGKILL, 2.0)):
        deadline = time.monotonic() + wait_s
        try:
            if usage(pid)["started"] != started:
                return
            os.kill(pid, number)
            while time.monotonic() < deadline:
                if usage(pid)["started"] != started:
                    return
                time.sleep(0.02)
        except (Failed, ProcessLookupError):
            return


# --- outside: one run ----------------------------------------------------------------------------


def executable_in(app, name):
    """The executable `name` of the bundle, which must be a file inside it, links followed."""
    binary = app / "Contents/MacOS" / name
    if Path(name).name != name or not binary.is_file() or not binary.resolve().is_relative_to(app.resolve()):
        raise Failed(f"{app} has no executable {name} inside itself")
    return binary


def bundle(app):
    """The bundle's property list and its executable, which must be a file inside the bundle."""
    try:
        info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
        name = info["CFBundleExecutable"]
    except (OSError, ValueError, KeyError) as error:
        raise Failed(f"{app} is not an app: {error}") from error
    return info, executable_in(app, name)


def kind_of(name):
    """The terminal a display name stands for: its first word."""
    return name.split(" ")[0]


def takes_command(version):
    """Whether SonicTerm `version` runs a command given with `-e` in a window of the configured grid."""
    number = re.match(r"(\d+)\.(\d+)\.(\d+)", version)
    if not number:
        raise Failed(f"SonicTerm's version is {version}, so its launch options are not known")
    return tuple(map(int, number.groups())) > LAST_SONICTERM_WITHOUT_COMMAND


def sonicterm_plan(app, binary, scratch, command):
    """How to start SonicTerm: with `-e`, or for an older build with the probe in the shell's place."""
    # Its default line height is taller than the font's own, which the other terminals use.
    argv, cols, rows, shell_line, line_height = [str(binary), "-e", *command], COLS, ROWS, "", "line_height = 1.0\n"
    if not takes_command(app_version("SonicTerm", app)):
        # That build sizes its window from an assumed cell; these values open COLS x ROWS with FONT, and
        # the probe checks it.
        shell = scratch / "probe.sh"
        shell.write_text("#!/bin/sh\nexec " + shlex.join(command) + "\n")
        shell.chmod(0o700)
        argv, cols, rows, shell_line, line_height = [str(binary)], 107, 38, f'shell = "{shell}"\n', ""
    (scratch / "sonicterm.toml").write_text(
        f'[window]\ncols = {cols}\nrows = {rows}\n\n[terminal]\nscrollback = {HISTORY_ROWS}\n{shell_line}\n'
        f'[font]\nfamily = "{FONT}"\nsize = {FONT_PT}.0\n{line_height}')
    return argv, {"SONICTERM_CONFIG_DIR": str(scratch), "SONICTERM_LOG_DIR": str(scratch / "logs")}, binary


def launch_plan(name, app, scratch, command, wezterm_front_end=None):
    """The argument list, extra environment and executable of one terminal with the common setup.

    `wezterm_front_end` replaces WezTerm's default drawing API, for a Mac that lacks it."""
    binary = bundle(app)[1]
    environment = {}
    name = kind_of(name)
    if name == "SonicTerm":
        return sonicterm_plan(app, binary, scratch, command)
    if name == "kitty":
        options = [f"initial_window_width={COLS}c", f"initial_window_height={ROWS}c",
                   "remember_window_size=no", f"font_family={FONT}", f"font_size={FONT_PT}",
                   f"scrollback_lines={HISTORY_ROWS}", "update_check_interval=0",
                   "macos_quit_when_last_window_closed=yes"]
        flags = [part for option in options for part in ("-o", option)]
        return [str(binary), "--config", "NONE", *flags, *command], environment, binary
    if name == "Alacritty":
        config = scratch / "alacritty.toml"
        config.write_text(f'[window]\ndimensions = {{ columns = {COLS}, lines = {ROWS} }}\n'
                          f'[scrolling]\nhistory = {HISTORY_ROWS}\n[font]\nsize = {FONT_PT}\n'
                          f'normal = {{ family = "{FONT}" }}\n')
        return [str(binary), "--config-file", str(config), "-e", *command], environment, binary
    if name == "WezTerm":
        config = scratch / "wezterm.lua"
        front_end = f'front_end = "{wezterm_front_end}", ' if wezterm_front_end else ""
        config.write_text(f'local wezterm = require "wezterm"\nreturn {{ initial_cols = {COLS}, '
                          f'initial_rows = {ROWS}, scrollback_lines = {HISTORY_ROWS}, '
                          f'font = wezterm.font("{FONT}"), font_size = {FONT_PT}, '
                          f'{front_end}check_for_updates = false }}\n')
        gui = executable_in(app, "wezterm-gui")
        return [str(gui), "--config-file", str(config), "start", "--always-new-process", "--",
                *command], environment, gui
    if name == "Ghostty":
        config = scratch / "ghostty.conf"
        config.write_text(f'window-width = {COLS}\nwindow-height = {ROWS}\nfont-family = {FONT}\n'
                          f'font-size = {FONT_PT}\nscrollback-limit = {GHOSTTY_HISTORY_BYTES}\n'
                          'auto-update = off\nwindow-save-state = never\nconfirm-close-surface = false\n')
        # The bundle's executable does not open a window when started from a shell.
        return ["/usr/bin/open", "-n", "-a", str(app), "--args", "--config-default-files=false",
                f"--config-file={config}", "-e", *command], environment, binary
    raise Failed(f"no launch plan for {name}")


def app_version(name, app):
    """The version the measured app itself reports."""
    if kind_of(name) == "WezTerm":
        # Its property list holds a placeholder.
        return helper([str(executable_in(app, "wezterm")), "--version"], timeout_s=20).split()[-1]
    return str(bundle(app)[0].get("CFBundleShortVersionString", "unknown")).lstrip("v")


def clean_environment():
    """The caller's environment without another terminal's or a no-color profile's variables."""
    dropped = re.compile(r"^(TERM.*|COLORTERM|NO_COLOR|CLICOLOR.*|TMUX.*|STY|SSH_.*|KITTY_.*|GHOSTTY_.*"
                         r"|WEZTERM_.*|ALACRITTY_.*|ITERM_.*|SONICTERM_.*|LC_TERMINAL.*)$")
    return {key: value for key, value in os.environ.items() if not dropped.match(key)}


def add_cpu(record, stages):
    """Add each case's CPU time and the idle load from the launcher's samples at the stage marks."""
    def span(key):
        begin, end = stages.get(f"{key}-start"), stages.get(f"{key}-end")
        if begin is None or end is None:
            raise Failed(f"no CPU sample at both ends of {key}")
        cpu_s, wall_s = end["cpu_s"] - begin["cpu_s"], end["at_s"] - begin["at_s"]
        if cpu_s < 0 or wall_s <= 0:
            raise Failed(f"the CPU samples of {key} are out of order")
        return cpu_s, wall_s

    for case, result in record["cases"].items():
        result["cpu_s"] = span(case)[0]
    for key in ("idle", "rest"):
        cpu_s, wall_s = span(key)
        record[f"{key}_cpu_percent"] = 100 * cpu_s / wall_s


def watch_probe(out, binary, process, before, timeout_s):
    """Sample the terminal at each stage mark until the probe reports; its pid, identity and samples."""
    deadline = time.monotonic() + timeout_s
    pid_file, pid, started, stages = Path(f"{out}.pid"), None, None, {}
    while True:
        finished = out.exists()
        if pid is None and pid_file.exists():
            pid = owner_of(int(pid_file.read_text()), binary, host().processes(), before)
            started = host().usage(pid)["started"]
            yield pid, started, stages
        if pid is not None:
            for marker in out.parent.glob(f"{out.name}.*-*"):
                stage = marker.name.removeprefix(f"{out.name}.")
                if stage.endswith(".seen") or stage in stages:
                    continue
                stages[stage] = sample(pid, started)
                Path(f"{marker}.seen").touch()
        if finished:
            yield pid, started, stages
            return
        if time.monotonic() > deadline:
            unknown = "; its terminal was not identified and may still be open" if pid is None else ""
            raise Failed(f"the probe did not finish in time{unknown}")
        if process.poll() not in (None, 0):
            raise Failed(f"the terminal exited with {process.returncode}")
        time.sleep(0.002)


def last_words(log, limit=300):
    """The end of what the terminal itself printed, which often says why it opened no window."""
    text = " ".join(log.read_bytes()[-4 * limit:].decode("utf-8", "replace").split())
    return f"; it said: {text[-limit:]}" if text else ""


def run_one(name, app, block, args):
    """Open `name` once, probe it, end it, and return the checked record."""
    prefix = f"terminal-{kind_of(name)}-"
    with tempfile.TemporaryDirectory(prefix=prefix, ignore_cleanup_errors=True) as folder:
        scratch = Path(folder).resolve()
        out = scratch / "probe.json"
        command = [sys.executable, "-I", str(Path(__file__).resolve()), "probe", "--out", str(out),
                   "--block", str(block), "--samples", str(args.samples), "--mib", str(args.mib),
                   "--idle-s", str(args.idle_s), "--rest-after-s", str(args.rest_after_s)]
        argv, extra, binary = host().launch_plan(name, app, scratch, command, args.wezterm_front_end)
        version = host().app_version(name, app)
        before = set(host().processes())
        launched_unix_s = time.time()
        said = scratch / "terminal.log"
        with said.open("wb") as log:
            process = subprocess.Popen(argv, env=clean_environment() | extra, stdin=subprocess.DEVNULL,
                                       stdout=log, stderr=log, start_new_session=True)
        pid = started = None
        try:
            for pid, started, stages in watch_probe(out, binary, process, before, args.timeout_s):
                pass
            record = json.loads(out.read_text())
            if "error" in record:
                raise Failed(record["error"])
            if pid is None:
                raise Failed("the terminal was never identified")
            last = stages.get("memory-end")
            if last is None:
                raise Failed("no memory sample")
            record |= {"terminal": name, "version": version, "block": block,
                       "end_footprint_bytes": last["footprint_bytes"], "peak_footprint_bytes": last["peak_bytes"],
                       "startup_ms": 1000 * (record.pop("began_unix_s") - launched_unix_s)}
            if "memory_detail" in last:
                record["memory_detail"] = last["memory_detail"]
            add_cpu(record, stages)
            check_record(record, args.samples, args.mib)
            return record
        except Failed as error:
            raise Failed(f"{error}{last_words(said)}") from error
        finally:
            if pid is not None:
                host().end_process(pid, started)
            # A terminal started directly is this child even when its probe never spoke.
            if process.poll() is None:
                process.kill()
            process.wait(timeout=10)


def check_record(record, samples, mib):
    """Refuse a record that is not one whole run of the requested experiment."""
    def number(value, least=0.0):
        return type(value) in (int, float) and math.isfinite(value) and value >= least

    try:
        problems = [text for wrong, text in (
            (record["schema"] != SCHEMA or "error" in record, "it is not a finished run of this version"),
            (record["grid"] != [COLS, ROWS], f"its grid is {record['grid']}"),
            (len(record["replies_ns"]) != samples or not all(number(value, 1) for value in record["replies_ns"]),
             "it lacks replies"),
            (sorted(record["cases"]) != sorted(workload.CASES), "it lacks a case"),
            (not number(record["startup_ms"], 1) or not number(record["idle_cpu_percent"])
             or not number(record["rest_cpu_percent"]), "a time is not valid"),
            (not number(record["end_footprint_bytes"], 1)
             or not number(record["peak_footprint_bytes"], record["end_footprint_bytes"]), "its memory is not valid"),
        ) if wrong]
        for case, entry in record["cases"].items():
            if (entry["bytes"], entry["sha256"]) != payload_facts(case, mib):
                problems.append(f"{case} sent other bytes")
            writes_ns = entry["writes_ns"]
            if len(writes_ns) != workload.WRITES or not all(number(value, 1) for value in writes_ns) \
                    or not number(entry["cpu_s"]):
                problems.append(f"{case} has no valid time")
    except (KeyError, TypeError) as error:
        problems = [f"it lacks {error}"]
    if problems:
        raise Failed("invalid record: " + "; ".join(problems))


def setup_of(samples, mib, system, idle_s, rest_after_s):
    """The experiment on `system` as the file states it; `report` refuses a file that states another."""
    return {"grid": [COLS, ROWS], "font": FONT_LABELS[system], "history_rows": HISTORY_ROWS, "mib": mib,
            "samples": samples, "idle_s": idle_s, "rest_after_s": rest_after_s}


def left_out(entries, names):
    """Terminals this comparison does not run, with the reason each report must give."""
    reasons = {}
    for entry in entries:
        name, _, reason = entry.partition("=")
        if not name or not reason or name in names or name in reasons:
            raise Failed(f"--left-out takes one NAME=REASON per terminal that does not run, not {entry}")
        reasons[name] = reason
    return reasons


def run(args):
    apps = {}
    for entry in args.app:
        name, _, path = entry.partition("=")
        if not path or name in apps:
            raise Failed(f"--app takes one NAME=PATH per terminal, not {entry}")
        apps[name] = Path(path).resolve()
    names = list(apps)
    data = {"schema": SCHEMA, "machine": host().machine(), "os": host().SYSTEM,
            "system": host().system_version(), "terminals": names, "blocks": args.blocks,
            "setup": setup_of(args.samples, args.mib, host().SYSTEM, args.idle_s, args.rest_after_s), "wezterm_front_end": args.wezterm_front_end,
            "left_out": left_out(args.left_out, names),
            "records": [], "problems": [], "added_blocks": 0, "suspected": []}
    # Written before the first run, so an older file is never mistaken for this comparison.
    args.out.write_text(json.dumps(data, indent=1))
    run_blocks(range(args.blocks), apps, args, data)
    rules = release_rules()
    data["suspected"] = rules.suspected(data)
    if data["suspected"]:
        print("A loss is suspected in", ", ".join(data["suspected"]), flush=True)
        data["added_blocks"] = rules.ADDED_BLOCKS
        run_blocks(range(args.blocks, args.blocks + rules.ADDED_BLOCKS),
                   {name: apps[name] for name in ("SonicTerm", PREVIOUS)}, args, data)


def run_blocks(blocks, apps, args, data):
    """Run every app of `apps` once in each of `blocks`, and add what came of it to `data` and its file."""
    for block in blocks:
        for name in order_of(list(apps), block):
            try:
                data["records"].append(run_one(name, apps[name], block, args))
                print(block, name, "ok", flush=True)
            # Whatever is wrong with one app must be recorded and must not cost the others their runs.
            except Exception as error:
                data["problems"].append({"terminal": name, "block": block, "error": str(error) or repr(error)})
                print(block, name, "FAILED", error, flush=True)
            # Kept after every run, so an interrupted comparison still shows what happened.
            args.out.write_text(json.dumps(data, indent=1))
            time.sleep(args.pause_s)


def order_of(names, block):
    """The order the terminals run in. It steps to and fro through the names from another one in each block, so
    after as many blocks as terminals each had every place once and each two of them ran next to each other
    twice. The next blocks turn that back to front, because five orders cannot also balance which of two goes
    first."""
    turn, backwards = block % len(names), block // len(names) % 2 == 1
    steps = [(place + 1) // 2 * (1 if place % 2 else -1) for place in range(len(names))]
    order = [names[(turn + step) % len(names)] for step in steps]
    return order[::-1] if backwards else order


def machine():
    return helper(["/usr/sbin/sysctl", "-n", "machdep.cpu.brand_string"]).strip()


def system_version():
    return platform.mac_ver()[0]


# --- the command line -----------------------------------------------------------------------------


def at_least(least):
    """An argparse type for a whole number no smaller than `least`."""
    def parse(text):
        value = int(text)
        if value < least:
            raise argparse.ArgumentTypeError(f"must be at least {least}")
        return value
    return parse


def positive(text):
    """An argparse type for a finite number above zero."""
    value = float(text)
    if not 0 < value < math.inf:
        raise argparse.ArgumentTypeError("must be a finite number above zero")
    return value


def main():
    if sys.version_info < (3, 10):
        sys.exit("terminal-compare: Python 3.10 or later is needed")
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    inside = commands.add_parser("probe", help="measure the terminal this runs in; `run` starts it")
    outside = commands.add_parser("run", help="open each terminal and probe it")
    for command in (inside, outside):
        command.add_argument("--out", type=Path, required=True)
        command.add_argument("--samples", type=at_least(MIN_SAMPLES), default=300)
        command.add_argument("--mib", type=at_least(1), default=16)
        command.add_argument("--idle-s", type=positive, default=4.0)
        command.add_argument("--rest-after-s", type=positive, default=REST_AFTER_S,
                             help="idle time after the last output before idle CPU is measured a second time")
    inside.add_argument("--block", type=at_least(0), required=True)
    inside.add_argument("--settle-s", type=float, default=1.0)
    inside.add_argument("--linger-s", type=float, default=30.0)
    outside.add_argument("--app", action="append", required=True, metavar="NAME=PATH",
                         help='a terminal and its bundle, or on Windows its folder; "SonicTerm candidate=PATH" adds a second build')
    outside.add_argument("--left-out", action="append", default=[], metavar="NAME=REASON",
                         help="name a terminal that cannot run here and why, for the report")
    outside.add_argument("--wezterm-front-end", choices=("WebGpu", "OpenGL", "Software"),
                         help="replace WezTerm's default, which needs a Mac with accelerated OpenGL")
    outside.add_argument("--blocks", type=at_least(1), default=5)
    outside.add_argument("--pause-s", type=float, default=2.0)
    outside.add_argument("--timeout-s", type=positive, default=300.0)
    pinned = commands.add_parser("fetch", help="download and unpack the pinned terminals")
    pinned.add_argument("--into", type=Path, required=True)
    pinned.add_argument("--release", metavar="TAG", help="also fetch this SonicTerm version")
    source = pinned.add_mutually_exclusive_group()
    source.add_argument("--package", type=Path, metavar="FOLDER",
                        help="take that version from this folder instead of its published release; the folder holds "
                             "the package and the *.asset.json in which its build recorded the hash")
    source.add_argument("--release-sha256", metavar="HASH", help="the hash its Apple Silicon DMG, or on Windows its MSI, must have")
    newest = commands.add_parser("previous", help="check that the pinned previous release is the newest published one")
    newest.add_argument("--tag", required=True)
    printed = commands.add_parser("report", help="print the Markdown table of a `run` file")
    printed.add_argument("file", type=Path)
    printed.add_argument("--require-lead", metavar="TAG",
                       help="fail unless SonicTerm is that release, every terminal it is compared with took part, it is best in "
                            "more rows than each of them, and no row got clearly worse than in its previous release")
    args = parser.parse_args()
    try:
        if args.command == "report":
            # Loaded only here: the probe's own start is part of what is measured.
            table().report(args)
        else:
            {"probe": probe, "run": run, "fetch": fetch, "previous": previous}[args.command](args)
    except Failed as error:
        sys.exit(f"terminal-compare: {error}")


if __name__ == "__main__":
    main()
