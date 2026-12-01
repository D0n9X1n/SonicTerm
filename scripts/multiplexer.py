"""The one way first-party Python tooling and tests build a tmux or rmux command line.

A tmux or rmux started without `-L <name>` talks to the default server of the user running it,
and a server kill there ends every session they have. So every argv here names its private
server first, and only ever as `-L <name>`: `multiplexer_argv(Kind.TMUX, ("-L", name), *args)` gives
`[<tmux>, "-L", name, *args]`. The only argv without a server is the version query,
`multiplexer_version_argv(kind)`, `[<program>, "-V"]`, which starts no server.

A caller names the multiplexer by its `Kind`, never by its program name: the kind maps to the
program here and nowhere else, so no caller holds a bare program name it could pass to
`subprocess` itself.

The server is a name, never a path: `("-S", path)` is refused, so no path a caller gives (a
link, a hard link, a mount) can reach another server's socket. The name matches
`^[A-Za-z0-9_-]+$`, so it is never empty, a path or a shell metacharacter; it does not start
with `-`, so `-L -V` can never name the server; and it is not `default` in any case (tmux
resolves `-L ./default` to the default server's socket).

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
import re



class Kind(enum.Enum):
    """A multiplexer, named without its program name; only this module maps it to one."""

    TMUX = enum.auto()
    RMUX = enum.auto()


_PROGRAMS = {Kind.TMUX: "tmux", Kind.RMUX: "rmux"}
# The one server flag the helper inserts.
SERVER_FLAG = "-L"
# The flags that name a server, refused anywhere in a caller's arguments.
SERVER_FLAGS = ("-L", "-S")
# tmux's global option letters that take no value; every other letter before the command is refused.
OPTION_LETTERS = frozenset("2CDlNuvV")
# tmux's own socket name for the default server, refused as a `-L` value in any case.
DEFAULT_SERVER = "default"
# The whole of an -L name: a plain word, so it can never be a path such as `./default`.
_NAME = re.compile(r"[A-Za-z0-9_-]+")


def program(kind: Kind) -> str:
    """The program `kind` runs; `ValueError` when `kind` is not a `Kind`."""
    if not isinstance(kind, Kind):
        raise ValueError(f"a multiplexer is a multiplexer.Kind, not {kind!r}")
    return _PROGRAMS[kind]


def installed(kind: Kind) -> bool:
    """Whether `kind`'s program is on `PATH`; nothing is run."""
    return shutil.which(program(kind)) is not None


def without_multiplexer_variables(environ: "os._Environ[str] | dict[str, str]") -> dict[str, str]:
    """`environ` without the variables a multiplexer sets for the programs inside it (every name
    starting with a program name in capitals, such as `TMUX` or `TMUX_PANE`), so a client started
    from inside one does not talk to that server."""
    prefixes = tuple(name.upper() for name in _PROGRAMS.values())
    return {name: value for name, value in environ.items() if not name.startswith(prefixes)}


def server_arguments(server: tuple[str, str]) -> list[str]:
    """`server`, `("-L", name)`, as the two arguments that name the private server, after
    refusing any other flag (`-S` included) and a name that is not a plain word or is the
    default server's."""
    if not isinstance(server, tuple) or len(server) != 2:
        raise ValueError(f"a server is ('-L', name), not {server!r}")
    flag, name = server
    if flag != SERVER_FLAG:
        raise ValueError(f"a server is named by -L only, not {flag!r}")
    if not isinstance(name, str) or not _NAME.fullmatch(name):
        raise ValueError(f"an -L name is letters, digits, _ and - only, not {name!r}")
    if name.startswith("-"):
        raise ValueError(f"an -L name looks like a flag, so -L would not take it: {name!r}")
    if name.lower() == DEFAULT_SERVER:
        raise ValueError(f"-L {name!r} names the default server")
    return [flag, name]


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


def multiplexer_argv(kind: Kind, server: tuple[str, str], *args: str,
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
