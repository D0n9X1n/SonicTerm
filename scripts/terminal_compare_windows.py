"""The Windows half of `terminal-compare.py`: its console, processes, downloads and launch plans.

`terminal-compare.py` loads this file, sets `core` to itself and calls the names both halves share.
An app is a folder here, not a bundle.

A program in a pane writes to ConPTY, which passes output on and leaves a cursor-position query to the
terminal. An answer therefore comes from the terminal, after it read everything sent before the query.
"""
import ctypes
import functools
import json
import os
import shutil
import struct
import sys
import time
import zipfile
from pathlib import Path

core = None  # `terminal-compare.py`, set by it right after loading.

SYSTEM = "Windows"
PINS = Path(__file__).with_suffix(".json")
# A face of every Windows. It is 14 pixels tall in every terminal at 96 dots per inch, and 120 columns of
# it fit the 1024-pixel screen of a hosted machine.
FONT, FONT_PX = "Consolas", 14
EXECUTABLES = {"SonicTerm": "sonicterm-windows.exe", "WindowsTerminal": "WindowsTerminal.exe",
               "WezTerm": "wezterm-gui.exe", "Rio": "rio.exe"}

INVALID_HANDLE = ctypes.c_void_p(-1).value
QUERY_LIMITED, TERMINATE, STILL_ACTIVE = 0x1000, 0x1, 259
GENERIC_READ_WRITE, SHARE_READ_WRITE, OPEN_EXISTING = 0xC0000000, 0x3, 3
WINDOW_INPUT, EXTENDED_FLAGS, VT_INPUT = 0x8, 0x80, 0x200
PROCESSED_OUTPUT, WRAP_AT_EOL, VT_OUTPUT, NO_AUTO_RETURN = 0x1, 0x2, 0x4, 0x8
UTF8, KEY_EVENT, SIZE_EVENT = 65001, 0x1, 0x4
RECORD_BYTES, RECORDS_PER_READ = 20, 256
SNAP_PROCESSES = 0x2


@functools.lru_cache(maxsize=None)
def kernel_function(name, result):
    """One kernel32 function, looked up once so that no lookup is timed."""
    function = getattr(ctypes.WinDLL("kernel32", use_last_error=True), name)
    function.restype = result
    return function


def kernel(name, *arguments, result=ctypes.c_int):
    """Call one kernel32 function. Handles and pointers are passed as `c_void_p`, so none is cut to 32 bits."""
    return kernel_function(name, result)(*arguments)


def last_error(action):
    return core.Failed(f"{action} failed: Windows error {ctypes.get_last_error()}")


# --- inside a terminal ---------------------------------------------------------------------------


def parse_input(records):
    """The text and the window sizes in a block of `INPUT_RECORD`s; every other event is dropped."""
    units, sizes = [], []
    for offset in range(0, len(records), RECORD_BYTES):
        kind = struct.unpack_from("<H", records, offset)[0]
        if kind == KEY_EVENT:
            pressed, _repeat, _key, _scan, unit = struct.unpack_from("<iHHHH", records, offset + 4)
            if pressed and unit:
                units.append(unit)
        elif kind == SIZE_EVENT:
            sizes.append(struct.unpack_from("<hh", records, offset + 4))
    return struct.pack(f"<{len(units)}H", *units).decode("utf-16-le", "replace").encode(), sizes


