#!/usr/bin/env python3
"""Success and failure controls for the offline latency window check."""

import copy
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest

import latency_windows as windows

ROOT = Path(__file__).resolve().parents[1]
MATCHED = ROOT / "tests/fixtures/latency-windows/matched.json"


def shift_day(doc):
    for hour in doc["candidate"]:
        hour["start"] = hour["start"].replace("2026-01-01", "2026-01-02")


def set_counts(hour, **counts):
    """Put every request at or below 0.75 s except the counts given per edge."""
    total = hour["buckets"]["+Inf"]
    for edge in windows.EDGES:
        hour["buckets"][edge] = counts.get(edge, total if edge not in ("0.005", "0.025") else 0)


def slow(doc, arm, at_one_second):
    """Give one 200-request hour this many requests at or below 1 s."""
    fast = {edge: 0 for edge in windows.EDGES[:6]}
    set_counts(doc[arm][3], **fast, **{"1": at_one_second})


def move_request(doc):
    doc["candidate"][5]["requests"]["hybrid"] -= 1
    doc["candidate"][5]["requests"]["keyword"] += 1


def add_request(doc):
    hour = doc["candidate"][5]
    hour["requests"]["hybrid"] += 1
    hour["buckets"]["+Inf"] += 1


def zero(doc):
    doc["legacy"][2]["requests"] = {}
    doc["legacy"][2]["buckets"] = dict.fromkeys(windows.EDGES, 0)


REJECTED = {
    "revision differs between arms": (
        lambda d: [h.update(revision="b" * 40) for h in d["candidate"]], "revision mismatch"),
    "revision changes inside both arms": (
        lambda d: [d[a][9].update(revision="b" * 40) for a in windows.ARMS], "revision mismatch"),
    "abbreviated revision": (lambda d: d["legacy"][0].update(revision="aaaaaaa"), "full lowercase commit SHA"),
    "different mix, same load": (move_request, "hour 5: workload mix mismatch"),
    "different load": (add_request, "hour 5: workload mix mismatch"),
    "mix does not cover the histogram": (
        lambda d: d["legacy"][5]["requests"].pop("keyword"), "do not add up"),
    "different day": (shift_day, "hour 0: timing mismatch"),
    "class with zero requests": (
        lambda d: d["legacy"][5]["requests"].update(unused=0), "each class to a positive integer"),
    "null hour": (lambda d: d["legacy"].__setitem__(7, None), "legacy hour 7: missing sample"),
    "null bucket": (lambda d: d["candidate"][7]["buckets"].update({"1": None}), "no count for le=1"),
    "absent bucket": (lambda d: d["candidate"][7]["buckets"].pop("+Inf"), "no count for le=+Inf"),
    "extra bucket": (lambda d: d["candidate"][7]["buckets"].update({"2": 200}), "unexpected bucket"),
    "zero samples": (zero, "legacy hour 2: zero samples"),
    "23 hours": (lambda d: [d[a].pop() for a in windows.ARMS], "23 of 24 hours"),
    "25 hours": (lambda d: d["legacy"].append(copy.deepcopy(d["legacy"][0])), "25 of 24 hours"),
    "gap in both arms": (
        lambda d: [d[a][23].update(start="2026-01-02T00:00:00Z") for a in windows.ARMS], "gap or overlap"),
    "overlap at the end of both arms": (
        lambda d: [d[a][23].update(start=d[a][22]["start"]) for a in windows.ARMS], "gap or overlap"),
    "repeated hour": (lambda d: d["legacy"].__setitem__(4, d["legacy"][3]), "gap or overlap"),
    "missing arm window": (lambda d: d.update(candidate=None), "candidate: missing window"),
    "falling cumulative count": (
        lambda d: d["legacy"][1]["buckets"].update({"0.5": 0}), "cumulative non-negative integers"),
    "boolean count": (lambda d: d["legacy"][1]["buckets"].update({"0.005": False}), "cumulative non-negative"),
    "not marked synthetic": (lambda d: d.update(synthetic=False), "only synthetic"),
    "unknown schema": (lambda d: d.update(schema="v0"), "schema must be"),
    "unknown key": (lambda d: d.update(note="x"), "exactly the keys"),
    "legacy p95 exactly 1 s": (lambda d: slow(d, "legacy", 190), "legacy hour 3: p95 1.0s"),
    "candidate p95 above 1 s": (lambda d: slow(d, "candidate", 180), "candidate hour 3: p95"),
    "p95 beyond the last finite edge": (
        lambda d: set_counts(d["legacy"][3], **{e: 100 for e in windows.BOUNDS[2:]}), "p95 >30s"),
}


