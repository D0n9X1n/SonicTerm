#!/usr/bin/env python3
"""Run a private, foreground macOS release session. No builds, benchmark gates or user panes.

The caller identifies the build tree. The ledger records the executable hash separately;
the release executable does not attest its source tree. Run on an otherwise idle desktop.
"""

from __future__ import annotations

import argparse
from contextlib import contextmanager
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import threading
import time
import uuid

import perf_font_diagnostics
import perf_memory
import perf_processes
import perf_watcher


def sibling(filename):
    spec = importlib.util.spec_from_file_location(filename.split('.')[0], Path(__file__).with_name(filename))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


smoke = sibling('mcp-smoke.py')
soak = sibling('soak-harness.py')
CASES = ('hardware', 'nvim', 'tmux', 'ssh', 'compile_log', 'concurrent_streams', 'chinese',
         'japanese', 'emoji', 'history_search', 'pane_resize', 'tab_churn', 'window_churn',
         'upload', 'idle', 'churn', 'metal_current_allocated_bytes', 'cleanup')
TEXT = {'chinese': '中文终端测试', 'japanese': '日本語かなカナ', 'emoji': '😀🚀🌍'}
PHASES = ('upload', 'idle', 'churn')
LAUNCH_METHOD = 'private macOS bundle via /usr/bin/open -n -F -W'
BUNDLE_BINARY = 'sonicterm-mac'
LAUNCH_KEYS = ('SONICTERM_CONFIG_DIR', 'SONICTERM_LOG_DIR', 'XDG_RUNTIME_DIR', 'ZDOTDIR',
               'WGPU_BACKEND', 'RUST_LOG', 'PATH', 'SHELL', 'LANG', 'LC_CTYPE')


class Failure(Exception):
    """A missing or contradicted observation; never include raw pane text in the report."""


class Impossible(Failure):
    """The host cannot provide a required fixture."""


def require(condition, reason):
    if not condition:
        raise Failure(reason)


def environment(base, root):
    """Preserve the login home; isolate each instance including its initial zsh startup."""
    import pwd
    login_home = pwd.getpwuid(os.getuid()).pw_dir
    if not base.get('HOME') or Path(base['HOME']).resolve() != Path(login_home).resolve():
        raise ValueError('HOME override refused: use the account home')
    clean = {name: value for name, value in base.items() if name in
             ('HOME', 'USER', 'LOGNAME', 'TMPDIR', 'LANG', 'LC_CTYPE', '__CF_USER_TEXT_ENCODING')}
    clean.update(PATH='/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin',
                 SHELL='/bin/zsh', ZDOTDIR=str(root), LANG='en_US.UTF-8', LC_CTYPE='UTF-8',
                 WGPU_BACKEND='metal', RUST_LOG='warn,sonicterm_gpu=info,memory=debug,frame_counters=debug')
    env = smoke.smoke_environment(clean, root, 'run', 'macos')
    smoke.prepare_run(root, 'run', env, True, 'macos')
    config = Path(env['SONICTERM_CONFIG_DIR']) / 'sonicterm.toml'
    with config.open('a', encoding='utf-8') as output:
        output.write('isolation = "session"\nmax_connections = 1\n\n[terminal]\nshell = "/bin/zsh"\n'
                     'scrollback = 9000\n\n[window]\ncols = 96\nrows = 30\n')
    return env


def launch_plan(app, root, env):
    """Use a fresh bundle identity so LaunchServices cannot reuse a user's app or saved state."""
    bundle = root / 'Qualification.app'
    bundle.mkdir(mode=0o700)
    contents = bundle / 'Contents'
    binary = contents / 'MacOS' / BUNDLE_BINARY
    binary.parent.mkdir(parents=True)
    shutil.copyfile(app, binary)
    binary.chmod(0o700)
    info = {'CFBundleName': 'SonicTerm Qualification', 'CFBundlePackageType': 'APPL',
            'CFBundleExecutable': BUNDLE_BINARY, 'CFBundleVersion': '1', 'NSHighResolutionCapable': True,
            'CFBundleIdentifier': 'org.sonicterm.qualification.' + uuid.uuid4().hex}
    (contents / 'Info.plist').write_bytes(plistlib.dumps(info))
    # Owned injects a unique marker after argv is built. Expand only that marker in the
    # launcher; paths and environment values are positional arguments, never shell code.
    wrapper = 'exec /usr/bin/open -n -F -W --env "SONICTERM_SMOKE_RUN=${SONICTERM_SMOKE_RUN:?}" "$@"'
    argv = ['/bin/sh', '-c', wrapper, 'qualification']
    for key in LAUNCH_KEYS:
        argv.extend(['--env', f'{key}={env[key]}'])
    return bundle, [*argv, str(bundle)]


