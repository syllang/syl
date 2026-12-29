from __future__ import annotations

import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch


MODULE_PATH = Path(__file__).resolve().parents[1] / "scripts" / "validate_commit_scope.py"
SPEC = importlib.util.spec_from_file_location("validate_commit_scope", MODULE_PATH)
if SPEC is None or SPEC.loader is None:
    raise RuntimeError(f"failed to load module from {MODULE_PATH}")
MODULE = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = MODULE
SPEC.loader.exec_module(MODULE)


def make_policy(repo: Path = Path(".")) -> object:
    return MODULE.ScopePolicy(
        repo,
        {
            "forbidden_scopes": [".", "workspace", "repo"],
            "scope_expression": {
                "separator": "+",
                "max_members": 3,
            },
            "selection_policy": {
                "prefer_atomic_over_composite": True,
                "prefer_explicit_combinations_when_member_count_lte": 3,
                "reject_broader_covering_scope_when_narrower_exists": True,
            },
            "atomic_scopes": {
                "core": {
                    "kind": "path",
                    "paths": ["src/core"],
                },
                "docs": {
                    "kind": "path",
                    "paths": ["docs"],
                },
            },
            "composite_scopes": {
                "product": {
                    "kind": "domain",
                    "tier": "tight",
                    "members": ["core", "docs"],
                }
            },
        },
    )


class ValidateCommitScopeTests(unittest.TestCase):
    def test_non_breaking_commit_rejects_out_of_scope_paths(self) -> None:
        policy = make_policy()

        with self.assertRaises(MODULE.ValidationError):
            MODULE.validate_header(
                policy,
                "feat(core): update module and docs",
                ["src/core/main.rs", "docs/guide.md"],
            )

    def test_breaking_commit_allows_supporting_out_of_scope_paths(self) -> None:
        policy = make_policy()

        MODULE.validate_header(
            policy,
            "feat(core)!: rename public API and docs",
            ["src/core/main.rs", "docs/guide.md"],
        )

    def test_breaking_commit_requires_at_least_one_in_scope_path(self) -> None:
        policy = make_policy()

        with self.assertRaises(MODULE.ValidationError):
            MODULE.validate_header(
                policy,
                "feat(core)!: rewrite docs only",
                ["docs/guide.md"],
            )

    def test_breaking_commit_still_requires_narrowest_scope(self) -> None:
        policy = make_policy()

        with self.assertRaises(MODULE.ValidationError):
            MODULE.validate_header(
                policy,
                "feat(product)!: rename public API and docs",
                ["src/core/main.rs", "docs/guide.md"],
            )

    def test_header_only_validation_allows_valid_scope_without_changed_paths(self) -> None:
        policy = make_policy()

        MODULE.validate_header(policy, "chore(product): prepare squash merge title", [])


REPOSITORY = "syllang/syl"


def merged_pull(commit, head, number=7):
    return {
        "number": number,
        "base": {"repo": {"full_name": REPOSITORY}, "ref": "main"},
        "merged_at": "2026-01-01T00:00:00Z",
        "merge_commit_sha": commit,
        "head": {"sha": head},
    }


