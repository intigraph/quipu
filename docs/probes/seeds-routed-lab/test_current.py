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


class ReleaseEvidence(unittest.TestCase):
    def load(self, kind):
        data = json.loads(Path(__file__).with_name(f"release-{kind}.json").read_text())
        self.assertEqual(data["quipu_sha"], "3506d1297f5958d9f787336013b0e61029233152")
        self.assertEqual(data["seeds_source_sha"], "ee5f9c3e082c94d2b077f8e40ee1f682fb7c1a0a")
        self.assertEqual(data["seeds"]["version"], "0.44.10")
        self.assertTrue(data["matrix_complete"])
        self.assertEqual(data["status"], "MEASURED_REQUIRES_REVIEW")
        return data

    def test_timing_failure_is_visible(self):
        data = self.load("timed")
        pair = data["timed_pair"]
        self.assertEqual({key for key, ok in timing(pair).items() if not ok}, {"legacy_loaded", "p95"})
        self.assertIsNone(pair["legacy"]["loaded_summary"]["p95_seconds"])
        for start, code in [(153, 8), (213, 0)]:
            commands = data["commands"][start:start + 20]
            self.assertEqual({c["argv"][-1] for c in commands}, {f"Timing {i}" for i in range(20, 40)})
            for command in commands:
                self.assertEqual(command["exit"], code)
                body = json.loads(command["stdout"])
                if code:
                    self.assertEqual(body["error"]["code"], "INDETERMINATE")
                else:
                    self.assertEqual(body[0]["title"], command["argv"][-1])

    def test_matrix_diagnostics(self):
        data = self.load("matrix")
        checks = {r["operation"]: r for r in data["matrix"]}
        pins = {"pinned_list", "pinned_show", "pinned_list_profile", "pinned_show_profile"}
        self.assertEqual({k for k, v in checks.items() if not v["pass"]}, pins)
        for name in pins:
            left, right = (data["commands"][i] for i in checks[name]["commands"])
            self.assertEqual(left["exit"], 0)
            self.assertEqual(left["argv"][8:], right["argv"][8:])
            self.assertEqual(right["exit"], 5 if name.endswith("profile") else 1)
        for i, index in enumerate(checks["history"]["commands"]):
            command = data["commands"][index]
            self.assertEqual(command["exit"], 0)
            self.assertTrue(history(json.loads(command["stdout"]), data["history_owner"] if i else None))
        races = [data["commands"][i] for i in checks["claim_race"]["commands"]]
        for arm in (races[:2], races[2:]):
            self.assertEqual({r["argv"][6] for r in arm}, {"race-a", "race-b"})
            self.assertEqual(sorted(r["exit"] for r in arm), [0, 4])
        controls = data["controls"]
        self.assertTrue(all(row["pass"] for row in controls.values()))
        self.assertEqual(controls["unavailable_owner"]["status"], 503)
        self.assertEqual(controls["unavailable_owner"]["body"]["outcome"], "incomplete-read")
        self.assertEqual(data["commands"][controls["missing_list"]["command"]]["exit"], 1)
        for case in ("no_authority", "wrong_bearer"):
            self.assertEqual(controls[case]["status"], 403)
