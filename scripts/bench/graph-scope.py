"""Run the two release probes sequentially and render a Markdown comparison."""

import itertools
import json
import math
import os
import statistics
import subprocess
import sys
from collections import defaultdict
from pathlib import Path

OUT = Path("target/graph-scope")
SLOTS = [2, 4, 6, 8, 12, 16]
GROUPS = list(itertools.product([45, 195], ["keyword", "hybrid"], [0, 2]))


def schedule():
    # Rotate every fan-out through every position and alternate build order.
    for turn in range(len(SLOTS)):
        for graphs, mode, load in GROUPS[turn:] + GROUPS[:turn]:
            for slots in SLOTS[turn:] + SLOTS[:turn]:
                for build in (["before", "after"] if turn % 2 else ["after", "before"]):
                    yield build, graphs, mode, load, slots


def batch(case):
    build, graphs, mode, load, slots = case
    env = dict(os.environ, PROBE_GRAPHS=str(graphs), PROBE_MODE=mode,
               PROBE_LOAD=str(load), PROBE_SLOTS=str(slots))
    output = subprocess.check_output(
        [OUT / build, "graph_scope_quota_probe", "--ignored", "--nocapture"],
        env=env, text=True,
    )
    rows = [json.loads(line.split("SAMPLE ", 1)[1])
            for line in output.splitlines() if "SAMPLE " in line]
    if ([r["cache"] for r in rows] != ["cold"] + ["warm"] * 5
            or any(r["quota"] != "800000 100000" for r in rows)):
        raise RuntimeError(f"invalid quota or samples for {case}")
    return rows


def measure(path):
    loads = defaultdict(list)
    with path.open("x") as log:
        def collect(case, repeat):
            rows = batch(case)
            loads[case].extend(r["load"] for r in rows)
            print(json.dumps(dict(case=case, repeat=repeat, rows=rows)), file=log, flush=True)

        for case in schedule():
            collect(case, False)
        # Keep the original observations. Repeat both sides of a noisy pair.
        median = statistics.median(itertools.chain.from_iterable(loads.values()))
        noisy = {case[1:] for case, values in loads.items()
                 if any(abs(v - median) > median * .1 for v in values)}
        for case in sorted(noisy):
            for build in ["before", "after"]:
                collect((build, *case), True)


def full(row, graphs):
    return (row.get("partial") is False and row.get("counts") == {"complete": graphs}
            and len(row["results"]) == 10)


def summarize(rows, graphs, references):
    times = sorted(r["ms"] for r in rows)
    n = len(times)
    latency = "/".join(f"{times[math.ceil(q*n)-1]:.2f}" for q in [.5, .95, 1])
    cpu, periods, throttled, usec = map(sum, zip(*(r["cpu"] for r in rows)))
    load = [r["load"] for r in rows]
    counts = [r["counts"] for r in rows if "counts" in r]
    states = ["complete", "timeout", "busy", "capacity"]
    totals = [sum(c.get(k, 0) for c in counts) for k in states]
    totals.append(sum(sum(c.values()) for c in counts) - sum(totals))
    coverage = "/".join(map(str, totals))
    if not all(full(r, graphs) for r in rows):
        match = "incomplete"
    elif not references:
        match = "unknown"
    else:
        match = "yes" if all(r["results"] == references[0]["results"]
                             for r in rows + references) else "no"
    return [n, latency, f"{cpu / 1e6:.3f}", periods, throttled, usec, coverage,
            n - len(counts), match, f"{min(load):.2f}–{max(load):.2f}"]


def report(stream):
    samples = defaultdict(list)
    references = defaultdict(list)
    for entry in map(json.loads, stream):
        build, graphs, mode, load, slots = entry["case"]
        for row in entry["rows"]:
            if row["quota"] != "800000 100000":
                raise ValueError("wrong quota")
            samples[build, graphs, mode, load, slots, row["cache"]].append(row)
            if slots == 16 and full(row, graphs):
                references[build, graphs, mode, load].append(row)
    print("| Build | Graphs | Mode | Background | Readers | Cache | N | ms p50/p95/max "
          "| CPU s | Periods | Throttled | Throttled µs | C/T/B/K/O | Unknown | =16 | Load |")
    print("|" + "---|" * 16)
    for case in sorted(set(schedule())):
        build, graphs, mode, load, slots = case
        for cache, minimum in [("cold", 6), ("warm", 30)]:
            rows = samples[(*case, cache)]
            if len(rows) < minimum:
                raise ValueError(f"missing samples for {case} {cache}")
            stats = summarize(rows, graphs, references[case[:-1]])
            fields = [build, graphs, mode, load * .75, slots, cache, *stats]
            print("| " + " | ".join(map(str, fields)) + " |")


if __name__ == "__main__":
    if len(sys.argv) != 3 or sys.argv[1] not in {"run", "report"}:
        sys.exit("usage: graph-scope.py run|report samples.jsonl")
    path = Path(sys.argv[2])
    if sys.argv[1] == "run":
        measure(path)
    with path.open() as stream:
        report(stream)