def verify_launch(expected, actual, entries, env, token):
    """Require an exact executable and unique, unambiguous private settings before MCP traffic."""
    require(actual == expected, 'control peer is not the private bundle executable')
    required = {key: env[key] for key in (*LAUNCH_KEYS, 'HOME')}
    required[smoke.PROCESS.MARKER_NAME] = token
    for key, value in required.items():
        prefix = os.fsencode(key + '=')
        require([item for item in entries if item.startswith(prefix)] == [prefix + os.fsencode(value)],
                f'private application environment mismatch: {key}')
    blocked = (b'NO_COLOR=', b'SONICTERM_CONTROL=', b'SONICTERM_PANE_ID=', b'SONICTERM_SHELL_TOKEN=', b'TMUX=')
    require(not any(item.startswith(blocked) for item in entries), 'foreign pane, color or shell environment')


def bundle_identity(bundle, env, child, table):
    """LaunchServices owns the app's parentage. Pin its path, private socket and start token."""
    directory = smoke.endpoint_dir(env, 'macos')
    def endpoint_pid():
        require(child.process.poll() is None, f'open exited before the private socket: {child.process.returncode}')
        entries = list(directory.glob('*.sock'))
        if not entries:
            return None
        require(len(entries) == 1 and entries[0].stem.isdecimal() and stat.S_ISSOCK(entries[0].lstat().st_mode),
                'ambiguous private MCP endpoint')
        pid = int(entries[0].stem)
        require(pid > 1 and pid not in (os.getpid(), child.process.pid), 'invalid application PID')
        return pid
    pid = until(endpoint_pid, 'timed out waiting for the private bundle MCP socket', 45)
    identity = table.read(pid)
    require(identity is not None, 'private application exited before verification')
    actual = table.executable_path(pid)
    require(actual is not None, 'cannot verify the private executable path')
    expected = bundle / 'Contents' / 'MacOS' / BUNDLE_BINARY
    entries = smoke.PROCESS.parse_procargs2(smoke.PROCESS.read_procargs2(pid) or b'')
    verify_launch(expected, actual, entries or [], env, child.token)
    # Seed the existing descendant tracker from the inherited launch marker. This also
    # covers pane shells that do not expose their environment to the process scanner.
    require(child.walk(include_marker=True), 'cannot verify private application custody')
    require(pid in child.known_pids() and table.read(pid) == identity, 'app identity changed during launch')
    return identity


def front_pid():
    """Read only the foreground PID. No process names, Apple events or activation requests."""
    import ctypes
    services = ctypes.CDLL('/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices')
    # Processes.h: ProcessSerialNumber is two UInt32s; OSErr and OSStatus have different widths.
    serial = (ctypes.c_uint32 * 2)()
    pid = ctypes.c_int32()
    services.GetFrontProcess.argtypes = (ctypes.POINTER(ctypes.c_uint32),)
    services.GetFrontProcess.restype = ctypes.c_int16
    services.GetProcessPID.argtypes = (ctypes.POINTER(ctypes.c_uint32), ctypes.POINTER(ctypes.c_int32))
    services.GetProcessPID.restype = ctypes.c_int32
    if services.GetFrontProcess(serial) or services.GetProcessPID(serial, ctypes.byref(pid)):
        return None
    return pid.value if pid.value > 1 else None


def wait_foreground(pid, sample, seconds=20, clock=time.monotonic, pause=time.sleep):
    """Only startup tolerates delayed activation. Never activate or send input to a bystander."""
    deadline = smoke.Deadline(seconds, clock)
    frontmost = False
    visible = []
    while not deadline.expired():
        front, windows = sample()
        frontmost = front == pid
        visible = [number for owner, number in windows if owner == pid and number > 0]
        if frontmost and visible and not deadline.expired():
            return visible
        pause(deadline.bound(0.2))
    raise Failure(f'foreground launch timed out after {seconds}s: pid={pid} '
                  f'frontmost={frontmost} visible={bool(visible)}')


def pane_map(listing, pid):
    require(listing.get('instance_pid') == pid and listing.get('control') == 'agent'
            and listing.get('read') == 'any' and listing.get('partial') is False,
            'wrong instance, scope or incomplete pane listing')
    panes = listing['panes']
    result = {pane['pane_id']: pane for pane in panes}
    require(len(result) == len(panes) and all(isinstance(key, str) and key.isdecimal() for key in result),
            'malformed pane identities')
    return result


def require_owned(pane):
    require(pane.get('owner') == 'you' and pane.get('agent_owned') is True, 'foreign pane refused')


def require_hardware(adapter, pid, front, windows):
    require(adapter and adapter.get('backend') == 'Metal' and adapter.get('software_rendering') is False
            and adapter.get('device_type') == 'IntegratedGpu' and adapter.get('name') == 'Apple M3 Pro',
            'no matching physical Apple M3 Pro Metal adapter')
    require(front == pid and any(owner == pid and number > 0 for owner, number in windows),
            'owned application is not foreground and visible')


