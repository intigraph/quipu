#!/usr/bin/env python3
"""Tests for reactive-observer-log.py."""

import importlib.util
import json
import pathlib
import unittest

SPEC = importlib.util.spec_from_file_location(
    "probe", pathlib.Path(__file__).with_name("reactive-observer-log.py")
)
probe = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(probe)


def line(event, **fields):
    return "Dec 23 10:00:00 host quipu[1]: " + json.dumps({"event": event, **fields})


def cost(ms, woken=(), skipped=(), failed=()):
    return {
        "elapsed_ms": ms,
        "asserted": 1,
        "retracted": 0,
        "rules_woken": list(woken),
        "rules_skipped": list(skipped),
        "rules_failed": list(failed),
    }


class Probe(unittest.TestCase):
    def test_a_log_without_observers_still_reports_hooks(self):
        out = probe.read(
            [
                "not json {",
                line("write_stage_end", durations_ms={"hooks": 9.0}),
                line("write_observation_end", durations_ms={"hooks": 6.0, "store_held": 80.0}),
                line("write_observation_end", durations_ms={"hooks": 130.0, "store_held": 200.0}),
            ]
        )
        self.assertEqual(out["write_lines"], 2)
        self.assertEqual(out["hooks_ms"]["p50"], 6.0)
        self.assertEqual(out["hooks_ms"]["max"], 130.0)
        self.assertEqual(out["hooks_ms"]["over_100ms"], 1)
        self.assertEqual(out["store_held_ms"]["sum"], 280.0)
        self.assertEqual(out["observers"], {})

    def test_every_write_line_contributes_its_observers(self):
        out = probe.read(
            [
                line("write_observation_end", observers={"datalog": cost(5.0, ["R1", "R2"], ["R2"])}),
                line("write_observation", store_held_ms=3.0, observers={"owl": cost(1.0)}),
                line("update_observation", store_held_ms=4.0, observers={"datalog": cost(7.0, ["R1"])}),
            ]
        )
        datalog = out["observers"]["datalog"]
        self.assertEqual(datalog["elapsed_ms"]["writes"], 2)
        self.assertEqual(datalog["elapsed_ms"]["sum"], 12.0)
        self.assertEqual(datalog["asserted"], 2)
        self.assertEqual(out["rule_writes"]["R1"]["woken"], 2)
        self.assertEqual(out["rule_writes"]["R2"], {"woken": 1, "skipped": 1, "failed": 0})
        self.assertEqual(out["store_held_ms"]["sum"], 7.0)


if __name__ == "__main__":
    unittest.main()
