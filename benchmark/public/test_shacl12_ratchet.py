"""Pass losses cannot hide behind gains, removed rows, or weakened baselines."""
import copy
import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest

import shacl12_ratchet as r


def report():
    rows = [{"id": f"urn:test:{index:04}", "action": "Validate",
             "batch": {"status": "failed"}} for index in range(592)]
    rows[0]["batch"] = {"status": "passed", "comparison": "report"}
    rows[1]["action"] = "EvalNodeExpr"
    rows[2]["action"] = "Infer"
    return {"schema": "quipu-shacl12-results/v2", "suite_revision": r.SUITE_REVISION,
            "cases": 592, "results": rows}


def baseline(candidate):
    return {"schema": r.SCHEMA, "suite_revision": r.SUITE_REVISION,
            "inventory_sha256": r.inventory_digest(candidate), "passing_ids": r.passing_ids(candidate)}


class RatchetTests(unittest.TestCase):
    def test_real_cli_green_and_planted_regression_red(self):
        with tempfile.TemporaryDirectory() as directory, contextlib.redirect_stdout(io.StringIO()) as output:
            root = Path(directory)
            results, expected = root / "results.json", root / "baseline.json"
            results.write_text(json.dumps(report()))
            args = ["--results", str(results), "--baseline", str(expected)]
            self.assertEqual(r.main(["update", *args]), 0)
            self.assertEqual(r.main(["check", *args]), 0)
            self.assertEqual(r.main(["control", *args]), 0)
            self.assertIn("planted regression rejected", output.getvalue())
            broken = report()
            broken["results"][0]["batch"]["status"] = "error"
            results.write_text(json.dumps(broken))
            self.assertEqual(r.main(["check", *args]), 1)
            self.assertEqual(r.main(["update", *args]), 1)
            self.assertEqual(r.main(["control", *args]), 1)

    def test_same_passes_green(self):
        candidate = report()
        self.assertEqual(r.check(candidate, baseline(candidate)), [])

    def test_equal_count_swap_is_a_regression_and_requires_update(self):
        candidate = report()
        expected = baseline(candidate)
        candidate["results"][0]["batch"]["status"] = "failed"
        candidate["results"][1]["batch"] = {"status": "passed", "comparison": "nodes"}
        errors = "\n".join(r.check(candidate, expected))
        self.assertIn("no longer passing", errors)
        self.assertIn("new passes", errors)

    def test_new_pass_requires_baseline_in_same_change(self):
        candidate = report()
        expected = baseline(candidate)
        candidate["results"][1]["batch"] = {"status": "passed", "comparison": "nodes"}
        self.assertIn("new passes", r.check(candidate, expected)[0])
        self.assertEqual(r.check(candidate, baseline(candidate), expected), [])

    def test_target_branch_passes_cannot_be_removed(self):
        candidate = report()
        previous = baseline(candidate)
        candidate["results"][1]["batch"] = {"status": "passed", "comparison": "nodes"}
        candidate["results"][0]["batch"]["status"] = "failed"
        self.assertIn("entries removed", r.check(candidate, baseline(candidate), previous)[0])

    def test_panic_timeout_unsupported_and_boolean_only_are_not_passes(self):
        for verdict in ({"status": "error"}, {"status": "unsupported"}, {"status": "passed"}):
            candidate = report()
            expected = baseline(candidate)
            candidate["results"][0]["batch"] = verdict
            self.assertIn("no longer passing", r.check(candidate, expected)[0])

    def test_only_vacuous_unique_values_pass_may_be_removed(self):
        candidate = report()
        candidate["results"][3]["id"] = r.VACUOUS_UNIQUE_VALUES
        candidate["results"][3]["batch"] = {"status": "passed", "comparison": "report"}
        previous = baseline(candidate)
        candidate["results"][3]["batch"] = {"status": "error"}
        self.assertEqual(r.check(candidate, baseline(candidate), previous), [])
        self.assertIn("no longer passing", "\n".join(r.check(candidate, previous)))
        candidate["results"][0]["batch"]["status"] = "failed"
        candidate["results"][1]["batch"] = {"status": "passed", "comparison": "nodes"}
        self.assertIn("entries removed", "\n".join(r.check(candidate, baseline(candidate), previous)))

    def test_inventory_changes_and_duplicates_fail(self):
        candidate = report()
        expected = baseline(candidate)
        candidate["results"][-1]["id"] = "urn:changed"
        self.assertIn("inventory differs", r.check(candidate, expected)[0])
        candidate["results"][-1] = copy.deepcopy(candidate["results"][0])
        with self.assertRaisesRegex(ValueError, "unique"):
            r.check(candidate, expected)

    def test_legacy_boolean_report_rejected(self):
        candidate = report()
        candidate["schema"] = "quipu-shacl12-verdicts/v1"
        with self.assertRaisesRegex(ValueError, "strict"):
            r.passing_ids(candidate)


if __name__ == "__main__":
    unittest.main()
