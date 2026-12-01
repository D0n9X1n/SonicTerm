#!/usr/bin/env python3
"""Contract tests for multiplexer.py: the argv it builds and every value it refuses.

Callers name a multiplexer by its `Kind`; the program names come from `multiplexer.program`, so
this file writes none. Nothing here starts a process."""

from __future__ import annotations

import os
from pathlib import Path, PurePosixPath
import tempfile
import unittest

import multiplexer

TMUX = multiplexer.Kind.TMUX
RMUX = multiplexer.Kind.RMUX
TMUX_PROGRAM = multiplexer.program(TMUX)
RMUX_PROGRAM = multiplexer.program(RMUX)
class ArgvTests(unittest.TestCase):
    def test_the_server_comes_first(self):
        """A command line names its server right after the program, before any argument."""
        self.assertEqual(multiplexer.multiplexer_argv(TMUX, ("-L", "sonic-x"), "ls"),
                         [TMUX_PROGRAM, "-L", "sonic-x", "ls"])
        self.assertEqual(multiplexer.multiplexer_argv(RMUX, ("-L", "qa_two")), [RMUX_PROGRAM, "-L", "qa_two"])

    def test_the_version_query_is_the_only_argv_without_a_server(self):
        """The version query starts no server, so it alone names none."""
        self.assertEqual(multiplexer.multiplexer_version_argv(TMUX), [TMUX_PROGRAM, "-V"])

    def test_each_kind_maps_to_its_own_program(self):
        """The two kinds map to two different programs, and nothing else is a kind."""
        self.assertEqual(len({multiplexer.program(kind) for kind in multiplexer.Kind}), 2)
        self.assertEqual(TMUX_PROGRAM, TMUX.name.lower())
        self.assertEqual(RMUX_PROGRAM, RMUX.name.lower())

    def test_a_program_name_or_path_is_not_a_kind(self):
        """A caller cannot pass a program name, a path or anything else in place of a kind."""
        for program in (TMUX_PROGRAM, str(PurePosixPath("/usr/bin") / RMUX_PROGRAM), "", "sh", None, 1):
            with self.assertRaises(ValueError, msg=repr(program)):
                multiplexer.multiplexer_argv(program, ("-L", "x"))
            with self.assertRaises(ValueError, msg=repr(program)):
                multiplexer.multiplexer_version_argv(program)
            with self.assertRaises(ValueError, msg=repr(program)):
                multiplexer.installed(program)

    def test_the_helper_exports_no_program_name(self):
        """No public name of the helper holds a program name a caller could run directly."""
        for name in dir(multiplexer):
            value = getattr(multiplexer, name)
            if name.startswith("_") or not isinstance(value, (str, tuple, list, frozenset, dict)):
                continue
            texts = [value] if isinstance(value, str) else [item for item in value if isinstance(item, str)]
            for text in texts:
                self.assertNotIn(text.lower(), (TMUX_PROGRAM, RMUX_PROGRAM), name)


    def test_the_multiplexer_variables_are_removed(self):
        """Every variable a multiplexer sets for its programs is removed; the rest are kept."""
        environ = {TMUX_PROGRAM.upper(): "s", f"{TMUX_PROGRAM.upper()}_PANE": "%1",
                   f"{RMUX_PROGRAM.upper()}_SESSION": "x", "HOME": "/h", "PATH": "/bin"}
        self.assertEqual(multiplexer.without_multiplexer_variables(environ), {"HOME": "/h", "PATH": "/bin"})

