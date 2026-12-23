"""Offline release rehearsal with a local HTTP service and fixture CI responses."""

from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import time
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from unittest.mock import patch

import artifact_provider as ci
import server_artifact as cd

OLD, NEW = "a" * 40, "b" * 40


def binary(sha, dirty="false"):
    return f"#!/bin/sh\necho git_sha: {sha}\necho git_dirty: {dirty}\n"


class Rehearsal(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(dir=".")
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name).resolve()
        self.served = OLD
        self.actions = []
        self.log_pipe = None
        self.holds = set()
        self.decisions = []
        self.requests = []
        self.executed = []
        self.bad = ""
        self.verified = []
        self.candidate = binary(NEW)
        fixture = self

        class Service(BaseHTTPRequestHandler):
            def do_GET(self):
                fixture.requests.append((fixture.served, "GET", self.path))
                if self.path not in ("/health", "/version"):
                    return self.send_error(404)
                self.send_response(200)
                self.end_headers()
                if fixture.bad == "slow" and fixture.served == NEW:
                    try:
                        for _ in range(100):
                            self.wfile.write(b" ")
                            time.sleep(0.05)
                    except OSError:
                        pass
                    return
                if self.path == "/health":
                    self.wfile.write(b"ok")
                    return
                self.wfile.write(json.dumps(dict(
                    git_sha=fixture.served, git_dirty=False,
                    features=dict.fromkeys(cd.FEATURES, True))).encode())

            def do_POST(self):
                fixture.requests.append((fixture.served, "POST", self.path))
                if self.path != "/shapes":
                    return self.send_error(404)
                if self.headers.get("Authorization") != "Bearer fixture":
                    return self.send_error(401)
                body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
                if json.loads(body) != {"action": "list"}:
                    return self.send_error(400)
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b'{"count":1}')

            def log_message(self, *args):
                pass

        server = ThreadingHTTPServer(("127.0.0.1", 0), Service)
        self.addCleanup(server.server_close)
        threading.Thread(target=server.serve_forever, args=(0.01,), daemon=True).start()
        self.addCleanup(server.shutdown)
        self.real_run = cd.run
        self.target = root / cd.SERVER
        self.target.write_text(binary(OLD))
        for p in (
            patch.multiple(cd, TARGET=self.target, run=self.command,
                           URL=f"http://127.0.0.1:{server.server_port}"),
            patch.dict(os.environ, DEPLOY_LOCK=str(root / "lock"), DEPLOY_ACTOR="test",
                       QUIPU_AUTH_TOKEN="fixture"),
            patch("sys.argv", ["server_artifact.py", NEW, "42", OLD]),
        ):
            p.start()
            self.addCleanup(p.stop)

    def command(self, *args, env=None):
        if args[0] == cd.CONTROLLER:
            _, action, actor, sha, checksum, run_id, *rollback = args
            self.actions.append(action)
            self.assertEqual((actor, run_id), ("test", "42"))
            if action in ("authorize", "install"):
                self.assertEqual(sha, NEW)
                self.assertEqual(checksum, hashlib.sha256(self.candidate.encode()).hexdigest())
                self.assertEqual(rollback, [OLD, hashlib.sha256(binary(OLD).encode()).hexdigest()])
                if self.bad == "deny-previous" and rollback[0] == OLD:
                    raise PermissionError("rollback release denied")
                if self.bad == ("change-previous", action):
                    self.backup.write_text("changed")
            else:
                self.assertEqual(rollback, [])
            if action == "authorize" and self.bad == "hold":
                raise PermissionError("release denied")
            if action == "install" and self.bad == "late":
                self.holds.add("restart")
            if action in ("authorize", "install", "restart", "restart-previous"):
                build_allowed = "build" not in self.holds
                restart_allowed = "restart" not in self.holds
                self.decisions.append((action, build_allowed, restart_allowed))
                if not restart_allowed:
                    raise PermissionError("restart held")
            if action.startswith("restart"):
                self.assertEqual(cd.digest(self.target), checksum)
                self.assertEqual(self.executed, [cd.SERVER, "previous"])
                self.assertEqual(self.target.read_text(), binary(sha))
                self.served = sha
                if action == "restart" and self.log_pipe is not None:
                    os.dup2(self.log_pipe, 1)
                if action == "restart" and self.bad in ("restart", "restart-both"):
                    raise PermissionError("restart refused")
                if action == "restart-previous" and self.bad == "restart-both":
                    raise PermissionError("previous restart refused")
                if action == "restart" and self.bad == "stale":
                    self.served = sha[:8]
            return ""
        if args[:2] == ("gh", "api"):
            return json.dumps(dict(id=42, head_sha=NEW, head_branch="main",
                                   event="push", path=ci.WORKFLOW, status="completed",
                                   conclusion="failure" if self.bad == "run" else "success",
                                   head_repository=dict(
                                       full_name="fork/quipu" if self.bad == "fork" else ci.REPO),
                                   run_attempt=1))
        if args[:3] == ("gh", "run", "download"):
            folder = args[-1]
            folder.mkdir()
            (folder / cd.SERVER).write_text(self.candidate)
            (folder / "quipu").write_text("cli")
            data = dict(schema="quipu-server-artifact/1", repository=ci.REPO,
                        sha=OLD if self.bad == "sha" else NEW, run_id=42, run_attempt=1,
                        workflow_ref=f"{ci.REPO}/{ci.WORKFLOW}@{ci.REF}",
                        target="x86_64-unknown-linux-gnu", features=cd.FEATURES,
                        default_features=True,
                        binaries={p.name: cd.digest(p) for p in folder.iterdir()})
            (folder / "manifest.json").write_text(json.dumps(data))
            if self.bad == "missing":
                (folder / cd.SERVER).unlink()
            if self.bad == "digest":
                (folder / cd.SERVER).write_text(binary(OLD))
            return ""
        if args[:3] == ("gh", "attestation", "verify"):
            self.assertIn("--deny-self-hosted-runners", args)
            self.assertEqual(args[args.index("--source-ref") + 1], "refs/heads/main")
            name = args[3].name
            if name == "previous":
                self.backup = args[3]
            self.verified.append(name)
            self.assertIn("https://github.com/intigraph/quipu/.github/workflows/server-artifact.yml@refs/heads/main", args)
            self.assertEqual(args[args.index("--source-digest") + 1],
                             OLD if name == "previous" else NEW)
            if name == self.bad:
                raise subprocess.CalledProcessError(1, args)
            return ""
        self.assertEqual(args[1:], ("--version",))
        self.assertIsInstance(args[0], Path)
        self.assertEqual(self.actions, ["authorize"])
        self.assertEqual(env, {})
        self.executed.append(args[0].name)
        return self.real_run(*args, env=env)

    def probes(self, sha):
        return [(sha, "GET", "/health"), (sha, "GET", "/version"),
                (sha, "POST", "/shapes")]

    def test_deploy_with_alternate_provider(self):
        verified = []

        class FixtureProvider:
            def download(self, stage, sha, run_id):
                stage.mkdir()
                (stage / cd.SERVER).write_text(binary(sha))
                (stage / "quipu").write_text("cli")
                provenance = dict(repository="local/project", workflow_ref="build", run_attempt=2)
                data = dict(schema="quipu-server-artifact/1", sha=sha, run_id=run_id,
                            target="x86_64-unknown-linux-gnu", features=cd.FEATURES,
                            default_features=True, **provenance,
                            binaries={p.name: cd.digest(p) for p in stage.iterdir()})
                (stage / "manifest.json").write_text(json.dumps(data))
                return provenance

            def attest(self, path, sha):
                verified.append((path.name, sha))

        cd.main(FixtureProvider())
        self.assertEqual(verified, [("manifest.json", NEW), (cd.SERVER, NEW),
                                    ("quipu", NEW), ("previous", OLD)])
        self.assertEqual(self.actions, ["authorize", "install", "restart"])
        self.assertEqual(self.requests, self.probes(OLD) + self.probes(NEW))

    def test_media_only_build_hold(self):
        self.holds.add("build")
        cd.main()
        self.assertEqual(self.decisions, [
            ("authorize", False, True), ("install", False, True), ("restart", False, True)])
        self.assertEqual(self.requests, self.probes(OLD) + self.probes(NEW))
        self.assertEqual(self.actions, ["authorize", "install", "restart"])
        self.assertEqual(self.verified, ["manifest.json", cd.SERVER, "quipu", "previous"])
        self.assertEqual(self.served, NEW)

    @contextmanager
    def closed_log_after_restart(self):
        saved = os.dup(1)
        reader, self.log_pipe = os.pipe()
        os.close(reader)
        try:
            yield
        finally:
            os.dup2(saved, 1)
            os.close(saved)
            os.close(self.log_pipe)

    def test_full_log_after_restart_does_not_wait_for_reader(self):
        saved = os.dup(1)
        reader, self.log_pipe = os.pipe()
        capacity = fcntl.fcntl(self.log_pipe, fcntl.F_GETPIPE_SZ)
        os.write(self.log_pipe, b"x" * capacity)
        # Drain only to release a regressed blocking writer and fail the test.
        drained = threading.Event()

        def rescue():
            drained.set()
            os.read(reader, capacity)

        watchdog = threading.Timer(2, rescue)
        watchdog.start()
        try:
            cd.main()
            self.assertFalse(drained.is_set())
            self.assertTrue(os.get_blocking(self.log_pipe))
        finally:
            watchdog.cancel()
            watchdog.join()
            os.dup2(saved, 1)
            os.close(saved)
            os.close(self.log_pipe)
            os.close(reader)
        self.assertEqual(self.actions, ["authorize", "install", "restart"])
        self.assertEqual(self.served, NEW)
        self.assertEqual(list(self.target.parent.glob(".quipu-*")), [])

    def test_closed_log_after_restart_keeps_healthy_candidate(self):
        with self.closed_log_after_restart(), patch.object(cd, "READY_SECONDS", 1):
            cd.main()
        self.assertEqual(self.actions, ["authorize", "install", "restart"])
        self.assertEqual(self.served, NEW)
        self.assertEqual(self.requests, self.probes(OLD) + self.probes(NEW))

    def test_closed_log_during_rollback_preserves_original_failure(self):
        self.bad = "restart"
        with self.closed_log_after_restart(), patch.object(cd, "READY_SECONDS", 0.5):
            with self.assertRaisesRegex(PermissionError, "restart refused"):
                cd.main()
        self.assertEqual(self.actions[-2:], ["restore", "restart-previous"])
        self.assertEqual(self.served, OLD)
        self.assertEqual(self.requests, self.probes(OLD) * 2)

    def test_refusals(self):
        for self.bad in ("run", "fork", "missing", "sha", "digest", "manifest.json",
                         cd.SERVER, "previous", "hold"):
            with self.subTest(reason=self.bad):
                self.actions.clear()
                with self.assertRaises((ValueError, OSError, subprocess.CalledProcessError)):
                    cd.main()
                self.assertEqual(self.actions, ["authorize"] if self.bad == "hold" else [])
                self.assertEqual(self.executed, [])
                self.assertEqual(self.target.read_text(), binary(OLD))

    def test_attested_but_denied_rollback_prevents_execution(self):
        self.bad = "deny-previous"
        with self.assertRaisesRegex(PermissionError, "rollback release denied"):
            cd.main()
        self.assertIn("previous", self.verified)
        self.assertEqual(self.actions, ["authorize"])
        self.assertEqual(self.executed, [])
        self.assertEqual(self.target.read_text(), binary(OLD))

    def test_changed_rollback_stops_at_gate(self):
        for action in ("authorize", "install"):
            with self.subTest(action=action):
                self.actions.clear()
                self.executed.clear()
                self.bad = ("change-previous", action)
                with self.assertRaisesRegex(ValueError, "authorized binary changed"):
                    cd.main()
                self.assertEqual(self.actions[-1], action)
                if action == "authorize":
                    self.assertEqual(self.executed, [])
                self.assertEqual(self.target.read_text(), binary(OLD))

    def test_dirty_build_refused_before_install(self):
        self.candidate = binary(NEW, dirty="true")
        with self.assertRaisesRegex(ValueError, "server identity mismatch"):
            cd.main()
        self.assertEqual(self.actions, ["authorize"])
        self.assertEqual(self.executed, [cd.SERVER])
        self.assertEqual(self.target.read_text(), binary(OLD))

    def test_failed_rollback_retains_stage(self):
        self.bad = "restart-both"
        lines = []
        with patch.object(cd, "report", lines.append):
            with self.assertRaisesRegex(PermissionError, "previous restart refused"):
                cd.main()
        self.assertEqual(self.actions[-2:], ["restore", "restart-previous"])
        self.assertEqual(self.target.read_text(), binary(OLD))
        retained = [line for line in lines if line.startswith("restore incomplete")]
        self.assertEqual(len(retained), 1)
        stage = Path(retained[0].rsplit(" ", 1)[1])
        self.assertTrue((stage / "restore-pending").exists())
        self.assertNotIn("rollback verified", lines)

    def test_success_and_verified_rollback_remove_stage(self):
        for self.bad in ("", "restart"):
            with self.subTest(reason=self.bad):
                lines = []
                with patch.object(cd, "report", lines.append):
                    if self.bad:
                        with self.assertRaises(PermissionError):
                            cd.main()
                    else:
                        cd.main()
                self.assertFalse(any(l.startswith("restore incomplete") for l in lines))
                self.assertEqual(list(self.target.parent.glob(".quipu-*")), [])
                self.target.write_text(binary(OLD))
                self.served = OLD
                self.executed.clear()
                self.actions.clear()

    def test_late_hold_prevents_install(self):
        self.bad = "late"
        with self.assertRaises(PermissionError):
            cd.main()
        self.assertEqual(self.actions, ["authorize", "install"])
        self.assertEqual(self.target.read_text(), binary(OLD))

    def test_response_limit(self):
        with patch.object(cd, "MAX_RESPONSE", 8), self.assertRaisesRegex(ValueError, "too large"):
            cd.main()
        self.assertEqual(self.actions, ["authorize"])
        self.assertEqual(self.target.read_text(), binary(OLD))

    def test_streaming_after_restart_restores_verified_server(self):
        self.bad = "slow"
        start = time.monotonic()
        with patch.object(cd, "READY_SECONDS", 0.5), self.assertRaises(cd.ProbeDeadline):
            cd.main()
        self.assertLess(time.monotonic() - start, 3)
        self.assertEqual(self.actions, ["authorize", "install", "restart", "restore", "restart-previous"])
        self.assertEqual(self.served, OLD)
        self.assertEqual(self.target.read_text(), binary(OLD))

    def test_stale_after_restart_restores_verified_server(self):
        self.bad = "stale"
        with patch.object(cd, "ready", cd.probe), self.assertRaisesRegex(ValueError, "serving"):
            cd.main()
        self.assertEqual(self.actions, ["authorize", "install", "restart", "restore", "restart-previous"])
        self.assertEqual(self.served, OLD)
        self.assertEqual(self.target.read_text(), binary(OLD))


if __name__ == "__main__":
    unittest.main()
