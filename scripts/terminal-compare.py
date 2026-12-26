#!/usr/bin/env python3
"""Compare SonicTerm with other terminals on one macOS machine.

`fetch` downloads the pinned builds in `terminal-compare.json` and unpacks them into a folder; nothing
is installed. `run` opens each terminal in turn with the same grid, font and history size, runs `probe` inside it,
and records the terminal's own CPU time and memory from outside. `report` turns the records into a
Markdown table. A block is one run of every terminal; the order rotates from block to block, so no
terminal always goes first.

What the numbers mean: a probe time ends when the terminal answers a cursor-position query, so it
covers reading and interpreting the output. It is not the time until the picture is on the screen,
and no key is pressed.
"""
import argparse
import ctypes
import hashlib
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
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

SCHEMA = "terminal-compare-1"
PINS = Path(__file__).with_suffix(".json")
RELEASES = "https://github.com/D0n9X1n/SonicTerm/releases/download"
COLS, ROWS, HISTORY_ROWS, FONT, FONT_PT = 120, 32, 10_000, "Menlo", 13
QUERY = b"\x1b[6n"
REPLY = re.compile(rb"\x1b\[(\d+);(\d+)R")
CASES = ("plain", "color", "unicode", "wrapped", "screen")
REPLY_TIMEOUT_S = 60


class Failed(Exception):
    """A run that cannot be compared."""


def percentile(values, percent):
    """Nearest-rank percentile."""
    return sorted(values)[math.ceil(len(values) * percent / 100) - 1]


def workload(case, size_bytes):
    """About `size_bytes` of output: the same bytes for every terminal."""
    lines = []
    for number in range(512):
        text = f"{number:04} task {number % 17:02} total={number * 173:06} log data 0123456789 abcdef"
        if case == "color":
            text = "".join(f"\x1b[38;5;{(number + word) % 216 + 16}m{part} " for word, part in
                           enumerate(text.split())) + "\x1b[0m"
        elif case == "unicode":
            text += " 中文界面 日本語 e\u0301 ─│┌ 🚀"
        elif case == "wrapped":
            text = (text + " ") * 9
        if case == "screen":
            text = f"\x1b[{number % (ROWS - 2) + 1};1H\x1b[2K{text}"
        else:
            text += "\r\n"
        lines.append(text.encode())
    block = b"".join(lines)
    return block * max(1, math.ceil(size_bytes / len(block)))


def write_all(data):
    view = memoryview(data)
    while view:
        view = view[os.write(1, view[:65536]):]


def answered(payload):
    """Nanoseconds from the first byte of `payload` to the terminal's cursor report after it."""
    started = time.perf_counter_ns()
    write_all(payload + QUERY)
    reply = b""
    while not REPLY.search(reply):
        left_s = REPLY_TIMEOUT_S - (time.perf_counter_ns() - started) / 1e9
        if left_s <= 0 or not select.select([0], [], [], left_s)[0]:
            raise Failed("the terminal did not answer")
        reply += os.read(0, 256)
    return time.perf_counter_ns() - started


def wait_for_grid():
    """Ask for the common grid and wait until the window has it."""
    write_all(f"\x1b[8;{ROWS};{COLS}t".encode())
    deadline = time.monotonic() + 5
    while os.get_terminal_size(1) != (COLS, ROWS):
        if time.monotonic() > deadline:
            size = os.get_terminal_size(1)
            raise Failed(f"the grid is {size.columns}x{size.lines}, not {COLS}x{ROWS}")
        time.sleep(0.05)


def measure(args):
    """The probe's work, once the terminal is raw."""
    began_unix_s = time.time()
    wait_for_grid()
    time.sleep(1.0)
    answered(b"warm up\r\n")
    replies_ns = []
    for number in range(args.samples):
        replies_ns.append(answered(f"\x1b[{number % 20 + 2};4H.".encode()))
        time.sleep(0.004)
    write_all(b"\x1b[2J\x1b[H")
    mark(args.out, "idle-start")
    time.sleep(args.idle_s)
    mark(args.out, "idle-end")
    cases = {}
    # The order differs between blocks and is the same for every terminal in one.
    turn = args.block % len(CASES)
    for case in CASES[turn:] + CASES[:turn]:
        data = workload(case, args.mib << 20)
        alternate = case == "screen"
        write_all(b"\x1b[?1049h" if alternate else b"\x1b[2J\x1b[H")
        answered(workload(case, 1))
        mark(args.out, f"{case}-start")
        elapsed_ns = answered(data)
        mark(args.out, f"{case}-end")
        write_all(b"\x1b[?1049l" if alternate else b"\x1b[0m")
        cases[case] = {"bytes": len(data), "elapsed_ns": elapsed_ns,
                       "sha256": hashlib.sha256(data).hexdigest()}
        time.sleep(0.4)
    return {"schema": SCHEMA, "began_unix_s": began_unix_s, "replies_ns": replies_ns, "cases": cases,
            "grid": [COLS, ROWS]}


