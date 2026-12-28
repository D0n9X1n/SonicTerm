#!/usr/bin/env python3
"""Run other projects' own terminal benchmarks in SonicTerm and in other terminals.

`vtebench` is Alacritty's and `kitten __benchmark__` is kitty's; both run unchanged. `fetch` downloads what
`upstream-bench.json` pins. `run` is one round: it opens each terminal in turn with the common grid and
requested history of `terminal-compare.py`, once for each benchmark, and keeps the benchmark's own numbers
with the terminal's CPU time and peak memory. `report` turns the files of all rounds into two Markdown tables.

The numbers are what each benchmark says. Neither is SonicTerm's comparison: `terminal-compare.py` is.
On Windows both benchmarks are Linux programs in a WSL distribution named `bench`.
"""
import argparse
import hashlib
import importlib.util
import json
import os
import re
import signal
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

SPEC = importlib.util.spec_from_file_location("terminal_compare", Path(__file__).with_name("terminal-compare.py"))
core = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = core
SPEC.loader.exec_module(core)

SCHEMA = "upstream-bench-1"
PINS = Path(__file__).with_suffix(".json")
SYSTEMS = ("macos", "windows", "linux")
LINUX, WINDOWS = sys.platform.startswith("linux"), sys.platform == "win32"
LINUX_FONT = "DejaVu Sans Mono"
DISTRIBUTION = "bench"
# Each benchmark, what its table shows, and whether a smaller number is better.
TOOLS = {"kitten": ("kitty's benchmark, `kitten __benchmark__` (MB/s, more is better)", False),
         "vtebench": ("Alacritty's benchmark, `vtebench` (ms for each sample, less is better)", True)}
# A benchmark that measured fewer cases says so nowhere.
KITTEN_CASES, VTEBENCH_CASES = 6, 12
# How often kitten sends each case. Terminals on Windows read it several times slower.
REPETITIONS = {"macos": 500, "windows": 100, "linux": 500}
# How long one benchmark may take in one terminal. Every run of a round can reach it and the round still
# ends before GitHub cancels its job, which would lose the round.
TIME_LIMITS_S = {"macos": 900, "windows": 2400, "linux": 900}
PAUSE_S = 2.0
# What the terminal runs. One TERM for all, so that `tput` gives every terminal the same output to read.
INSIDE = r"""#!/bin/bash
out="$1" tool="$2" tools="$3" repetitions="$4"
# The runner finds its terminal from this process upwards. Windows does not list the processes of WSL, so there
# the program that started WSL published its own number before.
[ -e "$out/pid" ] || echo "$$" > "$out/pid"
export TERM=xterm-256color
if [ "$(uname)" = Darwin ]; then
  # vtebench's scripts append what `ps` answers to /dev/. macOS ends it with a space, which names no device.
  mkdir "$out/bin"
  printf '#!/bin/bash\n/bin/ps "$@" | /usr/bin/sed "s/ *\\$//"\n' > "$out/bin/ps"
  chmod +x "$out/bin/ps"
  export PATH="$out/bin:$PATH"
fi
# A window may still change its size right after it opened.
sleep 2
stty size > "$out/size-before"
touch "$out/begun"
if [ "$tool" = vtebench ]; then
  "$tools/vtebench" --benchmarks "$tools/benchmarks" --dat "$out/result"
else
  "$tools/kitten" __benchmark__ --repetitions "$repetitions" > "$out/result" 2> "$out/errors"
fi
echo "$?" > "$out/done.partial"
stty size > "$out/size-after"
mv "$out/done.partial" "$out/done"
# The runner ends the terminal, so that none closes by itself while it is still measured.
sleep 60
"""
# On Windows the terminal runs this, which starts WSL in the same console and waits for it.
ENTER = """import os
import subprocess
import sys

with open(sys.argv[1], "w") as file:
    file.write(str(os.getpid()))
sys.exit(subprocess.run(sys.argv[2:]).returncode)
"""


# --- downloads -----------------------------------------------------------------------------------


