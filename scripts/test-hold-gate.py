#!/usr/bin/env python3
"""Run the hold-gate workflow's own shell step against a stub `gh`.

The step is extracted from .github/workflows/hold-gate.yml verbatim, so these
cases exercise the exact script CI runs: red while any PR in scope carries the
hold label, green otherwise, and labels read live rather than from the payload.
"""
import json
import os
from pathlib import Path
import stat
import subprocess
import tempfile
import unittest

import yaml

WORKFLOW = Path(__file__).resolve().parents[1] / ".github/workflows/hold-gate.yml"

# The stub answers the two endpoints the step calls, from a JSON fixture.
STUB = r"""#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
assert args[0] == "api", args
path = args[1]
fixture = json.load(open(os.environ["HOLD_GATE_FIXTURE"]))
with open(os.environ["HOLD_GATE_CALLS"], "a") as log:
    log.write(path + "\n")
if "/compare/" in path:
    if fixture.get("compare_fail"):
        sys.exit("502 Bad Gateway")
    for message in fixture.get("compare", []):
        print(message.split("\n")[0])
elif path.endswith("/labels"):
    number = path.split("/")[-2]
    if number not in fixture["labels"]:
        sys.exit("404 Not Found")
    for name in fixture["labels"][number]:
        print(name)
else:
    sys.exit("unexpected endpoint " + path)
"""


def step_script():
    workflow = yaml.safe_load(WORKFLOW.read_text())
    steps = workflow["jobs"]["hold-gate"]["steps"]
    (step,) = [s for s in steps if "run" in s]
    return step["run"], step["env"]


class HoldGate(unittest.TestCase):
    def run_gate(self, env, labels, compare=(), compare_fail=False):
        script, declared = step_script()
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            gh = tmp / "gh"
            gh.write_text(STUB)
            gh.chmod(gh.stat().st_mode | stat.S_IXUSR)
            fixture = tmp / "fixture.json"
            fixture.write_text(json.dumps({"labels": labels, "compare": list(compare),
                                           "compare_fail": compare_fail}))
            calls = tmp / "calls"
            calls.touch()
            full = {"PATH": f"{tmp}:{os.environ['PATH']}", "HOLD_GATE_FIXTURE": str(fixture),
                    "HOLD_GATE_CALLS": str(calls), "REPO": "o/r",
                    "HOLD_LABEL": declared["HOLD_LABEL"], "PR_NUMBER": "",
                    "QUEUE_REF": "", "QUEUE_BASE": "", "QUEUE_HEAD": ""}
            full.update(env)
            result = subprocess.run(["bash", "-c", script], env=full,
                                    capture_output=True, text=True, check=False)
            return result, calls.read_text().split()

    def test_declares_label_triggers_and_merge_group(self):
        workflow = yaml.load(WORKFLOW.read_text(), Loader=yaml.BaseLoader)
        events = workflow["on"]
        self.assertTrue({"labeled", "unlabeled", "opened", "synchronize", "reopened"}
                        <= set(events["pull_request"]["types"]))
        self.assertIn("merge_group", events)
        self.assertEqual(workflow["permissions"], {"contents": "read", "pull-requests": "read"})
        self.assertEqual(workflow["jobs"]["hold-gate"]["name"], "hold-gate")
        self.assertEqual(step_script()[1]["HOLD_LABEL"], "hold")

    def test_held_pr_fails(self):
        result, calls = self.run_gate({"EVENT": "pull_request", "PR_NUMBER": "7"},
                                      {"7": ["bug", "hold"]})
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("#7 carries the 'hold' label", result.stdout)
        self.assertEqual(calls, ["repos/o/r/issues/7/labels"])

    def test_unheld_pr_passes(self):
        result, _ = self.run_gate({"EVENT": "pull_request", "PR_NUMBER": "7"},
                                  {"7": ["bug", "on-hold", "holdout"]})
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("PASS", result.stdout)

    def test_merge_group_reads_current_labels_of_ref_pr(self):
        env = {"EVENT": "merge_group", "QUEUE_REF": "refs/heads/gh-readonly-queue/main/pr-1561-0123abcd",
               "QUEUE_BASE": "aaa", "QUEUE_HEAD": "bbb"}
        result, calls = self.run_gate(env, {"1561": ["hold"]},
                                      ["perf(shacl): bounded context (#1561)"])
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("repos/o/r/compare/aaa...bbb", calls)
        result, _ = self.run_gate(env, {"1561": []}, ["perf(shacl): bounded context (#1561)"])
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_batched_group_fails_when_an_entry_ahead_is_held(self):
        env = {"EVENT": "merge_group", "QUEUE_REF": "refs/heads/gh-readonly-queue/main/pr-20-ffff",
               "QUEUE_BASE": "aaa", "QUEUE_HEAD": "bbb"}
        compare = ["fix: ahead (#19)\n\nbody mentions (#3)", "feat: tip (#20)"]
        result, calls = self.run_gate(env, {"19": ["hold"], "20": []}, compare)
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("#19 carries", result.stdout)
        self.assertNotIn("repos/o/r/issues/3/labels", calls)

    def test_compare_failure_fails_closed_even_if_ref_pr_unheld(self):
        env = {"EVENT": "merge_group", "QUEUE_REF": "refs/heads/gh-readonly-queue/main/pr-20-ffff",
               "QUEUE_BASE": "aaa", "QUEUE_HEAD": "bbb"}
        result, calls = self.run_gate(env, {"19": ["hold"], "20": []}, compare_fail=True)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("Cannot list the merge group's commits", result.stdout)
        self.assertNotIn("PASS", result.stdout)
        self.assertNotIn("repos/o/r/issues/20/labels", calls)

    def test_merge_group_without_numbered_subjects_checks_ref_pr(self):
        env = {"EVENT": "merge_group", "QUEUE_REF": "refs/heads/gh-readonly-queue/main/pr-20-ffff",
               "QUEUE_BASE": "aaa", "QUEUE_HEAD": "bbb"}
        result, calls = self.run_gate(env, {"20": []}, ["Merge branch without number"])
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(calls, ["repos/o/r/compare/aaa...bbb", "repos/o/r/issues/20/labels"])

    def test_unresolvable_queue_ref_fails_closed(self):
        result, _ = self.run_gate({"EVENT": "merge_group", "QUEUE_REF": "refs/heads/main",
                                   "QUEUE_BASE": "a", "QUEUE_HEAD": "b"}, {})
        self.assertEqual(result.returncode, 1)
        self.assertIn("Cannot resolve the PR", result.stdout)

    def test_label_api_failure_fails_closed(self):
        result, _ = self.run_gate({"EVENT": "pull_request", "PR_NUMBER": "9"}, {})
        self.assertNotEqual(result.returncode, 0)
        self.assertNotIn("PASS", result.stdout)


if __name__ == "__main__":
    unittest.main()