def mark(out, name):
    """Tell the launcher that a stage began or ended, and let it sample the terminal's CPU time."""
    Path(f"{out}.{name}").touch()
    seen = Path(f"{out}.{name}.seen")
    deadline = time.monotonic() + 5
    while not seen.exists() and time.monotonic() < deadline:
        time.sleep(0.002)


def probe(args):
    import termios
    import tty
    result = {"schema": SCHEMA, "error": "the probe stopped early"}
    saved = termios.tcgetattr(0)
    try:
        tty.setraw(0)
        result = measure(args)
    except (Failed, OSError) as error:
        result = {"schema": SCHEMA, "error": str(error)}
    finally:
        termios.tcsetattr(0, termios.TCSANOW, saved)
        partial = Path(f"{args.out}.partial")
        partial.write_text(json.dumps(result))
        partial.rename(args.out)
    # Stay open while the launcher reads the terminal's memory; it ends the process.
    time.sleep(30)


def download(url, archive):
    """Save `url` over HTTPS, redirects included."""
    result = subprocess.run(["/usr/bin/curl", "--fail", "--silent", "--show-error", "--location", "--retry", "3",
                             "--proto", "=https", "--output", str(archive), url], capture_output=True, text=True)
    if result.returncode != 0:
        raise Failed(f"could not download {url}: {result.stderr.strip()}")


def unpack(archive, app, target):
    """Copy the bundle at `app` inside `archive`, a disk image or a ZIP, to `target`."""
    with tempfile.TemporaryDirectory(dir=target.parent) as name:
        folder = Path(name)
        if archive.suffix == ".zip":
            subprocess.run(["/usr/bin/ditto", "-x", "-k", str(archive), name], check=True)
            shutil.move(folder / app, target)
            return
        subprocess.run(["/usr/bin/hdiutil", "attach", "-quiet", "-nobrowse", "-readonly", "-mountpoint",
                        name, str(archive)], check=True, stdin=subprocess.DEVNULL)
        try:
            subprocess.run(["/usr/bin/ditto", str(folder / app), str(target)], check=True)
        finally:
            subprocess.run(["/usr/bin/hdiutil", "detach", "-quiet", "-force", name], check=True)


def release_pin(tag, sha256):
    """The pin of a published SonicTerm release: the caller supplies the hash the download must have."""
    if not re.fullmatch(r"v\d+\.\d+\.\d+", tag) or not re.fullmatch(r"[0-9a-f]{64}", sha256 or ""):
        raise Failed("a release needs a tag such as v1.6.3 and the SHA-256 of its Apple Silicon DMG")
    return {"version": tag, "sha256": sha256, "app": "SonicTerm.app",
            "url": f"{RELEASES}/{tag}/SonicTerm-{tag}-mac-aarch64.dmg"}


def fetch(args):
    """Download each pinned build, refuse one whose bytes changed, and unpack its app."""
    pins = json.loads(PINS.read_text())
    if args.release:
        pins["SonicTerm"] = release_pin(args.release, args.release_sha256)
    args.into.mkdir(parents=True, exist_ok=True)
    for name, pin in pins.items():
        archive = args.into / Path(pin["url"]).name
        download(pin["url"], archive)
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        if digest != pin["sha256"]:
            archive.unlink()
            raise Failed(f"{name}: expected SHA-256 {pin['sha256']}, got {digest}")
        unpack(archive, pin["app"], args.into / f"{name}.app")
        archive.unlink()
        print(name, pin["version"], "ready", flush=True)


class Usage(ctypes.Structure):
    """`rusage_info_v2`, as `proc_pid_rusage` fills it."""
    _fields_ = [("uuid", ctypes.c_uint8 * 16)] + [(name, ctypes.c_uint64) for name in (
        "user_time", "system_time", "pkg_idle_wkups", "interrupt_wkups", "pageins", "wired_size",
        "resident_size", "phys_footprint", "proc_start_abstime", "proc_exit_abstime",
        "child_user_time", "child_system_time", "child_pkg_idle_wkups", "child_interrupt_wkups",
        "child_pageins", "child_elapsed_abstime", "diskio_bytesread", "diskio_byteswritten")]


