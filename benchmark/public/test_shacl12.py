"""Controls for honest SHACL 1.2 inventory and verdict reporting."""
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import shacl12 as h


def iri(value):
    return {"kind": "iri", "value": value}


def blank(value):
    return {"kind": "blank", "value": value}


class HarnessTests(unittest.TestCase):
    def test_list_cycle_is_not_an_empty_inventory(self):
        head = blank("head")
        graph = h.Graph([[head, h.RDF + "first", iri("urn:test")],
                         [head, h.RDF + "rest", head]])
        with self.assertRaisesRegex(ValueError, "cyclic"):
            list(graph.items(head))

    def test_remote_and_escaping_graphs_are_refused(self):
        with self.assertRaisesRegex(ValueError, "local"):
            h.local_path("https://example.org/data", Path("/tmp/suite"))
        with self.assertRaisesRegex(ValueError, "escapes"):
            h.local_path("file:///tmp/other", Path("/tmp/suite"))

    def test_only_reachable_approved_entries_count(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            manifest = iri((root / "manifest.ttl").as_uri())
            head, rest = blank("head"), blank("rest")
            approved, proposed = iri(root.as_uri() + "/approved"), iri(root.as_uri() + "/proposed")
            rows = [[manifest, h.MF + "entries", head],
                    [head, h.RDF + "first", approved], [head, h.RDF + "rest", rest],
                    [rest, h.RDF + "first", proposed], [rest, h.RDF + "rest", iri(h.RDF + "nil")],
                    [approved, h.MF + "status", iri(h.SHT + "approved")],
                    [approved, h.RDF + "type", iri(h.SHT + "EvalNodeExpr")],
                    [approved, h.MF + "action", blank("action")]]
            with patch.object(h, "invoke", return_value=({"triples": rows}, "")):
                cases = h.discover(root, Path("adapter"))
            self.assertEqual(len(cases), 1)
            self.assertEqual(cases[0]["id"], h.SUITE_BASE + "approved")

    def test_unavailable_validator_is_not_a_correct_rejection(self):
        self.assertEqual(h.verdict(None, False, "unavailable")["status"], "error")
        self.assertEqual(h.verdict("false", False)["status"], "error")
        self.assertEqual(h.verdict(False, False)["status"], "passed")

    def test_node_expression_uses_engine_result_and_earl_passes_only_compared_terms(self):
        case = {"id": "urn:test", "entry": "urn:test", "action": "EvalNodeExpr",
                "fixture_path": Path("/tmp/fixture"), "expected_nodes": [iri("urn:node")],
                "ignore_order": False}
        with patch.object(h, "invoke", return_value=({"nodes": [iri("urn:node")]}, "")) as invoke:
            row = h.measure(case, Path("adapter"), 1)
        self.assertIn("--eval-node-expr", invoke.call_args.args)
        self.assertEqual(row["batch"]["status"], "passed")
        self.assertIn("earl:passed", h.earl([row], "urn:subject", "revision"))
        self.assertEqual(row["write"]["status"], "unsupported")

    def test_divergence_is_recorded_even_when_batch_is_wrong(self):
        case = {"id": "urn:test", "action": "Validate", "expected": False,
                "data": Path("/tmp/data"), "shapes": Path("/tmp/shapes"), "expected_report": []}
        with patch.object(h, "invoke", side_effect=[({"conforms": True}, ""), ({"triples": []}, ""),
                          ({"modes": {mode: {"conforms": False, "writes": []}
                                      for mode in h.MODES}}, "")]):
            row = h.measure(case, Path("adapter"), 1)
        self.assertEqual(row["batch"]["status"], "failed")
        self.assertEqual(row["divergences"], sorted(h.MODES))

    def test_timeout_is_error_not_expected_failure_success(self):
        with patch.object(h.subprocess, "run", side_effect=subprocess.TimeoutExpired("adapter", 1)):
            self.assertEqual(h.invoke(Path("adapter")), (None, "timeout"))

    def test_normal_report_does_not_satisfy_expected_failure(self):
        case = {"id": "urn:test", "action": "Validate", "expected": "failure",
                "data": Path("/tmp/data"), "shapes": Path("/tmp/shapes"), "expected_report": []}
        with patch.object(h, "invoke", side_effect=[({"conforms": True}, ""),
                          (None, "unavailable")]):
            row = h.measure(case, Path("adapter"), 1)
        self.assertEqual(row["batch"]["status"], "failed")
        self.assertEqual(row["write"]["status"], "error")

    def test_earl_does_not_promote_boolean_matches_to_full_conformance(self):
        row = {"id": "https://example.org/test", "batch": {"status": "passed"},
               "write": {"status": "unsupported"}}
        result = h.earl([row], "urn:quipu:test", "revision")
        self.assertIn("earl:cantTell", result)
        self.assertIn("earl:untested", result)
        self.assertNotIn("earl:passed", result)
        self.assertIn(json.dumps("revision"), result)


if __name__ == "__main__":
    unittest.main()
