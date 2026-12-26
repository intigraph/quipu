#!/usr/bin/env python3
"""Both-direction unit tests for the cross-workflow release gate."""

import unittest
import contextlib
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import tomllib
from unittest.mock import patch

from artifact_provider import REPO
import wait_release_correctness as waiter
from wait_release_correctness import FAILURE, PENDING, SUCCESS, classify


def check(
    ident: int,
    status: str = "completed",
    conclusion: str | None = "success",
    name: str = "Release correctness",
    app: str = "github-actions",
) -> dict:
    return {
        "id": ident,
        "name": name,
        "status": status,
        "conclusion": conclusion,
        "app": {"slug": app},
    }


class ClassifyTests(unittest.TestCase):
    def test_absent_is_pending(self):
        self.assertEqual(classify([])[0], PENDING)

    def test_in_progress_is_pending(self):
        self.assertEqual(classify([check(1, "in_progress", None)])[0], PENDING)

    def test_queued_is_pending(self):
        self.assertEqual(classify([check(1, "queued", None)])[0], PENDING)

    def test_success_passes(self):
        self.assertEqual(classify([check(1)])[0], SUCCESS)

    def test_failure_refuses(self):
        self.assertEqual(classify([check(1, conclusion="failure")])[0], FAILURE)

    def test_spoofed_check_name_is_ignored(self):
        self.assertEqual(classify([check(1, app="external-ci")])[0], PENDING)

    def test_newest_rerun_is_authoritative(self):
        runs = [check(10, conclusion="failure"), check(11)]
        self.assertEqual(classify(runs)[0], SUCCESS)


class WaiterTests(unittest.TestCase):
    def run_waiter(self, runs=None, error=None):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "outputs"
            summary = Path(directory) / "summary"
            env = {"GITHUB_REPOSITORY": "example/project", "GITHUB_OUTPUT": str(output),
                   "GITHUB_STEP_SUMMARY": str(summary), "CI_GATE_MAX_ATTEMPTS": "1",
                   "CI_GATE_INTERVAL_SECONDS": "0"}
            log = io.StringIO()
            with patch.dict(os.environ, env), patch.object(waiter.sys, "argv", ["waiter", "a" * 40]), \
                    patch.object(waiter, "fetch", return_value=runs, side_effect=error) as fetch, \
                    contextlib.redirect_stdout(log):
                code = waiter.main()
            fetch.assert_called_once_with("example/project", "a" * 40)
            return code, output.read_text(), summary.read_text(), log.getvalue()

    def test_budget_pending_is_deferred_never_ready(self):
        for status in ("queued", "in_progress"):
            with self.subTest(status=status):
                code, output, summary, log = self.run_waiter([check(1, status, None)])
                self.assertEqual(code, 0)
                self.assertEqual(output, "ready=false\n")
                self.assertIn("DEFERRED", summary)
                self.assertIn("::warning", log)

    def test_absent_or_unreadable_never_permits_publication(self):
        for runs, error in (([], None), (None, RuntimeError("API unavailable"))):
            code, output, summary, _ = self.run_waiter(runs, error)
            self.assertEqual((code, output), (0, "ready=false\n"))
            self.assertIn("DEFERRED", summary)

    def test_completed_failure_still_fails(self):
        for conclusion in ("failure", "cancelled", "skipped", "timed_out", None):
            with self.subTest(conclusion=conclusion):
                code, output, summary, _ = self.run_waiter([check(1, conclusion=conclusion)])
                self.assertEqual((code, output), (1, "ready=false\n"))
                self.assertIn("FAILED", summary)

    def test_only_success_is_ready(self):
        code, output, summary, _ = self.run_waiter([check(1)])
        self.assertEqual((code, output), (0, "ready=true\n"))
        self.assertIn("READY", summary)