def save(name, pin, into):
    """Download one pinned file as `name`, and keep it only with the bytes its pin states."""
    path = into / name
    core.host().download(pin["url"], path)
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    if digest != pin["sha256"]:
        path.unlink()
        raise core.Failed(f"{name}: expected SHA-256 {pin['sha256']}, got {digest}")
    print(name, pin["version"], "ready", flush=True)


def fetch(args):
    """Get the benchmarks (`tools`) or the terminals of one system, SonicTerm's release among them."""
    pins = json.loads(PINS.read_text())[args.what].get(args.system, {})
    if args.what == "terminals" and args.system == "linux":
        core.check_release(args.release, args.release_sha256, "Linux .deb")
        pins["sonicterm.deb"] = {"version": args.release, "sha256": args.release_sha256, "url":
                                 f"{core.RELEASES}/{args.release}/SonicTerm-{args.release}-linux-x86_64.deb"}
    elif args.what == "terminals":
        core.fetch(args)
    args.into.mkdir(parents=True, exist_ok=True)
    for name, pin in pins.items():
        save(name, pin, args.into)
    if args.what == "tools":
        (args.into / "kitten").chmod(0o755)


# --- Linux ---------------------------------------------------------------------------------------


def host():
    """The module that opens and measures terminals here: on Linux this one, else that of the comparison."""
    return sys.modules[__name__] if LINUX else core.host()


def launch_plan(name, app, scratch, command, _wezterm_front_end=None):
    """How to start one terminal on Linux; `app` is its executable."""
    kind, environment = core.kind_of(name), {}
    if kind == "SonicTerm":
        (scratch / "sonicterm.toml").write_text(
            f"[window]\ncols = {core.COLS}\nrows = {core.ROWS}\n\n[terminal]\nscrollback = {core.HISTORY_ROWS}\n\n"
            f'[font]\nfamily = "{LINUX_FONT}"\nsize = {core.FONT_PT}.0\nline_height = 1.0\n')
        environment = {"SONICTERM_CONFIG_DIR": str(scratch), "SONICTERM_LOG_DIR": str(scratch / "logs")}
        argv = ["-e", *command]
    elif kind == "kitty":
        options = [f"initial_window_width={core.COLS}c", f"initial_window_height={core.ROWS}c",
                   "remember_window_size=no", f"font_family={LINUX_FONT}", f"font_size={core.FONT_PT}",
                   f"scrollback_lines={core.HISTORY_ROWS}", "update_check_interval=0"]
        argv = ["--config", "NONE", *(part for option in options for part in ("-o", option)), *command]
    elif kind == "Alacritty":
        config = scratch / "alacritty.toml"
        config.write_text(f"[window]\ndimensions = {{ columns = {core.COLS}, lines = {core.ROWS} }}\n"
                          f"[scrolling]\nhistory = {core.HISTORY_ROWS}\n[font]\nsize = {core.FONT_PT}\n"
                          f'normal = {{ family = "{LINUX_FONT}" }}\n')
        argv = ["--config-file", str(config), "-e", *command]
    elif kind == "WezTerm":
        config = scratch / "wezterm.lua"
        config.write_text(f'local wezterm = require "wezterm"\nreturn {{ initial_cols = {core.COLS}, '
                          f"initial_rows = {core.ROWS}, scrollback_lines = {core.HISTORY_ROWS}, "
                          f'font = wezterm.font("{LINUX_FONT}"), font_size = {core.FONT_PT}, '
                          "check_for_updates = false }\n")
        argv = ["--config-file", str(config), "start", "--always-new-process", "--", *command]
    else:
        raise core.Failed(f"no launch plan for {name}")
    return [str(app), *argv], environment, app


def app_version(name, _app):
    """SonicTerm's version as its installed package states it, and the pinned one of another terminal."""
    if core.kind_of(name) == "SonicTerm":
        return core.helper(["/usr/bin/dpkg-query", "--show", "--showformat=${Version}", "sonicterm"]).strip()
    pins = {key: pin for what in json.loads(PINS.read_text()).values() for key, pin in what["linux"].items()}
    return next(pin["version"] for key, pin in pins.items() if key.split(".")[0] == core.kind_of(name).lower())


def machine():
    """The processor and its count of logical processors."""
    model = re.search(r"model name\s*: (.+)", Path("/proc/cpuinfo").read_text())
    return f"{model[1] if model else 'unknown'}, {os.cpu_count()} logical processors"


