#!/usr/bin/env python3
"""Tests for main-ci-scope.py: a push to main skips CI only on complete, matching evidence."""

from __future__ import annotations

import copy
from datetime import datetime, timedelta, timezone
import importlib.util
import io
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest
import zipfile

_HERE = Path(__file__).resolve().parent
_SPEC = importlib.util.spec_from_file_location("main_ci_scope", _HERE / "main-ci-scope.py")
main_ci_scope = importlib.util.module_from_spec(_SPEC)
sys.modules[_SPEC.name] = main_ci_scope
_SPEC.loader.exec_module(main_ci_scope)

REPO = "owner/project"
NOW = datetime(2026, 1, 10, tzinfo=timezone.utc)
RUSTC = "rustc 1.100.0 (abc 2026-01-01)"
PULL_RUN, FULL_RUN, SKIPPED_RUN = 11, 22, 33
WORKFLOW = """
env:
  CI_CACHE_NAMESPACE: ci-v3
  CARGO_INCREMENTAL: 0
jobs:
  core:
    runs-on: macos-latest
    container: ubuntu:22.04
    steps:
      - with:
          shared-key: unit-macos-latest
          key: vcpkg-one
      - run: cargo test
"""
FILES = {
    "Cargo.lock": "one\n", "README.md": "one\n", "src.rs": "one\n", "wiki/Logging.md": "one\n",
    "wiki/Performance-History.md": "one\n", "assets/screenshots/hero.png": "one\n",
    ".github/workflows/ci.yml": WORKFLOW,
}


def stamp(age: timedelta) -> str:
    """A GitHub timestamp `age` before the tests' clock."""
    return (NOW - age).strftime("%Y-%m-%dT%H:%M:%SZ")


class ScopeFixture(unittest.TestCase):
    """A real Git history and a fake GitHub on which the newest commit is a proven pull-request merge."""

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.git("init", "--quiet", "--initial-branch=main")
        self.before = self.commit(FILES)
        self.merge({"src.rs": "two\n"})

    def git(self, *arguments: str) -> str:
        """Run Git in the throwaway repository, free of the host's own configuration."""
        identity = ["-c", "user.name=test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false",
                    "-c", "core.autocrlf=false", "-c", "core.hooksPath=/dev/null"]
        return subprocess.run(["git", "-C", str(self.root), *identity, *arguments], check=True,
                              stdout=subprocess.PIPE, timeout=60).stdout.decode().strip()

    def commit(self, files: dict) -> str:
        """Write each file, or delete it when its text is None, and commit."""
        for name, text in files.items():
            path = self.root / name
            if text is None:
                path.unlink()
                continue
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")
        self.git("add", "--all")
        self.git("commit", "--quiet", "--allow-empty", "-m", "change")
        return self.git("rev-parse", "HEAD")

    def merge(self, files: dict) -> None:
        """Push `files` to main as the merge of pull request 7, whose CI run passed on the same tree."""
        self.sha = self.commit(files)
        self.tree = self.git("rev-parse", "HEAD^{tree}")
        self.head, self.tested = "a" * 40, "b" * 40
        self.pulls = [{"number": 7, "merge_commit_sha": self.sha, "merged_at": stamp(timedelta(0)),
                       "base": {"ref": "main"}, "head": {"sha": self.head}}]
        self.pull_runs = [{"id": PULL_RUN, "conclusion": "success", "head_repository": {"full_name": REPO}}]
        self.main_runs = [{"id": FULL_RUN, "created_at": stamp(timedelta(days=1))}]
        self.before_runs = [{"id": FULL_RUN}]
        self.tested_commit = {"tree": {"sha": self.tree}, "parents": [{"sha": self.before}, {"sha": self.head}]}
        self.records = {
            PULL_RUN: {"run_id": str(PULL_RUN), "event": "pull_request", "ref": "refs/pull/7/merge",
                       "pull_request_head": self.head, "commit": self.tested, "tree": self.tree,
                       "rustc_version": RUSTC},
            FULL_RUN: {"run_id": str(FULL_RUN), "event": "push", "commit": self.before, "rustc_version": RUSTC},
        }

    def runner(self, argv) -> bytes:
        """Answer `gh api` from the fixture and run everything else as Git in the repository."""
        if argv[0] != "gh":
            return subprocess.run(["git", "-C", str(self.root), *argv[1:]], check=True, stdout=subprocess.PIPE,
                                  stderr=subprocess.DEVNULL, timeout=60).stdout
        self.assertEqual(argv[:2], ["gh", "api"])
        path = argv[2].removeprefix(f"repos/{REPO}/")
        archive = re.fullmatch(r"actions/artifacts/(\d+)/zip", path)
        if archive:
            buffer = io.BytesIO()
            with zipfile.ZipFile(buffer, "w") as bundle:
                bundle.writestr("coverage-provenance.json", json.dumps(self.records[int(archive[1])]))
            return buffer.getvalue()
        artifacts = re.fullmatch(r"actions/runs/(\d+)/artifacts\?per_page=100", path)
        if artifacts:
            run_id = int(artifacts[1])
            # A rerun leaves the first attempt's artifact behind; that one has no record here, so reading it fails.
            named = [{"id": 98, "name": f"rust-logic-coverage-evidence-{run_id}-1", "created_at": "2026-01-01"},
                     {"id": run_id, "name": f"rust-logic-coverage-evidence-{run_id}-2", "created_at": "2026-01-02"}]
            other = [{"id": 99, "name": "macos-logic-coverage-evidence-1", "created_at": "2026-01-03"}]
            return json.dumps({"artifacts": other + (named if run_id in self.records else [])}).encode()
        main_runs = "actions/workflows/main-ci.yml/runs?branch=main&event=push&status=success"
        answers = {
            f"commits/{self.sha}/pulls": self.pulls,
            f"actions/workflows/ci.yml/runs?event=pull_request&head_sha={self.head}&per_page=1":
                {"workflow_runs": self.pull_runs},
            f"{main_runs}&per_page=100": {"workflow_runs": self.main_runs},
            f"{main_runs}&head_sha={self.before}&per_page=1": {"workflow_runs": self.before_runs},
            f"git/commits/{self.tested}": self.tested_commit,
        }
        # An unmodelled path is a real API error, as `gh` reports one.
        if path not in answers:
            raise subprocess.CalledProcessError(1, argv)
        return json.dumps(answers[path]).encode()

    def scope(self) -> str:
        """The decision for the fixture's newest push."""
        return main_ci_scope.decide(REPO, self.sha, self.before, self.runner, NOW)[0]