def request(connection, sequence, method, params, limit=1024 * 1024):
    """One bounded newline-framed exchange on the verified instance's private socket."""
    deadline = smoke.Deadline(25)
    connection.settimeout(deadline.remaining())
    connection.sendall(smoke.encode_request(sequence, method, params))
    data = bytearray()
    while not data.endswith(b'\n'):
        require(not deadline.expired(), 'control deadline expired')
        connection.settimeout(deadline.remaining())
        block = connection.recv(min(65536, limit + 1 - len(data)))
        require(block and len(data) + len(block) <= limit, 'closed or oversized control response')
        data.extend(block)
    try:
        reply = json.loads(data)
    except ValueError:
        raise Failure('invalid control response') from None
    require(isinstance(reply, dict) and reply.get('jsonrpc') == '2.0' and type(reply.get('id')) is int
            and reply['id'] == sequence and 'error' not in reply, 'mismatched or failed control response')
    return reply


def summary(values):
    if not values:
        return None
    if any(type(value) is not int or value < 0 for value in values):
        raise ValueError('byte samples must be nonnegative integers')
    return dict(count=len(values), first=values[0], peak=max(values), last=values[-1],
                delta=values[-1] - values[0], peak_to_last=max(values) - values[-1])


def memory_event(line):
    stamp = perf_memory.parse_utc_stamp(line)
    if stamp is None or perf_memory.MEMORY_MARKER not in line:
        return None
    fields = line.split(perf_memory.MEMORY_MARKER, 1)[1]
    result = dict(unix_s=stamp, metal_current_allocated_bytes=None)
    for key in ('graphics_os_footprint_bytes', 'graphics_os_nofootprint_bytes', 'graphics_requested_live_bytes'):
        result[key] = perf_memory._optional_count(fields, key)
    return result


def upload_totals(lines, begin, end):
    totals = dict(bytes=0, calls=0)
    for line in lines:
        if ' memory: renderer atlas upload synchronized ' not in line:
            continue
        stamp = perf_memory.parse_utc_stamp(line)
        if stamp is None or not begin <= stamp < end or ' software_presenter=false ' not in line:
            continue
        if perf_memory._field(line, 'atlas') not in ('glyph', '"glyph"'):
            continue
        calls = perf_memory._optional_count(line, 'upload_calls')
        size = perf_memory._optional_count(line, 'uploaded_bytes')
        if calls and size:
            totals['calls'] += calls
            totals['bytes'] += size
    return totals


