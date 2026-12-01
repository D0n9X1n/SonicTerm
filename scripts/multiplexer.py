"""The one way first-party Python tooling and tests build a tmux or rmux command line.

A tmux or rmux started without `-L <name>` or `-S <path>` talks to the default server of the
user running it, and a server kill there ends every session they have. So every argv here names
its server first: `multiplexer_argv(Kind.TMUX, ("-L", name), *args)` gives
`[<tmux>, "-L", name, *args]`. The only argv without a server is the version query,
`multiplexer_version_argv(kind)`, `[<program>, "-V"]`, which starts no server.

A caller names the multiplexer by its `Kind`, never by its program name: the kind maps to the
program here and nowhere else, so no caller holds a bare program name it could pass to
`subprocess` itself.

A server value is refused when it is empty, starts with `-`, or holds whitespace, a NUL or a
shell metacharacter (`<>|&;` backtick `$()`), so `-L >log` or `-L -V` can never name the server.
Both flags are then deny by default:

- an `-L` name matches `^[A-Za-z0-9_-]+$` and is not `default` in any case (tmux resolves
  `-L ./default` to the default server's socket, so a name is never a path);
- an `-S` path is absolute, has no `..` segment, its last component is not `default` in any
  case, and, after resolving symbolic links, it is not inside a real socket directory
  (`real_socket_directories`), where every socket is a server the user reaches by `-L` name.

`args` is read as tmux reads its own argv. Option clusters (`-uv`) run until the first word that
is not one, or until `--`; that word is the command. Before it, only the letters in
`OPTION_LETTERS` are accepted, all of which take no value: a cluster holding `L` or `S`
(`-uLother`, which tmux reads as `-u -L other`), `-f`, `-c`, `-T` or any unknown letter is
refused, so the inserted server (and `-f /dev/null` when the caller asks for `no_config`) is the
only value-taking option. From the command on, a word
equal to `-L` or `-S` or starting with either is refused. Refusals raise `ValueError`; nothing
here starts a process.

`scripts/check-scoped-multiplexer.py` treats this module as the only place a tmux or rmux
program name may be written.
"""

from __future__ import annotations

import enum
import os
import shutil
from pathlib import Path
import re
from typing import Union



class Kind(enum.Enum):
    """A multiplexer, named without its program name; only this module maps it to one."""

    TMUX = enum.auto()
    RMUX = enum.auto()


_PROGRAMS = {Kind.TMUX: "tmux", Kind.RMUX: "rmux"}
SERVER_FLAGS = ("-L", "-S")
# tmux's global option letters that take no value; every other letter before the command is refused.
OPTION_LETTERS = frozenset("2CDlNuvV")
# tmux's own socket name for the default server, refused as a `-L` value in any case.
DEFAULT_SERVER = "default"
# The variables that move tmux's and rmux's socket directory off `/tmp`. tmux reads
# `TMUX_TMPDIR`; rmux 0.10.0 reads `RMUX_TMPDIR` and `TMUX_TMPDIR` (its man page: "-L: the named
# socket below the rmux UID socket directory"); some newer builds use `TMPDIR`. Each non-empty
# one, and `/tmp` (on macOS a link to `/private/tmp`), is a candidate base.
SOCKET_DIRECTORY_VARIABLES = ("TMUX_TMPDIR", "RMUX_TMPDIR", "TMPDIR")
SOCKET_DIRECTORY_FALLBACK = "/tmp"
# Whitespace, NUL and the shell metacharacters a server value may not hold.
_REFUSED = re.compile(r"[\s\x00<>|&;`$()]")
# The whole of an -L name: a plain word, so it can never be a path such as `./default`.
_NAME = re.compile(r"[A-Za-z0-9_-]+")

PathText = Union[str, "os.PathLike[str]"]


def program(kind: Kind) -> str:
    """The program `kind` runs; `ValueError` when `kind` is not a `Kind`."""
    if not isinstance(kind, Kind):
        raise ValueError(f"a multiplexer is a multiplexer.Kind, not {kind!r}")
    return _PROGRAMS[kind]