class TestedScopeTests(ScopeFixture):
    """A merge whose pull request passed on the identical tree needs no second run."""

    def test_an_identical_tested_tree_skips_the_run(self):
        self.assertEqual(self.scope(), "tested")

    def test_each_missing_or_conflicting_fact_runs_full_ci(self):
        # Each mutation breaks one condition alone, so dropping any single check fails its own case.
        def record(run_id, key, value):
            return lambda: self.records[run_id].__setitem__(key, value)
        cases = {
            "direct push without a pull request": lambda: self.pulls.clear(),
            "pull request merged as another commit": lambda: self.pulls[0].update(merge_commit_sha="c" * 40),
            "open pull request": lambda: self.pulls[0].update(merged_at=None),
            "pull request into another branch": lambda: self.pulls[0].update(base={"ref": "next"}),
            "no pull-request run": lambda: self.pull_runs.clear(),
            "newest run failed": lambda: self.pull_runs[0].update(conclusion="failure"),
            "newest run unfinished": lambda: self.pull_runs[0].update(conclusion=None),
            "run from a fork": lambda: self.pull_runs[0].update(head_repository={"full_name": "fork/project"}),
            "no coverage record": lambda: self.records.pop(PULL_RUN),
            "record of another run": record(PULL_RUN, "run_id", "12"),
            "record of a push": record(PULL_RUN, "event", "push"),
            "record of another pull request": record(PULL_RUN, "ref", "refs/pull/8/merge"),
            "record of another head": record(PULL_RUN, "pull_request_head", "d" * 40),
            "another tested tree": record(PULL_RUN, "tree", "e" * 40),
            "another Rust than the cached one": record(PULL_RUN, "rustc_version", "rustc 1.101.0"),
            "tested commit unknown to GitHub": record(PULL_RUN, "commit", "f" * 40),
            "GitHub names another tree": lambda: self.tested_commit.update(tree={"sha": "e" * 40}),
            "tested commit merged another head":
                lambda: self.tested_commit.update(parents=[{"sha": self.head}, {"sha": self.before}]),
            "tested commit is no merge": lambda: self.tested_commit.update(parents=[{"sha": self.head}]),
        }
        state = copy.deepcopy((self.pulls, self.pull_runs, self.records, self.tested_commit))
        for name, mutate in cases.items():
            with self.subTest(name):
                self.pulls, self.pull_runs, self.records, self.tested_commit = copy.deepcopy(state)
                mutate()
                self.assertEqual(self.scope(), "full")