class Console:
    """The console the probe runs in, raw while entered. It is opened by name, because a terminal may
    start its program with other standard handles."""

    def __init__(self):
        self.sizes = []

    def __enter__(self):
        self.input, self.output = (self.open(name) for name in ("CONIN$", "CONOUT$"))
        self.saved = [(handle, self.mode(handle)) for handle in (self.input, self.output)]
        self.code_page = kernel("GetConsoleOutputCP")
        self.set_mode(self.input, VT_INPUT | WINDOW_INPUT | EXTENDED_FLAGS)
        self.set_mode(self.output, PROCESSED_OUTPUT | WRAP_AT_EOL | VT_OUTPUT | NO_AUTO_RETURN)
        if not kernel("SetConsoleOutputCP", UTF8):
            raise last_error("SetConsoleOutputCP")
        return self

    def __exit__(self, *_failure):
        kernel("SetConsoleOutputCP", self.code_page)
        for handle, mode in self.saved:
            kernel("SetConsoleMode", handle, mode)
            kernel("CloseHandle", handle)

    @staticmethod
    def open(name):
        handle = kernel("CreateFileW", ctypes.c_wchar_p(name), ctypes.c_uint32(GENERIC_READ_WRITE), SHARE_READ_WRITE,
                        None, OPEN_EXISTING, 0, None, result=ctypes.c_void_p)
        if handle in (None, INVALID_HANDLE):
            raise last_error(f"opening {name}")
        return ctypes.c_void_p(handle)

    @staticmethod
    def mode(handle):
        value = ctypes.c_uint32()
        if not kernel("GetConsoleMode", handle, ctypes.byref(value)):
            raise last_error("GetConsoleMode")
        return value

    @staticmethod
    def set_mode(handle, mode):
        if not kernel("SetConsoleMode", handle, mode):
            raise last_error("SetConsoleMode")

    def size(self):
        """The window's columns and rows."""
        info = (ctypes.c_int16 * 11)()
        if not kernel("GetConsoleScreenBufferInfo", self.output, ctypes.byref(info)):
            raise last_error("GetConsoleScreenBufferInfo")
        # Buffer size, cursor and attributes come first; then the window's left, top, right and bottom.
        left, top, right, bottom = info[5:9]
        return right - left + 1, bottom - top + 1

    def request_grid(self):
        """Nothing: the settings open the common grid, and a resize sequence stops at ConPTY."""

    def write(self, data):
        """Send all of `data`, in the pieces the POSIX half uses."""
        written = ctypes.c_uint32()
        for start in range(0, len(data), 65536):
            piece = bytes(data[start:start + 65536])
            while piece:
                if not kernel("WriteFile", self.output, piece, len(piece), ctypes.byref(written), None):
                    raise last_error("writing to the console")
                piece = piece[written.value:]

    def read(self, left_s):
        """The text that arrives within `left_s` seconds, or nothing. Window sizes are kept in `sizes`."""
        deadline = time.perf_counter() + left_s
        count, records = ctypes.c_uint32(), ctypes.create_string_buffer(RECORD_BYTES * RECORDS_PER_READ)
        while True:
            wait_ms = max(0, int((deadline - time.perf_counter()) * 1000))
            if kernel("WaitForSingleObject", self.input, wait_ms) != 0:
                return b""
            if not kernel("ReadConsoleInputW", self.input, records, RECORDS_PER_READ, ctypes.byref(count)):
                raise last_error("reading the console")
            text, sizes = parse_input(records.raw[:RECORD_BYTES * count.value])
            self.sizes += sizes
            if text:
                return text

    def drop_input(self):
        """Read what is waiting, so an old answer cannot count but a resize is still noticed."""
        while self.read(0):
            pass

    def settled(self):
        """Whether the window has the common grid. A console has no size in pixels to wait for."""
        return self.size() == (core.COLS, core.ROWS)

    def watch_resizes(self):
        self.drop_input()
        self.sizes.clear()

    def resized(self):
        """Whether the window had another size since `watch_resizes`, even if it was put back."""
        self.drop_input()
        return any(size != (core.COLS, core.ROWS) for size in self.sizes)


# --- downloads -----------------------------------------------------------------------------------


def system_tool(name):
    return str(Path(os.environ["SystemRoot"], "System32", name))


def download(url, archive):
    """Save `url` over HTTPS, redirects included."""
    core.helper([system_tool("curl.exe"), "--fail", "--silent", "--show-error", "--location", "--retry", "3",
                 "--proto", "=https", "--max-time", "900", "--output", str(archive), url], timeout_s=1000)


def release_pin(tag, sha256):
    """The pin of a SonicTerm version's MSI."""
    core.check_release(tag, sha256, "MSI")
    return {"version": tag, "sha256": sha256, "app": EXECUTABLES["SonicTerm"],
            "url": f"{core.RELEASES}/{tag}/SonicTerm-{tag}-windows-x86_64.msi"}