def installed(kind: Kind) -> bool:
    """Whether `kind`'s program is on `PATH`; nothing is run."""
    return shutil.which(program(kind)) is not None


def real_socket_directories(environ: "os._Environ[str] | dict[str, str]", uid: int | None) -> list[Path]:
    """Every directory where a real tmux or rmux server of `uid` keeps its sockets, as spelled:
    each non-empty `SOCKET_DIRECTORY_VARIABLES` value of `environ` (`TMUX_TMPDIR`, `RMUX_TMPDIR`,
    `TMPDIR`), and `/tmp`, joined with `tmux-<uid>` and `rmux-<uid>`, as tmux builds the path.
    None without a `uid` (Windows)."""
    if uid is None:
        return []
    bases = [environ[name] for name in SOCKET_DIRECTORY_VARIABLES if environ.get(name)]
    bases.append(SOCKET_DIRECTORY_FALLBACK)
    return [Path(base) / f"{name}-{uid}" for base in bases for name in _PROGRAMS.values()]


def _identity(path: Path) -> tuple[int, int]:
    """The (device, inode) pair of `path`, links followed."""
    status = os.stat(path)
    return status.st_dev, status.st_ino


def protected_identities(directories: list[Path]) -> set[tuple[int, int]]:
    """The (device, inode) of each of `directories` that exists, links followed. One that does
    not exist cannot be reached and is skipped; any other error refuses, so nothing fails open."""
    identities = set()
    for directory in directories:
        try:
            identities.add(_identity(directory))
        except (FileNotFoundError, NotADirectoryError):
            continue
        except OSError as error:
            raise ValueError(f"cannot read the socket directory {directory}: {error}") from error
    return identities


def refuse_protected_socket(path: Path, identities: set[tuple[int, int]]) -> None:
    """Refuse the absolute socket `path` when it reaches a protected directory by identity, or
    when it cannot be resolved. The deepest existing ancestor is resolved strictly; a missing
    component is accepted only when nothing at all, not even a dangling link, is there, and
    every other error (a loop, a denied search, a file used as a folder) refuses. Then that
    resolved ancestor and each of its own ancestors must not be the same file as a protected
    directory, which covers a case variant on a case-insensitive volume, nesting and links."""
    shown = os.fspath(path)
    for prefix in (path, *path.parents):
        try:
            resolved = prefix.resolve(strict=True)
        except FileNotFoundError:
            continue
        except (OSError, RuntimeError) as error:
            raise ValueError(f"-S {shown!r} cannot be resolved: {error}") from error
        remainder = path.relative_to(prefix).parts
        if remainder:
            try:
                os.lstat(resolved / remainder[0])
            except FileNotFoundError:
                pass
            except OSError as error:
                raise ValueError(f"-S {shown!r} cannot be resolved: {error}") from error
            else:
                raise ValueError(f"-S {shown!r} passes through {remainder[0]!r}, which does not resolve")
        for ancestor in (resolved, *resolved.parents):
            try:
                identity = _identity(ancestor)
            except OSError as error:
                raise ValueError(f"-S {shown!r} cannot be resolved: {error}") from error
            if identity in identities:
                raise ValueError(f"-S {shown!r} is in a real server's socket directory, {ancestor}")
        return
    raise ValueError(f"-S {shown!r} has no ancestor that resolves")


def _absolute(text: str) -> bool:
    """Whether `text` is absolute on this host: rooted at `/` on POSIX, and with a drive or a
    share as well as a root on Windows, so `C:/x` is relative on macOS."""
    if os.name == "nt":
        return bool(os.path.splitdrive(text)[0]) and os.path.isabs(text)
    return text.startswith("/") and os.path.isabs(text)


def without_multiplexer_variables(environ: "os._Environ[str] | dict[str, str]") -> dict[str, str]:
    """`environ` without the variables a multiplexer sets for the programs inside it (every name
    starting with a program name in capitals, such as `TMUX` or `TMUX_PANE`), so a client started
    from inside one does not talk to that server."""
    prefixes = tuple(name.upper() for name in _PROGRAMS.values())
    return {name: value for name, value in environ.items() if not name.startswith(prefixes)}


