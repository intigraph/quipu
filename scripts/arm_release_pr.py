#!/usr/bin/env python3
"""Arm the release PR's auto-merge at the exact head the correction produced.

Usage: arm_release_pr.py <branch> <expected-head-sha>

A push to the PR branch is not visible on the pull request at once. Arming
with --match-head-commit in that window fails with "expected head oid does
not match the current head oid". So read the PR's head until GitHub reports
the commit this run produced, and only then arm with that oid. If the head
never converges, refuse rather than arm an older or foreign head.
"""
import json
import re
import subprocess
import sys
import time

ATTEMPTS = 30
DELAY_SECONDS = 2.0


def gh(*args):
    result = subprocess.run(["gh", *args], text=True, capture_output=True)
    if result.returncode:
        raise RuntimeError(f"gh {' '.join(args)} failed: {result.stderr.strip()}")
    return result.stdout


def wait_for_head(branch, expected, run=gh, sleep=time.sleep,
                  attempts=ATTEMPTS, delay=DELAY_SECONDS):
    """Return the PR head oid once it equals expected; raise if it never does."""
    observed = None
    for attempt in range(attempts):
        observed = json.loads(run("pr", "view", branch, "--json", "headRefOid"))["headRefOid"]
        if observed == expected:
            return observed
        if attempt + 1 < attempts:
            sleep(delay)
    raise RuntimeError(f"PR head for {branch} is {observed}, not the pushed {expected}; "
                       "refusing to arm a head this run did not produce")


def arm(branch, expected, run=gh, sleep=time.sleep, attempts=ATTEMPTS, delay=DELAY_SECONDS):
    head = wait_for_head(branch, expected, run, sleep, attempts, delay)
    run("pr", "merge", branch, "--auto", "--squash", "--match-head-commit", head)
    return head


def main(argv):
    if len(argv) != 3 or not re.fullmatch(r"[0-9a-f]{40}", argv[2]):
        print("usage: arm_release_pr.py <branch> <expected-head-sha>", file=sys.stderr)
        return 2
    try:
        head = arm(argv[1], argv[2])
    except RuntimeError as error:
        print(f"::error::{error}", file=sys.stderr)
        return 1
    print(f"Armed auto-merge for {argv[1]} at {head}.")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
