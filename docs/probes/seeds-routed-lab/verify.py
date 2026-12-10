"""Check the committed blocked-lab evidence without contacting any service."""

import json
import math
from pathlib import Path
import statistics


def verify(path, sha, routed_refusals):
    data = json.loads(path.read_text())
    assert data["quipu_sha"] == sha
    assert data["seeds_source_sha"] == "ab17b41a28cff68c3cfde6ed8328a59b52dce89d"
    assert data["status"] == "BLOCKED"
    assert data["reason"] == "matrix comments: logical results differ"
    assert data["timings"] == {"legacy": [], "routed": []}
    assert not data.get("matrix_complete", False)
    controls = data["controls"]
    assert set(controls) == {"single_member", "two_members", "no_authority",
                             "unbounded_graph", "unavailable_owner"}
    assert all(row["pass"] for row in controls.values())
    assert controls["unavailable_owner"]["body"]["outcome"] == "incomplete-read"
    matrix = data["matrix"]
    assert [row["operation"] for row in matrix] == [
        "show_created", "update", "show_updated", "comment", "comments"]
    assert all(row["pass"] for row in matrix[:-1])
    assert matrix[-1]["pass"] is False
    assert matrix[-1]["routed"] == []
    assert matrix[-1]["legacy"][0]["text"] == "Lab comment"
    for server, expected in (("legacy", [6, 6]), ("routed", [6, 0])):
        assert [row["body"]["count"] for row in data["comment_diagnostics"][server]] == expected
        stats = data["substring"][server]
        rows = stats["requests"]
        assert len(rows) == 20
        expected_refusals = routed_refusals if server == "routed" else 0
        assert sum(row["status"] != 200 for row in rows) == expected_refusals
        assert stats["refusal_rate"] == expected_refusals / 20
        times = [row["seconds"] for row in rows]
        assert all(math.isfinite(value) and value > 0 for value in times)
        assert stats["p50_seconds"] == statistics.median(times)
        assert stats["p95_seconds"] == sorted(times)[18]
        for row in rows:
            assert row["request_headers"] == {"X-Quipu-Require-Substring": "v6"}
            if row["status"] == 200:
                assert row["substring_index"] == "v6"
                assert row["body"]["rows"] == [{"s": "https://seeds.local/item/sd-w6lhqe9r6"}]
            else:
                assert row["status"] == 400
                assert row["body"]["error"] == "substring contract cannot join a composed read"
                assert row["substring_index"] is None
    stale = [row for row in data["commands"] if "Stale" in row["argv"]]
    assert len(stale) == 2 and all(row["exit"] == 4 for row in stale)
    print(f"{path.name}: blocked boundary and raw substring measurements verified")


if __name__ == "__main__":
    root = Path(__file__).resolve().parent
    verify(root / "previous-main-results.json", "31e5631dd418260461121626ff42ca8032df078e", 20)
    verify(root / "substring-results.json", "592552f7437857fffc724833e63739b6b828e1a0", 0)