class PushScopeReplayTests(unittest.TestCase):
    def git(self, *args):
        return MODULE.run_git(*args, cwd=self.repo).stdout.strip()

    def commit(self, subject, parent=None, path=None):
        if path:
            target = self.repo / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(subject, encoding="utf-8")
            self.git("add", path)
        parents = ["-p", parent] if parent else []
        return self.git("commit-tree", self.git("write-tree"), "-m", subject, *parents)

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.repo = Path(tmp.name)
        self.policy = make_policy(self.repo)
        self.git("init", "-q")
        self.git("config", "user.email", "test@example.org")
        self.git("config", "user.name", "Scope Test")
        self.git("remote", "add", "origin", ".")
        self.base = self.commit("chore(core): initial")
        self.first = self.commit("feat(core): implement", self.base, "src/core/code")
        self.head = self.commit("docs(docs): explain", self.first, "docs/guide")
        self.git("update-ref", "refs/pull/7/head", self.head)
        self.squash = self.commit("feat(core): implement and explain (#7)", self.base)
        self.pull = merged_pull(self.squash, self.head)

    def push(self, tip, pulls):
        with patch.object(MODULE, "associated_pulls", return_value=pulls) as lookup:
            MODULE.validate_push(self.policy, f"{self.base}..{tip}", REPOSITORY)
            return lookup.call_count

    def test_merged_history(self):
        with self.assertRaises(MODULE.ValidationError):
            MODULE.validate_commit(self.policy, self.squash)
        unrelated = dict(self.pull, merge_commit_sha=self.first)
        self.assertEqual(self.push(self.squash, [unrelated, self.pull]), 1)

        fixtures = os.environ.get("SYL_SCOPE_FIXTURES")
        if not fixtures:
            return
        repo = MODULE_PATH.parents[1]
        policy = MODULE.load_policy(repo)
        history = json.loads((Path(fixtures) / "merges.json").read_text())["syl"]
        associations = json.loads((Path(fixtures) / "associations.json").read_text())
        pulls = {
            row["sha"]: [
                {
                    **pr,
                    "base": {"repo": {"full_name": pr["repo"]}, "ref": pr["base"]},
                    "head": {"sha": pr["head"]},
                }
                for pr in row["associated"]
            ]
            for row in associations
        }
        heads = {row["number"]: row["live_pull_ref"] for row in associations}
        strict = verified = 0
        for row in history:
            sha = row["merge"]
            with (
                self.subTest(pr=row["number"]),
                patch.object(MODULE, "associated_pulls", return_value=pulls[sha]),
                patch.object(MODULE, "fetch_pull_head", side_effect=lambda repo, n: heads[n]) as fetch,
            ):
                try:
                    MODULE.validate_commit(policy, sha)
                except MODULE.ValidationError:
                    expected_fetches = 1
                else:
                    expected_fetches = 0
                MODULE.validate_push(policy, f"{row['pre_merge_parent']}..{sha}", REPOSITORY)
                self.assertEqual(fetch.call_count, expected_fetches)
                verified += fetch.call_count
                strict += 1 - fetch.call_count
        self.assertEqual((len(history), strict, verified), (30, 1, 29))
        print(
            f"\nhistory={len(history)} accepted={strict + verified} strict={strict} "
            f"verified_squash={verified} rejected=0",
            flush=True,
        )

    def test_merge_after_main_advanced_and_paginated_metadata(self):
        self.git("read-tree", self.base)
        parent = self.commit("docs(docs): new file", self.base, "docs/new")
        self.git("read-tree", self.head)
        self.git("add", "docs/new")
        tip = self.commit("feat(core): implement", parent)
        pages = [[self.pull], [merged_pull(tip, self.head)]]
        with patch.object(subprocess, "check_output", return_value=json.dumps(pages)) as gh:
            MODULE.validate_push(self.policy, f"{self.base}..{tip}", REPOSITORY)
        gh.assert_called_once()
        self.assertIn("--paginate", gh.call_args.args[0])
        self.assertIn(f"repos/{REPOSITORY}/commits/{tip}/pulls", gh.call_args.args[0])

    def test_direct_commit_and_invalid_title_do_not_query_github(self):
        self.assertEqual(self.push(self.head, []), 0)
        for title in ["missing scope (#7)", "feat(unknown): invalid scope (#7)"]:
            commit = self.commit(title, self.base)
            with patch.object(MODULE, "associated_pulls") as lookup:
                with self.assertRaises(MODULE.ValidationError):
                    MODULE.validate_push(self.policy, f"{self.base}..{commit}", REPOSITORY)
                lookup.assert_not_called()

    def test_rejects_missing_ambiguous_or_mismatched_associations(self):
        base = self.pull["base"]
        for pulls in [
            [],
            [self.pull, self.pull],
            [dict(self.pull, base=dict(base, ref="other"))],
            [dict(self.pull, base=dict(base, repo={"full_name": "other/repo"}))],
            [dict(self.pull, merge_commit_sha=self.first)],
            [dict(self.pull, merged_at=None)],
            [dict(self.pull, head={"sha": self.first})],
            [dict(self.pull, number=8)],
        ]:
            with self.subTest(pulls=pulls), self.assertRaises(MODULE.ValidationError):
                self.push(self.squash, pulls)

    def test_lookup_failure_retains_scope_error(self):
        with patch.object(MODULE, "associated_pulls", side_effect=subprocess.CalledProcessError(1, "gh")):
            with self.assertRaisesRegex(MODULE.ValidationError, "does not cover all changed paths"):
                MODULE.validate_push(self.policy, f"{self.base}..{self.squash}", REPOSITORY)

    def test_rejects_different_tree_and_conflict(self):
        extra = self.commit("feat(core): extra file", self.base, "docs/extra")
        with self.assertRaisesRegex(MODULE.ValidationError, "tree"):
            self.push(extra, [merged_pull(extra, self.head)])
        self.git("read-tree", self.base)
        parent = self.commit("docs(docs): diverge", self.base, "docs/guide")
        self.git("read-tree", self.head)
        conflict = self.commit("feat(core): resolves conflict", parent, "docs/extra")
        with self.assertRaisesRegex(MODULE.ValidationError, "merge-tree"):
            self.push(conflict, [merged_pull(conflict, self.head)])

    def test_rejects_invalid_source_commit_and_mixed_push(self):
        invalid = self.commit("fix(core): touches docs", self.first)
        self.git("update-ref", "refs/pull/7/head", invalid)
        with self.assertRaisesRegex(MODULE.ValidationError, invalid):
            self.push(self.squash, [merged_pull(self.squash, invalid)])
        self.git("update-ref", "refs/pull/7/head", self.head)
        bad = self.commit("fix(core): unrelated (#7)", self.squash, "docs/extra")
        with self.assertRaisesRegex(MODULE.ValidationError, bad):
            self.push(bad, [self.pull])


if __name__ == "__main__":
    unittest.main()
