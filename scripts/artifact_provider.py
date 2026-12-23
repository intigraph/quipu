"""Trusted CI artifact sources for the server installer."""

import json
from pathlib import Path
from typing import Protocol


class ArtifactProvider(Protocol):
    def download(self, stage: Path, sha: str, run_id: int) -> dict:
        """Validate the successful main push, download it and return manifest provenance."""
        ...

    def attest(self, path: Path, sha: str) -> None:
        """Raise unless the trusted builder signed this file for this revision."""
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
