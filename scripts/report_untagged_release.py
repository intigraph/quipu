#!/usr/bin/env python3
"""Explain a merged release's missing tag without moving its release boundary."""
from __future__ import annotations

import json
import os
import subprocess

from release_commit_guard import git, release_commit, tag_exists, version_at


def api(path: str) -> dict:
    result = subprocess.run(["gh", "api", path], capture_output=True, text=True, check=True)
    return json.loads(result.stdout)


def reason(repo: str, sha: str) -> str:
    runs = api(f"repos/{repo}/actions/workflows/release.yml/runs"
               f"?head_sha={sha}&event=push&per_page=100").get("workflow_runs", [])
    # The API lists newest attempts first; an active retry is not a failure.
    if not runs:
        return "no Release run found for the release commit"
    run = runs[0]
    jobs = api(f"repos/{repo}/actions/runs/{run['id']}/jobs?per_page=100").get("jobs", [])
    failed = []
    for job in jobs:
        for step in job.get("steps", []):
            if step.get("conclusion") in {"failure", "cancelled", "timed_out"}:
                failed.append(f"{job['name']} / {step['name']} ({step['conclusion']})")
    if failed:
        return "; ".join(failed)
    if run["status"] != "completed":
        return f"Release run {run['id']} is {run['status']}"
    return f"Release run {run['id']} concluded {run.get('conclusion')} without a tag"


def main() -> int:
    head = git("rev-parse", "HEAD").strip()
    version = version_at(head)
    if not version or tag_exists(version):
        return 0
    sha = release_commit(head, version)
    if not sha:
        print("No merged package version transition found; missing-tag status is unknown.")
        return 0
    try:
        detail = reason(os.environ["GITHUB_REPOSITORY"], sha)
    except (subprocess.CalledProcessError, KeyError, ValueError) as error:
        detail = f"Release run details unavailable ({type(error).__name__})"
    message = f"release v{version} merged at {sha} but untagged: {detail}"
    # Escape workflow command data from API-provided job/step names.
    escaped = message.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
    print(f"::warning title=Release untagged::{escaped}")
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(summary, "a") as output:
            output.write(message + "\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