class Timebase(ctypes.Structure):
    _fields_ = [("numerator", ctypes.c_uint32), ("denominator", ctypes.c_uint32)]


def usage(pid):
    """CPU seconds and footprint bytes of `pid`."""
    system = ctypes.CDLL("/usr/lib/libSystem.B.dylib", use_errno=True)
    info, base = Usage(), Timebase()
    if system.proc_pid_rusage(pid, 2, ctypes.byref(info)) != 0:
        raise Failed(f"process {pid} is gone")
    system.mach_timebase_info(ctypes.byref(base))
    ticks = info.user_time + info.system_time
    return {"cpu_s": ticks * base.numerator / base.denominator / 1e9,
            "footprint_bytes": info.phys_footprint}


def launch_plan(name, app, scratch, command):
    """The argument list, extra environment and executable of one terminal with the common setup."""
    if not (app / "Contents/Info.plist").is_file():
        raise Failed(f"there is no app at {app}")
    binary = app / "Contents/MacOS" / plistlib.loads(
        (app / "Contents/Info.plist").read_bytes())["CFBundleExecutable"]
    environment = {}
    if name == "SonicTerm":
        # The window is sized from an assumed cell; these values open COLS x ROWS with FONT, and the
        # probe checks it.
        # The macOS build takes no command argument, so the probe takes the shell's place.
        shell = scratch / "probe.sh"
        shell.write_text("#!/bin/sh\nexec " + shlex.join(command) + "\n")
        shell.chmod(0o700)
        (scratch / "sonicterm.toml").write_text(
            f'[window]\ncols = 107\nrows = 38\n\n[terminal]\nscrollback = {HISTORY_ROWS}\nshell = "{shell}"\n\n'
            f'[font]\nfamily = "{FONT}"\nsize = {FONT_PT}.0\n')
        environment = {"SONICTERM_CONFIG_DIR": str(scratch), "SONICTERM_LOG_DIR": str(scratch / "logs")}
        return [str(binary)], environment, binary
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
        config.write_text(f'local wezterm = require "wezterm"\nreturn {{ initial_cols = {COLS}, '
                          f'initial_rows = {ROWS}, scrollback_lines = {HISTORY_ROWS}, '
                          f'font = wezterm.font("{FONT}"), font_size = {FONT_PT}, '
                          'check_for_updates = false }\n')
        gui = app / "Contents/MacOS/wezterm-gui"
        return [str(gui), "--config-file", str(config), "start", "--always-new-process", "--",
                *command], environment, gui
    if name == "Ghostty":
        config = scratch / "ghostty.conf"
        config.write_text(f'window-width = {COLS}\nwindow-height = {ROWS}\nfont-family = {FONT}\n'
                          f'font-size = {FONT_PT}\nscrollback-limit = 20000000\nauto-update = off\n'
                          'window-save-state = never\nconfirm-close-surface = false\n')
        # The bundle's executable does not open a window when started from a shell.
        return ["/usr/bin/open", "-n", "-a", str(app), "--args", "--config-default-files=false",
                f"--config-file={config}", "-e", *command], environment, binary
    raise Failed(f"no launch plan for {name}")


def running(binary):
    """Processes that run `binary` itself."""
    listing = subprocess.run(["/bin/ps", "-axo", "pid=,comm="], capture_output=True, text=True,
                             check=True).stdout
    rows = (line.strip().split(None, 1) for line in listing.splitlines())
    return [int(row[0]) for row in rows if len(row) == 2 and row[1] == str(binary)]


def clean_environment():
    """The caller's environment without another terminal's or a no-color profile's variables."""
    dropped = re.compile(r"^(TERM.*|COLORTERM|NO_COLOR|CLICOLOR.*|TMUX.*|STY|SSH_.*|KITTY_.*|GHOSTTY_.*"
                         r"|WEZTERM_.*|ALACRITTY_.*|ITERM_.*|SONICTERM_.*|LC_TERMINAL.*)$")
    return {key: value for key, value in os.environ.items() if not dropped.match(key)}


