"""The one way first-party Python tooling and tests build a tmux or rmux command line.

A tmux or rmux started without `-L <name>` or `-S <path>` talks to the default server of the
user running it, and a server kill there ends every session they have. So every argv here names
its server first: `multiplexer_argv(program, ("-L", name), *args)` gives
`[program, "-L", name, *args]`. The only argv without a server is the version query,
`multiplexer_version_argv(program)`, `[program, "-V"]`, which starts no server.

`program` is exactly `tmux` or `rmux`, or a path whose last component is one of them, in any
case, with or without `.exe`. A server value is refused when it is empty, starts with `-`, or
holds whitespace, a NUL or a shell metacharacter (`<>|&;` backtick `$()`), so `-L >log` or
`-L -V` can never name the server, and `-L default` (any case) is refused because it names the
default server. A later `-L` or `-S` in `args`, alone, joined (`-Sfoo`) or after `--`, is
refused too, since tmux reads the last one and `-S` overrides `-L`. Refusals raise `ValueError`; nothing here starts a process.

`scripts/check-scoped-multiplexer.py` treats this module as the only place a tmux or rmux
program name may be written as a string literal.
"""

from __future__ import annotations

import os
import re
from typing import Union

TMUX = "tmux"
RMUX = "rmux"
PROGRAMS = (TMUX, RMUX)
# Prefixes of the variables a multiplexer sets for the programs inside it; a client started from
# inside one would otherwise talk to that server.
VARIABLE_PREFIXES = ("TMUX", "RMUX")
SERVER_FLAGS = ("-L", "-S")
# tmux's own socket name for the default server, refused as a `-L` value in any case.
DEFAULT_SERVER = "default"
_PROGRAM = re.compile(r"(?:tmux|rmux)(?:\.exe)?", re.IGNORECASE)
# Whitespace, NUL and the shell metacharacters a server value may not hold.
_REFUSED = re.compile(r"[\s\x00<>|&;`$()]")

PathText = Union[str, "os.PathLike[str]"]


def program_name(program: PathText) -> str:
    """`program`'s multiplexer, `tmux` or `rmux`, read from its last path component in any case
    with or without `.exe`; `ValueError` when it names neither."""
    text = os.fspath(program)
    if not isinstance(text, str) or "\x00" in text:
        raise ValueError(f"not a multiplexer program: {text!r}")
    last = re.split(r"[\\/]", text)[-1]
    if not _PROGRAM.fullmatch(last):
        raise ValueError(f"not a multiplexer program: {text!r}")
    return last.lower().removesuffix(".exe")


def server_arguments(server: tuple[str, PathText]) -> list[str]:
    """`server`, `("-L", name)` or `("-S", path)`, as the two arguments that name it, after
    refusing a flag that is neither and a value that could be read as something else."""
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
    if flag == "-L" and text.lower() == DEFAULT_SERVER:
        raise ValueError(f"-L {text!r} names the default server")
    return [flag, text]


def refuse_server_flags(args: tuple[str, ...]) -> None:
    """Refuse a later `-L` or `-S` among `args`, alone or joined to its value, before or after
    `--`: tmux reads the last one, and `-S` overrides `-L`, so the private server would no
    longer be the one named."""
    for arg in args:
        if not isinstance(arg, str):
            raise ValueError(f"an argument is a string, not {arg!r}")
        if arg.startswith(SERVER_FLAGS):
            raise ValueError(f"a later server flag would override the private server: {arg!r}")


def multiplexer_argv(program: PathText, server: tuple[str, PathText], *args: str) -> list[str]:
    """`[program, flag, value, *args]`: a command line for the private server `server`."""
    program_name(program)
    refuse_server_flags(args)
    return [os.fspath(program), *server_arguments(server), *args]


def multiplexer_version_argv(program: PathText) -> list[str]:
    """`[program, "-V"]`: the version query, which starts no server."""
    program_name(program)
    return [os.fspath(program), "-V"]