def target_of(into, name):
    return into / name


def unpack(archive, app, target):
    """Put the terminal in `archive` at `target`: the folder `app` of a ZIP, or the one that holds the
    executable `app` of an MSI, which Windows Installer unpacks without installing it."""
    folder = archive.parent / "unpacked"
    folder.mkdir()
    if archive.suffix == ".zip":
        with zipfile.ZipFile(archive) as bundle:
            bundle.extractall(folder)
        shutil.move(folder / app, target)
        return
    core.helper([system_tool("msiexec.exe"), "/a", str(archive), "/qn", "/norestart", f"TARGETDIR={folder}"],
                timeout_s=300)
    found = list(folder.rglob(app))
    if len(found) != 1:
        raise core.Failed(f"the MSI holds {len(found)} copies of {app}, not one")
    shutil.move(found[0].parent, target)


# --- outside: processes --------------------------------------------------------------------------


class MemoryCounters(ctypes.Structure):
    """`PROCESS_MEMORY_COUNTERS_EX`."""
    _fields_ = [("size", ctypes.c_uint32), ("page_faults", ctypes.c_uint32)] + [
        (name, ctypes.c_size_t) for name in (
            "peak_working_set", "working_set", "peak_paged_pool", "paged_pool", "peak_nonpaged_pool",
            "nonpaged_pool", "pagefile", "peak_pagefile", "private")]


class ProcessEntry(ctypes.Structure):
    """`PROCESSENTRY32W`."""
    _fields_ = [("size", ctypes.c_uint32), ("usage", ctypes.c_uint32), ("pid", ctypes.c_uint32),
                ("heap", ctypes.c_size_t), ("module", ctypes.c_uint32), ("threads", ctypes.c_uint32),
                ("parent", ctypes.c_uint32), ("priority", ctypes.c_int32), ("flags", ctypes.c_uint32),
                ("name", ctypes.c_wchar * 260)]


class Process:
    """An open handle to the process `pid`."""

    def __init__(self, pid, access=QUERY_LIMITED):
        self.pid, self.access = pid, access

    def __enter__(self):
        handle = kernel("OpenProcess", self.access, 0, self.pid, result=ctypes.c_void_p)
        if not handle:
            raise core.Failed(f"process {self.pid} is gone")
        self.handle = ctypes.c_void_p(handle)
        return self.handle

    def __exit__(self, *_failure):
        kernel("CloseHandle", self.handle)


def usage(pid):
    """`pid`'s CPU seconds, current and lifetime-peak private memory, and the start time that identifies it."""
    created, exited, in_kernel, in_user = (ctypes.c_uint64() for _ in range(4))
    memory, code = MemoryCounters(size=ctypes.sizeof(MemoryCounters)), ctypes.c_uint32()
    with Process(pid) as handle:
        # The launcher's own handle keeps an ended child's number, so its exit code decides.
        if not kernel("GetExitCodeProcess", handle, ctypes.byref(code)) or code.value != STILL_ACTIVE:
            raise core.Failed(f"process {pid} is gone")
        if not kernel("GetProcessTimes", handle, ctypes.byref(created), ctypes.byref(exited),
                      ctypes.byref(in_kernel), ctypes.byref(in_user)):
            raise last_error("GetProcessTimes")
        if not kernel("K32GetProcessMemoryInfo", handle, ctypes.byref(memory), memory.size):
            raise last_error("GetProcessMemoryInfo")
    # Process times count 100 ns.
    return {"cpu_s": (in_kernel.value + in_user.value) / 1e7, "at_s": time.monotonic(),
            "footprint_bytes": memory.private, "peak_bytes": max(memory.peak_pagefile, memory.private),
            "started": created.value,
            # Private memory leaves out sections shared with the window manager; the raw file keeps the rest.
            "memory_detail": {name: getattr(memory, name) for name, _ in MemoryCounters._fields_[2:]}}