def add_cpu(record, stages):
    """Add each case's CPU time and the idle load from the launcher's samples at the stage marks."""
    needed = [f"{case}-{edge}" for case in (*record["cases"], "idle") for edge in ("start", "end")]
    lost = [key for key in needed if key not in stages]
    if lost:
        raise Failed("no CPU sample at " + ", ".join(lost))
    for case, result in record["cases"].items():
        result["cpu_s"] = stages[f"{case}-end"]["cpu_s"] - stages[f"{case}-start"]["cpu_s"]
    begin, end = stages["idle-start"], stages["idle-end"]
    record["idle_cpu_percent"] = 100 * (end["cpu_s"] - begin["cpu_s"]) / (end["at_s"] - begin["at_s"])


def run_one(name, app, block, args):
    """Open `name` once, probe it, and return the record."""
    scratch = Path(tempfile.mkdtemp(prefix=f"{name}-", dir=args.work))
    out = scratch / "probe.json"
    command = [sys.executable, "-I", str(Path(__file__).resolve()), "probe", "--out", str(out),
               "--block", str(block), "--samples", str(args.samples), "--mib", str(args.mib),
               "--idle-s", str(args.idle_s)]
    argv, extra, binary = launch_plan(name, app, scratch, command)
    if running(binary):
        raise Failed(f"{name} already runs from {binary}")
    pin = json.loads(PINS.read_text()).get(name)
    version = pin["version"] if pin else plistlib.loads(
        (app / "Contents/Info.plist").read_bytes())["CFBundleShortVersionString"].lstrip("v")
    launched_unix_s = time.time()
    process = subprocess.Popen(argv, env=clean_environment() | extra, stdin=subprocess.DEVNULL,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                               start_new_session=True)
    stages, peak_bytes, pid = {}, 0, None
    try:
        deadline = time.monotonic() + args.timeout_s
        while not out.exists():
            if time.monotonic() > deadline:
                raise Failed("the probe did not finish in time")
            if pid is None:
                pid = next(iter(running(binary)), None)
            else:
                peak_bytes = max(peak_bytes, usage(pid)["footprint_bytes"])
                for marker in scratch.glob("probe.json.*-*"):
                    if marker.suffix in (".seen", ".partial") or marker.name in stages:
                        continue
                    stages[marker.name] = usage(pid) | {"at_s": time.monotonic()}
                    Path(f"{marker}.seen").touch()
            time.sleep(0.004)
        record = json.loads(out.read_text())
        if "error" in record:
            raise Failed(record["error"])
        if pid is None:
            raise Failed(f"no process runs {binary}")
        time.sleep(1.0)
        record["end_footprint_bytes"] = usage(pid)["footprint_bytes"]
        record["peak_footprint_bytes"] = peak_bytes
    finally:
        for owned in running(binary):
            os.kill(owned, signal.SIGTERM)
        time.sleep(0.8)
        for owned in running(binary):
            os.kill(owned, signal.SIGKILL)
        process.wait(timeout=10)
        shutil.rmtree(scratch, ignore_errors=True)
    add_cpu(record, {key.removeprefix("probe.json."): value for key, value in stages.items()})
    record["startup_ms"] = 1000 * (record.pop("began_unix_s") - launched_unix_s)
    return record | {"terminal": name, "version": version, "block": block}


def run(args):
    apps = dict(entry.split("=", 1) for entry in args.app)
    args.work.mkdir(parents=True, exist_ok=True)
    names, records, problems = list(apps), [], []
    for block in range(args.blocks):
        turn = block % len(names)
        for name in names[turn:] + names[:turn]:
            try:
                record = run_one(name, Path(apps[name]).resolve(), block, args)
                records.append(record)
                print(block, name, "ok", round(record["startup_ms"]), "ms", flush=True)
            except Failed as error:
                problems.append({"terminal": name, "block": block, "error": str(error)})
                print(block, name, "FAILED", error, flush=True)
            time.sleep(args.pause_s)
    chip = subprocess.run(["/usr/sbin/sysctl", "-n", "machdep.cpu.brand_string"], capture_output=True,
                          text=True).stdout.strip()
    args.out.write_text(json.dumps({"schema": SCHEMA, "machine": chip, "system": platform.mac_ver()[0],
                                    "setup": {"grid": [COLS, ROWS], "font": f"{FONT} {FONT_PT}",
                                              "history_rows": HISTORY_ROWS, "mib": args.mib,
                                              "samples": args.samples},
                                    "records": records, "problems": problems}, indent=1))


