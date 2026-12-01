#!/usr/bin/env python3
"""Contract tests for multiplexer.py: the argv it builds and every value it refuses.

Callers name a multiplexer by its `Kind`; the program names come from `multiplexer.program`, so
this file writes none. Nothing here starts a process."""

from __future__ import annotations

import os
from pathlib import PurePosixPath
import tempfile
import unittest
from unittest import mock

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
        self.assertEqual(multiplexer.multiplexer_argv(RMUX, ("-S", "/private/tmp/sock")),
                         [RMUX_PROGRAM, "-S", "/private/tmp/sock"])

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

    def test_a_name_is_a_plain_word_and_never_the_default(self):
        """An -L name is letters, digits, `_` and `-` only and never `default` in any case, so a
        path such as `./default`, which tmux resolves to the default socket, is refused."""
        for value in ("./default", "default/", "Default", "../x", "a/b", "", "a.b", "a\\b", "x:y"):
            with self.assertRaises(ValueError, msg=value):
                multiplexer.multiplexer_argv(TMUX, ("-L", value), "ls")
        for value in ("sonic-x", "qa_one", "A1", "defaults", "my-default"):
            self.assertEqual(multiplexer.multiplexer_argv(TMUX, ("-L", value))[2], value)

    def test_a_socket_is_an_absolute_path_not_named_default(self):
        """An -S path is absolute, has no `..` segment, and its last component is not `default`."""
        for value in ("/tmp/tmux-501/default", "/private/tmp/DEFAULT", "/tmp/x/default/", "default",
                      "./sock", "sock", "tmp/sock", "/tmp/../tmp/sock", "/tmp/x/..", "C:\\t\\default",
                      "C:\\t\\..\\s"):
            with self.assertRaises(ValueError, msg=value):
                multiplexer.multiplexer_argv(TMUX, ("-S", value), "ls")
        for value in ("/private/tmp/sock", "/tmp/default-x", "/tmp/a..b", "C:\\t\\sock"):
            self.assertEqual(multiplexer.multiplexer_argv(RMUX, ("-S", value))[2], value)

    def test_the_real_socket_directories_follow_tmux(self):
        """tmux keeps a user's sockets in `$TMUX_TMPDIR` (when set and non-empty, else `/tmp`)
        `/tmux-<uid>`; rmux 0.10.0 also reads `RMUX_TMPDIR`. Without a uid there are none."""
        self.assertEqual(multiplexer.real_socket_directories({}, 501),
                         [f"/tmp/{TMUX_PROGRAM}-501", f"/tmp/{RMUX_PROGRAM}-501"])
        self.assertEqual(multiplexer.real_socket_directories({"TMUX_TMPDIR": ""}, 7),
                         [f"/tmp/{TMUX_PROGRAM}-7", f"/tmp/{RMUX_PROGRAM}-7"])
        self.assertEqual(multiplexer.real_socket_directories({"TMUX_TMPDIR": "/x", "RMUX_TMPDIR": "/y"}, 7)[:4],
                         [f"/x/{TMUX_PROGRAM}-7", f"/x/{RMUX_PROGRAM}-7", f"/y/{TMUX_PROGRAM}-7", f"/y/{RMUX_PROGRAM}-7"])
        self.assertEqual(multiplexer.real_socket_directories({"TMUX_TMPDIR": "/x"}, None), [])

    @unittest.skipUnless(hasattr(os, "getuid"), "Unix socket directories")
    def test_a_socket_of_the_real_server_is_refused(self):
        """The exact default socket, the same socket through a linked folder, and a socket under a
        `TMUX_TMPDIR` override are refused; a private socket elsewhere is not."""
        uid = os.getuid()
        for kind in multiplexer.Kind:
            with self.assertRaises(ValueError, msg=kind):
                multiplexer.multiplexer_argv(kind, ("-S", f"/tmp/{TMUX_PROGRAM}-{uid}/default"), "ls")
            with self.assertRaises(ValueError, msg=kind):
                multiplexer.multiplexer_argv(kind, ("-S", f"/tmp/{TMUX_PROGRAM}-{uid}/work"), "ls")
        with tempfile.TemporaryDirectory() as folder:
            folder = os.path.realpath(folder)
            real = os.path.join(folder, f"{TMUX_PROGRAM}-{uid}")
            os.mkdir(real)
            link = os.path.join(folder, "link")
            os.symlink(real, link)
            with mock.patch.dict(os.environ, {"TMUX_TMPDIR": folder}):
                for path in (os.path.join(real, "default"), os.path.join(link, "sock"), os.path.join(real, "x")):
                    with self.assertRaises(ValueError, msg=path):
                        multiplexer.multiplexer_argv(TMUX, ("-S", path), "ls")
                private = os.path.join(folder, "private-sock")
                self.assertEqual(multiplexer.multiplexer_argv(TMUX, ("-S", private))[2], private)
            linked_socket = os.path.join(folder, "sock-link")
            os.symlink(f"/tmp/{TMUX_PROGRAM}-{uid}/default", linked_socket)
            with self.assertRaises(ValueError):
                multiplexer.multiplexer_argv(TMUX, ("-S", linked_socket), "ls")

    @unittest.skipUnless(hasattr(os, "getuid"), "Unix socket directories")
    def test_the_tmp_socket_directories_are_refused_through_links(self):
        """(a) A socket under `/tmp/<name>-<uid>` is refused, and so is the same socket by the
        path `/tmp` links to (`/private/tmp` on macOS); (d) a socket elsewhere is accepted."""
        uid = os.getuid()
        tmp = os.path.realpath("/tmp")
        for kind in multiplexer.Kind:
            name = multiplexer.program(kind)
            for base in sorted({"/tmp", tmp}):
                path = os.path.join(base, f"{name}-{uid}", "work")
                with self.assertRaises(ValueError, msg=path):
                    multiplexer.multiplexer_argv(kind, ("-S", path), "ls")
            elsewhere = os.path.join(tmp, f"sonic-private-{uid}", "sock")
            self.assertEqual(multiplexer.multiplexer_argv(kind, ("-S", elsewhere))[2], elsewhere)

    def test_the_tmpdir_socket_directories_are_refused(self):
        """(b, c) With `TMPDIR` set and non-empty, a socket under `$TMPDIR/tmux-<uid>` or
        `$TMPDIR/rmux-<uid>` is refused, also through a linked `TMPDIR`; (d) a socket elsewhere
        in `TMPDIR` is not. The environment is passed in, never set on this process."""
        uid = 501
        with tempfile.TemporaryDirectory() as folder:
            real = os.path.realpath(folder)
            link = os.path.join(real, "linked-tmpdir")
            os.symlink(real, link)
            for tmpdir in (real, link, real + "/"):
                directories = multiplexer.real_socket_directories({"TMPDIR": tmpdir}, uid)
                for kind in multiplexer.Kind:
                    socket = os.path.join(real, f"{multiplexer.program(kind)}-{uid}", "default")
                    self.assertTrue(multiplexer.in_real_socket_directory(socket, directories), (tmpdir, kind))
                self.assertFalse(multiplexer.in_real_socket_directory(os.path.join(real, "sock"), directories))
            if hasattr(os, "getuid"):
                for kind in multiplexer.Kind:
                    socket = os.path.join(link, f"{multiplexer.program(kind)}-{os.getuid()}", "work")
                    with self.assertRaises(ValueError, msg=socket):
                        multiplexer.server_arguments(("-S", socket), {"TMPDIR": real})
                private = os.path.join(real, "private-sock")
                self.assertEqual(multiplexer.server_arguments(("-S", private), {"TMPDIR": real}), ["-S", private])
            empty = multiplexer.real_socket_directories({"TMPDIR": ""}, uid)
            self.assertFalse(multiplexer.in_real_socket_directory(
                os.path.join(real, f"{TMUX_PROGRAM}-{uid}", "x"), empty))

    def test_every_base_is_paired_with_both_names(self):
        """The bases are `TMUX_TMPDIR`, `RMUX_TMPDIR`, `TMPDIR` (each when non-empty) and `/tmp`,
        each joined with `tmux-<uid>` and `rmux-<uid>`."""
        environ = {"TMUX_TMPDIR": "/a", "RMUX_TMPDIR": "/b", "TMPDIR": "/c"}
        self.assertEqual(multiplexer.real_socket_directories(environ, 7),
                         [f"{base}/{name}-7" for base in ("/a", "/b", "/c", "/tmp")
                          for name in (TMUX_PROGRAM, RMUX_PROGRAM)])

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
        self.assertEqual(multiplexer.multiplexer_argv(RMUX, ("-S", "/private/tmp/s"), no_config=True),
                         [RMUX_PROGRAM, "-S", "/private/tmp/s", "-f", "/dev/null"])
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

    def test_a_path_value_is_accepted(self):
        """A path object names an `-S` server as its text."""
        self.assertEqual(multiplexer.server_arguments(("-S", PurePosixPath("/private/tmp/s"))),
                         ["-S", "/private/tmp/s"])


if __name__ == "__main__":
    unittest.main(verbosity=2)