def image_of(pid):
    """The executable path of `pid`, or an empty one when Windows does not tell."""
    name, length = ctypes.create_unicode_buffer(32768), ctypes.c_uint32(32768)
    try:
        with Process(pid) as handle:
            known = kernel("QueryFullProcessImageNameW", handle, 0, name, ctypes.byref(length))
    except core.Failed:
        return ""
    return name.value if known else ""


def processes():
    """Every process as pid -> (parent pid, executable path)."""
    snapshot = kernel("CreateToolhelp32Snapshot", SNAP_PROCESSES, 0, result=ctypes.c_void_p)
    if snapshot in (None, INVALID_HANDLE):
        raise last_error("listing processes")
    snapshot, table = ctypes.c_void_p(snapshot), {}
    entry = ProcessEntry(size=ctypes.sizeof(ProcessEntry))
    try:
        more = kernel("Process32FirstW", snapshot, ctypes.byref(entry))
        while more:
            table[entry.pid] = (entry.parent, image_of(entry.pid))
            more = kernel("Process32NextW", snapshot, ctypes.byref(entry))
    finally:
        kernel("CloseHandle", snapshot)
    return table


def end_process(pid, started):
    """End the process `pid` if it is still the one that began at `started`."""
    deadline = time.monotonic() + 5
    try:
        if usage(pid)["started"] != started:
            return
        with Process(pid, TERMINATE) as handle:
            kernel("TerminateProcess", handle, 1)
        while usage(pid)["started"] == started and time.monotonic() < deadline:
            time.sleep(0.02)
    except core.Failed:
        return


# --- outside: one run ----------------------------------------------------------------------------


def executable(name, app):
    """The terminal's own executable in its folder."""
    program = EXECUTABLES.get(core.kind_of(name))
    if program is None:
        raise core.Failed(f"no launch plan for {name}")
    if not (app / program).is_file():
        raise core.Failed(f"{app} has no {program}")
    return app / program


def sonicterm_plan(binary, scratch, command):
    # SonicTerm counts 72 points to the inch, so its size is the height in pixels.
    (scratch / "sonicterm.toml").write_text(
        f'[window]\ncols = {core.COLS}\nrows = {core.ROWS}\n\n[terminal]\nscrollback = {core.HISTORY_ROWS}\n\n'
        f'[font]\nfamily = "{FONT}"\nsize = {FONT_PX}.0\nline_height = 1.0\n')
    return [str(binary), "-e", *command], {"SONICTERM_CONFIG_DIR": str(scratch),
                                           "SONICTERM_LOG_DIR": str(scratch / "logs")}, binary


def windows_terminal_plan(app, binary, command):
    """How to start Windows Terminal with settings of its own: a `.portable` file beside it keeps them there."""
    (app / ".portable").touch()
    settings = app / "settings"
    # State of an earlier run could restore its window.
    shutil.rmtree(settings, ignore_errors=True)
    settings.mkdir()
    # It counts 96 points to the inch.
    (settings / "settings.json").write_text(json.dumps({
        "initialCols": core.COLS, "initialRows": core.ROWS, "firstWindowPreference": "defaultProfile",
        "profiles": {"defaults": {"historySize": core.HISTORY_ROWS, "closeOnExit": "always",
                                  "font": {"face": FONT, "size": FONT_PX * 72 / 96}}}}, indent=1))
    return [str(binary), "new-tab", "--", *command], {}, binary


def wezterm_plan(binary, scratch, command, front_end):
    # A machine without a GPU has only a software adapter, which the WebGpu front end refuses unless told
    # to take it. The default front end keeps its own choice.
    config = scratch / "wezterm.lua"
    front_end = f'front_end = "{front_end}", webgpu_force_fallback_adapter = true, ' if front_end else ""
    config.write_text(f'local wezterm = require "wezterm"\nreturn {{ initial_cols = {core.COLS}, '
                      f'initial_rows = {core.ROWS}, scrollback_lines = {core.HISTORY_ROWS}, '
                      f'font = wezterm.font("{FONT}"), font_size = {FONT_PX * 72 / 96}, '
                      f'{front_end}check_for_updates = false }}\n')
    return [str(binary), "--config-file", str(config), "start", "--always-new-process", "--", *command], {}, binary