def processes():
    """Every process this user may read as pid -> (parent pid, executable path)."""
    table = {}
    for folder in Path("/proc").glob("[0-9]*"):
        try:
            table[int(folder.name)] = int(stat_of(folder)[1]), os.readlink(folder / "exe")
        except OSError:
            continue
    return table


def stat_of(folder):
    """The fields of a process's `stat` after its name, which itself may hold spaces and brackets."""
    return (folder / "stat").read_text().rsplit(")", 1)[1].split()


def usage(pid):
    """`pid`'s CPU seconds and lifetime-peak memory, and the start time that identifies it."""
    folder = Path("/proc", str(pid))
    try:
        fields, peak = stat_of(folder), re.search(r"VmHWM:\s+(\d+)", (folder / "status").read_text())
    except OSError as error:
        raise core.Failed(f"process {pid} is gone") from error
    # An ended process that nobody waited for has no memory left.
    if peak is None:
        raise core.Failed(f"process {pid} is gone")
    return {"cpu_s": (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK"), "started": int(fields[19]),
            "peak_bytes": int(peak[1]) * 1024}


def end_process(pid, started):
    """End the process `pid` if it is still the one that began at `started`."""
    try:
        if usage(pid)["started"] == started:
            os.kill(pid, signal.SIGKILL)
    except (core.Failed, ProcessLookupError):
        return


# --- one run -------------------------------------------------------------------------------------


def inside_path(path):
    """`path` as the shell inside the terminal sees it, which on Windows is one of WSL."""
    if not WINDOWS:
        return str(path)
    return f"/mnt/{path.drive[0].lower()}{path.as_posix()[2:]}"


def shell_command(scratch, arguments):
    """The command a terminal runs: bash with the script `INSIDE`, which on Windows is the bash of the WSL
    distribution. Either way a process of this system that descends from the terminal leaves its number in the
    file `pid`."""
    script, starter = scratch / "inside.sh", scratch / "enter.py"
    script.write_text(INSIDE, newline="\n")
    shell = ["/bin/bash", inside_path(script), inside_path(scratch), *arguments]
    if not WINDOWS:
        return shell
    starter.write_text(ENTER)
    return [sys.executable, "-I", str(starter), str(scratch / "pid"), wsl(), "-d", DISTRIBUTION, "-u", "root", "--", *shell]


def wsl():
    return str(Path(os.environ["SystemRoot"], "System32", "wsl.exe"))


def kitten_rates(text):
    """The MB/s of each line of kitten's own table."""
    plain = re.sub(r"\x1b\[[0-9;]*m", "", text)
    return {name.strip(): float(rate) for name, rate in re.findall(r"(?m)^  (.+?)\s+: \S+\s+@ ([\d.]+)\s+MB/s", plain)}


def vtebench_samples(text):
    """Each case's samples in milliseconds from vtebench's own data file. A case it names without measuring it, or
    a row that does not fit the names, would lose a result without a word, so either is refused."""
    header, *lines = text.splitlines() or [""]
    names = header.split()
    columns = {name: [] for name in names}
    if len(columns) != len(names):
        raise core.Failed("vtebench named a case twice")
    for number, line in enumerate(lines, 1):
        values = line.split()
        if len(values) != len(names):
            raise core.Failed(f"vtebench's row {number} has {len(values)} of {len(names)} columns")
        for name, value in zip(names, values):
            if value != "_":
                columns[name].append(int(value))
    missing = [name for name, samples in columns.items() if not samples]
    if missing:
        raise core.Failed(f"vtebench has no sample of {', '.join(missing)}")
    return columns


def outcome(tool, scratch):
    """The numbers `tool` left in `scratch`, refused unless it ended well with every case in the common grid."""
    sizes = [(scratch / f"size-{when}").read_text().strip() for when in ("before", "after")]
    code = (scratch / "done").read_text().strip()
    if code != "0":
        raise core.Failed(f"{tool} ended with {code}")
    if set(sizes) != {f"{core.ROWS} {core.COLS}"}:
        raise core.Failed(f"the grid was {' and then '.join(sizes)}, not {core.ROWS} {core.COLS}")
    text = (scratch / "result").read_text(encoding="utf-8")
    values, wanted = ((kitten_rates(text), KITTEN_CASES) if tool == "kitten" else (vtebench_samples(text), VTEBENCH_CASES))
    if len(values) != wanted:
        raise core.Failed(f"{tool} reported {len(values)} of {wanted} cases")
    return {"rates" if tool == "kitten" else "samples_ms": values}


def run_one(name, app, tool, args):
    """Open `name`, run `tool` in it, end it, and return what the tool and the system reported."""
    with tempfile.TemporaryDirectory(prefix="upstream-", ignore_cleanup_errors=True) as folder:
        scratch = Path(folder).resolve()
        said = scratch / "terminal.log"
        command = shell_command(scratch, [tool, args.tools, str(args.repetitions)])
        argv, extra, binary = host().launch_plan(name, app, scratch, command, args.wezterm_front_end)
        before = set(host().processes())
        with said.open("wb") as log:
            process = subprocess.Popen(argv, env=core.clean_environment() | extra, stdin=subprocess.DEVNULL,
                                       stdout=log, stderr=log, start_new_session=True)
        pid = first = None
        deadline = time.monotonic() + args.time_limit_s
        try:
            while not (scratch / "begun").exists():
                if time.monotonic() > deadline or process.poll() not in (None, 0):
                    raise core.Failed(f"{tool} never began{core.last_words(said)}")
                time.sleep(0.01)
            pid = core.owner_of(int((scratch / "pid").read_text()), binary, host().processes(), before)
            first, began_s = host().usage(pid), time.monotonic()
            while not (scratch / "done").exists():
                if time.monotonic() > deadline:
                    raise core.Failed(f"{tool} did not finish in {args.time_limit_s:.0f} s")
                if host().usage(pid)["started"] != first["started"]:
                    raise core.Failed("the terminal ended during the run")
                time.sleep(0.05)
            last = host().usage(pid)
            return {"wall_s": time.monotonic() - began_s, "cpu_s": last["cpu_s"] - first["cpu_s"],
                    "peak_bytes": last["peak_bytes"], **outcome(tool, scratch)}
        finally:
            if first is not None:
                host().end_process(pid, first["started"])
            if process.poll() is None:
                process.kill()
            process.wait(timeout=10)
            if WINDOWS:
                # A benchmark that lost its terminal would go on in WSL and slow the next run.
                core.helper([wsl(), "--terminate", DISTRIBUTION])


def run(args):
    """One round. Whatever one run does, the others still run, and the file holds all that is known so far."""
    apps = {name: Path(path).resolve() for name, _, path in (entry.partition("=") for entry in args.app)}
    data = {"schema": SCHEMA, "machine": host().machine(), "system": args.system, "round": args.round,
            "repetitions": args.repetitions, "terminals": list(apps),
            "versions": {name: host().app_version(name, app) for name, app in apps.items()}, "records": [], "problems": []}
    for name in core.order_of(list(apps), args.round):
        for tool in reversed(TOOLS) if args.round % 2 == 0 else TOOLS:
            entry, began_s = {"terminal": name, "tool": tool, "round": args.round}, time.monotonic()
            try:
                data["records"].append(entry | run_one(name, apps[name], tool, args))
                said = "ok"
            except Exception as error:
                said = str(error) or repr(error)
                data["problems"].append(entry | {"error": said})
            print(args.round, name, tool, said, f"{time.monotonic() - began_s:.0f} s", flush=True)
            args.out.write_text(json.dumps(data, indent=1))
            time.sleep(PAUSE_S)


# --- the tables ----------------------------------------------------------------------------------


def rounds_of(files):
    """The files' rounds in order. A later file of a round, from a job that ran again, replaces the earlier one."""
    rounds = {}
    for path in files:
        data = json.loads(path.read_text(encoding="utf-8"))
        if data.get("schema") != SCHEMA:
            raise core.Failed(f"{path} is not a result of this version")
        rounds[data["round"]] = data
    rounds = [rounds[number] for number in sorted(rounds)]
    if len({json.dumps([data[key] for key in ("system", "versions", "repetitions")]) for data in rounds}) != 1:
        raise core.Failed("the files are of other builds or another setup")
    return rounds


def table_of(tool, rounds):
    """Print the table of one benchmark; return the terminals without any result of it."""
    title, smaller = TOOLS[tool]
    names, versions, rows = rounds[0]["terminals"], rounds[0]["versions"], {}
    for record in (record for data in rounds for record in data["records"] if record["tool"] == tool):
        # A round counts once, however many samples its machine took.
        values = record["rates"] if tool == "kitten" else {
            case: statistics.median(samples) for case, samples in record["samples_ms"].items()}
        for case, value in values.items():
            rows.setdefault(case, {}).setdefault(record["terminal"], []).append(value)
    print(f"\n### {title}\n\n| | " + " | ".join(f"{name} {versions[name]}" for name in names) + " |\n"
          + "|---" * (len(names) + 1) + "|")
    for case, values in rows.items():
        medians = {name: statistics.median(numbers) for name, numbers in values.items()}
        best, cells = (min if smaller else max)(medians.values()), []
        for name in names:
            if name not in medians:
                cells.append("–")
                continue
            text = f"{medians[name]:.4g}"
            text = f"**{text}**" if medians[name] == best else text
            cells.append(f"{text} ({min(values[name]):.4g}–{max(values[name]):.4g})")
        print(f"| {case} | " + " | ".join(cells) + " |")
    return [name for name in names if not any(name in values for values in rows.values())]


def report(args):
    rounds = rounds_of(args.files)
    print(f"{rounds[0]['system']}, {core.COLS}x{core.ROWS} cells. Median of the rounds, with the range; best in bold. "
          f"Each of the {len(rounds)} rounds ran on a machine of its own: {'; '.join(data['machine'] for data in rounds)}.")
    absent = [f"{name} in {tool}" for tool in TOOLS for name in table_of(tool, rounds)]
    problems = [problem for data in rounds for problem in data["problems"]]
    print(f"\nFailed runs: {len(problems)}." + (" A gap or a missing round is one of these:" if problems else ""))
    for problem in problems:
        print(f"- {problem['terminal']}, {problem['tool']}, round {problem['round']}: {problem['error']}")
    if absent:
        raise core.Failed(f"no result of {', '.join(absent)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    pinned = commands.add_parser("fetch", help="download the pinned benchmarks or terminals")
    pinned.add_argument("--what", choices=("tools", "terminals"), required=True)
    pinned.add_argument("--into", type=Path, required=True)
    pinned.add_argument("--release", metavar="TAG", help="the SonicTerm release to measure")
    pinned.add_argument("--release-sha256", metavar="HASH", help="the hash its DMG, MSI or .deb must have")
    pinned.set_defaults(package=None)
    single = commands.add_parser("run", help="run every benchmark in every terminal once")
    for command in (pinned, single):
        command.add_argument("--system", choices=SYSTEMS, required=True)
    single.add_argument("--out", type=Path, required=True)
    single.add_argument("--app", action="append", required=True, metavar="NAME=PATH")
    single.add_argument("--tools", required=True, help="folder of vtebench, its benchmarks/ and kitten, as the shell sees it")
    single.add_argument("--round", type=core.at_least(0), required=True, help="decides the order of the terminals")
    single.add_argument("--wezterm-front-end", choices=("WebGpu", "OpenGL", "Software"))
    single.add_argument("--repetitions", type=core.at_least(1), help="how often kitten sends each case")
    single.add_argument("--time-limit-s", type=core.positive, help="how long one benchmark may take in one terminal")
    printed = commands.add_parser("report", help="print the Markdown tables of all rounds")
    printed.add_argument("files", type=Path, nargs="+")
    args = parser.parse_args()
    if args.command == "run":
        args.repetitions = args.repetitions or REPETITIONS[args.system]
        args.time_limit_s = args.time_limit_s or TIME_LIMITS_S[args.system]
    try:
        {"fetch": fetch, "run": run, "report": report}[args.command](args)
    except core.Failed as error:
        sys.exit(f"upstream-bench: {error}")


if __name__ == "__main__":
    main()
