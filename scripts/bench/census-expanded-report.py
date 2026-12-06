#!/usr/bin/env python3
"""Summarize one admitted expanded disposable run; never grants activation."""
import argparse
import json
import math
from collections import defaultdict
from pathlib import Path


def p99(values):
    return sorted(values)[math.ceil(len(values) * 0.99) - 1]


def delta(before, after):
    return {key: after[key] - before[key] for key in before}


def summarize(root, partial=False):
    rows = [json.loads(line) for line in (root / "expanded.jsonl").read_text().splitlines()]
    complete = bool(rows and rows[-1]["kind"] == "complete")
    if not partial and not complete:
        raise ValueError("partial expanded run: no acceptance")
    samples = defaultdict(list)
    for row in rows:
        if row["kind"] == "sample_v3" and not row["warm"]:
            samples[row["case"], row["repetition"], row["on"]].append(row)
    cases = []
    for row in rows:
        if row["kind"] != "case_v3":
            continue
        case, rep = row["case"], row["repetition"]
        arms = {}
        for on in (False, True):
            group = samples[case, rep, on]
            assert len(group) == 1000
            assert {r["sample"] for r in group} == set(range(64, 1064))
            times = sorted(r["reservation_ns"] for r in group)
            arms[str(on)] = {"n": len(group), "p50_ns": times[499], "p95_ns": times[949],
                             "p99_ns": times[989], "max_ns": times[-1],
                             "completions_per_second": 1e12 / sum(r["wall_ns"] for r in group),
                             "confirmed_busy_samples": sum(r["busy_callbacks"] > 0 for r in group)}
        off, on = arms["False"], arms["True"]
        cases.append({"case": case, "repetition": rep, "arms": arms,
                      "p99_delta_ns": on["p99_ns"] - off["p99_ns"],
                      "throughput_delta_percent": 100 * (on["completions_per_second"] / off["completions_per_second"] - 1),
                      "parity": row["parity"], "numerical_pass": row["numerical_pass"],
                      "drops_including_warmup": row["drops_including_warmup"]})
    variance = [case for case in cases if case["case"] == "success-variance"]
    deltas = [case["p99_delta_ns"] for case in variance]
    io_pages = []
    for row in rows:
        if row["kind"] == "reader_sink_io":
            io_pages.append({"page": row["page"], "receipts": row["receipts"],
                             "source_ns": row["source_ns"], "sink_ns": row["sink_ns"],
                             "source_io_delta": delta(row["source_before"], row["source_after"]),
                             "sink_io_delta": delta(row["source_after"], row["sink_after"])})
    allocation = {"complete": False}
    allocation_path = root / "allocations.jsonl"
    if allocation_path.exists():
        counted = [json.loads(line) for line in allocation_path.read_text().splitlines()]
        windows = [r for r in rows if r["kind"] == "allocation_copy"]
        if len(counted) == len(windows) == 2000:
            assert [r["allocation_sequence"] for r in counted] == list(range(2000))
            assert [r["allocation_sequence"] for r in windows] == list(range(2000))
            allocation = {"complete": True, "arms": {}}
            for on in (False, True):
                selected = [(r, counted[r["allocation_sequence"]]) for r in windows if r["on"] == on]
                allocation["arms"][str(on)] = {"samples": len(selected),
                    "total_requested_bytes": sum(c["requested_bytes"] for _, c in selected),
                    "total_calls": sum(c["calls"] for _, c in selected),
                    "copy_p99_ns": p99([r["copy_ns"] for r, _ in selected])}
    supervisor_path = root / "supervisor.json"
    supervisor = json.loads(supervisor_path.read_text()) if supervisor_path.exists() else {}
    expected_cases = {"max-captured-writer", "max-admitted-writer", "sqlite-contention", "index-write", "success-variance"}
    contention = next((c for c in cases if c["case"] == "sqlite-contention"), None)
    qualified = (complete and supervisor.get("rc") == 0 and not supervisor.get("abort")
                 and {c["case"] for c in cases} == expected_cases and len(cases) == 7
                 and contention is not None and all(a["confirmed_busy_samples"] == 1000 for a in contention["arms"].values())
                 and len(variance) >= 3 and max(deltas, default=10**20) <= 2_000_000
                 and all(case["numerical_pass"] and case["parity"] for case in cases)
                 and allocation["complete"] and sum(p["receipts"] for p in io_pages) == 1064)
    return {"complete": complete, "supervisor": supervisor, "qualified_fixture_limits": qualified, "cases": cases,
            "variance": {"repetitions": len(variance), "p99_deltas_ns": deltas,
                         "worst_delta_ns": max(deltas, default=None),
                         "spread_ns": max(deltas) - min(deltas) if deltas else None},
            "index_migration": [r for r in rows if r["kind"] == "index_migration"],
            "reader_sink_io": io_pages, "allocation": allocation,
            "activation": "NO GO; historical failures retained; no live permission"}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--partial", action="store_true")
    args = parser.parse_args()
    print(json.dumps(summarize(args.root, args.partial), indent=2))


if __name__ == "__main__":
    main()
