"""Check the exact-main matrix and isolation acceptance from raw evidence."""

import json
from pathlib import Path

from acceptance import percentiles


def verify(root):
    data = json.loads((root / "results.json").read_text())
    assert data["quipu_sha"] == "3a4717b47e68522e03b99540c283001b645e0958"
    assert data["seeds_source_sha"] == "e6c9ace61e207f6c29d2e6b150bc92abfe91ced4"
    assert data["seeds"]["version"] == "0.33.0"
    assert data["status"] == "MEASURED_REQUIRES_REVIEW"
    assert data["matrix_complete"]
    assert all(row["pass"] for row in data["matrix"])
    assert all(row["pass"] for row in data["controls"].values())
    comments = next(row for row in data["matrix"] if row["operation"] == "comments")
    assert comments["legacy"] and comments["routed"]
    assert comments["legacy"] == comments["routed"]
    for name in ("legacy", "routed"):
        assert data["comment_join"][name]["body"]["count"] == 6
        requests = data["substring"][name]["requests"]
        assert len(requests) == 20
        assert all(row["status"] == 200 and row["substring_index"] == "v6"
                   for row in requests)
        assert all(row["body"] == data["substring"]["legacy"]["requests"][0]["body"]
                   for row in requests)
        arm = data["timed_pair"][name]
        assert len(arm["idle"]) == len(arm["loaded"]) == arm["overlap_count"] == 20
        assert arm["idle_summary"] == percentiles(arm["idle"])
        assert arm["loaded_summary"] == percentiles(arm["loaded"])
        assert arm["loaded_summary"]["successes"] == 20
        publication = arm["publication"]
        assert publication["status"] == 200 and publication["body"]["count"] == 20000
        assert arm["readback"]["status"] == 200
        assert arm["readback"]["body"]["rows"] == [{"n": 20000}]
        assert all(publication["start_seconds"] < row["start_seconds"]
                   < publication["end_seconds"] for row in arm["loaded"])
    history = [row for row in data["commands"] if "history" in row["argv"]]
    assert [row["exit"] for row in history] == [0, 2]
    assert "history_unsupported_routed" in history[1]["stdout"] + history[1]["stderr"]
    search = [row for row in data["commands"] if "search" in row["argv"]]
    assert len(search) == 2 and all(row["exit"] == 0 for row in search)
    assert search[0]["stdout"].encode() == search[1]["stdout"].encode()
    legacy, routed = (data["timed_pair"][name] for name in ("legacy", "routed"))
    assert legacy["publication"]["seconds"] >= 30
    assert routed["publication"]["seconds"] <= 1.25 * legacy["publication"]["seconds"]
    assert routed["loaded_summary"]["p95_seconds"] < legacy["loaded_summary"]["p95_seconds"] / 2
    assert all(row["end_seconds"] < routed["publication"]["end_seconds"]
               for row in routed["loaded"])
    preflight = data["preflight"]
    assert preflight["cargo"]["exit"] == 1 and not preflight["cargo"]["stdout"]
    assert preflight["disk_free_bytes"] >= 40 * 1024**3
    assert data["postflight_cargo"]["exit"] == 1
    assert not data["postflight_cargo"]["stdout"]
    print("Exact-main matrix, refusal controls and isolated timing gate PASS")


if __name__ == "__main__":
    verify(Path(__file__).resolve().parent)
