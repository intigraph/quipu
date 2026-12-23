"""Offline checks of the recorded graph-variable runs."""

import json
from pathlib import Path
import unittest

HERE = Path(__file__).parent


def load(name):
    data = json.loads((HERE / f"graph-variable-{name}.json").read_text())
    return data, {row["name"]: row for row in data["pairs"]}, {row["name"]: row for row in data["inbox"]}


def answer(row, arm):
    return sorted([r["g"], r["m"].rsplit("/", 1)[-1]] for r in row[arm]["body"]["rows"])


class GraphVariableTests(unittest.TestCase):
    def test_same_queries_ran_before_and_after(self):
        before, after = load("before"), load("after")
        self.assertEqual({n: r["query"] for n, r in before[1].items()},
                         {n: r["query"] for n, r in after[1].items()})
        self.assertEqual(before[0]["message_ids"], after[0]["message_ids"])
        self.assertNotEqual(before[0]["quipu_sha"], after[0]["quipu_sha"])

    def test_server_commit_is_the_recorded_one(self):
        for name in ("before", "after"):
            data = load(name)[0]
            self.assertEqual([v["git_sha"] for v in data["server_versions"]], [data["quipu_sha"]] * 2)

    def test_before_lost_rows_behind_http_200(self):
        _, pairs, inbox = load("before")
        for name, found in (("values_from_named_owned", 0), ("values_from_named_both", 1)):
            split = pairs[name]["split"]
            self.assertEqual((split["status"], split["body"]["count"]), (200, found))
            self.assertGreater(len(pairs[name]["expected"]), found)
        self.assertNotEqual(inbox["list"]["split"]["exit"], 0)

    def test_after_returns_the_known_messages_on_both_stores(self):
        data, pairs, inbox = load("after")
        for name, row in pairs.items():
            if isinstance(row["expected"], int):
                self.assertEqual(row["split"]["status"], row["expected"], name)
                self.assertIn("error", row["split"]["body"], name)
                continue
            for arm in ("single", "split"):
                self.assertEqual(answer(row, arm), sorted(row["expected"]), f"{name} {arm}")
        self.assertEqual(len(pairs["values_both"]["expected"]), 3)
        self.assertEqual(len(pairs["fixed_owned"]["expected"]), 2)
        known = sorted(data["message_ids"].values())
        for name in ("list", "list_unread", "list_unread_no_ttl", "list_everyone", "inbox"):
            for arm in ("single", "split"):
                self.assertEqual(inbox[name][arm]["ids"], known, f"{name} {arm}")


if __name__ == "__main__":
    unittest.main()
