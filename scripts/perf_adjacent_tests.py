"""Offline checks for measuring a selected first-parent edge with the PR checkout's harness."""

from __future__ import annotations

import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

import gate_test_fixture
import perf_adjacent
import perf_arguments
import perf_build_policy
import perf_driver
import perf_focus_tests
import perf_harness_sources
import perf_home_tests
import perf_pane_matrix
import perf_settings
import perf_watcher_tests
import perf_shards


class AdjacentTests(unittest.TestCase):
    repository = "example/terminal"
    digest = "a0" * 32

    @classmethod
    def git(cls, *args):
        return gate_test_fixture.git(cls.root, *args).stdout.decode().strip()

    @classmethod
    def setUpClass(cls):
        # Keep any enclosing checkout, index, hooks and signing settings out of this real Git graph.
        environment = {key: value for key, value in os.environ.items() if not key.upper().startswith("GIT_")}
        environment.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", GIT_AUTHOR_NAME="Fixture",
                           GIT_AUTHOR_EMAIL="fixture@example.invalid", GIT_COMMITTER_NAME="Fixture",
                           GIT_COMMITTER_EMAIL="fixture@example.invalid")
        isolated = mock.patch.dict(os.environ, environment, clear=True)
        isolated.start()
        cls.addClassCleanup(isolated.stop)
        directory = tempfile.TemporaryDirectory()
        cls.addClassCleanup(directory.cleanup)
        cls.root = Path(directory.name)
        cls.git("init", "-q", "--object-format=sha1")
        tree = cls.git("write-tree")

        def commit(message, *parents):
            return cls.git("commit-tree", tree, "-m", message, *(arg for parent in parents for arg in ("-p", parent)))

        # The side branch is a real ancestor of HEAD but was never a reviewed first-parent edge.
        cls.older = commit("older")
        cls.release = commit("release", cls.older)
        cls.child = commit("child", cls.release)
        cls.side = commit("side", cls.release)
        cls.merge = commit("merge", cls.child, cls.side)
        cls.head = commit("campaign", cls.merge)
        cls.git("update-ref", "HEAD", cls.head)
        cls.git("tag", "-a", "v1.5.8", "-m", "release", cls.release)

    def setUp(self):
        self.selector = f"perf-adjacent: {self.head} {self.release} {self.child}"
        self.pull = {"number": 7, "body": f"Description\r\n{self.selector}\r\nMore text",
                     "head": {"repo": {"full_name": self.repository}, "sha": self.head},
                     "base": {"repo": {"full_name": self.repository}}, "labels": [{"name": "perf-adjacent"}]}
        self.event = {"action": "labeled", "number": 7, "label": {"name": "perf-adjacent"}, "pull_request": self.pull}

    def plan(self, *, ref="refs/pull/7/merge", event_name="pull_request", digest=None):
        with mock.patch.object(perf_pane_matrix, "BASE_SHA", self.release):
            return perf_adjacent.plan(self.event, event_name=event_name, repository=self.repository, ref=ref,
                                      root=self.root, harness_hash=self.digest if digest is None else digest)

    def test_shard_arguments_and_reports_identify_the_exact_measurement(self):
        plan = self.plan()
        out = self.root / "report"
        for shard in plan["shards"]:
            platform, partition = shard["platform"], shard["partition"]
            args = perf_adjacent.shard_args(plan, platform, partition, out)
            plain = perf_arguments.parse_args(["--base", self.release, "--head", self.child,
                                               *shard["selection"].split(), "--out", str(out)])
            self.assertNotIn("adjacent", vars(plain))
            self.assertEqual({key: value for key, value in vars(args).items() if key != "adjacent"}, vars(plain))
            ordinary = perf_build_policy.comparison_command(plain)
            self.assertTrue(ordinary.startswith(f"python3 scripts/perf-compare.py --base {self.release} --head {self.child} "))
            report = perf_build_policy.comparison_command(args)
            self.assertNotIn("scripts/perf-compare.py", report)
            self.assertIn(ordinary.partition("perf-compare.py ")[2], report)
            for field in ("adjacent", platform, partition, self.head, self.digest):
                self.assertIn(field, report)
        with self.assertRaises(ValueError):
            perf_adjacent.shard_args(plan, "Linux", "full-1", out)
        with self.assertRaises(ValueError):
            perf_adjacent.shard_args(dict(plan, shards=plan["shards"] * 2), "Windows", "full-1", out)

    def make_trees(self):
        # Different feature declarations, sources and harness files expose an accidental production overlay.
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        roots = {side: Path(temporary.name) / side for side in ("base", "head", "campaign")}
        features = {"base": "base-only", "head": "perf-frame-texture", "campaign": "perf-hook-checkpoint-memory"}
        methods = {"base": "base_only", "head": "head_only", "campaign": "__perf_checkpoint_memory"}
        self.prefixes = {}
        for side, root in roots.items():
            source = root / perf_harness_sources.APP_SOURCE_DIRECTORY / "lib.rs"
            source.parent.mkdir(parents=True)
            source.write_bytes(f"impl App {{\n    pub fn {methods[side]}(&self) {{}}\n}}\n".encode())
            self.prefixes[side] = (perf_home_tests.BASE_MANIFEST + f"\n[features]\n{features[side]} = []\n\n").encode()
            entries = perf_home_tests.HARNESS_TABLES.replace("test = true", "test = false") if side == "head" else perf_home_tests.HARNESS_TABLES
            (root / perf_settings.APP_MANIFEST).write_bytes(self.prefixes[side] + entries.encode())
            directory = root / perf_settings.HARNESS_DIRECTORY
            directory.mkdir(parents=True)
            (directory / "main.rs").write_bytes(side.encode())
        perf_watcher_tests.write_atlas_retry_api(roots["head"])
        self.campaign = roots.pop("campaign")
        self.trees = roots
        self.worktrees = mock.Mock()
        self.worktrees.create.side_effect = lambda side, commit: roots[side]
        digest = perf_harness_sources.tree_harness_hash(self.campaign)
        self.args = perf_adjacent.shard_args(self.plan(digest=digest), "macOS", "full-1", self.root / "report")

    def prepare(self, args, overrides=None):
        def host_run(argv):
            ref = argv[-1].partition("^")[0]
            resolved = (overrides or {}).get(ref, self.head if ref == "HEAD" else ref)
            return perf_focus_tests.command(argv, resolved + "\n")

        with mock.patch.object(perf_settings, "ROOT", self.campaign):
            return perf_driver.prepare_trees(args, self.worktrees, host_run)

    def test_both_refs_get_campaign_examples_but_keep_their_own_capabilities(self):
        self.make_trees()
        table = perf_settings.load_gate().HARNESS_API_CFGS

        def decisions():
            features = {side: perf_harness_sources.tree_features(tree) for side, tree in self.trees.items()}
            sources = {(side, file.relative_to(tree)): file.read_bytes() for side, tree in self.trees.items()
                       for file in tree.rglob("*.rs") if "src" in file.parts}
            return features, perf_harness_sources.harness_cfg_decision(self.trees, table), sources

        before = decisions()
        self.assertEqual(before[0], {"base": (), "head": ("perf-frame-texture",)})
        self.assertEqual(perf_harness_sources.tree_features(self.campaign), ("perf-hook-checkpoint-memory",))
        self.assertEqual(before[1], ((), {"base": (), "head": ("perf_atlas_retry_api",)}))
        shas, trees, digest = self.prepare(self.args)
        self.assertEqual(shas, {"base": self.release, "head": self.child})
        self.assertEqual(before, decisions())
        self.assertEqual(digest, perf_harness_sources.tree_harness_hash(self.campaign))
        for side, tree in trees.items():
            self.assertEqual(perf_harness_sources.tree_harness_hash(tree), digest)
            self.assertEqual((tree / perf_settings.APP_MANIFEST).read_bytes(),
                             self.prefixes[side] + perf_home_tests.HARNESS_TABLES.encode())
            self.assertEqual((tree / perf_settings.HARNESS_DIRECTORY / "main.rs").read_bytes(), b"campaign")

    def test_ordinary_invocation_uses_only_the_child_harness(self):
        self.make_trees()
        ordinary = perf_arguments.parse_args(["--base", self.release, "--head", self.child])
        child_hash = perf_harness_sources.tree_harness_hash(self.trees["head"])
        self.assertNotEqual(child_hash, perf_harness_sources.tree_harness_hash(self.campaign))
        self.assertEqual(self.prepare(ordinary)[2], child_hash)
        self.assertEqual(perf_harness_sources.tree_harness_hash(self.trees["base"]), child_hash)

    def test_mismatched_arguments_resolutions_or_campaign_abort_before_worktree_creation(self):
        self.make_trees()
        for key in ("base", "head"):
            with mock.patch.object(self.args, key, self.side), self.assertRaises(ValueError):
                self.prepare(self.args)
        for ref in (self.release, self.child, "HEAD"):
            with self.subTest(ref=ref), self.assertRaises(ValueError):
                self.prepare(self.args, {ref: self.side})
        (self.campaign / perf_settings.HARNESS_DIRECTORY / "main.rs").write_bytes(b"unexpected")
        with self.assertRaises(ValueError):
            self.prepare(self.args)
        self.worktrees.create.assert_not_called()

    def test_equal_but_wrong_overlays_are_not_the_campaign(self):
        self.make_trees()
        original = perf_harness_sources.overlay_harness

        def corrupt(source, target):
            original(source, target)
            (target / perf_settings.HARNESS_DIRECTORY / "main.rs").write_bytes(b"wrong")

        with mock.patch.object(perf_harness_sources, "overlay_harness", side_effect=corrupt), self.assertRaises(ValueError):
            self.prepare(self.args)
        self.assertEqual(perf_harness_sources.tree_harness_hash(self.trees["base"]),
                         perf_harness_sources.tree_harness_hash(self.trees["head"]))

    def test_release_edge_and_every_full_partition_are_bound_to_the_campaign(self):
        plan = self.plan()
        self.assertEqual((plan["campaign"], plan["parent"], plan["candidate"], plan["harness_hash"]),
                         (self.head, self.release, self.child, self.digest))
        expected = []
        for platform, runner in (("macOS", "macos-15"), ("Windows", "windows-latest")):
            for job in perf_shards.matrix(perf_shards.load_profiles()["full"], platform):
                expected.append(dict(job, runner=runner, selection="--require-base --short " + job["selection"]))
        expected.append(dict(platform="Linux", runner="ubuntu-latest", partition="full-software",
                             selection="--require-base --short --runs 2 --scenario S2 S3 S7"))
        self.assertEqual(len(expected), 7)
        # Only the isolated macOS S2 control shard adds launch and foreground typing during spawn.
        control, = [job for job in expected if job["platform"] == "macOS" and "S2" in job["selection"].split()]
        self.assertEqual(control["partition"], "full-2")
        control["selection"] += " --scenario S1/startup S2/spawn --laps-scenario S1/startup --laps-runs 2 --alloc"
        self.assertEqual(plan["shards"], expected)

    def test_merge_first_parent_and_campaign_tip_are_valid_candidates(self):
        for parent, child in ((self.child, self.merge), (self.merge, self.head)):
            self.pull["body"] = f"perf-adjacent: {self.head} {parent} {child}"
            self.assertEqual(self.plan()["candidate"], child)

    def test_side_parent_skipped_edge_reverse_and_out_of_range_are_not_reviewed(self):
        for parent, child in ((self.release, self.side), (self.side, self.merge), (self.child, self.head),
                              (self.head, self.merge), (self.older, self.release), (self.child, self.child),
                              (self.release, "1" * 40)):
            self.pull["body"] = f"perf-adjacent: {self.head} {parent} {child}"
            with self.subTest(parent=parent, child=child), self.assertRaises(ValueError):
                self.plan()

    def test_release_reachable_only_via_second_parent_is_not_a_baseline(self):
        # Even a valid edge above the merge is out of scope when the chain misses the release.
        with mock.patch.object(self, "release", self.side):
            self.git("tag", "-f", "v1.5.8", self.side)
            try:
                self.pull["body"] = f"perf-adjacent: {self.head} {self.merge} {self.head}"
                with self.assertRaises(ValueError):
                    self.plan()
            finally:
                self.git("tag", "-f", "v1.5.8", type(self).release)

    def test_moved_tag_shallow_and_stale_checkout_fail_closed(self):
        self.git("tag", "-f", "v1.5.8", self.child)
        try:
            with self.assertRaises(ValueError):
                self.plan()
        finally:
            self.git("tag", "-f", "v1.5.8", self.release)
        shallow = self.root / ".git" / "shallow"
        shallow.write_bytes((self.older + "\n").encode())
        try:
            with self.assertRaises(ValueError):
                self.plan()
        finally:
            shallow.unlink()
        self.pull["head"]["sha"] = self.merge
        self.pull["body"] = self.selector.replace(self.head, self.merge)
        with self.assertRaises(ValueError):
            self.plan()

    def test_one_literal_selector_with_full_ids_and_only_lf_or_crlf(self):
        for body in (None, "", self.selector + "\n" + self.selector, self.selector + "\nperf-adjacent: bad",
                     self.selector + "\n  perf-adjacent: bad", "text " + self.selector, "text\r" + self.selector,
                     self.selector[:-1], self.selector + " ", self.selector.upper(), self.selector.replace(self.head, self.side),
                     self.selector.replace(self.child, "HEAD"), self.selector.replace(self.release, "--all")):
            self.pull["body"] = body
            with self.subTest(body=body), self.assertRaises(ValueError):
                self.plan()

    def test_event_must_bind_both_repositories_label_numbers_ref_and_digest(self):
        for data, changes in ((self.event, {"action": "synchronize"}), (self.event, {"number": 8}),
                              (self.event, {"number": True}), (self.pull, {"number": 0}),
                              (self.pull, {"labels": []}), (self.event["label"], {"name": "perf-full"}),
                              (self.pull["head"], {"repo": None}), (self.pull["base"], {"repo": {"full_name": "fork/app"}}),
                              (self.pull["head"]["repo"], {"full_name": "fork/app"})):
            with self.subTest(changes=changes), mock.patch.dict(data, changes), self.assertRaises(ValueError):
                self.plan()
        for options in ({"ref": "refs/pull/7/head"}, {"event_name": "pull_request_target"}, {"digest": "abc"}):
            with self.subTest(options=options), self.assertRaises(ValueError):
                self.plan(**options)
