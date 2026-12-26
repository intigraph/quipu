#!/usr/bin/env python3
"""Arm the release PR's auto-merge at the exact head the correction produced.

Usage: arm_release_pr.py <branch> <expected-head-sha>

A push to the PR branch is not visible on the pull request at once. Arming
with --match-head-commit in that window fails with "expected head oid does
not match the current head oid". So read the PR's head until the forge reports
the commit this run produced, and only then arm with that oid. If the head
never converges, refuse rather than arm an older or foreign head.
"""
import re
import sys
import time

from artifact_provider import UnknownForge, select_forge

ATTEMPTS = 30
DELAY_SECONDS = 2.0


def wait_for_head(branch, expected, forge, sleep=time.sleep,
                  attempts=ATTEMPTS, delay=DELAY_SECONDS):
    """Return the PR head oid once it equals expected; raise if it never does."""
    observed = None
    for attempt in range(attempts):
        observed = forge.head(branch)
        if observed == expected:
            return observed
        if attempt + 1 < attempts:
            sleep(delay)
    raise RuntimeError(f"PR head for {branch} is {observed}, not the pushed {expected}; "
                       "refusing to arm a head this run did not produce")


def arm(branch, expected, forge, sleep=time.sleep, attempts=ATTEMPTS, delay=DELAY_SECONDS):
    head = wait_for_head(branch, expected, forge, sleep, attempts, delay)
    forge.arm(branch, head)
    return head


def main(argv):
    if len(argv) != 3 or not re.fullmatch(r"[0-9a-f]{40}", argv[2]):
        print("usage: arm_release_pr.py <branch> <expected-head-sha>", file=sys.stderr)
        return 2
    try:
        forge = select_forge()
    except UnknownForge as error:
        print(f"::error::{error}", file=sys.stderr)
        return 2
    try:
        head = arm(argv[1], argv[2], forge)
    except RuntimeError as error:
        print(f"::error::{error}", file=sys.stderr)
        return 1
    print(f"Armed auto-merge for {argv[1]} at {head}.")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
