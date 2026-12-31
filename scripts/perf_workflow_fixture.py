"""Perf workflow fixture."""

from __future__ import annotations
import json
import re
from pathlib import Path



# --- perf.yml as a job graph: a YAML reader, an `if:` evaluator and a run simulator ---------------

PERF_WORKFLOW = Path(__file__).resolve().parent.parent / ".github" / "workflows" / "perf.yml"
# The harness's scenario catalogue, the source `--list` prints; every variant a partition names must be in it.
SCENARIO_CATALOGUE = (Path(__file__).resolve().parent.parent / "crates" / "sonicterm-app" / "examples"
                      / "perf_scenarios" / "scenarios.rs")
# The plan's and the result's eligibility: the `perf` label being added.
ELIGIBILITY = "github.event.label.name == 'perf'"
PERF_JOBS = ("plan", "compare-macos", "compare-windows", "perf-result")
COMPARISON_JOBS = ("compare-macos", "compare-windows")
# Each comparison job's platform, its fixed runner and the plan output its matrix reads.
COMPARISON_PLATFORMS = {"compare-macos": "macOS", "compare-windows": "Windows"}
COMPARISON_RUNNERS = {"compare-macos": "macos-latest", "compare-windows": "windows-latest"}
COMPARISON_OUTPUTS = {"compare-macos": "macos", "compare-windows": "windows"}
PLAN_NAME = "Plan the comparison"
REF_STEP = "Choose the refs"
PARTITION_STEP = "List the partitions"
COMPARE_STEP = "Compare the base and the head"
SUMMARY_STEP = "Publish the table in the job summary"
EVIDENCE_STEP = "Upload the comparison evidence"
RESULT_STEP = "Require every comparison job to succeed"
RESULT_NAME = "Performance comparison result"
RESULT_NOT_RUN = "Performance comparison result (not run)"
JOB_RESULTS = ("success", "failure", "cancelled", "skipped", "")
# Variants only one platform measures: S2/keys posts Windows key messages.
PLATFORM_ONLY = {"S2/keys": "Windows"}
# Variants one report reads together, so each group shares a partition: S13's contention verdict reads both two-
# and four-pane runs.
SHARED_PARTITION = (("S13/default", "S13/sustained-4"),)

FAKE_GIT = """#!/usr/bin/env bash
# Answers the ref step's Git calls; in `broken` mode the merge base cannot be found.
case "$1" in
  fetch) exit 0 ;;
  merge-base)
    if [ "$FAKE_GIT_MODE" = broken ]; then echo "fatal: no merge base" >&2; exit 1; fi
    echo merge-base-commit ;;
  *) echo "unexpected git $*" >&2; exit 2 ;;
esac
"""
PR_HEAD_SHA = "c" * 40


def pull_request_github(action, labels, label=None, run_id="70"):
    """A pull_request event's context: its action, the labels the PR carries and the label just added."""
    event = {"action": action, "pull_request": {"number": 1575, "labels": [{"name": name} for name in labels],
                                                "head": {"sha": PR_HEAD_SHA}, "base": {"ref": "main"}}}
    if label is not None:
        event["label"] = {"name": label}
    return {"github": {"event_name": "pull_request", "event": event, "run_id": run_id, "ref_name": "1575/merge",
                       "run_attempt": "1", "sha": "merge-commit", "workspace": "/w"}}


_CATALOGUE_ENTRY = re.compile(r'spec\(\s*"(?P<id>S[0-9]+)",\s*"[^"]*",\s*&\[(?P<variants>[^\]]*)\]', re.S)


def harness_catalogue():
    """Every `ID/variant` label the harness catalogue declares, read from the source `--list` prints."""
    source = SCENARIO_CATALOGUE.read_text(encoding="utf-8")
    labels = set()
    scenarios = set()
    for entry in _CATALOGUE_ENTRY.finditer(source):
        scenarios.add(entry["id"])
        labels.update(f"{entry['id']}/{variant}" for variant in re.findall(r'"([^"]+)"', entry["variants"]))
    # A format change that read nothing must fail here, not pass every membership test against an empty set.
    if len(scenarios) != 13:
        raise AssertionError(f"read {len(scenarios)} scenarios from {SCENARIO_CATALOGUE}, expected S1 to S13")
    return labels


_YAML_ENTRY = re.compile(r"(?P<key>[A-Za-z0-9_.-]+)\s*:(?:\s+(?P<value>.*))?$")


def _indent(line):
    """The number of leading spaces of a YAML line."""
    return len(line) - len(line.lstrip(" "))


def _strip_yaml_comment(text):
    """Drop a `#` comment that follows whitespace outside quotes."""
    quote = None
    for position, char in enumerate(text):
        if quote:
            if char == quote:
                quote = None
        elif char in "'\"" and (position == 0 or text[position - 1].isspace()):
            quote = char
        elif char == "#" and (position == 0 or text[position - 1].isspace()):
            return text[:position].rstrip()
    return text.strip()


