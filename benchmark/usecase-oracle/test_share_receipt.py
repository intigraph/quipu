"""Share application receipt contract, separate from frozen generic fixtures."""
import copy
import unittest

from oracle import evaluate
from share_receipt_case import CASE


class ShareReceiptTests(unittest.TestCase):
    def observation(self):
        return copy.deepcopy({"current": CASE["expected_current"],
                              "history": CASE["expected_history"],
                              "report": CASE["expected_report"],
                              "transactions": CASE["expected_transactions"]})

    def test_share_noop_requires_exactly_one_empty_application_receipt(self):
        self.assertEqual(CASE["path"], "share")
        self.assertTrue(evaluate(CASE, self.observation())["correct"])
        for transactions in [[], CASE["expected_transactions"] * 2,
                             [{"role": "decide", "close": [], "assert": []}],
                             [{"role": "receive", "close": [], "assert": ["unexpected"]}]]:
            with self.subTest(transactions=transactions):
                observation = self.observation()
                observation["transactions"] = transactions
                result = evaluate(CASE, observation)
                self.assertFalse(result["correct"])
                self.assertFalse(result["transactions_match"])

    def test_generic_noop_fixtures_remain_without_transactions(self):
        from temporal_cases import CASES
        frozen = {"C1b", "C2a", "C2b", "C5b-ours"}
        selected = [case for case in CASES if case["case"] in frozen]
        self.assertEqual(len(selected), 4)
        for case in selected:
            self.assertEqual(case["expected_transactions"], [])


if __name__ == "__main__":
    unittest.main()
