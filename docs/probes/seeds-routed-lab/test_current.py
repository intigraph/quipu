"""Offline checks of the current release lab's comparison rules."""

import json
from pathlib import Path
import unittest

from current import facts, history
from evidence import timing


class CurrentChecks(unittest.TestCase):
    def test_dependency_clock_is_not_an_actor_or_edge(self):
        def row(second, actor="lab", relation="blocks"):
            origin = ["target", relation, f"2026-12-23T00:00:{second:02}Z", actor]
            return facts([{"s": "item", "p": "https://seeds.local/ontology/dependencyOrigin",
                           "o": json.dumps(origin)}])
        self.assertEqual(row(0), row(1))
        self.assertNotEqual(row(0), row(0, "other"))
        self.assertNotEqual(row(0), row(0, relation="parent-child"))

    def test_history_requires_owner_order_and_all_versions(self):
        owner = {"store_id": "store", "log_epoch": "epoch"}
        versions = [{"revision": i, "tx": i * 2, "title": "Lab control",
                     "status": "closed" if i == 7 else "open"} for i in range(1, 9)]
        response = {"versions": versions, "owner": owner}
        self.assertTrue(history(response, owner))
        self.assertFalse(history(response, None))
        versions[3]["tx"] = 6
        self.assertFalse(history(response, owner))
        versions.pop(3)
        self.assertFalse(history(response, owner))

    def test_isolation_cannot_pass_with_a_failed_or_late_sample(self):
        pair = json.loads(Path(__file__).with_name("results.json").read_text())["timed_pair"]
        self.assertTrue(all(timing(pair).values()))
        sample = pair["routed"]["loaded"][0]
        sample["exit"] = 1
        self.assertFalse(timing(pair)["routed_loaded"])
        sample["exit"] = 0
        sample["start_seconds"] = pair["routed"]["publication"]["end_seconds"]
        self.assertFalse(timing(pair)["routed_overlap"])
        pair["routed"]["publication"]["seconds"] = 1.26 * pair["legacy"]["publication"]["seconds"]
        self.assertFalse(timing(pair)["publication_ratio"])
