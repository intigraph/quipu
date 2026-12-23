"""Offline checks of the route table and the recorded read-only run."""

import json
from pathlib import Path
import unittest

import read_only

HERE = Path(__file__).parent
TABLE = json.loads((HERE / "read-only-routes.json").read_text())
RUN = json.loads((HERE / "read-only-results.json").read_text())


class ReadOnlyTests(unittest.TestCase):
    def test_a_new_or_removed_route_is_reported(self):
        self.assertEqual(read_only.coverage(TABLE), [])
        writes = dict(TABLE["writes"])
        del writes["POST /knot"]
        writes["POST /gone"] = {}
        self.assertEqual(read_only.coverage({**TABLE, "writes": writes}), [
            "POST /knot: registered write has no matrix entry",
            "POST /gone: matrix entry is not a registered write"])

    def test_recorded_run_refused_every_write_and_changed_nothing(self):
        self.assertEqual((RUN["status"], RUN["failures"], RUN["server"][2]), ("PASS", [], "git_dirty: false"))
        for server, rows in RUN["routes"].items():
            self.assertTrue(all(row["unchanged"] and row["attempts"] == len(RUN["readers"]) for row in rows), server)
            for row in rows:
                if row["class"] == "write":
                    unmounted = TABLE["writes"][row["route"]].get("unmounted")
                    self.assertEqual(row["status"], 404 if unmounted else 401, row["route"])
            self.assertEqual(*RUN["store"][server]["watermark_tx"])
            self.assertEqual(*RUN["store"][server]["rows"])

    def test_previous_release_never_makes_a_reader_a_writer(self):
        previous = RUN["previous_release"]
        self.assertEqual((previous["read_auth_bearer"]["started"], previous["read_auth_bearer"]["exit"]), (False, 2))
        self.assertEqual(previous["read_auth_open"]["reader_write_statuses"], [401, 404])


if __name__ == "__main__":
    unittest.main()