class ServerTests(unittest.TestCase):
    def test_a_socket_server_is_refused(self):
        """The helper inserts only a private `-L <name>`: an `("-S", path)` server, any path,
        is refused, so no path a caller gives can name a server."""
        for value in ("/x", os.fspath(Path(tempfile.gettempdir()).resolve() / "sock"), "sock"):
            with self.assertRaises(ValueError, msg=value):
                multiplexer.multiplexer_argv(TMUX, ("-S", value), "ls")

    def test_an_empty_or_flag_looking_value_is_refused(self):
        """`-L` with nothing or a flag after it can never name the server: `-L -V` is refused."""
        for value in ("", "-V", "-L", "--", "-x"):
            with self.assertRaises(ValueError, msg=value):
                multiplexer.multiplexer_argv(TMUX, ("-L", value), "ls")

    def test_a_shell_metacharacter_in_the_value_is_refused(self):
        """A value a shell would read as a redirection or another command, such as `>log`, is refused."""
        for value in (">log", "<in", "a|b", "a;b", "a&b", "`x`", "$(x)", "$X", "a b", "a\tb", "a\nb", "a\x00b"):
            with self.assertRaises(ValueError, msg=value):
                multiplexer.multiplexer_argv(TMUX, ("-L", value), "ls")

    def test_a_server_is_exactly_an_l_or_s_pair(self):
        """A server is `("-L", name)`; any other shape or flag, `-S` included, is refused."""
        for server in (("-V", "x"), ("-f", "x"), ("-L",), ("-L", "x", "y"), ["-L", "x"], "-L x", None):
            with self.assertRaises(ValueError, msg=repr(server)):
                multiplexer.multiplexer_argv(TMUX, server, "ls")

    def test_an_argument_is_a_string(self):
        """A non-string argument is refused rather than turned into text."""
        with self.assertRaises(ValueError):
            multiplexer.multiplexer_argv(TMUX, ("-L", "x"), 3)

    def test_the_default_socket_name_is_refused(self):
        """`-L default` names tmux's own default server, in any case."""
        for value in ("default", "DEFAULT", "Default"):
            with self.assertRaises(ValueError, msg=value):
                multiplexer.multiplexer_argv(TMUX, ("-L", value), "ls")

    def test_a_name_is_a_plain_word_and_never_the_default(self):
        """An -L name is letters, digits, `_` and `-` only and never `default` in any case, so a
        path such as `./default`, which tmux resolves to the default socket, is refused."""
        for value in ("./default", "default/", "Default", "../x", "a/b", "", "a.b", "a\\b", "x:y"):
            with self.assertRaises(ValueError, msg=value):
                multiplexer.multiplexer_argv(TMUX, ("-L", value), "ls")
        for value in ("sonic-x", "qa_one", "A1", "defaults", "my-default"):
            self.assertEqual(multiplexer.multiplexer_argv(TMUX, ("-L", value))[2], value)

    def test_a_later_server_flag_is_refused(self):
        """A later -L or -S, alone, joined to its value or after `--`, would override the
        private server, so it is refused."""
        for args in (("-S", "/tmp/x", "ls"), ("-L", "other"), ("-Sfoo",), ("-Lbar", "ls"), ("--", "-S", "x")):
            with self.assertRaises(ValueError, msg=repr(args)):
                multiplexer.multiplexer_argv(TMUX, ("-L", "x"), *args)
        self.assertEqual(multiplexer.multiplexer_argv(TMUX, ("-L", "x"), "split-window", "-l", "3", "-s"),
                         [TMUX_PROGRAM, "-L", "x", "split-window", "-l", "3", "-s"])

    def test_a_server_letter_in_an_option_cluster_is_refused(self):
        """tmux reads `-uLqa-two` as `-u` plus `-L qa-two`, and `-2uS/tmp/x` as `-2 -u -S /tmp/x`,
        so a cluster holding L or S before the command is refused."""
        for args in (("-uLqa-two", "list-sessions"), ("-2uS/tmp/x", "ls"), ("-Lx", "-Ly"), ("-vL", "y")):
            with self.assertRaises(ValueError, msg=repr(args)):
                multiplexer.multiplexer_argv(TMUX, ("-L", "qa-one"), *args)

    def test_a_value_taking_or_unknown_option_is_refused(self):
        """`-f file`, `-c`, `-T` and any letter outside the known no-value set are refused before the command."""
        for args in (("-f", "file", "ls"), ("-ffile",), ("-c", "true"), ("-T", "RGB"), ("-x", "ls"), ("-uq", "ls")):
            with self.assertRaises(ValueError, msg=repr(args)):
                multiplexer.multiplexer_argv(TMUX, ("-L", "x"), *args)

    def test_a_server_flag_after_the_command_is_refused(self):
        """After the command word, a word equal to or starting with -L or -S is refused."""
        for args in (("ls", "-S", "x"), ("ls", "-Lother"), ("new-session", "-d", "-Sfoo"), ("--", "ls", "-L", "y")):
            with self.assertRaises(ValueError, msg=repr(args)):
                multiplexer.multiplexer_argv(TMUX, ("-L", "x"), *args)

    def test_known_options_before_the_command_stay_accepted(self):
        """Known no-value options, clustered or not, and command flags such as -f or -t stay accepted."""
        self.assertEqual(multiplexer.multiplexer_argv(TMUX, ("-L", "qa-one"), "-u", "-2N", "list-sessions"),
                         [TMUX_PROGRAM, "-L", "qa-one", "-u", "-2N", "list-sessions"])
        self.assertEqual(multiplexer.multiplexer_argv(TMUX, ("-L", "x"), "display", "-p", "-t", "=s:", "-F", "#{x}"),
                         [TMUX_PROGRAM, "-L", "x", "display", "-p", "-t", "=s:", "-F", "#{x}"])
        self.assertEqual(multiplexer.multiplexer_argv(TMUX, ("-L", "x"), "-l", "--", "ls"),
                         [TMUX_PROGRAM, "-L", "x", "-l", "--", "ls"])

    def test_no_config_inserts_dev_null_after_the_server(self):
        """`no_config=True` puts `-f /dev/null` right after the server and before the caller's
        arguments; without it no `-f` is inserted."""
        self.assertEqual(multiplexer.multiplexer_argv(TMUX, ("-L", "qa-one"), "ls", no_config=True),
                         [TMUX_PROGRAM, "-L", "qa-one", "-f", "/dev/null", "ls"])
        self.assertEqual(multiplexer.multiplexer_argv(RMUX, ("-L", "qa-two"), no_config=True),
                         [RMUX_PROGRAM, "-L", "qa-two", "-f", "/dev/null"])
        self.assertEqual(multiplexer.multiplexer_argv(TMUX, ("-L", "x"), "ls"), [TMUX_PROGRAM, "-L", "x", "ls"])

    def test_a_caller_config_is_refused_with_or_without_no_config(self):
        """A caller's own `-f`, separate or joined, is refused whether or not the helper inserts one."""
        for no_config in (False, True):
            for args in (("-f", "x", "ls"), ("-fx", "ls"), ("-uf", "x")):
                with self.assertRaises(ValueError, msg=(no_config, args)):
                    multiplexer.multiplexer_argv(TMUX, ("-L", "x"), *args, no_config=no_config)

    def test_no_config_is_a_boolean(self):
        """A truthy value that is not `True`, such as a path, is refused rather than read as yes."""
        for value in ("/etc/tmux.conf", 1, None):
            with self.assertRaises(ValueError, msg=repr(value)):
                multiplexer.multiplexer_argv(TMUX, ("-L", "x"), "ls", no_config=value)

    def test_a_name_is_a_string(self):
        """A path object or any other non-string name is refused rather than turned into text."""
        for value in (PurePosixPath("sonic-x"), None, 3):
            with self.assertRaises(ValueError, msg=repr(value)):
                multiplexer.server_arguments(("-L", value))

if __name__ == "__main__":
    unittest.main(verbosity=2)
