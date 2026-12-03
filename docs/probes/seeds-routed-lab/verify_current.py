"""Verify current-main raw evidence, including the failed isolation gate."""

import json
from pathlib import Path

from acceptance import percentiles


def verify(root):
    matrix = json.loads((root / "matrix-baseline.json").read_text())
    timed = json.loads((root / "timed-results.json").read_text())
    for data in (matrix, timed):
        assert data["quipu_sha"] == "2c964331c5d2ec7335fa1b3a76c70ef257c01fc4"
        assert data["seeds_source_sha"] == "e6c9ace61e207f6c29d2e6b150bc92abfe91ced4"
        assert data["seeds"]["version"] == "0.33.0"
        assert all(row["pass"] for row in data["controls"].values())
        assert [data["comment_join"][name]["body"]["count"] for name in ("legacy", "routed")] == [6, 6]
        comments = next(row for row in data["matrix"] if row["operation"] == "comments")
        assert comments["pass"] and comments["legacy"] and comments["routed"]
        expected = {"count": 1, "labels": None, "rows": [
            {"s": "https://seeds.local/item/sd-w6lhqe9r6"}], "truncated": False, "variables": ["s"]}
        for name in ("legacy", "routed"):
            rows = data["substring"][name]["requests"]
            assert len(rows) == 20
            assert all(row["status"] == 200 and row["substring_index"] == "v6"
                       and row["body"] == expected for row in rows)
    assert matrix["matrix_complete"] and all(row["pass"] for row in matrix["matrix"])
    history = [row for row in matrix["commands"] if "history" in row["argv"]]
    assert [row["exit"] for row in history] == [0, 2]
    assert json.loads(history[1]["stdout"])["error"]["details"]["code"] == "history_unsupported_routed"
    for name in ("legacy", "routed"):
        arm = timed["timed_pair"][name]
        assert len(arm["idle"]) == len(arm["loaded"]) == arm["overlap_count"] == 20
        assert arm["publication"]["status"] == 200
        assert arm["publication"]["body"]["count"] == 20000
        assert arm["readback"]["body"]["rows"] == [{"n": 20000}]
        assert arm["idle_summary"] == percentiles(arm["idle"])
        assert arm["loaded_summary"] == percentiles(arm["loaded"])
    legacy, routed = (timed["timed_pair"][name] for name in ("legacy", "routed"))
    assert legacy["publication"]["seconds"] >= 30
    assert legacy["loaded_summary"]["successes"] == 20
    assert legacy["loaded_summary"]["p50_seconds"] > 30
    assert routed["loaded_summary"]["successes"] == 0
    failures = [row for row in timed["commands"] if row["exit"] and "update" in row["argv"]
                and any(arg.startswith("Timing ") for arg in row["argv"])]
    assert len(failures) == 20
    assert all("incomplete-read" in row["stdout"] and "503" in row["stdout"] for row in failures)
    print("Current matrix, explicit history refusal and FAILED isolation gate verified")


if __name__ == "__main__":
    verify(Path(__file__).resolve().parent)