class CacheTests(ScopeFixture):
    """Only full runs on main save the caches, so a skip needs a recent one with the same cache keys."""

    def test_the_last_full_run_must_be_under_seven_days_old(self):
        self.main_runs[0]["created_at"] = stamp(timedelta(days=6, hours=23))
        self.assertEqual(self.scope(), "tested")
        self.main_runs[0]["created_at"] = stamp(timedelta(days=7))
        self.assertEqual(self.scope(), "full")

    def test_a_skipped_run_does_not_count_as_a_full_one(self):
        # A skipped run is green too, but it has no coverage record and saved no cache.
        skipped = {"id": SKIPPED_RUN, "created_at": stamp(timedelta(hours=1))}
        self.main_runs.insert(0, skipped)
        self.assertEqual(self.scope(), "tested")
        self.main_runs = [skipped]
        self.assertEqual(self.scope(), "full")

    def test_changes_that_leave_an_older_cache_usable_can_skip(self):
        # Changed packages and CI steps still restore the last full run's cache.
        self.merge({"Cargo.lock": "two\n",
                    ".github/workflows/ci.yml": WORKFLOW.replace("cargo test", "cargo test --workspace")})
        self.assertEqual(self.scope(), "tested")

    def test_a_cache_no_full_run_saved_yet_runs_full_ci(self):
        # Every pull request would build from nothing until a full run on main saves the newly named cache.
        for old, new in (("ci-v3", "ci-v4"), ("INCREMENTAL: 0", "INCREMENTAL: 1"),
                         ("runs-on: macos-latest", "runs-on: macos-27"), ("unit-macos-latest", "unit-macos-27"),
                         ("ubuntu:22.04", "ubuntu:24.04"), ("vcpkg-one", "vcpkg-two")):
            with self.subTest(new):
                self.merge({".github/workflows/ci.yml": WORKFLOW.replace(old, new)})
                self.assertEqual(self.scope(), "full")


class DocsScopeTests(ScopeFixture):
    """A push that only edits published numbers or pictures on a green commit needs only their checks."""

    def push(self, files: dict) -> str:
        """The decision for a push of `files` on the newest commit that no pull-request run proves."""
        self.before = self.git("rev-parse", "HEAD")
        self.merge(files)
        self.pulls = []
        return self.scope()

    def test_edited_numbers_and_pictures_need_only_the_docs_checks(self):
        self.assertEqual(self.push({"README.md": "two\n", "wiki/Performance-History.md": "two\n",
                                    "assets/screenshots/hero.png": "two\n"}), "docs")

    def test_the_docs_scope_does_not_wait_for_the_pull_request_run(self):
        # A docs pull request is usually merged before its own run ends; the passed commit before it is the proof.
        self.before = self.git("rev-parse", "HEAD")
        self.merge({"README.md": "two\n"})
        self.pull_runs[0].update(conclusion=None)
        self.assertEqual(self.scope(), "docs")

    def test_any_other_change_runs_full_ci(self):
        for files in ({"README.md": "two\n", "src.rs": "three\n"}, {"wiki/Logging.md": "two\n"},
                      {"assets/screenshots/new.png": "one\n"}, {"README.md": None},
                      {"assets/screenshots/tool.py": "one\n"}):
            with self.subTest(sorted(files)):
                self.assertEqual(self.push(files), "full")

    def test_a_changed_file_mode_runs_full_ci(self):
        self.git("update-index", "--chmod=+x", "README.md")
        self.git("commit", "--quiet", "-m", "mode")
        self.sha, self.pulls = self.git("rev-parse", "HEAD"), []
        self.before = self.git("rev-parse", "HEAD~1")
        self.assertEqual(self.scope(), "full")

    def test_the_commit_before_the_push_must_have_passed(self):
        self.assertEqual(self.push({"README.md": "two\n"}), "docs")
        self.before_runs = []
        self.assertEqual(self.scope(), "full")

    def test_an_unknown_previous_commit_runs_full_ci(self):
        self.pulls, self.before = [], "0" * 40
        self.assertEqual(self.scope(), "full")

    def test_no_rust_source_reads_a_docs_scope_file(self):
        # A Rust test that reads one of these files would go unrun in the docs scope; take it off the list instead.
        named = subprocess.run(
            ["git", "grep", "-hE", r'README\.md"|Performance-History|assets/screenshots', "--", "*.rs"],
            cwd=_HERE.parent, stdout=subprocess.PIPE, timeout=60)
        # The one allowed line lists the bundled font's directory, whose README is not the one at the root.
        self.assertEqual([line.strip() for line in named.stdout.decode().splitlines()],
                         ['["LICENSE-SymbolsNerdFont.txt", "README.md", "SymbolsNerdFontMono-Regular.ttf"]'])


class CommandTests(unittest.TestCase):
    """The command prints one scope and never lets an error skip CI."""

    def test_an_unexpected_error_means_full_ci(self):
        def broken(_argv):
            raise OSError("gh is missing")
        scope, reason = main_ci_scope.decide(REPO, "a" * 40, "b" * 40, broken, NOW)
        self.assertEqual(scope, "full")
        self.assertIn("gh is missing", reason)


if __name__ == "__main__":
    unittest.main(verbosity=2)
