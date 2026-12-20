"""Defeated controls for the native answer checker, without a store."""
import unittest

from asof_cases import CASE
from oracle import evaluate
from competency import check, check_intervals


class CompetencyTests(unittest.TestCase):
    def setUp(self):
        self.capture = {
            key.removeprefix("expected_"): value
            for key, value in CASE.items() if key.startswith("expected_")
        }
        self.capture.update(pins={"receive": 8, "decide": 9}, native_transactions=[
            {"id": 8, "role": "receive"}, {"id": 9, "role": "decide"}])
        self.envelope = {
            "schema": "quipu-native-capture/v1", "case": CASE["case"],
            "path": "share", "native": {"outcome": "promoted"},
            "before_tx": 7, "after_tx": 9, "capture": self.capture,
        }

    def test_identity_and_outcome(self):
        check(CASE, "share", self.envelope)
        for change in [{"path": "fork-promote"}, {"case": "other"},
                       {"native": {"outcome": "error"}}, {"after_tx": 10}]:
            with self.assertRaises(ValueError):
                check(CASE, "share", self.envelope | change)

    def test_wrong_pin(self):
        self.capture["pins"]["receive"] = 9
        with self.assertRaisesRegex(ValueError, "pin"):
            check(CASE, "share", self.envelope)

    def test_extra_facts_and_duplicate_history(self):
        for key, extra in [("current", "unexpected"), ("history", self.capture["history"][0])]:
            bad = self.capture | {key: self.capture[key] + [extra]}
            self.assertFalse(evaluate(CASE, bad)["facts_match"])
            with self.assertRaises(ValueError):
                check(CASE, "share", self.envelope | {"capture": bad})

    def test_absent_report_is_only_a_facts_pass(self):
        result = evaluate(CASE, self.capture | {"report": {}})
        self.assertTrue(result["facts_match"])
        self.assertFalse(result["correct"])

    def test_interval_boundaries(self):
        def row(start, end):
            return {"from": start, "to": end}

        check_intervals([row(1, 3), row(2, 2), row(3, None)])
        for rows in [[row(3, 2)], [row(1, 3), row(2, None)], [row(1, None), row(2, 3)]]:
            with self.assertRaises(ValueError):
                check_intervals(rows)
