"""Bind an opt-in comparison to one first-parent edge of the reviewed campaign."""

from __future__ import annotations

import argparse
from dataclasses import dataclass
from pathlib import Path
import re

import perf_arguments
import perf_focus
import perf_pane_matrix
import perf_scenarios
import perf_settings
import perf_shards


LABEL = "perf-adjacent"
SELECTOR = re.compile(r"perf-adjacent: ([0-9a-f]{40}) ([0-9a-f]{40}) ([0-9a-f]{40})")


def _selection(event: dict, event_name: str, repository: str, ref: str) -> tuple[str, str, str]:
    """Only the label event's immutable body selects an edge, never a later PR edit."""
    try:
        pull = event["pull_request"]
        number = event["number"]
        if (event_name != "pull_request" or event["action"] != "labeled" or event["label"]["name"] != LABEL
                or not any(label["name"] == LABEL for label in pull["labels"])
                or type(number) is not int or number < 1 or type(pull["number"]) is not int or pull["number"] != number
                or ref != f"refs/pull/{number}/merge" or not repository
                or pull["head"]["repo"]["full_name"] != repository or pull["base"]["repo"]["full_name"] != repository):
            raise ValueError("expected a matching same-repository PR label event")
        body = pull["body"]
        head = pull["head"]["sha"]
    except (KeyError, TypeError) as error:
        raise ValueError("incomplete PR event") from error
    if not isinstance(body, str):
        raise ValueError("missing PR selector")
    # Count malformed and indented markers too, but accept only a single canonical line.
    markers = [line for line in body.replace("\r\n", "\n").split("\n") if line.lstrip().startswith(LABEL + ":")]
    match = SELECTOR.fullmatch(markers[0]) if len(markers) == 1 else None
    if not match or match[1] != head:
        raise ValueError("expected one exact campaign, parent and candidate selector for the PR head")
    return match[1], match[2], match[3]


def _check_history(root: Path, campaign: str, parent: str, candidate: str) -> None:
    """Require both the selected edge and the pinned release on the actual first-parent walk."""
    runner = perf_settings.load_gate().SMOKE_RUNNER.run_command

    def git(*arguments: str) -> str:
        command = ("git", "--no-replace-objects", *arguments)
        record = perf_focus.bounded_command(runner, command, perf_scenarios.GIT_TIMEOUT_S, cwd=root)
        failure = perf_focus._command_failure(record)
        if failure:
            raise ValueError(failure)
        return record.stdout.strip()

    release = perf_pane_matrix.BASE_SHA
    if (git("rev-parse", "--is-shallow-repository") != "false"
            or git("rev-parse", "--verify", "refs/tags/v1.5.8^{commit}") != release
            or git("rev-parse", "--verify", "HEAD^{commit}") != campaign):
        raise ValueError("expected full history, pinned release and exact campaign checkout")
    # A release reachable through a merge's second parent also produces a nonempty range.
    # Follow each first parent explicitly and require the walk to land on the release itself.
    expected = campaign
    found = False
    for line in git("rev-list", "--first-parent", "--parents", f"{release}..{campaign}").splitlines():
        commits = line.split()
        if len(commits) < 2 or commits[0] != expected:
            raise ValueError("incomplete first-parent path to the release")
        expected = commits[1]
        if commits[0] == candidate and expected == parent:
            found = True
    if expected != release or not found:
        raise ValueError("selected edge is outside the campaign first-parent path")


def plan(event: dict, *, event_name: str, repository: str, ref: str, root: Path, harness_hash: str) -> dict:
    """Plan the full profile for one edge, using the harness digest supplied by the campaign checkout."""
    campaign, parent, candidate = _selection(event, event_name, repository, ref)
    if not isinstance(harness_hash, str) or not re.fullmatch(r"[0-9a-f]{64}", harness_hash):
        raise ValueError("invalid campaign harness digest")
    _check_history(root, campaign, parent, candidate)
    profile = perf_shards.load_profiles()["full"]
    shards = []
    for platform, runner in (("macOS", "macos-15"), ("Windows", "windows-latest")):
        for job in perf_shards.matrix(profile, platform):
            selection = "--require-base --short " + job["selection"]
            if platform == "macOS" and job["partition"] == "full-2":
                if "S2" not in selection.split():
                    raise ValueError("startup checkpoint needs the S2 control on the same runner")
                selection += " --scenario S1/startup S2/spawn --laps-scenario S1/startup --laps-runs 2 --alloc"
            shards.append(dict(job, runner=runner, selection=selection))
    # Linux's private display accepts only the fixed timed software workload.
    shards.append(dict(platform="Linux", partition="full-software", runner="ubuntu-latest",
                       selection="--require-base --short --runs 2 --scenario S2 S3 S7"))
    return dict(campaign=campaign, parent=parent, candidate=candidate, harness_hash=harness_hash, shards=shards)


@dataclass(frozen=True)
class Edge:
    """The campaign supplying the harness is distinct from both production revisions."""
    campaign: str
    harness_hash: str
    parent: str
    candidate: str
    platform: str
    partition: str


def shard_args(planned: dict, platform: str, partition: str, out: Path) -> argparse.Namespace:
    """Select from a freshly verified local plan, never a job-supplied command line."""
    matches = [job for job in planned["shards"] if (job["platform"], job["partition"]) == (platform, partition)]
    if len(matches) != 1:
        raise ValueError("expected exactly one planned adjacent shard")
    edge = Edge(planned["campaign"], planned["harness_hash"], planned["parent"], planned["candidate"], platform, partition)
    args = perf_arguments.parse_args(["--base", edge.parent, "--head", edge.candidate,
                                      *matches[0]["selection"].split(), "--out", str(out)])
    args.adjacent = edge
    return args