def _uid() -> int | None:
    getuid = getattr(os, "getuid", None)
    return getuid() if getuid else None


def server_arguments(server: tuple[str, PathText],
                     environ: "os._Environ[str] | dict[str, str] | None" = None) -> list[str]:
    """`server`, `("-L", name)` or `("-S", path)`, as the two arguments that name it, after
    refusing a flag that is neither and a value that could be read as something else. The real
    socket directories are read from `environ`, this process's environment when it is `None`."""
    if not isinstance(server, tuple) or len(server) != 2:
        raise ValueError(f"a server is ('-L', name) or ('-S', path), not {server!r}")
    flag, value = server
    if flag not in SERVER_FLAGS:
        raise ValueError(f"a server flag is -L or -S, not {flag!r}")
    text = os.fspath(value)
    if not isinstance(text, str) or not text:
        raise ValueError(f"{flag} needs a value")
    if text.startswith("-"):
        raise ValueError(f"{flag} value looks like a flag: {text!r}")
    if _REFUSED.search(text):
        raise ValueError(f"{flag} value holds whitespace, NUL or a shell metacharacter: {text!r}")
    if flag == "-L":
        if not _NAME.fullmatch(text):
            raise ValueError(f"an -L name is letters, digits, _ and - only, not {text!r}")
        if text.lower() == DEFAULT_SERVER:
            raise ValueError(f"-L {text!r} names the default server")
    else:
        if not _absolute(text):
            raise ValueError(f"an -S path is absolute on this host, not {text!r}")
        parts = [part for part in re.split(r"[\\/]", text) if part]
        if "." in parts or ".." in parts:
            raise ValueError(f"an -S path has no . or .. segment: {text!r}")
        if not parts or parts[-1].lower() == DEFAULT_SERVER:
            raise ValueError(f"-S {text!r} names the default server's socket")
        uid = _uid()
        if uid is not None:
            directories = real_socket_directories(os.environ if environ is None else environ, uid)
            refuse_protected_socket(Path(text), protected_identities(directories))
    return [flag, text]


def refuse_server_flags(args: tuple[str, ...]) -> None:
    """Read `args` as tmux reads its argv and refuse anything that could name another server:
    before the command, an option cluster holding `L` or `S` or any letter outside
    `OPTION_LETTERS`; from the command on, a word equal to or starting with `-L` or `-S`."""
    command = False
    for arg in args:
        if not isinstance(arg, str):
            raise ValueError(f"an argument is a string, not {arg!r}")
        if not command:
            if arg == "--":
                command = True
                continue
            if arg.startswith("-") and arg != "-":
                letters = arg[1:]
                if "L" in letters or "S" in letters:
                    raise ValueError(f"a later server flag would override the private server: {arg!r}")
                unknown = sorted(set(letters) - OPTION_LETTERS)
                if unknown:
                    raise ValueError(f"an option before the command is not a known no-value tmux option: {arg!r}")
                continue
            command = True
        if arg.startswith(SERVER_FLAGS):
            raise ValueError(f"a later server flag would override the private server: {arg!r}")


# The one configuration file the helper itself may name: none at all.
NO_CONFIG = ("-f", "/dev/null")


def multiplexer_argv(kind: Kind, server: tuple[str, PathText], *args: str,
                     no_config: bool = False) -> list[str]:
    """`[program, flag, value, *args]`: a command line for `kind` and its private server `server`. With
    `no_config`, `-f /dev/null` follows the server, so neither the user's nor the system-wide
    configuration is read; a caller's own `-f` is refused either way."""
    name = program(kind)
    if not isinstance(no_config, bool):
        raise ValueError(f"no_config is True or False, not {no_config!r}")
    refuse_server_flags(args)
    return [name, *server_arguments(server), *(NO_CONFIG if no_config else ()), *args]


def multiplexer_version_argv(kind: Kind) -> list[str]:
    """`[program, "-V"]`: `kind`'s version query, which starts no server."""
    return [program(kind), "-V"]
