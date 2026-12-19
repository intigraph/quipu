#!/usr/bin/env python3
"""Offline refresh policy controls, including the workflow entry points."""

import os
from pathlib import Path
import tempfile
import unittest
from datetime import datetime, timedelta, timezone
from unittest.mock import patch

import yaml
import release_pr_refresh as policy


class RefreshTests(unittest.TestCase):
    def setUp(self):
        self.now = datetime.now(timezone.utc)
        self.pr = {"headRefName": "release-plz-test", "headRefOid": "a" * 40,
                   "number": 7, "isCrossRepository": False, "autoMergeRequest": {}}

    def test_armed_required_pending_or_green_protected_at_bounds(self):
        for buckets in (["pending"], ["pass"], ["pass", "pending", "skipping"]):
            self.assertFalse(policy.decide(self.pr, 20, self.now - timedelta(hours=24),
                                           buckets, self.now))

    def test_refresh_past_either_bound(self):
        for behind, age in ((21, 1), (0, 24.01)):
            self.assertTrue(policy.decide(self.pr, behind, self.now - timedelta(hours=age),
                                          ["pending"], self.now))

    def test_failed_or_unarmed_can_refresh(self):
        self.assertTrue(policy.decide(self.pr, 0, self.now, ["fail"], self.now))
        self.assertTrue(policy.decide({**self.pr, "autoMergeRequest": None}, 0,
                                      self.now, ["pass"], self.now))

    def test_armed_stale_freshness_refreshes(self):
        for buckets in (["pass"], ["pending"]):
            self.assertTrue(policy.decide(self.pr, 0, self.now, buckets, self.now, ["fail"]))
            self.assertTrue(policy.decide(self.pr, 0, self.now, buckets, self.now,
                                          ["pass", "fail"]))

    def test_armed_fresh_pending_or_absent_freshness_protected(self):
        for freshness in (["pass"], ["pending"], [], ()):
            self.assertFalse(policy.decide(self.pr, 0, self.now, ["pass"], self.now,
                                           freshness))
        self.assertTrue(policy.decide({**self.pr, "autoMergeRequest": None}, 0,
                                      self.now, ["pass"], self.now, ["pass"]))

    def test_freshness_matched_by_check_or_workflow_name(self):
        checks = [{"name": "Release PR freshness", "bucket": "fail"},
                  {"name": "Check release PR freshness", "workflow": "Release PR freshness",
                   "bucket": "pass"},
                  {"name": "Tests", "workflow": "CI", "bucket": "fail"}]
        self.assertEqual(policy.freshness_buckets(checks), ["fail", "pass"])
        self.assertEqual(policy.freshness_buckets(None), [])

    def test_missing_required_set_is_unknown(self):
        with self.assertRaises(ValueError):
            policy.decide(self.pr, 0, self.now, [], self.now)

    def run_policy(self, event, responses):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "output"
            with patch.dict(os.environ, {"GITHUB_EVENT_NAME": event,
                                         "GITHUB_OUTPUT": str(output),
                                         "GITHUB_REPOSITORY": "example/project"}), \
                    patch.object(policy, "gh", side_effect=responses) as gh:
                policy.main()
            return output.read_text(), gh.call_args_list

    def responses(self, age=1, behind=0):
        return [[self.pr], {"ahead_by": behind},
                {"commit": {"committer": {"date": (self.now - timedelta(hours=age)).isoformat()}}},
                [{"bucket": "pending"}], [], {"headRefOid": self.pr["headRefOid"]}]

    def test_main_push_never_reads_or_refreshes(self):
        output, calls = self.run_policy("push", [])
        self.assertEqual(output, "refresh=false\n")
        self.assertEqual(calls, [])

    def test_schedule_and_dispatch_share_protection(self):
        for event in ("schedule", "workflow_dispatch"):
            output, calls = self.run_policy(event, self.responses())
            self.assertEqual(output, "refresh=false\n")
            self.assertIn("--required", calls[3].args)
            output, _ = self.run_policy(event, self.responses(behind=21))
            self.assertEqual(output, "refresh=true\n")
            output, _ = self.run_policy(event, self.responses(age=25))
            self.assertEqual(output, "refresh=true\n")
            stale = self.responses()
            stale[4] = [{"name": "Release PR freshness", "bucket": "fail"}]
            output, calls = self.run_policy(event, stale)
            self.assertEqual(output, "refresh=true\n")
            self.assertNotIn("--required", calls[4].args)
            for bucket in ("pass", "pending"):
                fresh = self.responses()
                fresh[4] = [{"name": "Release PR freshness", "bucket": bucket}]
                self.assertEqual(self.run_policy(event, fresh)[0], "refresh=false\n")
        # A refreshed head resets age; PR creation age never enters the policy.
        output, _ = self.run_policy("schedule", self.responses(age=0))
        self.assertEqual(output, "refresh=false\n")

    def test_no_pr_or_fork_creates_proposal(self):
        for prs in ([], [{**self.pr, "isCrossRepository": True}]):
            self.assertEqual(self.run_policy("schedule", [prs])[0], "refresh=true\n")

    def test_eligible_proposal_becomes_protected_before_generation(self):
        for bucket in ("pending", "pass"):
            initial = self.responses()
            initial[0] = [{**self.pr, "autoMergeRequest": None}]
            self.assertEqual(self.run_policy("schedule", initial)[0], "refresh=true\n")
            renewed = self.responses()
            renewed[3] = [{"bucket": bucket}]
            self.assertEqual(self.run_policy("schedule", renewed)[0], "refresh=false\n")

    def test_checks_not_yet_attached_read_as_pending(self):
        for code in (0, 1, 8):
            done = policy.subprocess.CompletedProcess([], code, stdout="", stderr="no checks reported")
            with patch.object(policy.subprocess, "run", return_value=done):
                self.assertIsNone(policy.gh("pr", "checks", "7", pending=True))
        empty = policy.subprocess.CompletedProcess([], 0, stdout="", stderr="")
        with patch.object(policy.subprocess, "run", return_value=empty), \
                self.assertRaises(ValueError):
            policy.gh("pr", "list")
        for behind, expected in ((0, "refresh=false\n"), (21, "refresh=true\n")):
            responses = self.responses(behind=behind)
            responses[3] = None
            self.assertEqual(self.run_policy("schedule", responses)[0], expected)

    def test_ambiguous_unreadable_or_moving_head_refuses(self):
        with self.assertRaises(ValueError):
            self.run_policy("schedule", [[self.pr, self.pr]])
        responses = self.responses()
        responses[-1] = {"headRefOid": "b" * 40}
        with self.assertRaises(ValueError):
            self.run_policy("schedule", responses)
        with self.assertRaises(RuntimeError):
            self.run_policy("schedule", [RuntimeError("unreadable")])

    def test_workflow_entry_points_and_queue(self):
        workflow = yaml.safe_load(Path(".github/workflows/release-pr-daily.yml").read_text())
        events = workflow.get("on", workflow.get(True))
        self.assertEqual(set(events), {"schedule", "workflow_dispatch"})
        self.assertEqual(events["schedule"], [{"cron": "0 */6 * * *"}])
        gate = workflow["jobs"]["ci-correctness"]
        self.assertEqual(gate["needs"], "refresh")
        self.assertEqual(gate["if"], "needs.refresh.outputs.refresh == 'true'")
        steps = workflow["jobs"]["release-pr"]["steps"]
        generation = next(i for i, step in enumerate(steps)
                          if step.get("uses", "").startswith("MarcoIeni/release-plz-action@"))
        recheck = steps[generation - 1]
        self.assertEqual(recheck["id"], "refresh")
        self.assertEqual(recheck["run"], "python3 scripts/release_pr_refresh.py")
        self.assertEqual(recheck["env"]["GH_TOKEN"], "${{ secrets.GITHUB_TOKEN }}")
        for job in ("refresh", "release-pr"):
            permissions = workflow["jobs"][job]["permissions"]
            self.assertEqual(permissions["checks"], "read")
            # The freshness verdict is a commit status, not a check run.
            self.assertEqual(permissions["statuses"], "read")
        for step in steps[generation:]:
            self.assertEqual(step["if"], "steps.refresh.outputs.refresh == 'true'")
        correction = steps[-1]["run"]
        head = correction.index('HEAD="$(git rev-parse HEAD)"')
        self.assertLess(correction.index('git push origin "$BR"'), head)
        self.assertLess(correction.index('./scripts/verify-changelog.sh'), head)
        self.assertLess(head, correction.index('python3 scripts/arm_release_pr.py "$BR" "$HEAD"'))
        freshness = Path(".github/workflows/release-pr-freshness.yml").read_text()
        self.assertNotIn("gh workflow run", freshness)


if __name__ == "__main__":
    unittest.main()