def _flow_items(text):
    """Split a flow sequence's inside on commas outside quotes."""
    items, current, quote = [], "", None
    for char in text:
        if quote and char == quote:
            quote = None
        elif not quote and char in "'\"":
            quote = char
        if char == "," and not quote:
            items.append(current.strip())
            current = ""
        else:
            current += char
    if current.strip():
        items.append(current.strip())
    return items


def _yaml_scalar(text):
    """Decode a plain, quoted or flow-sequence scalar; plain scalars stay strings."""
    text = _strip_yaml_comment(text)
    if text.startswith('"'):
        return json.loads(text)
    if text.startswith("'"):
        return text[1:-1].replace("''", "'")
    if text.startswith("["):
        return [_yaml_scalar(item) for item in _flow_items(text[1:-1])]
    return text


class WorkflowYaml:
    """The YAML subset the workflows use: block mappings and sequences, plain, quoted and flow scalars, `|` and `>-`.

    PyYAML is not on every runner that runs these tests, and the supply-chain checker already confines the
    workflows to this directly auditable grammar; anything else raises instead of being guessed at.
    """

    def __init__(self, text):
        self.lines = text.splitlines()
        self.index = 0

    @classmethod
    def parse(cls, text):
        """Parse a whole document; a line left unread is an error."""
        reader = cls(text)
        document = reader.node(0)
        reader.skip_blank()
        if reader.index != len(reader.lines):
            raise ValueError(f"unparsed line {reader.index + 1}: {reader.lines[reader.index]!r}")
        return document

    def skip_blank(self):
        """Skip blank and comment lines between nodes (never inside a block scalar)."""
        while self.index < len(self.lines) and (not self.lines[self.index].strip()
                                                or self.lines[self.index].lstrip().startswith("#")):
            self.index += 1

    def node(self, minimum):
        """Read the mapping or sequence that starts at or deeper than `minimum`, or "" when there is none."""
        self.skip_blank()
        if self.index >= len(self.lines) or _indent(self.lines[self.index]) < minimum:
            return ""
        level = _indent(self.lines[self.index])
        text = self.lines[self.index].strip()
        return self.sequence(level) if text == "-" or text.startswith("- ") else self.mapping(level)

    def mapping(self, level):
        """Read `key: value` lines at exactly `level`."""
        result = {}
        while True:
            self.skip_blank()
            if self.index >= len(self.lines) or _indent(self.lines[self.index]) < level:
                return result
            line = self.lines[self.index]
            text = line.strip()
            match = _YAML_ENTRY.match(text)
            if _indent(line) > level or text.startswith("- ") or match is None:
                raise ValueError(f"line {self.index + 1} is not a mapping entry at indent {level}: {line!r}")
            self.index += 1
            key = match.group("key")
            if key in result:
                raise ValueError(f"duplicate key {key!r} at line {self.index}")
            result[key] = self.value(match.group("value") or "", level)

    def value(self, raw, level):
        """Read an entry's value: a block scalar, an inline scalar or a nested node."""
        raw = _strip_yaml_comment(raw)
        if raw in ("|", "|-", ">", ">-"):
            return self.block(raw, level)
        if raw:
            return _yaml_scalar(raw)
        return self.node(level + 1)

    def sequence(self, level):
        """Read `- item` lines at exactly `level`; an item whose line holds a key is a mapping at that key's column."""
        items = []
        while True:
            self.skip_blank()
            if self.index >= len(self.lines) or _indent(self.lines[self.index]) < level:
                return items
            line = self.lines[self.index]
            text = line.strip()
            if _indent(line) > level:
                raise ValueError(f"line {self.index + 1} is deeper than its sequence: {line!r}")
            if not (text == "-" or text.startswith("- ")):
                return items
            rest = text[1:].lstrip()
            column = _indent(line) + len(text) - len(rest)
            if not rest:
                self.index += 1
                items.append(self.node(level + 1))
            elif _YAML_ENTRY.match(rest) and not rest.startswith(("'", '"')):
                # The mapping's first key shares the dash's line: re-read the line as that key at its column.
                self.lines[self.index] = " " * column + rest
                items.append(self.mapping(column))
            else:
                self.index += 1
                items.append(_yaml_scalar(rest))

    def block(self, style, level):
        """Read a literal (`|`) or folded (`>`) block deeper than `level`; `-` drops the final newline."""
        collected = []
        while self.index < len(self.lines):
            line = self.lines[self.index]
            if line.strip() and _indent(line) <= level:
                break
            collected.append(line)
            self.index += 1
        while collected and not collected[-1].strip():
            collected.pop()
        if not collected:
            return ""
        content = min(_indent(line) for line in collected if line.strip())
        body = [line[content:] if line.strip() else "" for line in collected]
        ending = "" if style.endswith("-") else "\n"
        if style.startswith("|"):
            return "\n".join(body) + ending
        return " ".join(line.strip() for line in body if line.strip()) + ending


def load_perf_workflow():
    """perf.yml, parsed."""
    return WorkflowYaml.parse(PERF_WORKFLOW.read_text(encoding="utf-8"))
