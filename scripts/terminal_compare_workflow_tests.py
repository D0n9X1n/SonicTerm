#!/usr/bin/env python3
"""Offline contracts of the workflows that run the terminal comparison and act on its result."""

from __future__ import annotations

import importlib.util
import json
from pathlib import Path
import re
import shlex
import sys
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github/workflows/terminal-comparison.yml"
RELEASE_WORKFLOW = ROOT / ".github/workflows/release.yml"
# The tool finds itself by this name, so each test file needs its own.
SPEC = importlib.util.spec_from_file_location("terminal_compare_for_workflow_tests", ROOT / "scripts/terminal-compare.py")
compare = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = compare
SPEC.loader.exec_module(compare)
windows = compare.sibling("terminal_compare_windows")
rules = compare.release_rules()


class WorkflowTests(unittest.TestCase):
    """The comparison workflow, which a release calls and a person can start."""

    def setUp(self):
        self.text = WORKFLOW.read_text(encoding="utf-8")
        self.release = RELEASE_WORKFLOW.read_text(encoding="utf-8")

    def job(self, name):
        """One job of the release workflow."""
        return re.split(r"\n  (?=[a-z][a-z0-9_-]*:\n)", self.release.split(f"\n  {name}:\n", 1)[1], maxsplit=1)[0]

    def test_only_a_release_or_a_person_starts_it(self):
        """The runs hold a Mac that CI needs, so no push, label or schedule starts one by itself."""
        triggers = self.text.split("\non:\n", 1)[1].split("\npermissions:", 1)[0]
        names = [line.strip() for line in triggers.splitlines() if line.startswith("  ") and line[2] != " "]
        self.assertEqual(names, ["workflow_call:", "workflow_dispatch:"])
        self.assertIn("permissions:\n  contents: read\n", self.text)
        for text in (self.text, self.release):
            self.assertNotIn("timeout-minutes", text)

    def test_every_run_measures_the_same_and_must_lead(self):
        """Both systems share one job, which has no condition that could skip it or let it pass."""
        self.assertEqual(self.text.count("runs-on:"), 1)
        self.assertIn("runs-on: ${{ inputs.system == 'windows' && 'windows-latest' || 'macos-latest' }}\n", self.text)
        self.assertEqual(re.findall(r"(?m)^ +if: (.+)$", self.text), ["inputs.package != ''", "always()"])
        self.assertNotIn("continue-on-error", self.text)
        self.assertIn("BLOCKS: ${{ inputs.blocks || '5' }}\n", self.text)
        self.assertEqual(self.text.count('report --require-lead "$RELEASE"'), 1)
        self.assertIn("defaults:\n  run:\n    shell: bash\n", self.text, "this shell fails a pipe whose first command fails")
        # The numbers reach the summary before the exit status decides, and the raw file is kept either way.
        self.assertIn('| tee -a "$GITHUB_STEP_SUMMARY"', self.text)
        self.assertLess(self.text.index("--require-lead"), self.text.index("if: always()"))
        # A comparison started by hand must not cancel the waiting one of a release, which would stop the release.
        self.assertIn("group: terminal-comparison-${{ inputs.package != '' && github.run_id || 'by-hand' }}-", self.text)
        self.assertIn("${{ github.run_attempt }}", self.text, "a repeated job must not replace the first result")

    def test_every_pinned_terminal_runs_or_is_named_as_left_out(self):
        """The summary must account for each terminal, and a release needs those its lead is judged against."""
        branch = self.text.split('if [ "$SYSTEM" = windows ]; then\n            #', 1)[1]
        on_windows, on_a_mac = branch.split("          fi\n", 1)[0].split("          else\n")
        for lines, pins, others in ((on_windows, windows.PINS, ["Alacritty"]), (on_a_mac, compare.PINS, [])):
            loop = lines.split("for name in ", 1)[1].split(";", 1)[0]
            loop = shlex.split(loop)
            self.assertEqual(tuple(loop), rules.LEAD_TERMINALS["Windows" if pins == windows.PINS else "macOS"])
            for name in (*json.loads(pins.read_text()), *others):
                self.assertNotEqual(name in loop, f'--left-out "{name}=' in lines, name)

    def test_a_release_is_published_only_after_it_leads_on_both_systems(self):
        """Each comparison takes the package its build uploaded, and publishing waits for both."""
        for name, build, system, package in (("compare-macos", "build-mac-aarch64", "macos", "macos-packaged-aarch64"),
                                             ("compare-windows", "build-windows", "windows", "release-assets-windows")):
            job = self.job(name)
            self.assertIn(f"    needs: [{build}]\n    uses: ./.github/workflows/terminal-comparison.yml\n", job)
            given = dict(re.findall(r"(?m)^      ([a-z]+): (.+)$", job.split("    with:\n", 1)[1]))
            self.assertEqual(given, {"release": "${{ github.ref_name }}", "system": system, "package": package})
            self.assertIn(f"          name: {package}\n", self.job(build))
            self.assertIn(".asset.json\n", self.job(build).split(f"          name: {package}\n", 1)[1])
            self.assertNotRegex(job, r"(?m)^    (?:if|permissions|continue-on-error):")
        publish = self.job("publish")
        self.assertIn("    needs: [package-mac, build-windows, package-linux, compare-macos, compare-windows]\n", publish)
        # A condition such as always() would publish after a failed comparison.
        self.assertNotRegex(publish, r"(?m)^    if:")


class SharedProcessTests(unittest.TestCase):
    """One Python process can run every comparison test file."""

    def test_each_test_file_keeps_its_own_copy_of_the_tool(self):
        """The tool finds itself by name, so a name used twice hands one file the other file's classes."""
        names = ("terminal-compare_tests", "terminal_compare_windows_tests", "terminal_compare_workflow_tests",
                 "terminal_compare_workload_tests", "upstream-bench_tests")
        tools = []
        # Loading this file again must not replace the copy its other tests use.
        with mock.patch.dict(sys.modules):
            for name in names:
                spec = importlib.util.spec_from_file_location(name, ROOT / f"scripts/{name}.py")
                module = importlib.util.module_from_spec(spec)
                spec.loader.exec_module(module)
                tools.append(module.core if name == "upstream-bench_tests" else module.compare)
            for tool in tools:
                self.assertIs(sys.modules[tool.__name__], tool)
                self.assertIs(tool.table().core.Failed, tool.Failed)


if __name__ == "__main__":
    unittest.main(verbosity=2)
