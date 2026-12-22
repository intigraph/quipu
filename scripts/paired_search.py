"""Summarize paired offline agent trials without resampling timing repeats."""

import collections
import json
import random
import statistics
import sys


def paired(rows, control, candidate):
    by_arm = {control: {}, candidate: {}}
    for row in rows:
        if row["mode"] not in by_arm:
            continue
        key = tuple(row[k] for k in ("project", "task", "reader", "round"))
        arm = by_arm[row["mode"]]
        if key in arm:
            raise ValueError("duplicate trial")
        arm[key] = row
    left, right = by_arm[control], by_arm[candidate]
    if not left or left.keys() != right.keys():
        raise ValueError("unpaired trials")
    tasks = collections.defaultdict(list)
    for key, baseline in left.items():
        treatment = right[key]
        if baseline["negative"] != treatment["negative"]:
            raise ValueError("inconsistent judgment")
        tasks[key[:2]].append(int(treatment["success"]) - int(baseline["success"]))
    return {key: statistics.mean(values) for key, values in tasks.items()}


def interval(deltas):
    projects = collections.defaultdict(list)
    for (project, _), delta in deltas.items():
        projects[project].append(delta)
    rng = random.Random(1662)
    clusters = list(projects.values())
    samples = []
    for _ in range(10_000):
        draw = rng.choices(clusters, k=len(clusters))
        samples.append(statistics.mean(x for cluster in draw for x in cluster))
    samples.sort()
    return statistics.mean(deltas.values()), samples[249], samples[9749]


if __name__ == "__main__":
    records = []
    for line in sys.stdin:
        if line.startswith("{"):
            row = json.loads(line)
            if "task" in row:
                records.append(row)
    for candidate in sys.argv[2:]:
        differences = paired(records, sys.argv[1], candidate)
        print(candidate, interval(differences))
        for negative in (False, True):
            keys = {(r["project"], r["task"]) for r in records if r["negative"] == negative}
            subset = {k: v for k, v in differences.items() if k in keys}
            if subset:
                print("abstain" if negative else "answer", interval(subset))
        for task in sorted({task for _, task in differences}):
            print(task, interval({k: d for k, d in differences.items() if k[1] == task}))
