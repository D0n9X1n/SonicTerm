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
# This host's filesystem root: `/` on POSIX, the temporary folder's drive (such as `C:\\`) on
# Windows, so every absolute path below is absolute on the host that runs the test.
ROOT = Path(tempfile.gettempdir()).resolve().anchor


def absolute(*parts: str) -> str:
    """An absolute path on this host, `ROOT` joined with `parts`."""
    return os.fspath(Path(ROOT).joinpath(*parts))


SOCKET = absolute("private", "tmp", "sock")


class ArgvTests(unittest.TestCase):
    def test_the_server_comes_first(self):
        """A command line names its server right after the program, before any argument."""
        self.assertEqual(multiplexer.multiplexer_argv(TMUX, ("-L", "sonic-x"), "ls"),
                         [TMUX_PROGRAM, "-L", "sonic-x", "ls"])
        self.assertEqual(multiplexer.multiplexer_argv(RMUX, ("-S", SOCKET)), [RMUX_PROGRAM, "-S", SOCKET])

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
        """An -S path is absolute on this host, has no `.` or `..` segment, and its last
        component is not `default`."""
        for value in (absolute("tmp", f"{TMUX_PROGRAM}-501", "default"), absolute("private", "tmp", "DEFAULT"),
                      absolute("tmp", "x", "default") + os.sep, "default", "./sock", "sock", "tmp/sock",
                      absolute("tmp", "..", "tmp", "sock"), absolute("tmp", "x", ".."), "C:\\t\\default",
                      "C:\\t\\..\\s"):
            with self.assertRaises(ValueError, msg=value):
                multiplexer.server_arguments(("-S", value), {})
        for value in (SOCKET, absolute("tmp", "default-x"), absolute("tmp", "a..b")):
            self.assertEqual(multiplexer.server_arguments(("-S", value), {}), ["-S", value])

    def test_the_real_socket_directories_follow_tmux(self):
        """tmux keeps a user's sockets in `$TMUX_TMPDIR` (when set and non-empty, else `/tmp`)
        `/tmux-<uid>`; rmux 0.10.0 also reads `RMUX_TMPDIR`. Without a uid there are none."""
        tmp = [Path("/tmp") / f"{name}-501" for name in (TMUX_PROGRAM, RMUX_PROGRAM)]
        self.assertEqual(multiplexer.real_socket_directories({}, 501), tmp)
        self.assertEqual(multiplexer.real_socket_directories({"TMUX_TMPDIR": ""}, 501), tmp)
        moved = multiplexer.real_socket_directories({"TMUX_TMPDIR": "/x", "RMUX_TMPDIR": "/y"}, 7)
        self.assertEqual(moved[:4], [Path(base) / f"{name}-7" for base in ("/x", "/y")
                                     for name in (TMUX_PROGRAM, RMUX_PROGRAM)])
        self.assertEqual(multiplexer.real_socket_directories({"TMUX_TMPDIR": "/x"}, None), [])

    def test_every_base_is_paired_with_both_names(self):
        """The bases are `TMUX_TMPDIR`, `RMUX_TMPDIR`, `TMPDIR` (each when non-empty) and `/tmp`,
        each joined with `tmux-<uid>` and `rmux-<uid>`."""
        environ = {"TMUX_TMPDIR": "/a", "RMUX_TMPDIR": "/b", "TMPDIR": "/c"}
        self.assertEqual(multiplexer.real_socket_directories(environ, 7),
                         [Path(base) / f"{name}-7" for base in ("/a", "/b", "/c", "/tmp")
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
        self.assertEqual(multiplexer.multiplexer_argv(RMUX, ("-S", SOCKET), no_config=True),
                         [RMUX_PROGRAM, "-S", SOCKET, "-f", "/dev/null"])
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
        self.assertEqual(multiplexer.server_arguments(("-S", Path(SOCKET)), {}), ["-S", SOCKET])



@unittest.skipUnless(hasattr(os, "getuid"), "identity checks need a Unix uid; Windows has none")
class SocketIdentityTests(unittest.TestCase):
    """An `-S` path is refused by the identity of what it reaches, not by its spelling, and a
    path that cannot be resolved is refused. Every protected directory is made in a private
    folder and passed in through the environment; this process's environment is never set."""

    def private(self) -> Path:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        return Path(folder.name).resolve()

    def protected(self, base: Path, kind=TMUX) -> Path:
        directory = base / f"{multiplexer.program(kind)}-{os.getuid()}"
        directory.mkdir()
        return directory

    def refused(self, base: Path, path) -> None:
        with self.assertRaises(ValueError, msg=str(path)):
            multiplexer.server_arguments(("-S", path), {"TMUX_TMPDIR": str(base)})

    def accepted(self, base: Path, path) -> None:
        flag, value = multiplexer.server_arguments(("-S", path), {"TMUX_TMPDIR": str(base)})
        self.assertEqual((flag, Path(value)), ("-S", Path(path)))

    def test_a_base_reached_through_a_link_is_the_same_base(self):
        """(a) `/tmp` on macOS is a link to `/private/tmp`: a socket under the protected
        directory is refused by either spelling of its base, whichever spelling the
        environment uses."""
        real = self.private()
        link = real / "linked-base"
        os.symlink(real, link)
        self.protected(real)
        for spelled in (real, link):
            for through in (real, link):
                socket = through / f"{TMUX_PROGRAM}-{os.getuid()}" / "work"
                with self.assertRaises(ValueError, msg=(spelled, socket)):
                    multiplexer.server_arguments(("-S", socket), {"TMUX_TMPDIR": str(spelled)})
            self.accepted(spelled, real / "elsewhere" / "sock")

    def test_the_tmp_base_on_this_host_is_refused_by_either_spelling(self):
        """(a) On this host's own `/tmp`, when a real socket directory is there, a socket under it
        is refused by `/tmp` and by what `/tmp` links to. Only reads; skipped when there is none."""
        tmp = Path("/tmp")
        present = [kind for kind in multiplexer.Kind
                   if (tmp / f"{multiplexer.program(kind)}-{os.getuid()}").is_dir()]
        if not present:
            self.skipTest("no real tmux or rmux socket directory under /tmp on this host")
        for kind in present:
            name = f"{multiplexer.program(kind)}-{os.getuid()}"
            for base in (tmp, tmp.resolve()):
                with self.assertRaises(ValueError, msg=str(base / name)):
                    multiplexer.server_arguments(("-S", base / name / "work"), {})

    def test_the_tmpdir_socket_directories_are_refused(self):
        """(b, c) With `TMPDIR` set, a socket under `$TMPDIR/tmux-<uid>` or `$TMPDIR/rmux-<uid>` is
        refused, also through a linked `TMPDIR`; (d) a socket elsewhere in it is accepted, and an
        empty `TMPDIR` adds no base."""
        real = self.private()
        link = real / "linked-tmpdir"
        os.symlink(real, link)
        for kind in multiplexer.Kind:
            self.protected(real, kind)
        for tmpdir in (real, link):
            for kind in multiplexer.Kind:
                socket = link / f"{multiplexer.program(kind)}-{os.getuid()}" / "work"
                with self.assertRaises(ValueError, msg=(tmpdir, socket)):
                    multiplexer.server_arguments(("-S", socket), {"TMPDIR": str(tmpdir)})
            private = real / "private-sock"
            self.assertEqual(multiplexer.server_arguments(("-S", private), {"TMPDIR": str(tmpdir)}),
                             ["-S", os.fspath(private)])
        inside = real / f"{TMUX_PROGRAM}-{os.getuid()}" / "x"
        self.assertEqual(multiplexer.server_arguments(("-S", inside), {"TMPDIR": ""}), ["-S", os.fspath(inside)])

    def test_a_socket_of_a_protected_directory_is_refused(self):
        """The default socket, any other socket, and a socket reached through a linked folder or a
        socket link are all refused."""
        base = self.private()
        protected = self.protected(base)
        (protected / "default").write_text("", encoding="utf-8")
        os.symlink(protected, base / "link")
        os.symlink(protected / "default", base / "sock-link")
        for path in (protected / "work", base / "link" / "sock", base / "sock-link"):
            self.refused(base, path)
        self.accepted(base, base / "private-sock")

    def test_a_case_variant_of_a_protected_directory_is_refused(self):
        """On a case-insensitive volume `TMUX-<uid>/work` is the same file as `tmux-<uid>/work`."""
        base = self.private()
        self.protected(base)
        (base / "probe").mkdir()
        if not (base / "PROBE").exists():
            self.skipTest("case-sensitive volume: no case variant names the protected directory")
        for variant in (TMUX_PROGRAM.upper(), TMUX_PROGRAM.capitalize()):
            self.refused(base, base / f"{variant}-{os.getuid()}" / "work")

    def test_a_link_loop_is_refused(self):
        """A path through a link to itself, or through two links to each other, cannot be
        resolved, so it is refused rather than accepted."""
        base = self.private()
        os.symlink(base / "cycle", base / "cycle")
        os.symlink(base / "b", base / "a")
        os.symlink(base / "a", base / "b")
        for path in (base / "cycle" / "work", base / "a" / "work", base / "cycle"):
            self.refused(base, path)

    def test_an_unresolvable_component_is_refused(self):
        """A file used as a folder or a dangling link in the middle of the path is refused."""
        base = self.private()
        (base / "file").write_text("x", encoding="utf-8")
        os.symlink(base / "nowhere", base / "dangling")
        for path in (base / "file" / "sock", base / "dangling" / "sock"):
            self.refused(base, path)

    def test_a_path_nested_under_a_protected_directory_is_refused(self):
        """A socket anywhere below a protected directory, through folders that exist or not, is refused."""
        base = self.private()
        for kind in multiplexer.Kind:
            protected = self.protected(base, kind)
            (protected / "made").mkdir()
            for path in (protected / "nested" / "work", protected / "a" / "b" / "c", protected / "made" / "work"):
                self.refused(base, path)

    def test_a_link_into_a_protected_directory_is_refused(self):
        """A linked folder whose target is a protected directory, or below one, is refused."""
        base = self.private()
        protected = self.protected(base)
        (protected / "inner").mkdir()
        os.symlink(protected, base / "to-protected")
        os.symlink(protected / "inner", base / "to-inner")
        for path in (base / "to-protected" / "work", base / "to-inner" / "work"):
            self.refused(base, path)

    def test_an_unreadable_ancestor_is_refused(self):
        """A path below a folder this process cannot search (mode 000) cannot be resolved, so it
        is refused. Root searches any folder, so the test is skipped as root."""
        if os.geteuid() == 0:
            self.skipTest("root bypasses the permission denial this test relies on")
        base = self.private()
        locked = base / "locked"
        locked.mkdir()
        (locked / "inner").mkdir()
        locked.chmod(0)
        try:
            for path in (locked / "sock", locked / "inner" / "sock", locked / "missing" / "sock"):
                self.refused(base, path)
        finally:
            locked.chmod(0o700)

    def test_a_socket_link_into_a_protected_directory_is_refused(self):
        """`<private>/link -> <protected>/x` names a socket inside the protected directory,
        whether or not `x` exists yet."""
        base = self.private()
        protected = self.protected(base)
        os.symlink(protected / "x", base / "link")
        (protected / "y").write_text("", encoding="utf-8")
        os.symlink(protected / "y", base / "link-y")
        for path in (base / "link", base / "link-y"):
            self.refused(base, path)

    def test_a_private_path_that_does_not_exist_yet_is_accepted(self):
        """A socket in a private folder, existing or not, beside a protected directory, is accepted."""
        base = self.private()
        self.protected(base)
        (base / "made").mkdir()
        for path in (base / "not-yet" / "sock", base / "made" / "sock",
                     base / f"{TMUX_PROGRAM}-{os.getuid()}-other" / "sock"):
            self.accepted(base, path)


class SocketSyntaxTests(unittest.TestCase):
    """The syntax rules, which apply on every host."""

    def private(self) -> Path:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        return Path(folder.name).resolve()

    @unittest.skipUnless(os.name == "nt", "the drive and root rules are Windows path rules")
    def test_a_path_without_a_drive_or_root_is_not_absolute_on_windows(self):
        for value in ("\\x", "/x", "C:x", "x\\y"):
            with self.assertRaises(ValueError, msg=value):
                multiplexer.server_arguments(("-S", value), {})

    @unittest.skipIf(os.name == "nt", "a drive path is absolute on Windows")
    def test_a_drive_path_is_not_absolute_on_posix(self):
        for value in ("C:/x", "C:\\x", "c:/work/socket", "C:x"):
            with self.assertRaises(ValueError, msg=value):
                multiplexer.server_arguments(("-S", value), {})

    def test_a_dot_segment_is_refused(self):
        """`.` and `..` segments are refused wherever they are, so `<dir>/default/.` cannot
        normalise to a socket named `default`."""
        base = os.fspath(self.private())
        for value in (os.path.join(base, "default", "."), os.path.join(base, ".", "x"),
                      os.path.join(base, "x", "."), os.path.join(base, "x", "..", "y"),
                      os.path.join(base, ".", "default")):
            with self.assertRaises(ValueError, msg=value):
                multiplexer.server_arguments(("-S", value), {})

    def test_a_last_component_named_default_is_refused(self):
        base = self.private()
        for name in ("default", "DEFAULT", "Default"):
            for value in (os.fspath(base / name), os.fspath(base / name) + os.sep):
                with self.assertRaises(ValueError, msg=value):
                    multiplexer.server_arguments(("-S", value), {})
        for name in ("default-x", "a..b", "defaults"):
            value = os.fspath(base / name)
            self.assertEqual(multiplexer.server_arguments(("-S", value), {}), ["-S", value])


if __name__ == "__main__":
    unittest.main(verbosity=2)
