#!/usr/bin/env python3
"""Bound release proposal rewrites while auto-merge waits for required checks."""

import json
import os
import subprocess
from datetime import datetime, timedelta, timezone


def gh(*args, pending=False):
    result = subprocess.run(["gh", *args], text=True, capture_output=True)
    if result.returncode != 0 and not (pending and result.returncode in {1, 8}):
        raise RuntimeError(result.stderr or "GitHub read failed")
    if pending and not result.stdout.strip():
        # Checks not attached yet (seconds after a push): nothing reported.
        return None
    return json.loads(result.stdout)


def decide(pr, behind, committed_at, buckets, now):
    if behind > 20 or now - committed_at > timedelta(hours=24):
        return True
    if pr["autoMergeRequest"] is not None:
        if not buckets:
            raise ValueError("Required checks are unknown")
        return not all(bucket in {"pass", "pending", "skipping"} for bucket in buckets)
    return True


def main():
    if os.environ["GITHUB_EVENT_NAME"] not in {"schedule", "workflow_dispatch"}:
        refresh = False
    else:
        prs = gh("pr", "list", "--state", "open", "--base", "main", "--limit", "1000",
                 "--json", "headRefName,headRefOid,number,isCrossRepository,autoMergeRequest")
        prs = [pr for pr in prs if not pr["isCrossRepository"]
               and pr["headRefName"].startswith("release-plz")]
        if len(prs) > 1:
            raise ValueError("Multiple release proposals; refusing an ambiguous refresh")
        refresh = True
        if prs:
            pr = prs[0]
            repo = os.environ["GITHUB_REPOSITORY"]
            head = pr["headRefOid"]
            comparison = gh("api", f"repos/{repo}/compare/{head}...main")
            commit = gh("api", f"repos/{repo}/commits/{head}")
            committed_at = datetime.fromisoformat(commit["commit"]["committer"]["date"].replace("Z", "+00:00"))
            checks = gh("pr", "checks", str(pr["number"]), "--required", "--json", "bucket",
                        pending=True)
            # Required checks that have not attached yet are pending, not unknown:
            # rewriting the proposal now would restart CI it is about to start.
            buckets = ["pending"] if checks is None else [check["bucket"] for check in checks]
            refresh = decide(pr, comparison["ahead_by"], committed_at, buckets,
                             datetime.now(timezone.utc))
            current = gh("pr", "view", str(pr["number"]), "--json", "headRefOid")
            if current["headRefOid"] != head:
                raise ValueError("Release proposal moved during the refresh decision")
    print(f"Release proposal refresh: {refresh}")
    with open(os.environ["GITHUB_OUTPUT"], "a") as output:
        output.write(f"refresh={str(refresh).lower()}\n")


if __name__ == "__main__":
    main()