class ProviderTests(unittest.TestCase):
    """Exact commands and verdicts with every subprocess replaced."""

    SHA = "a" * 40

    def invoke(self, results, provider=None, attempts="1"):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "outputs"
            env = {k: v for k, v in os.environ.items() if k != "FORGE_PROVIDER"}
            env.update(GITHUB_REPOSITORY=REPO, GITHUB_OUTPUT=str(output),
                       GITHUB_STEP_SUMMARY=str(Path(directory) / "summary"),
                       CI_GATE_MAX_ATTEMPTS=attempts, CI_GATE_INTERVAL_SECONDS="0")
            if provider is not None:
                env["FORGE_PROVIDER"] = provider
            out, err = io.StringIO(), io.StringIO()
            with patch.dict(os.environ, env, clear=True), \
                    patch.object(waiter.sys, "argv", ["waiter", self.SHA]), \
                    patch.object(subprocess, "run", side_effect=results) as run, \
                    patch.object(subprocess, "Popen", side_effect=AssertionError("live command")), \
                    contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                code = waiter.main()
            return (code, output.read_text() if output.exists() else None,
                    [list(call.args[0]) for call in run.call_args_list], out.getvalue(), err.getvalue())

    @staticmethod
    def result(*runs, code=0, stderr="", stdout=None):
        body = json.dumps({"check_runs": runs}) if stdout is None else stdout
        return subprocess.CompletedProcess([], code, body, stderr)

    COMMAND = ["gh", "api", f"repos/intigraph/quipu/commits/{SHA}/check-runs?per_page=100"]

    def test_canonical_slug_matches_the_package_repository(self):
        package = tomllib.loads((Path(__file__).resolve().parents[1] / "Cargo.toml").read_text())
        self.assertEqual(REPO, "intigraph/quipu")
        self.assertEqual(package["package"]["repository"].removesuffix(".git"),
                         f"https://github.com/{REPO}")

    def test_exact_command_and_verdict_for_default_and_named_provider(self):
        cases = ((check(1), 0, "ready=true\n", "READY"),
                 (check(1, conclusion="failure"), 1, "ready=false\n", "FAILED"),
                 (check(1, "queued", None), 0, "ready=false\n", "DEFERRED"),
                 (check(1, app="external-ci"), 0, "ready=false\n", "DEFERRED"))
        for provider in (None, "github"):
            for run, expected, ready, word in cases:
                with self.subTest(provider=provider, verdict=word):
                    code, output, calls, log, _ = self.invoke([self.result(run)], provider)
                    self.assertEqual((code, output, calls), (expected, ready, [self.COMMAND]))
                    self.assertIn(f"{word}: Release correctness on exact SHA {self.SHA}", log)

    def test_unreadable_checks_stay_deferred_with_the_same_detail(self):
        for result, detail in ((self.result(code=1, stderr="denied\n"), "denied"),
                               (self.result(code=1), "gh api failed without an error message"),
                               (self.result(stdout="not json"), "Expecting value")):
            with self.subTest(detail=detail):
                code, output, calls, log, _ = self.invoke([result])
                self.assertEqual((code, output, calls), (0, "ready=false\n", [self.COMMAND]))
                self.assertIn(f"{self.SHA}: could not read checks: {detail}", log)

    def test_a_read_failure_is_retried(self):
        code, output, calls, _, _ = self.invoke(
            [self.result(code=1, stderr="busy"), self.result(check(1))], attempts="3")
        self.assertEqual((code, output, calls), (0, "ready=true\n", [self.COMMAND] * 2))

    def test_unknown_provider_refuses_before_any_command(self):
        for provider in ("forgejo", "gitlab", "GitHub", ""):
            with self.subTest(provider=provider):
                code, output, calls, _, err = self.invoke(
                    AssertionError("live command"), provider, attempts="3")
                self.assertEqual((code, output, calls), (2, None, []))
                self.assertIn(f"unknown forge provider {provider!r}", err)


if __name__ == "__main__":
    unittest.main()
