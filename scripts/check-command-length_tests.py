#!/usr/bin/env python3
"""Contract tests for the compiler command length check."""
from __future__ import annotations

import importlib.util
from pathlib import Path
import sys
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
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

    def test_harness_lints_measure_every_cfg_on_lint_with_the_real_wrapper(self):
        # The step measures what failed on Windows: each cfg-on clippy plan, echo trace and test mode included,
        # run through the toolchain's own driver, not a plain cargo rustc of one example.
        import gate_harness
        with mock.patch.object(gate_harness, "toolchain_clippy_driver", return_value="/toolchain/bin/clippy-driver"):
            plans = check.harness_lint_plans({})
        self.assertGreaterEqual(len(plans), 4)
        for argv, env in plans:
            self.assertEqual(argv[:2], ["cargo", "rustc"])
            self.assertIn("--cfg", argv)
            self.assertEqual(env["RUSTC_WORKSPACE_WRAPPER"], "/toolchain/bin/clippy-driver")
        self.assertTrue(any("perf-echo-trace" in " ".join(argv) for argv, _ in plans), "the echo-trace lint")
        self.assertTrue(any("--test" in argv for argv, _ in plans), "the test-mode lint")

    def test_a_command_over_the_limit_warns_and_does_not_fail(self):
        # Cargo 1.100's build-dir layout gives each dependency its own -L entry, so a long command is normal; the
        # argfile proof, not the length, is what must hold.
        long = "rustc --crate-name perf_scenarios " + " ".join(f"-L dependency=/t/build/p{number}/out" for number in range(40))
        warnings = check.too_long(f"     Running `{long}`\n", limit=200)
        self.assertEqual(len(warnings), 1)
        self.assertEqual(check.verdict(warnings=warnings, argfile_seen=True, direct_ok=True), 0)

    def test_no_argfile_seen_fails(self):
        self.assertEqual(check.verdict(warnings=[], argfile_seen=False, direct_ok=True), 1)

    def test_a_driver_that_cannot_read_an_argfile_fails(self):
        self.assertEqual(check.verdict(warnings=[], argfile_seen=True, direct_ok=False), 1)

    def test_recorded_argv_with_only_an_argfile_counts_as_seen(self):
        self.assertTrue(check.argfile_used([["/x/rustc", "@/tmp/cargo-argfile.ab"]]))
        self.assertFalse(check.argfile_used([["/x/rustc", "-vV"], ["/x/rustc", "--crate-name", "a"]]))

    def test_a_long_generated_argfile_is_over_forty_thousand_characters(self):
        lines = check.long_argfile_lines(Path("/tmp/x.rs"), Path("/tmp/out"))
        self.assertGreater(sum(len(line) + 1 for line in lines), 40_000)
        self.assertIn("/tmp/x.rs", lines)

    def test_the_limit_stays_below_windows_maximum(self):
        self.assertLess(check.LIMIT, 32_767)


if __name__ == "__main__":
    unittest.main(verbosity=2)