class Ledger:
    def __init__(self, tree, versions):
        self.tree = tree
        self.versions = dict(versions, launch_method=LAUNCH_METHOD)
        self.coverage = {}
        self.samples = []
        self.events = []
        for name in CASES:
            self.record(name, 'missing', 'not reached', {})
        self.record('metal_current_allocated_bytes', 'missing', 'no complete in-process device series', {})
        for name in ('shared_device_window_churn', 'native_window_resize', 'scroll_gesture',
                     'device_recovery', 'pressure_restore', 'windows', 'linux'):
            self.record(name, 'missing', 'not exercised by this macOS control-server run', {})

    def record(self, name, status, reason, evidence):
        if status not in ('tested', 'impossible', 'missing') or not reason.strip() or (status == 'tested' and not evidence):
            raise ValueError('coverage needs a status, reason and positive evidence for tested rows')
        self.coverage[name] = dict(status=status, reason=reason, evidence=evidence)

    def write(self, destination):
        report = dict(tree=self.tree, tree_source='caller-supplied build identity, not binary attestation',
                      versions=self.versions, coverage=self.coverage, samples=self.samples, diagnostics=self.events)
        (destination / 'coverage.json').write_text(json.dumps(report, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
        lines = ['# Physical qualification', '', f'Build tree (declared): `{self.tree}`', '',
                 'Diagnostic bytes only. No speed verdict. Raw samples are in `coverage.json`.', '',
                 '## Versions and identity', '']
        lines.extend(f'- {key}: `{value}`' for key, value in self.versions.items())
        lines.extend(['', '| Workload | Status | Reason | Evidence |', '|---|---|---|---|'])
        for name, item in self.coverage.items():
            reason = item['reason'].replace('|', '\\|').replace('\n', ' ')
            evidence = json.dumps(item['evidence'], ensure_ascii=False).replace('|', '\\|')
            lines.append(f"| {name} | {item['status']} | {reason} | `{evidence}` |")
        (destination / 'coverage.md').write_text('\n'.join(lines) + '\n', encoding='utf-8')


def stream(label, rows, pause):
    """Deterministic colored compiler or agent output, generated inside an owned PTY."""
    for index in range(rows):
        message = 'Compiling module' if label == 'build' else ('plan', 'edit', 'verify')[index % 3]
        print(f'\x1b[3{index % 6 + 1}m{label}-{index:06d}\x1b[0m {message} src/unit_{index}.rs', flush=True)
        if pause:
            time.sleep(pause)
    print(f'{label}-DONE', flush=True)


def ssh_client(root, port):
    options = ['BatchMode=yes', 'IdentityAgent=none', 'IdentitiesOnly=yes', 'StrictHostKeyChecking=yes',
               'GlobalKnownHostsFile=/dev/null', f'UserKnownHostsFile={root}/known_hosts',
               'ForwardAgent=no', 'ClearAllForwardings=yes', 'ConnectTimeout=4', 'ConnectionAttempts=1']
    return ['/usr/bin/ssh', '-F', '/dev/null', '-T', '-i', str(root / 'client'), '-p', str(port),
            *(arg for option in options for arg in ('-o', option)), '127.0.0.1', 'echo qualification-ssh']


def command(argv, root, env):
    return smoke.SMOKE_RUNNER.run_command(argv, root, 10, env)


def worker(label, rows, pause):
    return [sys.executable, '-B', str(Path(__file__).resolve()), 'stream', label, str(rows), str(pause)]


def find_history(page, marker):
    """Follow bounded MCP pages without treating a busy page as progress."""
    cursor = None
    visited = set()
    for _ in range(100):
        reply = page(cursor)
        if reply.get('busy'):
            time.sleep(0.05)
            continue
        if any(item['line'].startswith(marker + ' ') for item in reply['matches']):
            return len(visited) + 1
        cursor = reply.get('next_before_row')
        require(not reply.get('scan_complete') and cursor and cursor not in visited,
                'history marker absent or search cursor stalled')
        visited.add(cursor)
    raise Failure('history page limit reached')


def renderer_totals(lines, begin, end):
    """Include only complete main-window spans. A quiet interval may emit no line at all."""
    totals = None
    for line in lines:
        if ' frame_counters: [frame_counters] window=main ' not in line:
            continue
        stamp = perf_memory.parse_utc_stamp(line)
        span = perf_memory._optional_count(line, 'span_ms')
        if stamp is None or span is None or stamp - span / 1000 < begin or stamp >= end:
            continue
        if totals is None:
            totals = dict.fromkeys(('gpu_frames', 'buffer_write_calls', 'vertex_bytes', 'glyph_vertex_bytes',
                                    'upload_slot_uses', 'upload_slot_fallbacks', 'glyph_upload_bytes'), 0)
        for key in totals:
            totals[key] += perf_memory._optional_count(line, key) or 0
    return totals


def metal_reading(listing, pid):
    # An older app can omit the diagnostic. Never infer it from a renderer or kernel ledger.
    require(listing.get('instance_pid') == pid and listing.get('read') == 'any'
            and listing.get('control') == 'agent', 'foreign memory diagnostic or changed scope')
    value = listing.get('metal_current_allocated_bytes')
    require(value is None or (type(value) is int and 0 <= value < 2**64), 'invalid Metal allocation bytes')
    return value


def finish_phases(ledger, pid, intervals, lines):
    field = 'metal_current_allocated_bytes'
    measured = {}
    for line in lines:
        event = memory_event(line)
        if event:
            event['pid'] = pid
            event['phase'] = next((phase for phase, (begin, end) in intervals.items()
                                   if begin <= event['unix_s'] < end), None)
            ledger.events.append(event)
    for phase, (begin, end) in intervals.items():
        samples = [item for item in ledger.samples if item['phase'] == phase and item['pid'] == pid]
        readings = [item['phys_footprint'] for item in samples if item['phys_footprint'] is not None]
        metal = [item.get(field) for item in samples]
        measured[phase] = summary(metal) if len(metal) >= 2 and None not in metal else None
        writes = upload_totals(lines, begin, end)
        renderer = renderer_totals(lines, begin, end)
        evidence = {'pid': pid, 'phys_footprint': summary(readings), field: measured[phase], 'glyph_uploads': writes,
                    'renderer': renderer, 'begin_unix_s': begin, 'end_unix_s': end,
                    'graphics_snapshots': sum(event['phase'] == phase for event in ledger.events)}
        if len(readings) < 2:
            ledger.record(phase, 'missing', 'insufficient identity-checked footprint samples', evidence)
        elif phase == 'upload' and not writes['bytes']:
            ledger.record(phase, 'missing', 'no glyph upload in this interval', evidence)
        elif phase != 'idle' and not (renderer and renderer['gpu_frames']):
            ledger.record(phase, 'missing', 'no complete main-window GPU frame span', evidence)
        elif phase == 'idle' and writes['calls']:
            ledger.record(phase, 'missing', 'glyph uploads continued during idle', evidence)
        elif phase == 'churn' and ledger.coverage['tab_churn']['status'] != 'tested':
            ledger.record(phase, 'missing', 'tab churn not confirmed', evidence)
        else:
            ledger.record(phase, 'tested', 'app-only phys_footprint bytes; Metal allocation separate', evidence)
    complete = all(measured.get(phase) and ledger.coverage[phase]['status'] == 'tested' for phase in PHASES)
    ledger.record(field, 'tested' if complete else 'missing',
                  'MTLDevice.currentAllocatedSize on the shared device' if complete else
                  'missing device reading or unverified upload, idle or churn phase', measured)


def log_lines(directory):
    for logfile in sorted(directory.glob('sonicterm.log*')):
        if logfile.is_file() and not logfile.is_symlink():
            with logfile.open(encoding='utf-8', errors='replace') as stream_file:
                yield from stream_file


def until(check, reason, seconds=10):
    deadline = smoke.Deadline(seconds)
    while not deadline.expired():
        result = check()
        if result:
            return result
        time.sleep(0.1)
    raise Failure(reason)


class Session:
    """Use only the private bundle's verified PID, never the waiting open process or a global endpoint."""

    def __init__(self, root, env, process, connection, table, windows, identity):
        self.root = root
        self.env = env
        self.process = process
        self.pid = identity.pid
        self.table = table
        self.windows = windows
        self.connection = connection
        self.control_lock = threading.Lock()
        self.sequence = 1
        self.logs = Path(env['SONICTERM_LOG_DIR'])
        self.owned_panes = set()
        self.anchor = None
        self.next_focus = 0.0
        endpoint = smoke.endpoint_entry(smoke.endpoint_dir(env, 'macos'), self.pid, 'macos')
        metadata = endpoint.lstat()
        require(stat.S_ISSOCK(metadata.st_mode) and metadata.st_uid == os.getuid()
                and stat.S_IMODE(metadata.st_mode) == 0o600, 'untrusted control socket')
        connection.settimeout(5)
        connection.connect(str(endpoint))
        # Darwin sys/un.h: SOL_LOCAL / LOCAL_PEERPID. Do not send even initialize to a different PID.
        require(connection.getsockopt(0, 2) == self.pid and process.poll() is None, 'wrong socket peer')
        require(table.read(self.pid) == identity, 'application identity changed before MCP initialization')
        self.start = identity.start
        response = request(connection, self.sequence, 'initialize', {
            'protocolVersion': smoke.PROTOCOL_VERSION, 'capabilities': {},
            'clientInfo': {'name': 'physical-qualification', 'version': '1'}})['result']
        require(response.get('protocolVersion') == smoke.PROTOCOL_VERSION
                and response['serverInfo']['name'] == 'sonicterm', 'wrong MCP server')
        self.version = response['serverInfo']['version']
        connection.sendall(smoke.encode_notification('notifications/initialized'))
        panes = until(self.panes, 'no initial pane', 20)
        require(len(panes) == 1 and next(iter(panes.values()))['owner'] == 'user', 'unexpected startup panes')
        self.anchor = next(iter(panes))
        self.adapter = until(lambda: next((adapter for line in log_lines(self.logs)
                                         if (adapter := perf_font_diagnostics.parse_adapter_line(line))), None),
                             'no wgpu adapter diagnostic')
        wait_foreground(self.pid, self.foreground_sample)
        self.front()

    def foreground_sample(self):
        require(self.process.poll() is None, 'private application exited during focus check')
        return front_pid(), self.windows()

    def front(self):
        front, windows = self.foreground_sample()
        require_hardware(self.adapter, self.pid, front, windows)
        return [number for owner, number in windows if owner == self.pid]

    def call(self, name, **arguments):
        require(self.process.poll() is None, 'app exited')
        pane = arguments.get('pane_id')
        if pane is not None:
            require(pane in self.owned_panes, 'refusing a nonfixture pane')
        # The existing sampler and workload share one agent session and one in-flight call.
        with self.control_lock:
            self.sequence += 1
            response = request(self.connection, self.sequence, 'tools/call', {'name': name, 'arguments': arguments})
        failed, result = smoke.tool_outcome(response)
        require(not failed, f'{name} refused: {result.get("error", "unknown")}')
        if pane is not None and 'pane_id' in result:
            require(result['pane_id'] == pane, 'control returned a different pane')
        if name in ('send_text', 'send_keys'):
            require(result.get('delivery') in ('written', 'queued'), 'input delivery failed')
        return result

    def panes(self):
        return pane_map(self.call('list_panes'), self.pid)

    def metal_bytes(self):
        return metal_reading(self.call('list_panes', include_memory=True), self.pid)

    def create(self, argv, *, anchor=None, placement='tab', focus=True):
        require(anchor is None or anchor in self.owned_panes, 'foreign split anchor')
        result = self.call('create_pane', anchor_pane_id=anchor or self.anchor, placement=placement,
                           argv=argv, cwd=str(self.root), title='Qualification')
        pane = result['pane_id']
        require(result.get('started') is True and pane != self.anchor and pane not in self.owned_panes,
                'pane did not start or returned a duplicate identity')
        require_owned(self.panes()[pane])
        self.owned_panes.add(pane)
        if focus:
            # The MCP service accepts one focus request every two seconds per session.
            time.sleep(max(0, self.next_focus - time.monotonic()))
            selected = self.call('focus_pane', pane_id=pane)
            self.next_focus = time.monotonic() + 2.1
            require(selected.get('selected') and selected.get('raised'), 'pane is not foreground')
            self.front()
        return pane

    def close(self, pane):
        self.call('close_pane', pane_id=pane)
        until(lambda: pane not in self.panes(), 'pane not retired')
        self.owned_panes.remove(pane)

    def wait(self, pane, marker, seconds=12):
        def seen():
            reply = self.call('read_pane', pane_id=pane, mode='screen')
            return not reply.get('busy') and any(marker in line for line in reply['lines'])
        until(seen, 'expected pane marker not observed', seconds)

    def exited(self, pane):
        reply = self.call('wait_for', pane_id=pane, exit=True, timeout_ms=15000)
        require(reply.get('reason') == 'exited' and reply.get('exit_code') == 0, 'pane did not exit cleanly')

    def size(self, pane):
        record = self.panes()[pane]
        if record.get('busy') or not record.get('cols') or not record.get('rows'):
            return None
        return [record['cols'], record['rows']]


@contextmanager
def application(app, root, owned, table, windows):
    root.mkdir(mode=0o700)
    env = environment(os.environ, root)
    bundle, argv = launch_plan(app, root, env)
    with (root / 'open.log').open('wb') as output:
        child = owned.launch(argv, cwd=root, env=env, stdin=subprocess.DEVNULL,
                             stdout=output, stderr=subprocess.STDOUT)
    try:
        identity = bundle_identity(bundle, env, child, table)
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
            yield Session(root, env, child.process, connection, table, windows, identity)
    finally:
        smoke.stop_app(child, owned, 'application cleanup')


def installed(session, ledger, name, flag):
    program = shutil.which(name, path=session.env['PATH'])
    if not program:
        raise Impossible(f'{name} is not installed on the fixture PATH')
    result = command([program, flag], session.root, session.env)
    require(result.returncode == 0, f'{name} version query failed')
    ledger.versions[name] = (result.stdout or result.stderr).decode(errors='replace').splitlines()[0][:120]
    return program


def editor(session, ledger):
    nvim = installed(session, ledger, 'nvim', '--version')
    target = session.root / 'edit.txt'
    target.write_text('qualification-start\n', encoding='utf-8')
    pane = session.create([nvim, '--clean', '-n', '-i', 'NONE', str(target)])
    session.wait(pane, 'qualification-start')
    session.call('send_keys', pane_id=pane, keys=['o'])
    session.call('send_text', pane_id=pane, text='qualification-saved')
    session.wait(pane, 'qualification-saved')
    session.call('send_keys', pane_id=pane, keys=['Escape', ':', 'w', 'q', 'Enter'])
    session.exited(pane)
    require(target.read_bytes() == b'qualification-start\nqualification-saved\n', 'editor save mismatch')
    return {'pane': pane, 'saved_lines': 2}


def multiplexer(session, ledger):
    tmux = installed(session, ledger, 'tmux', '-V')
    pane = session.create([tmux, '-S', str(session.root / 'tmux.sock'), '-f', '/dev/null',
                           'new-session', '-s', 'fixture', '/bin/zsh', '-f', '-c',
                           'echo fixture-ready; read -r word; echo received-$word; read -r word'])
    session.wait(pane, 'fixture-ready')
    session.call('send_text', pane_id=pane, text='tmux-input', submit=True)
    session.wait(pane, 'received-tmux-input')
    session.call('send_keys', pane_id=pane, keys=['Enter'])
    session.exited(pane)
    return {'pane': pane, 'private_server': True, 'input_echo': True}


def ssh_exit(reply):
    if reply.get('reason') == 'exited' and reply.get('exit_code') == 255:
        raise Impossible('controlled loopback SSH connection rejected or unavailable (exit 255)')
    require(reply.get('reason') == 'exited' and reply.get('exit_code') == 0, 'SSH command not verified')


def localhost(session, ledger, owned):
    """A throwaway unprivileged loopback server, never the account's SSH keys or login service."""
    installed(session, ledger, 'ssh', '-V')
    if not all(os.access(name, os.X_OK) for name in ('/usr/sbin/sshd', '/usr/bin/ssh-keygen', '/usr/bin/ssh')):
        raise Impossible('system SSH fixture executables unavailable')
    root = session.root / 'ssh'
    root.mkdir(mode=0o700)
    for name in ('host', 'client'):
        result = command(['/usr/bin/ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-C', 'fixture',
                          '-f', str(root / name)], root, session.env)
        if result.returncode:
            raise Impossible('could not create disposable SSH fixture keys')
    with socket.socket() as listener:
        listener.bind(('127.0.0.1', 0))
        port = listener.getsockname()[1]
    public = (root / 'host.pub').read_text()
    (root / 'known_hosts').write_text(f'[127.0.0.1]:{port} {public}')
    config = root / 'sshd_config'
    config.write_text(f'ListenAddress 127.0.0.1\nPort {port}\nHostKey {root}/host\nPidFile {root}/pid\n'
                      f'AuthorizedKeysFile {root}/client.pub\nAuthenticationMethods publickey\n'
                      'PasswordAuthentication no\nKbdInteractiveAuthentication no\nUsePAM no\n'
                      'DisableForwarding yes\nPermitTTY no\nForceCommand /bin/echo qualification-ssh\n')
    with (root / 'server.log').open('wb') as output:
        server = owned.launch(['/usr/sbin/sshd', '-D', '-e', '-f', str(config)], cwd=root, env=session.env,
                              stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT)
    try:
        until(lambda: server.process.poll() is not None or b'Server listening' in (root / 'server.log').read_bytes(),
              'loopback SSH server did not report readiness', 5)
        if server.process.poll() is not None:
            raise Impossible(f'unprivileged loopback sshd exited with code {server.process.returncode}')
        pane = session.create(ssh_client(root, port))
        ssh_exit(session.call('wait_for', pane_id=pane, exit=True, timeout_ms=15000))
        session.wait(pane, 'qualification-ssh')
        return {'pane': pane, 'host': '127.0.0.1', 'fixture': 'ephemeral pinned host and client'}
    finally:
        smoke.stop_app(server, owned, 'SSH fixture cleanup')


def history(session, ledger):
    pane = session.create(worker('build', 6000, 0))
    session.wait(pane, 'build-DONE', 20)
    session.exited(pane)
    ledger.record('compile_log', 'tested', 'synthetic colored compile log reached the held pane',
                  {'pane': pane, 'lines': 6000})
    marker = 'build-000001'
    def page(cursor):
        args = {'before_row': cursor} if cursor else {}
        return session.call('search_pane', pane_id=pane, regex='^' + marker, **args)
    pages = find_history(page, marker)
    require(pages > 1, 'expected an older history page')
    ledger.record('history_search', 'tested', 'paged search found an early compile record',
                  {'pane': pane, 'pages': pages, 'marker': marker})
    initial = until(lambda: session.size(pane), 'no history pane geometry')
    split = session.create(['/bin/sleep', '30'], anchor=pane, placement='right', focus=False)
    def smaller():
        size = session.size(pane)
        return size if size and size[0] < initial[0] else None
    changed = until(smaller, 'split did not resize the history pane')
    session.close(split)
    until(lambda: session.size(pane) == initial, 'history pane dimensions not restored')
    return {'pane': pane, 'before': initial, 'split': changed, 'restored': initial,
            'pages_after_resize': find_history(page, marker)}


def agents(session):
    # The workers wait for a shared file so a slow pane creation cannot serialize output.
    barrier = session.root / 'begin-streams'
    panes = []
    for label, placement in [('plan', 'tab'), ('patch', 'right'), ('review', 'down')]:
        pane = session.create(worker(label, 160, 0.035) + [str(barrier)],
                              anchor=panes[0][0] if panes else None, placement=placement, focus=not panes)
        panes.append((pane, label))
    for pane, label in panes:
        session.wait(pane, label + '-READY')
    barrier.touch(exist_ok=False)
    for pane, label in panes:
        session.wait(pane, label + '-')
    def simultaneous():
        listing = session.panes()
        return all(listing[pane].get('exited') is False and any(re.search(label + r'-\d{6}', line)
                   for line in session.call('read_pane', pane_id=pane, mode='screen')['lines'])
                   for pane, label in panes)
    until(simultaneous, 'three concurrent live output streams were not observed', 8)
    for pane, label in panes:
        session.exited(pane)
        session.wait(pane, label + '-DONE')
    return {'panes': [pane for pane, _ in panes], 'lines_each': 160, 'concurrent': True}


def exercise(session, ledger, name, action, reason):
    try:
        evidence = action()
        session.front()
        ledger.record(name, 'tested', reason, evidence)
    except Impossible as error:
        ledger.record(name, 'impossible', str(error), {'pid': session.pid})
    except Failure as error:
        ledger.record(name, 'missing', str(error), {'pid': session.pid})
    finally:
        for pane in list(session.owned_panes):
            session.close(pane)


def sample_phase(session, ledger, intervals, phase, action):
    stop = threading.Event()
    problems = []
    def sample():
        metal = session.metal_bytes()
        reading = soak._target_metrics(session.table, session.pid, session.start)
        ledger.samples.append({'pid': session.pid, 'start': session.start, 'phase': phase,
                               'unix_s': time.time(), 'phys_footprint': reading['physical_footprint_bytes'],
                               'metal_current_allocated_bytes': metal})
    session.front()
    begin = time.time()
    thread = perf_watcher.run_periodically(sample, 0.25, stop, problems, 'app footprint')
    try:
        action()
        session.front()
    finally:
        stop.set()
        # Allow an in-flight workload exchange and the bounded diagnostic exchange to finish.
        thread.join(timeout=51)
    require(not thread.is_alive() and not problems, 'identity, footprint or Metal sampling failed')
    intervals[phase] = (begin, time.time())


def upload(session, ledger):
    pane = session.create([sys.executable, '-B', str(Path(__file__).resolve()), 'glyphs'])
    for name, text in TEXT.items():
        session.wait(pane, text)
        ledger.record(name, 'tested', 'exact mixed-script text read from fixture screen; not a pixel oracle',
                      {'pane': pane, 'text': text})
    session.wait(pane, 'glyphs-DONE', 50)
    session.exited(pane)


def churn(session, ledger):
    retired = []
    for index in range(12):
        label = f'tab{index}'
        pane = session.create(worker(label, 40, 0.01))
        session.wait(pane, label + '-DONE')
        session.exited(pane)
        session.close(pane)
        retired.append(pane)
    ledger.record('tab_churn', 'tested', 'created, selected, verified output and retired tabs', {'panes': retired})


def qualify(app, scratch, owned, ledger):
    table = perf_processes.MacProcessTable()
    windows = perf_watcher.mac_visible_windows()
    with application(app, scratch / 'main', owned, table, windows) as session:
        ledger.versions.update(app=session.version, adapter=session.adapter['name'], backend=session.adapter['backend'])
        ledger.record('hardware', 'tested', 'foreground WindowServer owner and hardware adapter confirmed',
                      {'pid': session.pid, 'start': session.start, 'windows': session.front(), 'adapter': session.adapter})
        exercise(session, ledger, 'nvim', lambda: editor(session, ledger), 'saved and verified an edit')
        exercise(session, ledger, 'tmux', lambda: multiplexer(session, ledger), 'private tmux input and echo')
        exercise(session, ledger, 'ssh', lambda: localhost(session, ledger, owned), 'isolated localhost SSH command')
        exercise(session, ledger, 'pane_resize', lambda: history(session, ledger), 'split and restore with deep history')
        exercise(session, ledger, 'concurrent_streams', lambda: agents(session), 'three live coding-agent streams')
        intervals = {}
        try:
            sample_phase(session, ledger, intervals, 'upload', lambda: upload(session, ledger))
            # Leave the completed pane visible without further input for a full memory-log cycle.
            sample_phase(session, ledger, intervals, 'idle', lambda: time.sleep(35))
            for pane in list(session.owned_panes):
                session.close(pane)
            sample_phase(session, ledger, intervals, 'churn', lambda: churn(session, ledger))
        finally:
            finish_phases(ledger, session.pid, intervals, list(log_lines(session.logs)))
        window_evidence = []
        for index in range(2):
            with application(app, scratch / f'window{index}', owned, table, windows) as extra:
                pane = extra.create(worker('window', 40, 0.01))
                extra.wait(pane, 'window-DONE')
                extra.exited(pane)
                window_evidence.append({'pid': extra.pid, 'windows': extra.front(), 'pane': pane})
                extra.close(pane)
        ledger.record('window_churn', 'tested', 'separate full app windows opened and reaped beside primary process',
                      {'instances': window_evidence})


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--app', required=True, type=Path, help='prebuilt release sonicterm-mac executable')
    parser.add_argument('--tree', required=True, help='full source tree used for the supplied build')
    parser.add_argument('--out', required=True, type=Path, help='new private evidence directory')
    args = parser.parse_args(argv)
    if not re.fullmatch('[0-9a-f]{40}', args.tree):
        parser.error('--tree must be a full lowercase Git tree ID')
    if args.out.exists():
        parser.error('--out must not already exist')
    app = args.app.resolve()
    if not app.is_file() or not os.access(app, os.X_OK):
        parser.error('--app must be an executable file')
    args.out.mkdir(mode=0o700, parents=True)
    ledger = Ledger(args.tree, {'python': platform.python_version(), 'macOS': platform.mac_ver()[0],
                                'architecture': platform.machine(), 'app_sha256': hashlib.sha256(app.read_bytes()).hexdigest()})
    owned = smoke.Owned()
    def expire():
        owned.expire(smoke.print_cleanup_problems)
    watchdog = threading.Timer(360, expire)
    watchdog.daemon = True
    def interrupted(_number, _frame):
        raise KeyboardInterrupt
    previous = signal.signal(signal.SIGTERM, interrupted)
    watchdog.start()
    try:
        require(sys.platform == 'darwin' and platform.machine() == 'arm64' and os.geteuid() != 0,
                'requires a non-root Apple Silicon desktop')
        with tempfile.TemporaryDirectory(prefix='stphys-', dir='/tmp') as directory:
            try:
                qualify(app, Path(directory).resolve(), owned, ledger)
            finally:
                problems = owned.cleanup()
                ledger.record('cleanup', 'missing' if problems else 'tested',
                              'cleanup could not verify every descendant' if problems else 'owned process trees reaped',
                              {'problems': len(problems)})
    except (Exception, KeyboardInterrupt) as error:
        reason = str(error) if isinstance(error, (Failure, Impossible)) else type(error).__name__
        ledger.record('run', 'missing', reason, {})
        print(f'qualification incomplete: {reason}', file=sys.stderr)
    finally:
        watchdog.cancel()
        signal.signal(signal.SIGTERM, previous)
        ledger.write(args.out)
    failed = any(ledger.coverage[name]['status'] == 'missing' for name in CASES)
    print(f'Coverage: {args.out / "coverage.json"} and {args.out / "coverage.md"}')
    return int(failed or 'run' in ledger.coverage)


if __name__ == '__main__':
    if sys.argv[1:2] == ['stream']:
        if len(sys.argv) == 6:
            print(sys.argv[2] + '-READY', flush=True)
            until(Path(sys.argv[5]).exists, 'stream barrier unavailable', 30)
        stream(sys.argv[2], int(sys.argv[3]), float(sys.argv[4]))
    elif sys.argv[1:] == ['glyphs']:
        for index in range(350):
            glyphs = ''.join(chr(0x4e00 + (index * 16 + offset) % 5000) for offset in range(16))
            print(f'\x1b[3{index % 6 + 1}m{glyphs}\x1b[0m', *TEXT.values(), flush=True)
            time.sleep(0.1)
        print('glyphs-DONE', flush=True)
    else:
        raise SystemExit(main(sys.argv[1:]))
