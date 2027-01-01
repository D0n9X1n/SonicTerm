#!/usr/bin/env python3
"""Print how much CI a push to main still needs, as one word; main-ci.yml reads it.

- `tested`: the merged pull request's newest CI run passed on the identical Git tree, so nothing is left to run.
- `docs`: the push only edits published numbers or pictures on a commit that passed, so only their checks run.
- `full`: everything else, including any error and any missing or conflicting fact that the other two rely on. `docs`
  relies on the commit before the push, not on the pull request's run, which a docs merge often does not wait for.

Only full runs on main save the dependency caches, so both skips also need a recent full run whose caches still fit.
"""

from __future__ import annotations

import argparse
from datetime import datetime, timedelta, timezone
import io
import json
import re
import subprocess
import sys
from typing import Callable, Sequence
import zipfile

Runner = Callable[[Sequence[str]], bytes]

COMMAND_TIMEOUT_S = 60
# GitHub evicts a cache that nothing restored for seven days.
FULL_RUN_MAX_AGE = timedelta(days=7)
MAIN_RUNS = "actions/workflows/main-ci.yml/runs?branch=main&event=push&status=success"
# Files whose content no Rust test or build reads. main-ci.yml's docs job runs every check that does read it.
DOCS_FILES = re.compile(r"README\.md|wiki/Performance-History(?:-zh-CN)?\.md|assets/screenshots/[^/]+\.(?:png|gif)")
# The ci.yml lines that name a cache: its keys, its host, and the variables rust-cache puts in every key. Changed
# packages are not here, because a job then still restores the older cache and builds only what changed.
CACHE_LINES = re.compile(r"(?m)^\s*(?:shared-key|key|runs-on|container|CI_CACHE_NAMESPACE|"
                         r"(?:CARGO|CC|CFLAGS|CMAKE|CXX|RUST)\w*):.*$")


class Unproven(Exception):
    """A fact a skip needs is missing or does not match."""


def require(condition: object, problem: str) -> None:
    """Stop the current proof with `problem` unless its condition holds."""
    if not condition:
        raise Unproven(problem)


def run_command(argv: Sequence[str]) -> bytes:
    """Run one read-only command with a deadline and return its output."""
    return subprocess.run(argv, check=True, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          timeout=COMMAND_TIMEOUT_S).stdout


