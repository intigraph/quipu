#!/usr/bin/env python3
"""Offline controls: the release PR is armed only at the head this run pushed."""
import contextlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import patch

import yaml

sys.path.insert(0, str(Path(__file__).resolve().parent))
import arm_release_pr as arming  # noqa: E402
from artifact_provider import GitHubForge  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
OLD, NEW = "a" * 40, "b" * 40


class FakeGh:
    def __init__(self, heads):
        self.heads = list(heads)
        self.calls = []

    def __call__(self, *args):
        self.calls.append(args)
        if args[:3] == ("gh", "pr", "view"):
            head = self.heads.pop(0) if len(self.heads) > 1 else self.heads[0]
            return json.dumps({"headRefOid": head})
        if args[:3] == ("gh", "pr", "merge"):
            return ""
        raise AssertionError(f"unexpected call {args}")

    def merges(self):
        return [call for call in self.calls if call[:3] == ("gh", "pr", "merge")]


class ArmTests(unittest.TestCase):
    def test_push_that_changes_head_arms_new_oid_never_old(self):
        fake = FakeGh([OLD, OLD, NEW])
        sleeps = []
        head = arming.arm("release-plz-x", NEW, GitHubForge(fake), sleep=sleeps.append)
        self.assertEqual(head, NEW)
        self.assertEqual(fake.merges(), [("gh", "pr", "merge", "release-plz-x", "--auto",
                                          "--squash", "--match-head-commit", NEW)])
        self.assertNotIn(OLD, [arg for call in fake.merges() for arg in call])
        self.assertEqual(len(sleeps), 2)

    def test_unchanged_head_arms_without_waiting(self):
        fake = FakeGh([NEW])
        sleeps = []
        self.assertEqual(arming.arm("b", NEW, GitHubForge(fake), sleep=sleeps.append), NEW)
        self.assertEqual(sleeps, [])

    def test_head_that_never_converges_refuses_to_arm(self):
        fake = FakeGh([OLD])
        with self.assertRaises(RuntimeError):
            arming.arm("b", NEW, GitHubForge(fake), sleep=lambda _: None, attempts=3)
        self.assertEqual(fake.merges(), [])

    def test_usage_requires_full_sha(self):
        self.assertEqual(arming.main(["arm", "b", "abc"]), 2)
        # Forty characters that are not a lowercase hex oid are refused too.
        self.assertEqual(arming.main(["arm", "b", "z" * 40]), 2)
        self.assertEqual(arming.main(["arm", "b", "B" * 40]), 2)

    def test_workflow_arms_through_the_head_check(self):
        workflow = yaml.safe_load((ROOT / ".github/workflows/release-pr-daily.yml").read_text())
        steps = workflow["jobs"]["release-pr"]["steps"]
        script = next(step["run"] for step in steps
                      if step.get("name", "").startswith("Correct the release PR"))
        self.assertIn('python3 scripts/arm_release_pr.py "$BR" "$HEAD"', script)
        self.assertNotIn("gh pr merge", script)

    def invoke(self, results, provider=None):
        """Run main with every subprocess replaced; no command can reach a forge."""
        env = {k: v for k, v in os.environ.items() if k != "FORGE_PROVIDER"}
        if provider is not None:
            env["FORGE_PROVIDER"] = provider
        out, err = io.StringIO(), io.StringIO()
        with patch.dict(os.environ, env, clear=True), \
                patch.object(subprocess, "run", side_effect=results) as run, \
                patch.object(subprocess, "Popen", side_effect=AssertionError("live command")), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = arming.main(["arm", "release-plz-x", NEW])
        return code, [list(call.args[0]) for call in run.call_args_list], out.getvalue(), err.getvalue()

    VIEW = ["gh", "pr", "view", "release-plz-x", "--json", "headRefOid"]
    MERGE = ["gh", "pr", "merge", "release-plz-x", "--auto", "--squash", "--match-head-commit", NEW]

    @staticmethod
    def result(stdout="", code=0, stderr=""):
        return subprocess.CompletedProcess([], code, stdout, stderr)

    def test_exact_commands_for_default_and_named_provider(self):
        for provider in (None, "github"):
            with self.subTest(provider=provider):
                code, calls, out, _ = self.invoke(
                    [self.result(json.dumps({"headRefOid": NEW})), self.result()], provider)
                self.assertEqual((code, calls), (0, [self.VIEW, self.MERGE]))
                self.assertEqual(out, f"Armed auto-merge for release-plz-x at {NEW}.\n")

    def test_foreign_head_is_rejected_without_a_merge_command(self):
        with patch.object(arming.arm, "__defaults__", (lambda _: None, 3, 0)):
            code, calls, _, err = self.invoke([self.result(json.dumps({"headRefOid": OLD}))] * 3)
        self.assertEqual((code, calls), (1, [self.VIEW] * 3))
        self.assertEqual(err, f"::error::PR head for release-plz-x is {OLD}, not the pushed {NEW}; "
                              "refusing to arm a head this run did not produce\n")

    def test_command_failures_keep_their_verdict_and_message(self):
        failed = self.result(code=1, stderr="denied\n")
        for results, command in (([failed], self.VIEW),
                                 ([self.result(json.dumps({"headRefOid": NEW})), failed], self.MERGE)):
            with self.subTest(command=command[2]):
                code, calls, _, err = self.invoke(results)
                self.assertEqual((code, calls[-1], len(calls)), (1, command, len(results)))
                self.assertEqual(err, f"::error::{' '.join(command)} failed: denied\n")

    def test_unknown_provider_refuses_before_any_command(self):
        for provider in ("forgejo", "gitlab", "GitHub", ""):
            with self.subTest(provider=provider):
                code, calls, out, err = self.invoke(AssertionError("live command"), provider)
                self.assertEqual((code, calls, out), (2, [], ""))
                self.assertIn(f"unknown forge provider {provider!r}", err)


if __name__ == "__main__":
    unittest.main()
