"""Controls for the SHACL 1.2 write parity regression gate."""
from copy import deepcopy
import unittest

import shacl12 as h
import shacl12_parity as p


def output():
    return {"batch": {"conforms": True}, "triples": 1, "modes": {
        mode: {"conforms": True, "writes": [{"accepted": True, "count": 1}],
               "atomic": {"accepted": True, "count": 1}} for mode in h.MODES}}


class ParityTests(unittest.TestCase):
    def row(self, out=None):
        return p.classify({"id": h.SUITE_BASE + "control", "expected": True},
                          out or output(), "")

    def test_every_completed_split_checks_the_real_gate_verdict(self):
        out = output()
        out["modes"]["per_triple"]["atomic"] = {"accepted": False, "rejection": "shacl"}
        row = self.row(out)
        self.assertEqual(p.inventory([row])["differences"],
                         [["control", "atomic", "per_triple", False, True]])

    def test_unavailable_gate_is_an_error_not_a_rejection(self):
        out = output()
        out["modes"]["single"]["atomic"] = {"accepted": None, "error": "store unavailable"}
        row = self.row(out)
        self.assertIsNone(row["atomic"]["single"])
        self.assertTrue(row["errors"])
        self.assertEqual(p.inventory([row])["differences"], [])

    def test_missing_modes_and_incomplete_atomic_writes_fail(self):
        out = output()
        del out["modes"]["single"]
        out["modes"]["per_triple"]["atomic"]["count"] = 0
        self.assertEqual(len(self.row(out)["errors"]), 2)

    def test_empty_document_does_not_claim_atomic_or_independent_parity(self):
        out = output()
        out["triples"] = 0
        for mode in out["modes"].values():
            mode.update(conforms=None, writes=[])
        row = self.row(out)
        self.assertEqual(len(row["refusals"]), 14)
        self.assertTrue(all(value is None for value in row["atomic"].values()))

    def test_refusal_is_preserved_even_if_another_write_was_rejected(self):
        out = output()
        out["modes"]["single"].update(conforms=None, writes=[
            {"accepted": False, "rejection": "shacl"},
            {"accepted": None, "error": p.REFUSAL + "; submit a document"}])
        row = self.row(out)
        self.assertIsNone(row["independent"]["single"])
        self.assertEqual(row["refusals"], [["independent", "single", p.REFUSAL]])

    def test_ledger_cannot_hide_lost_whole_graph_coverage_or_new_differences(self):
        rows = []
        for i in range(274):
            row = self.row()
            row["id"] = str(i)
            rows.append(row)
        ledger = {**p.inventory(rows), "limitations": {}}
        self.assertEqual(p.gate(rows, ledger), [])
        changed = deepcopy(rows)
        changed[0]["atomic"]["single"] = False
        self.assertTrue(any("NEW differences" in error for error in p.gate(changed, ledger)))
        changed = deepcopy(rows)
        changed[0]["batch"] = None
        self.assertTrue(any("STALE whole_graph_passes" in error for error in p.gate(changed, ledger)))
        self.assertTrue(p.gate(rows[:-1], ledger))

    def test_a_documented_exception_is_exact_and_cannot_become_stale(self):
        row = self.row()
        row["independent"]["single"] = False
        ledger = {**p.inventory([row]), "limitations": {}}
        self.assertTrue(any("limitation" in error for error in p.gate([row], ledger)))
        ledger["limitations"]["control"] = "Independent incomplete prefixes are refused."
        self.assertFalse(any("limitation" in error for error in p.gate([row], ledger)))
        row["independent"]["single"] = True
        self.assertTrue(any("STALE differences" in error for error in p.gate([row], ledger)))


if __name__ == "__main__":
    unittest.main()
