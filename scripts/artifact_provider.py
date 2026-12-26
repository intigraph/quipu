"""Forge providers: CI artifacts for the server installer, and release automation.

Release scripts call a ForgeProvider and never a forge command directly.
FORGE_PROVIDER names the provider and defaults to github. An unknown name is
refused before any command runs.
"""

import json
import os
from pathlib import Path
import subprocess
from typing import Protocol


class ArtifactProvider(Protocol):
    def download(self, stage: Path, sha: str, run_id: int) -> dict:
        """Validate the successful main push, download it and return manifest provenance."""
        ...

    def attest(self, path: Path, sha: str) -> None:
        """Raise unless the trusted builder signed this file for this revision."""
        ...


class ForgeProvider(Protocol):
    def head(self, branch: str) -> str:
        """Return the commit that the open change for this branch reports now."""
        ...

    def arm(self, branch: str, head: str) -> None:
        """Merge the change once its checks pass, only while it is at this head."""
        ...

    def checks(self, repo: str, sha: str) -> list[dict]:
        """Return the check runs of this exact commit; raise RuntimeError if unreadable."""
        ...


REPO = "intigraph/quipu"
WORKFLOW = ".github/workflows/server-artifact.yml"
REF = "refs/heads/main"


class GitHubActions:
    def __init__(self, run):
        self.run = run

    def download(self, stage, sha, run_id):
        info = json.loads(self.run("gh", "api", f"repos/{REPO}/actions/runs/{run_id}"))
        expected = dict(id=run_id, head_sha=sha, head_branch="main", event="push",
                        path=WORKFLOW, status="completed", conclusion="success")
        if (any(info.get(k) != v for k, v in expected.items())
                or info["head_repository"]["full_name"] != REPO):
            raise ValueError("wrong build run")
        self.run("gh", "run", "download", str(run_id), "--repo", REPO,
                 "--name", f"quipu-server-linux-x86_64-{sha}", "--dir", stage)
        return dict(repository=REPO, workflow_ref=f"{REPO}/{WORKFLOW}@{REF}",
                    run_attempt=info["run_attempt"])

    def attest(self, path, sha):
        self.run("gh", "attestation", "verify", path, "--repo", REPO,
                 "--cert-identity", f"https://github.com/{REPO}/{WORKFLOW}@{REF}",
                 "--source-ref", REF, "--source-digest", sha, "--deny-self-hosted-runners")


class CommandError(RuntimeError):
    def __init__(self, args, stderr):
        super().__init__(f"{' '.join(args)} failed: {stderr}")
        self.stderr = stderr


def run_command(*args):
    result = subprocess.run(args, text=True, capture_output=True, check=False)
    if result.returncode:
        raise CommandError(args, result.stderr.strip())
    return result.stdout


class GitHubForge:
    def __init__(self, run=run_command):
        self.run = run

    def head(self, branch):
        return json.loads(self.run("gh", "pr", "view", branch, "--json", "headRefOid"))["headRefOid"]

    def arm(self, branch, head):
        self.run("gh", "pr", "merge", branch, "--auto", "--squash", "--match-head-commit", head)

    def checks(self, repo, sha):
        try:
            payload = self.run("gh", "api", f"repos/{repo}/commits/{sha}/check-runs?per_page=100")
        except CommandError as error:
            raise RuntimeError(error.stderr or "gh api failed without an error message") from error
        return json.loads(payload).get("check_runs", [])


class UnknownForge(ValueError):
    """The configured provider has no implementation here."""


FORGES = {"github": GitHubForge}


def select_forge() -> ForgeProvider:
    name = os.environ.get("FORGE_PROVIDER", "github")
    if name not in FORGES:
        raise UnknownForge(f"unknown forge provider {name!r}; supported: {', '.join(sorted(FORGES))}")
    return FORGES[name]()
