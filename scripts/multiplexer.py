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
default server.

`args` is read as tmux reads its own argv. Option clusters (`-uv`) run until the first word that
is not one, or until `--`; that word is the command. Before it, only the letters in
`OPTION_LETTERS` are accepted, all of which take no value: a cluster holding `L` or `S`
(`-uLother`, which tmux reads as `-u -L other`), `-f`, `-c`, `-T` or any unknown letter is
refused, so the inserted server (and `-f /dev/null` when the caller asks for `no_config`) is the
only value-taking option. From the command on, a word
equal to `-L` or `-S` or starting with either is refused. Refusals raise `ValueError`; nothing
here starts a process.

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
# tmux's global option letters that take no value; every other letter before the command is refused.
OPTION_LETTERS = frozenset("2CDlNuvV")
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


def multiplexer_argv(program: PathText, server: tuple[str, PathText], *args: str,
                     no_config: bool = False) -> list[str]:
    """`[program, flag, value, *args]`: a command line for the private server `server`. With
    `no_config`, `-f /dev/null` follows the server, so neither the user's nor the system-wide
    configuration is read; a caller's own `-f` is refused either way."""
    program_name(program)
    if not isinstance(no_config, bool):
        raise ValueError(f"no_config is True or False, not {no_config!r}")
    refuse_server_flags(args)
    return [os.fspath(program), *server_arguments(server), *(NO_CONFIG if no_config else ()), *args]


def multiplexer_version_argv(program: PathText) -> list[str]:
    """`[program, "-V"]`: the version query, which starts no server."""
    program_name(program)
    return [os.fspath(program), "-V"]
