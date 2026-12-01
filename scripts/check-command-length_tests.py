#!/usr/bin/env python3
"""Contract tests for the compiler command length check."""
from __future__ import annotations

import importlib.util
from pathlib import Path
import unittest

_SPEC = importlib.util.spec_from_file_location("check_command_length", Path(__file__).with_name("check-command-length.py"))
check = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(check)


class CommandLengthTests(unittest.TestCase):
    def test_reads_only_cargos_running_lines(self):
        output = "   Compiling a v1\n     Running `rustc --crate-name a src/lib.rs`\nwarning: x\n"
        self.assertEqual(check.commands(output), ["rustc --crate-name a src/lib.rs"])

    def test_reads_a_running_line_cargo_coloured(self):
        # CI sets CARGO_TERM_COLOR=always, so Cargo wraps the status word in ANSI escapes.
        output = "\x1b[1m\x1b[92m     Running\x1b[0m `rustc --crate-name a src/lib.rs`\n"
        self.assertEqual(check.commands(output), ["rustc --crate-name a src/lib.rs"])

    def test_a_command_over_the_limit_is_named_with_what_makes_it_long(self):
        long = "rustc --crate-name perf_scenarios " + " ".join(f"-L dependency=/t/build/p{number}/out" for number in range(40))
        problems = check.too_long(f"     Running `{long}`\n", limit=200)
        self.assertEqual(len(problems), 1)
        self.assertTrue(problems[0].startswith("perf_scenarios: "), problems[0])
        self.assertIn("-L ", problems[0])

    def test_a_command_at_the_limit_passes(self):
        command = "rustc --crate-name a " + "x" * 79
        self.assertEqual(check.too_long(f"     Running `{command}`\n", limit=len(command)), [])

    def test_the_limit_stays_below_windows_maximum(self):
        self.assertLess(check.LIMIT, 32_767)


if __name__ == "__main__":
    unittest.main(verbosity=2)
