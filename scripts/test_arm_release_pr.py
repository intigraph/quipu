#!/usr/bin/env python3
"""Offline controls: the release PR is armed only at the head this run pushed."""
import json
from pathlib import Path
import sys
import unittest

import yaml

sys.path.insert(0, str(Path(__file__).resolve().parent))
import arm_release_pr as arming  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
OLD, NEW = "a" * 40, "b" * 40


class FakeGh:
    def __init__(self, heads):
        self.heads = list(heads)
        self.calls = []

    def __call__(self, *args):
        self.calls.append(args)
        if args[:2] == ("pr", "view"):
            head = self.heads.pop(0) if len(self.heads) > 1 else self.heads[0]
            return json.dumps({"headRefOid": head})
        if args[:2] == ("pr", "merge"):
            return ""
        raise AssertionError(f"unexpected gh call {args}")

    def merges(self):
        return [call for call in self.calls if call[:2] == ("pr", "merge")]


class ArmTests(unittest.TestCase):
    def test_push_that_changes_head_arms_new_oid_never_old(self):
        fake = FakeGh([OLD, OLD, NEW])
        sleeps = []
        head = arming.arm("release-plz-x", NEW, run=fake, sleep=sleeps.append)
        self.assertEqual(head, NEW)
        self.assertEqual(fake.merges(), [("pr", "merge", "release-plz-x", "--auto", "--squash",
                                          "--match-head-commit", NEW)])
        self.assertNotIn(OLD, [arg for call in fake.merges() for arg in call])
        self.assertEqual(len(sleeps), 2)

    def test_unchanged_head_arms_without_waiting(self):
        fake = FakeGh([NEW])
        sleeps = []
        self.assertEqual(arming.arm("b", NEW, run=fake, sleep=sleeps.append), NEW)
        self.assertEqual(sleeps, [])

    def test_head_that_never_converges_refuses_to_arm(self):
        fake = FakeGh([OLD])
        with self.assertRaises(RuntimeError):
            arming.arm("b", NEW, run=fake, sleep=lambda _: None, attempts=3)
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


if __name__ == "__main__":
    unittest.main()