def rio_plan(binary, scratch, command):
    # Rio counts its font size in pixels, and opens one column more than `columns` says.
    (scratch / "config.toml").write_text(
        f'confirm-before-quit = false\nscrollback-history-limit = {core.HISTORY_ROWS}\n'
        f'[window]\ncolumns = {core.COLS - 1}\nrows = {core.ROWS}\n[fonts]\nsize = {FONT_PX}.0\nfamily = "{FONT}"\n')
    return [str(binary), "-e", *command], {"RIO_CONFIG_HOME": str(scratch)}, binary


def launch_plan(name, app, scratch, command, wezterm_front_end=None):
    """The argument list, extra environment and executable of one terminal with the common setup.

    `wezterm_front_end` replaces WezTerm's default drawing API, for a machine without a GPU."""
    binary, kind = executable(name, app), core.kind_of(name)
    if kind == "SonicTerm":
        return sonicterm_plan(binary, scratch, command)
    if kind == "WezTerm":
        return wezterm_plan(binary, scratch, command, wezterm_front_end)
    if kind == "Rio":
        return rio_plan(binary, scratch, command)
    return windows_terminal_plan(app, binary, command)


def app_version(name, app):
    """The version the measured executable itself reports. WezTerm's always says 1.0.0.0 and Rio's adds a
    fourth number, so theirs is the pinned one, whose hash the download had."""
    path = str(executable(name, app))
    if core.kind_of(name) in ("WezTerm", "Rio"):
        return json.loads(PINS.read_text())[core.kind_of(name)]["version"]
    if core.kind_of(name) == "SonicTerm":
        return stated_version(path)
    value = version_value(path, "\\")
    # `VS_FIXEDFILEINFO`: after its signature and own version, the file version as two 32-bit words.
    high, low = struct.unpack_from("<II", value, 8)
    return ".".join(map(str, (high >> 16, high & 0xFFFF, low >> 16, low & 0xFFFF)))


def stated_version(path):
    """The version as the program's text states it: its numbers alone would show a prerelease as the release."""
    language, code_page = struct.unpack_from("<HH", version_value(path, "\\VarFileInfo\\Translation"))
    entry = f"\\StringFileInfo\\{language:04x}{code_page:04x}\\FileVersion"
    return version_value(path, entry, ctypes.sizeof(ctypes.c_wchar)).decode("utf-16-le").rstrip("\0")


def version_value(path, entry, unit_bytes=1):
    """One entry of a program's version resource. Windows counts text in characters and the rest in bytes."""
    library = ctypes.WinDLL("version", use_last_error=True)
    size = library.GetFileVersionInfoSizeW(ctypes.c_wchar_p(path), None)
    data = ctypes.create_string_buffer(size or 1)
    value, length = ctypes.c_void_p(), ctypes.c_uint32()
    if not (size and library.GetFileVersionInfoW(ctypes.c_wchar_p(path), 0, size, data)
            and library.VerQueryValueW(data, ctypes.c_wchar_p(entry), ctypes.byref(value), ctypes.byref(length))):
        raise core.Failed(f"{path} states no version")
    return ctypes.string_at(value, length.value * unit_bytes)


def machine():
    """The processor, its count of logical processors, and the display adapters, which decide how each terminal draws."""
    script = ("(Get-CimInstance Win32_Processor | Select-Object -First 1).Name.Trim() + ', ' + "
              "$env:NUMBER_OF_PROCESSORS + ' logical processors, display: ' + "
              "((Get-CimInstance Win32_VideoController).Name -join ' and ')")
    powershell = Path(system_tool("WindowsPowerShell")) / "v1.0/powershell.exe"
    return core.helper([str(powershell), "-NoProfile", "-NonInteractive", "-Command", script]).strip()


def system_version():
    build = sys.getwindowsversion()
    return f"{build.major}.{build.minor}.{build.build}"
