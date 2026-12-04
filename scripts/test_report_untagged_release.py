#!/usr/bin/env python3
"""Offline controls for the Release missing-tag diagnostic.

# arming: ci; changelog-verify-test and the Release workflow.
"""
import contextlib
import io
import os
import unittest
from unittest.mock import patch

import report_untagged_release as report


class MissingTag(unittest.TestCase):
    def test_failed_step_is_named(self):
        with patch.object(report, "api", side_effect=[
            {"workflow_runs": [{"id": 12, "status": "completed", "conclusion": "failure"}]},
            {"jobs": [{"name": "Release-plz", "steps": [
                {"name": "Require CI", "conclusion": "failure"}]}]},
        ]):
            self.assertEqual(report.reason("example/project", "abc"),
                             "Release-plz / Require CI (failure)")

    def test_active_retry_is_reported_without_old_failure(self):
        with patch.object(report, "api", side_effect=[{"workflow_runs": [
            {"id": 13, "status": "in_progress"},
            {"id": 12, "status": "completed", "conclusion": "failure"},
        ]}, {"jobs": []}]) as api:
            self.assertIn("13 is in_progress", report.reason("example/project", "abc"))
            self.assertEqual(api.call_count, 2)

    def test_failed_step_is_visible_while_verifier_job_is_still_running(self):
        with patch.object(report, "api", side_effect=[
            {"workflow_runs": [{"id": 12, "status": "in_progress"}]},
            {"jobs": [{"name": "Release-plz", "steps": [
                {"name": "Check coverage", "conclusion": "failure"}]}]},
        ]):
            self.assertIn("Check coverage (failure)", report.reason("example/project", "abc"))

    def test_missing_run_is_explicit(self):
        with patch.object(report, "api", return_value={"workflow_runs": []}):
            self.assertIn("no Release run found", report.reason("example/project", "abc"))

    def test_tagged_release_needs_no_api_read(self):
        with patch.object(report, "git", return_value="abc"), \
                patch.object(report, "version_at", return_value="1.2.3"), \
                patch.object(report, "tag_exists", return_value=True), \
                patch.object(report, "api") as api:
            self.assertEqual(report.main(), 0)
            api.assert_not_called()

    def test_annotation_includes_version_commit_and_reason(self):
        output = io.StringIO()
        with patch.object(report, "git", return_value="later"), \
                patch.object(report, "version_at", return_value="1.2.3"), \
                patch.object(report, "tag_exists", return_value=False), \
                patch.object(report, "release_commit", return_value="release-sha"), \
                patch.object(report, "reason", return_value="Build / Compile (failure)"), \
                patch.dict(os.environ, {"GITHUB_REPOSITORY": "example/project", "GITHUB_STEP_SUMMARY": ""}), \
                contextlib.redirect_stdout(output):
            self.assertEqual(report.main(), 0)
        self.assertIn("release v1.2.3 merged at release-sha but untagged: "
                      "Build / Compile (failure)", output.getvalue())


if __name__ == "__main__":
    unittest.main()