class LatencyWindows(unittest.TestCase):
    def setUp(self):
        self.document = json.loads(MATCHED.read_text())

    def test_matched_day_passes_without_authorizing_traffic(self):
        report = windows.validate(self.document)
        self.assertEqual((report["status"], report["problems"]), ("pass", []))
        self.assertIs(report["authorizes_traffic"], False)
        # Hour 0 legacy: rank 190 of 200, 170 at 0.75 s and 196 at 1 s.
        self.assertEqual(report["p95_seconds"]["legacy"]["worst_hour"], round(0.75 + 0.25 * 20 / 26, 6))

    def test_each_defect_is_rejected_for_its_own_reason(self):
        for name, (damage, reason) in REJECTED.items():
            with self.subTest(name):
                document = copy.deepcopy(self.document)
                damage(document)
                report = windows.validate(document)
                self.assertEqual(report["status"], "reject")
                self.assertTrue(any(reason in p for p in report["problems"]), report["problems"])

    def test_one_slow_hour_rejects_when_the_pooled_day_is_fast(self):
        slow(self.document, "candidate", 180)
        report = windows.validate(self.document)
        self.assertEqual(report["status"], "reject")
        self.assertLess(report["p95_seconds"]["candidate"]["pooled"], 1)

    def test_one_more_fast_request_than_the_limit_passes(self):
        slow(self.document, "legacy", 191)
        self.assertEqual(windows.validate(self.document)["status"], "pass")

    def test_tie_on_a_flat_bucket_uses_the_lower_edge(self):
        fast = {edge: 0 for edge in windows.EDGES[:5]}
        set_counts(self.document["legacy"][3], **fast, **{"0.75": 190, "1": 190})
        self.assertEqual(windows.p95(list(self.document["legacy"][3]["buckets"].values())), 0.75)
        self.assertEqual(windows.validate(self.document)["status"], "pass")

    def test_partial_windows_report_no_quantiles(self):
        self.document["legacy"][7] = None
        self.assertIsNone(windows.validate(self.document)["p95_seconds"])

    def test_edges_match_the_exported_histogram(self):
        source = (ROOT / "src/metrics/histogram.rs").read_text()
        body = re.search(r"const BUCKETS: \[f64; \d+\] = \[(.*?)\];", source, re.S).group(1)
        exported = [float(edge) for edge in body.split(",") if edge.strip()]
        self.assertEqual([float(edge) for edge in windows.BOUNDS], exported)

    def test_command_exit_codes(self):
        def run(path):
            command = [sys.executable, "-B", str(ROOT / "scripts/latency_windows.py"), str(path)]
            return subprocess.run(command, capture_output=True, text=True, check=False)

        self.assertEqual(run(MATCHED).returncode, 0)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "windows.json"
            self.assertEqual(run(path).returncode, 2)
            self.document["legacy"].pop()
            path.write_text(json.dumps(self.document))
            rejected = run(path)
            self.assertEqual(rejected.returncode, 1)
            self.assertEqual(json.loads(rejected.stdout)["status"], "reject")
            path.write_text('{"schema": 1, "schema": 2}')
            self.assertEqual(run(path).returncode, 2)


if __name__ == "__main__":
    unittest.main()
