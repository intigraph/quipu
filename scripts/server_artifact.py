"""Install an approved server on Linux through the host release controller."""

import argparse
from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import tempfile
import time
import urllib.request

REPO = "intigraph/quipu"
WORKFLOW = ".github/workflows/server-artifact.yml"
REF = "refs/heads/main"
FEATURES = ["shacl", "onnx", "owl", "reactive-reasoner", "server"]
SERVER = "quipu-server"
CONTROLLER = "/usr/local/libexec/quipu-release-gate"
TARGET = Path("/usr/local/bin/quipu-server")
READY_SECONDS = 60
MAX_RESPONSE = 8 * 1024 * 1024
URL = "http://localhost:3030"


def report(message):
    # Avoid buffered stdout retrying a failed flush at interpreter shutdown.
    try:
        os.write(1, (message + "\n").encode())
    except OSError:
        pass


def require(condition, message):
    if not condition:
        raise ValueError(message)


def run(*args, env=None):
    return subprocess.check_output(args, text=True, timeout=180, env=env)


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def attest(path, sha):
    require(path.is_file() and not path.is_symlink(), f"missing regular file {path}")
    run("gh", "attestation", "verify", path, "--repo", REPO,
        "--cert-identity", f"https://github.com/{REPO}/{WORKFLOW}@{REF}",
        "--source-ref", REF, "--source-digest", sha, "--deny-self-hosted-runners")


def check_server(path, sha):
    path.chmod(0o755)
    report = run(path, "--version", env={}).splitlines()
    require(f"git_sha: {sha}" in report and "git_dirty: false" in report,
            "server identity mismatch")


def fetch(stage, sha, run_id):
    info = json.loads(run("gh", "api", f"repos/{REPO}/actions/runs/{run_id}"))
    expected = dict(id=run_id, head_sha=sha, head_branch="main", event="push",
                    path=WORKFLOW, status="completed", conclusion="success")
    require(all(info.get(k) == v for k, v in expected.items())
            and info["head_repository"]["full_name"] == REPO, "wrong build run")
    run("gh", "run", "download", str(run_id), "--repo", REPO,
        "--name", f"quipu-server-linux-x86_64-{sha}", "--dir", stage)
    manifest = stage / "manifest.json"
    attest(manifest, sha)
    data = json.loads(manifest.read_text())
    expected = dict(schema="quipu-server-artifact/1", repository=REPO, sha=sha,
                    workflow_ref=f"{REPO}/{WORKFLOW}@{REF}", run_id=run_id,
                    run_attempt=info["run_attempt"], target="x86_64-unknown-linux-gnu",
                    features=FEATURES)
    require(data.get("default_features") is True and
            all(data.get(k) == v for k, v in expected.items()), "wrong manifest")
    for name in (SERVER, "quipu"):
        path = stage / name
        require(digest(path) == data["binaries"][name], f"{name} checksum mismatch")
        attest(path, sha)
    return stage / SERVER, data["binaries"][SERVER]


class ProbeDeadline(Exception):
    """Terminal timeout, distinct from retryable socket errors."""


@contextmanager
def probe_budget():
    # Linux CLI runs on the main thread. Bound headers, body and retries together.
    def expired(*args):
        raise ProbeDeadline("service readiness deadline exceeded")

    previous = signal.signal(signal.SIGALRM, expired)
    try:
        signal.setitimer(signal.ITIMER_REAL, READY_SECONDS)
        yield
    finally:
        signal.setitimer(signal.ITIMER_REAL, 0)
        signal.signal(signal.SIGALRM, previous)


def probe(sha):
    # Never forward a shapes bearer to a redirect or an environment proxy.
    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *args):
            return None

    client = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())

    def request(route, body=None):
        req = urllib.request.Request(URL + route, data=body)
        if body:
            req.add_header("Content-Type", "application/json")
            if os.getenv("QUIPU_AUTH_TOKEN"):
                req.add_header("Authorization", "Bearer " + os.environ["QUIPU_AUTH_TOKEN"])
        with client.open(req, timeout=5) as response:
            require(response.status == 200, f"{route} failed")
            data = response.read(MAX_RESPONSE + 1)
            require(len(data) <= MAX_RESPONSE, f"{route} response too large")
            return data

    request("/health")
    version = json.loads(request("/version"))
    require(version["git_sha"] == sha and version["git_dirty"] is False
            and all(version["features"][f] is True for f in FEATURES),
            "wrong serving revision or features")
    count = json.loads(request("/shapes", b'{"action":"list"}'))["count"]
    require(type(count) is int and count > 0, "no shapes loaded")
    return f"health=200 served_sha={sha} shapes={count}"


def ready(sha):
    with probe_budget():
        while True:
            try:
                result = probe(sha)
                break
            except (OSError, ValueError, KeyError):
                time.sleep(1)
    report(result)


def deploy(stage, sha, run_id, previous, actor):
    require(all(re.fullmatch("[0-9a-f]{40}", rev) for rev in (sha, previous))
            and run_id > 0 and actor.strip(), "need full revisions, run ID and actor")
    require(TARGET.is_file() and not TARGET.is_symlink(), "need existing regular server")
    candidate, checksum = fetch(stage / "download", sha, run_id)
    backup = stage / "previous"
    shutil.copyfile(TARGET, backup)
    previous_checksum = digest(backup)
    attest(backup, previous)

    def gate(action, revision, path, expected):
        # The controller owns policy and the actual service restart.
        files = [(path, expected)]
        args = [CONTROLLER, action, actor, revision, expected, str(run_id)]
        if action in ("authorize", "install"):
            files.append((backup, previous_checksum))
            args.extend((previous, previous_checksum))

        def verify(message):
            for binary, checksum in files:
                require(digest(binary) == checksum, message)

        verify("verified binary changed")
        run(*args)
        verify("authorized binary changed")

    gate("authorize", sha, candidate, checksum)
    check_server(candidate, sha)
    require(digest(backup) == previous_checksum, "rollback binary changed")
    check_server(backup, previous)
    with probe_budget():
        result = probe(previous)
    report(result)
    gate("install", sha, candidate, checksum)
    # Present from replacement until the candidate or a verified rollback serves.
    pending = stage / "restore-pending"
    pending.touch()
    os.replace(candidate, TARGET)
    try:
        gate("restart", sha, TARGET, checksum)
        ready(sha)
    except BaseException:
        gate("restore", previous, backup, previous_checksum)
        os.replace(backup, TARGET)
        gate("restart-previous", previous, TARGET, previous_checksum)
        ready(previous)
        pending.unlink()
        report("rollback verified")
        raise
    pending.unlink()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sha")
    parser.add_argument("run_id", type=int)
    parser.add_argument("previous")
    args = parser.parse_args()
    start = time.monotonic()
    # Same default as build-deploy-server.sh so both installers exclude each other.
    with open(os.getenv("DEPLOY_LOCK", "/tmp/quipu-deploy.lock"), "a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        stage = Path(tempfile.mkdtemp(dir=TARGET.parent, prefix=".quipu-"))
        try:
            deploy(stage, args.sha, args.run_id, args.previous, os.environ["DEPLOY_ACTOR"])
        except BaseException:
            if (stage / "restore-pending").exists():
                report(f"restore incomplete, retained {stage}")
            else:
                shutil.rmtree(stage)
            raise
        else:
            shutil.rmtree(stage)
        finally:
            report(f"elapsed_seconds={time.monotonic() - start:.3f}")


if __name__ == "__main__":
    main()