class Evidence:
    """Reads one repository's GitHub API and the local checkout."""

    def __init__(self, repo: str, runner: Runner):
        self.repo, self.runner = repo, runner

    def api(self, path: str):
        """One GitHub API read, as JSON."""
        return json.loads(self.runner(["gh", "api", f"repos/{self.repo}/{path}"]))

    def git(self, *arguments: str) -> str:
        """One Git read in the checkout."""
        return self.runner(["git", *arguments]).decode("utf-8")

    def coverage_record(self, run_id: int) -> dict | None:
        """The provenance record of a CI run's Linux coverage job, or None for a run that measured nothing."""
        name = re.compile(rf"rust-logic-coverage-evidence-{run_id}-\d+")
        artifacts = [artifact for artifact in self.api(f"actions/runs/{run_id}/artifacts?per_page=100")["artifacts"]
                     if name.fullmatch(artifact["name"])]
        if not artifacts:
            return None
        newest = max(artifacts, key=lambda artifact: artifact["created_at"])
        archive = self.runner(["gh", "api", f"repos/{self.repo}/actions/artifacts/{newest['id']}/zip"])
        with zipfile.ZipFile(io.BytesIO(archive)) as bundle:
            record = json.loads(bundle.read("coverage-provenance.json"))
        require(record["run_id"] == str(run_id), f"the coverage record of run {run_id} names another run")
        return record

    def cache_lines(self, commit: str) -> list:
        """The lines of a commit's ci.yml that decide which caches its jobs restore."""
        return CACHE_LINES.findall(self.git("show", f"{commit}:.github/workflows/ci.yml"))

    def last_full_run(self, now: datetime) -> dict:
        """The record of the newest successful run on main that ran full CI, which a skipped run has none of."""
        for run in self.api(f"{MAIN_RUNS}&per_page=100")["workflow_runs"]:
            if now - datetime.strptime(run["created_at"], "%Y-%m-%dT%H:%M:%S%z") >= FULL_RUN_MAX_AGE:
                break
            record = self.coverage_record(run["id"])
            if record is not None:
                return record
        raise Unproven(f"no full run on main in the last {FULL_RUN_MAX_AGE.days} days")

    def prove_tested(self, sha: str, rustc_version: str) -> str:
        """Stop unless the pull request merged as `sha` passed CI on the identical tree."""
        merged = [pull for pull in self.api(f"commits/{sha}/pulls")
                  if pull["merged_at"] and pull["merge_commit_sha"] == sha and pull["base"]["ref"] == "main"]
        require(len(merged) == 1, f"{len(merged)} pull requests were merged to main as this commit")
        number, head = merged[0]["number"], merged[0]["head"]["sha"]
        runs = self.api(f"actions/workflows/ci.yml/runs?event=pull_request&head_sha={head}&per_page=1")["workflow_runs"]
        require(runs and runs[0]["conclusion"] == "success" and runs[0]["head_repository"]["full_name"] == self.repo,
                f"the newest CI run of pull request {number} did not pass in this repository")
        record = self.coverage_record(runs[0]["id"])
        require(record is not None, f"run {runs[0]['id']} has no coverage record")
        tree = self.git("rev-parse", f"{sha}^{{tree}}").strip()
        expected = {"event": "pull_request", "ref": f"refs/pull/{number}/merge", "pull_request_head": head,
                    "tree": tree, "rustc_version": rustc_version}
        for key, value in expected.items():
            require(record[key] == value, f"run {runs[0]['id']} recorded {key} {record[key]}, not {value}")
        # The record comes from the pull request's own run; GitHub's commit object confirms what it claims.
        tested = self.api(f"git/commits/{record['commit']}")
        require(tested["tree"]["sha"] == tree and [parent["sha"] for parent in tested["parents"]][1:] == [head],
                f"commit {record['commit']} is not pull request {number} merged into this tree")
        return f"pull request {number} passed on this tree in run {runs[0]['id']}"

    def prove_docs(self, before: str, sha: str) -> str:
        """Stop unless the push only edits docs-scope files on a commit whose own run on main passed."""
        for line in self.git("diff", "--raw", "--no-renames", before, sha).splitlines():
            modes, path = line.split("\t", 1)
            # Only an edit of a regular file counts: a new path or file type was never checked out on every platform.
            require(re.fullmatch(r":100644 100644 \S+ \S+ M", modes) and DOCS_FILES.fullmatch(path),
                    f"{path} needs full CI")
        require(self.api(f"{MAIN_RUNS}&head_sha={before}&per_page=1")["workflow_runs"],
                f"the commit before this push, {before}, has no successful run on main")
        return f"only published numbers or pictures changed since {before}, which passed"


def decide(repo: str, sha: str, before: str, runner: Runner, now: datetime) -> tuple[str, str]:
    """Return the scope and the reason for it; whatever goes wrong, the scope is `full`."""
    evidence = Evidence(repo, runner)
    try:
        full = evidence.last_full_run(now)
        require(evidence.cache_lines(full["commit"]) == evidence.cache_lines(sha),
                "ci.yml uses other caches than the last full run saved")
        try:
            return "tested", evidence.prove_tested(sha, full["rustc_version"])
        except Unproven as untested:
            try:
                return "docs", evidence.prove_docs(before, sha)
            except Unproven as undocumented:
                return "full", f"{untested}; {undocumented}"
    except Exception as error:  # Any failure to read the evidence must run CI, never skip it.
        return "full", f"{type(error).__name__}: {error}"


def main() -> int:
    """Print the scope on stdout and the reason on stderr."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--repo", required=True, help="owner/name")
    parser.add_argument("--sha", required=True, help="the commit now at the tip of main")
    parser.add_argument("--before", required=True, help="the commit at the tip before the push")
    args = parser.parse_args()
    scope, reason = decide(args.repo, args.sha, args.before, run_command, datetime.now(timezone.utc))
    print(scope)
    print(f"{scope}: {reason}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
