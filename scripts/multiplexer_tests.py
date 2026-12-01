#!/usr/bin/env python3
"""Contract tests for multiplexer.py: the argv it builds and every value it refuses.

Program names come from the module's own constants, so this file writes none; nothing here
starts a process."""

from __future__ import annotations

from pathlib import PurePosixPath, PureWindowsPath
import unittest

import multiplexer

TMUX = multiplexer.TMUX
RMUX = multiplexer.RMUX


class ArgvTests(unittest.TestCase):
    def test_the_server_comes_first(self):
        """A command line names its server right after the program, before any argument."""
        self.assertEqual(multiplexer.multiplexer_argv(TMUX, ("-L", "sonic-x"), "ls"),
                         [TMUX, "-L", "sonic-x", "ls"])
        self.assertEqual(multiplexer.multiplexer_argv(RMUX, ("-S", "/private/tmp/sock")),
                         [RMUX, "-S", "/private/tmp/sock"])

    def test_the_version_query_is_the_only_argv_without_a_server(self):
        """The version query starts no server, so it alone names none."""
        self.assertEqual(multiplexer.multiplexer_version_argv(TMUX), [TMUX, "-V"])

    def test_a_path_or_exe_names_its_program(self):
        """A path's last component, in any case and with or without .exe, names the program."""
        for program in (str(PurePosixPath("/usr/bin") / TMUX), str(PureWindowsPath("C:/t") / f"{RMUX}.exe"),
                        TMUX.upper(), f"{RMUX.upper()}.EXE"):
            self.assertIn(multiplexer.program_name(program), multiplexer.PROGRAMS, program)
            self.assertEqual(multiplexer.multiplexer_argv(program, ("-L", "x"))[0], program)

    def test_another_program_is_refused(self):
        """Only tmux or rmux may be built; a longer name or another program is refused."""
        for program in ("", "sh", f"{TMUX}inator", f"my{RMUX}", f"{TMUX}/", f"{TMUX}\x00"):
            with self.assertRaises(ValueError, msg=program):
                multiplexer.multiplexer_argv(program, ("-L", "x"))
            with self.assertRaises(ValueError, msg=program):
                multiplexer.multiplexer_version_argv(program)


class ServerTests(unittest.TestCase):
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
            with self.assertRaises(ValueError, msg=value):
                multiplexer.server_arguments(("-S", value))

    def test_a_server_is_exactly_an_l_or_s_pair(self):
        """A server is `("-L", name)` or `("-S", path)`; any other shape or flag is refused."""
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
        self.assertEqual(multiplexer.multiplexer_argv(TMUX, ("-S", "/private/tmp/default"))[2], "/private/tmp/default")

    def test_a_later_server_flag_is_refused(self):
        """A later -L or -S, alone, joined to its value or after `--`, would override the
        private server, so it is refused."""
        for args in (("-S", "/tmp/x", "ls"), ("-L", "other"), ("-Sfoo",), ("-Lbar", "ls"), ("--", "-S", "x")):
            with self.assertRaises(ValueError, msg=repr(args)):
                multiplexer.multiplexer_argv(TMUX, ("-L", "x"), *args)
        self.assertEqual(multiplexer.multiplexer_argv(TMUX, ("-L", "x"), "split-window", "-l", "3", "-s"),
                         [TMUX, "-L", "x", "split-window", "-l", "3", "-s"])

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
                         [TMUX, "-L", "qa-one", "-u", "-2N", "list-sessions"])
        self.assertEqual(multiplexer.multiplexer_argv(TMUX, ("-L", "x"), "display", "-p", "-t", "=s:", "-F", "#{x}"),
                         [TMUX, "-L", "x", "display", "-p", "-t", "=s:", "-F", "#{x}"])
        self.assertEqual(multiplexer.multiplexer_argv(TMUX, ("-L", "x"), "-l", "--", "ls"),
                         [TMUX, "-L", "x", "-l", "--", "ls"])

    def test_no_config_inserts_dev_null_after_the_server(self):
        """`no_config=True` puts `-f /dev/null` right after the server and before the caller's
        arguments; without it no `-f` is inserted."""
        self.assertEqual(multiplexer.multiplexer_argv(TMUX, ("-L", "qa-one"), "ls", no_config=True),
                         [TMUX, "-L", "qa-one", "-f", "/dev/null", "ls"])
        self.assertEqual(multiplexer.multiplexer_argv(RMUX, ("-S", "/private/tmp/s"), no_config=True),
                         [RMUX, "-S", "/private/tmp/s", "-f", "/dev/null"])
        self.assertEqual(multiplexer.multiplexer_argv(TMUX, ("-L", "x"), "ls"), [TMUX, "-L", "x", "ls"])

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

    def test_a_path_value_is_accepted(self):
        """A path object names an `-S` server as its text."""
        self.assertEqual(multiplexer.server_arguments(("-S", PurePosixPath("/private/tmp/s"))),
                         ["-S", "/private/tmp/s"])


if __name__ == "__main__":
    unittest.main(verbosity=2)
