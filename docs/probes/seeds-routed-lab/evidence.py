"""Evaluate the isolation criteria separately from matrix and authorization failures."""

import json
from pathlib import Path
import sys

from acceptance import percentiles


def timing(pair):
    results = {}
    for name in ("legacy", "routed"):
        arm = pair[name]
        pub = arm["publication"]
        results[name + "_publish"] = (
            pub.get("status") == 200 and pub["body"]["count"] == arm["facts"] == 20000
            and arm["readback"]["status"] == 200 and arm["readback"]["body"]["rows"] == [{"n": 20000}])
        samples = arm["loaded"]
        results[name + "_overlap"] = (
            len(samples) == arm["overlap_count"] == 20
            and all(pub["start_seconds"] < r["start_seconds"] < pub["end_seconds"] for r in samples))
        for phase in ("idle", "loaded"):
            summary = percentiles(arm[phase])
            results[name + "_" + phase] = (
                len(arm[phase]) == summary["successes"] == 20 and summary == arm[phase + "_summary"])
    legacy, routed = pair["legacy"], pair["routed"]
    baseline = legacy["publication"]["seconds"]
    results["long_publish"] = baseline >= 30
    results["publication_ratio"] = routed["publication"]["seconds"] <= 1.25 * baseline
    results["p95"] = (results["legacy_loaded"] and results["routed_loaded"]
                      and routed["loaded_summary"]["p95_seconds"] < legacy["loaded_summary"]["p95_seconds"] / 2)
    results["finished_inside"] = all(r["end_seconds"] < routed["publication"]["end_seconds"]
                                     for r in routed["loaded"])
    return results


def failures(data):
    if data["status"] != "MEASURED_REQUIRES_REVIEW" or not data["matrix_complete"]:
        raise ValueError("incomplete run")
    failed = [row["operation"] for row in data["matrix"] if not row["pass"]]
    failed.extend(name for name, row in data["controls"].items() if not row["pass"])
    if "timed_pair" in data:
        failed.extend(name for name, ok in timing(data["timed_pair"]).items() if not ok)
    else:
        failed.append("timing_not_run")
    return failed


if __name__ == "__main__":
    data = json.loads(Path(sys.argv[1]).read_text())
    failed = failures(data)
    print("FAIL " + ", ".join(failed) if failed else "PASS")
    sys.exit(bool(failed))
