#!/usr/bin/env python3
"""Summarize private paired JSONL; never launches a writer or grants activation."""
import argparse
import json
import math
from collections import defaultdict


def percentile(values, q):
    """Nearest-rank percentile, without interpolation."""
    return sorted(values)[max(0, math.ceil(len(values) * q) - 1)]


def summarize(rows):
    """Require a complete run and parity before reporting bounded deltas."""
    assert rows[0]["kind"] == "method", "missing method"
    assert rows[-1]["kind"] == "complete", "partial run; no qualification"
    samples = defaultdict(list)
    arms = defaultdict(list)
    parity = [r for r in rows if r["kind"] == "parity"]
    assert len(parity) == 8 and all(r["equal"] for r in parity), "parity incomplete"
    for row in rows:
        if row["kind"] == "sample":
            samples[row["case"], row["on"]].append(row)
        if row["kind"] == "arm":
            arms[row["case"], row["on"]].append(row)
    result = {"method": rows[0], "cases": {}, "incomplete": rows[-1]["incomplete"]}
    for case in sorted({case for case, _ in samples}):
        summary = {}
        for on in (False, True):
            group = samples[case, on]
            assert len(group) == 1000, "incomplete arm"
            assert {(r["block"], r["sample"]) for r in group} == {
                (b, n) for b in range(2) for n in range(500)
            }, "duplicated/missing sample"
            times = [r["reservation_ns"] for r in group]
            wall = sum(r["wall_ns"] for r in group)
            summary["on" if on else "off"] = {
                "n": len(group), "reservation_ns": {
                    "p50": percentile(times, 0.50), "p95": percentile(times, 0.95),
                    "p99": percentile(times, 0.99), "max": max(times)},
                "completions_per_second": len(group) * 1e9 / wall,
                "drops": sum(r["drops"] for r in arms[case, on]),
                "copied_value_time_bytes": sum(r["copied_value_time_bytes"] for r in group),
            }
        off, on = summary["off"], summary["on"]
        hold_delta = on["reservation_ns"]["p99"] - off["reservation_ns"]["p99"]
        throughput_delta = 100 * (on["completions_per_second"] / off["completions_per_second"] - 1)
        summary.update(p99_hold_delta_ns=hold_delta,
                       throughput_delta_percent=throughput_delta,
                       numerical_pass=hold_delta <= 2_000_000 and throughput_delta >= -10)
        result["cases"][case] = summary
    result["activation"] = "NO GO: incomplete coverage and separate operator GO required"
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("receipt")
    args = parser.parse_args()
    with open(args.receipt, encoding="utf-8") as source:
        rows = [json.loads(line) for line in source]
    print(json.dumps(summarize(rows), indent=2))


if __name__ == "__main__":
    main()