def missing(data):
    """Terminals without one valid run: a table without them would hide that."""
    return sorted({entry["terminal"] for entry in data["problems"]}
                  - {entry["terminal"] for entry in data["records"]})


def figures(record):
    """The compared numbers of one record, and whether a smaller one is better."""
    result = {"Start to program running (ms)": (record["startup_ms"], True)}
    for percent in (50, 99):
        value = percentile(record["replies_ns"], percent) / 1e6
        result[f"Idle query reply, p{percent} (ms)"] = (value, True)
    for case in CASES:
        entry = record["cases"][case]
        mib = entry["bytes"] / 1048576
        result[f"Output speed, {case} (MiB/s)"] = (mib * 1e9 / entry["elapsed_ns"], False)
    total = sum(entry["bytes"] for entry in record["cases"].values()) / 1048576
    cpu_ms = 1000 * sum(entry["cpu_s"] for entry in record["cases"].values())
    result["CPU per MiB of output (ms)"] = (cpu_ms / total, True)
    result["Idle CPU (%)"] = (record["idle_cpu_percent"], True)
    result["Memory after the run (MiB)"] = (record["end_footprint_bytes"] / 1048576, True)
    result["Peak memory (MiB)"] = (record["peak_footprint_bytes"] / 1048576, True)
    return result


def report(args):
    data = json.loads(args.file.read_text())
    groups, versions = {}, {}
    for record in data["records"]:
        versions[record["terminal"]] = record["version"]
        for label, (value, smaller) in figures(record).items():
            groups.setdefault((label, smaller), {}).setdefault(record["terminal"], []).append(value)
    names = list(versions)
    setup = data["setup"]
    print(f"{data['machine']}, macOS {data['system']}, {setup['grid'][0]}x{setup['grid'][1]} cells, "
          f"{setup['font']}, {setup['history_rows']} history rows, {setup['mib']} MiB per output case. "
          "Median of all blocks, with the range.\n")
    print("| | " + " | ".join(f"{name} {versions[name]}" for name in names) + " |")
    print("|---" * (len(names) + 1) + "|")
    for (label, smaller), values in groups.items():
        medians = {name: statistics.median(numbers) for name, numbers in values.items()}
        best = (min if smaller else max)(medians.values())
        cells = []
        for name in names:
            text = f"{medians[name]:.3g}"
            text = f"**{text}**" if medians[name] == best else text
            cells.append(f"{text} ({min(values[name]):.3g}–{max(values[name]):.3g})")
        print(f"| {label} | " + " | ".join(cells) + " |")
    counts = ", ".join(f"{name} {sum(r['terminal'] == name for r in data['records'])}" for name in names)
    print(f"\nRuns: {counts}. Failed runs: {len(data['problems'])}.")
    for problem in data["problems"]:
        print(f"- {problem['terminal']}, block {problem['block']}: {problem['error']}")
    if missing(data):
        raise Failed("no valid run of " + ", ".join(missing(data)))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    inside = commands.add_parser("probe", help="measure the terminal this runs in; `run` starts it")
    outside = commands.add_parser("run", help="open each terminal and probe it")
    for command in (inside, outside):
        command.add_argument("--out", type=Path, required=True)
        command.add_argument("--samples", type=int, default=300)
        command.add_argument("--mib", type=int, default=16)
        command.add_argument("--idle-s", type=float, default=4.0)
    inside.add_argument("--block", type=int, required=True)
    outside.add_argument("--app", action="append", required=True, metavar="NAME=PATH")
    outside.add_argument("--work", type=Path, required=True)
    outside.add_argument("--blocks", type=int, default=10)
    outside.add_argument("--pause-s", type=float, default=2.0)
    outside.add_argument("--timeout-s", type=float, default=180.0)
    pinned = commands.add_parser("fetch", help="download and unpack the pinned terminals")
    pinned.add_argument("--into", type=Path, required=True)
    pinned.add_argument("--release", metavar="TAG", help="also fetch this SonicTerm release")
    pinned.add_argument("--release-sha256", metavar="HASH", help="the hash its Apple Silicon DMG must have")
    table = commands.add_parser("report", help="print the Markdown table of a `run` file")
    table.add_argument("file", type=Path)
    args = parser.parse_args()
    try:
        {"probe": probe, "run": run, "report": report, "fetch": fetch}[args.command](args)
    except Failed as error:
        sys.exit(f"terminal-compare: {error}")


if __name__ == "__main__":
    main()
