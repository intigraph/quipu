"""Offline controls for refusing misleading lab comparisons and percentiles."""

import unittest

from acceptance import percentiles
from matrix import logical


class EvidenceControls(unittest.TestCase):
    def test_failed_updates_cannot_supply_success_percentiles(self):
        self.assertEqual(percentiles([{"exit": 1, "seconds": .001}]), {
            "successes": 0, "p50_seconds": None, "p95_seconds": None})
        rows = [{"exit": 0, "seconds": i} for i in range(1, 21)]
        rows.append({"exit": 1, "seconds": 10000})
        self.assertEqual(percentiles(rows), {
            "successes": 20, "p50_seconds": 10.5, "p95_seconds": 19})

    def test_comparison_preserves_revisions_and_provenance_order(self):
        a = {"revision": 2, "tx": 30, "events": ["create", "edit"]}
        b = {"revision": 2, "tx": 300, "events": ["create", "edit"]}
        self.assertEqual(logical(a), logical(b))
        b["revision"] = 3
        self.assertNotEqual(logical(a), logical(b))
        b["revision"] = 2
        b["events"].reverse()
        self.assertNotEqual(logical(a), logical(b))


if __name__ == "__main__":
    unittest.main()
