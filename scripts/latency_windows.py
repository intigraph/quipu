#!/usr/bin/env python3
"""Check a synthetic pair of 24-hour latency histogram windows, offline.

Reads one JSON file and prints a JSON report. Exits 0 on pass, 1 on reject and
2 when the file cannot be read as JSON. A pass covers the supplied file only
and authorizes no traffic.
"""

import datetime
from fractions import Fraction
import json
import re
import sys

SCHEMA = "quipu-latency-windows/v1"
ARMS = ("legacy", "candidate")
HOURS = 24
LIMIT_SECONDS = 1
# Edges exported by src/metrics/histogram.rs; the tests compare the two lists.
BOUNDS = ("0.005", "0.025", "0.1", "0.25", "0.5", "0.75", "1", "1.5", "2.5", "5", "10", "30")
EDGES = (*BOUNDS, "+Inf")
HOUR_KEYS = {"start", "revision", "requests", "buckets"}


def is_count(value):
    return type(value) is int and value >= 0


def parse_hour(row):
    """Return (start, revision, requests, cumulative counts) or raise ValueError."""
    if row is None:
        raise ValueError("missing sample")
    if not isinstance(row, dict) or row.keys() != HOUR_KEYS:
        raise ValueError(f"hour must have exactly the keys {sorted(HOUR_KEYS)}")
    try:
        start = datetime.datetime.strptime(row["start"], "%Y-%m-%dT%H:%M:%SZ")
    except (TypeError, ValueError):
        raise ValueError("start must look like 2026-01-01T00:00:00Z") from None
    revision = row["revision"]
    if not isinstance(revision, str) or not re.fullmatch(r"[0-9a-f]{40}", revision):
        raise ValueError("revision must be a full lowercase commit SHA")
    buckets = row["buckets"]
    if not isinstance(buckets, dict):
        raise ValueError("missing sample: no buckets")
    absent = [edge for edge in EDGES if buckets.get(edge) is None]
    if absent:
        raise ValueError(f"missing sample: no count for le={', '.join(absent)}")
    if len(buckets) != len(EDGES):
        raise ValueError("unexpected bucket boundary")
    counts = [buckets[edge] for edge in EDGES]
    if not all(map(is_count, counts)) or counts != sorted(counts):
        raise ValueError("bucket counts must be cumulative non-negative integers")
    if counts[-1] == 0:
        raise ValueError("zero samples")
    requests = row["requests"]
    if not isinstance(requests, dict) or not all(is_count(n) and n for n in requests.values()):
        raise ValueError("requests must map each class to a positive integer")
    if sum(requests.values()) != counts[-1]:
        raise ValueError("requests do not add up to the +Inf bucket")
    return start, revision, requests, counts


def parse_arm(name, rows, problems):
    if not isinstance(rows, list):
        problems.append(f"{name}: missing window")
        return []
    if len(rows) != HOURS:
        problems.append(f"{name}: incomplete 24h coverage, {len(rows)} of {HOURS} hours")
    hours = []
    for index, row in enumerate(rows):
        try:
            hours.append(parse_hour(row))
        except ValueError as error:
            problems.append(f"{name} hour {index}: {error}")
    if len(hours) == len(rows):
        for index in range(1, len(hours)):
            step = hours[index][0] - hours[index - 1][0]
            if step != datetime.timedelta(hours=1):
                problems.append(f"{name} hour {index}: gap or overlap, starts {step} after the previous hour")
    return hours


def p95(counts):
    """Interpolate like Prometheus. None means the quantile is above every finite edge."""
    rank = Fraction(95 * counts[-1], 100)
    index = next(i for i, count in enumerate(counts) if count >= rank)
    if index == len(BOUNDS):
        return None
    lower = Fraction(BOUNDS[index - 1]) if index else Fraction(0)
    below = counts[index - 1] if index else 0
    width = Fraction(BOUNDS[index]) - lower
    return lower + width * (rank - below) / (counts[index] - below)


def shown(seconds):
    return f">{BOUNDS[-1]}" if seconds is None else round(float(seconds), 6)


def compare(arms, problems):
    if len({hour[1] for hours in arms.values() for hour in hours}) != 1:
        problems.append("revision mismatch: every hour of both arms must share one revision")
    for index, (left, right) in enumerate(zip(*arms.values())):
        if left[0] != right[0]:
            problems.append(f"hour {index}: timing mismatch between arms")
        if left[2] != right[2]:
            problems.append(f"hour {index}: workload mix mismatch between arms")
    summary = {}
    for name, hours in arms.items():
        values = [p95(hour[3]) for hour in hours]
        for index, value in enumerate(values):
            if value is None or value >= LIMIT_SECONDS:
                problems.append(f"{name} hour {index}: p95 {shown(value)}s is not below {LIMIT_SECONDS}s")
        worst = None if None in values else max(values)
        pooled = [sum(column) for column in zip(*(hour[3] for hour in hours))]
        summary[name] = {"worst_hour": shown(worst), "pooled": shown(p95(pooled))}
    return summary


def validate(document):
    problems, summary = [], None
    if not isinstance(document, dict) or document.keys() != {"schema", "synthetic", *ARMS}:
        problems.append(f"document must have exactly the keys schema, synthetic, {', '.join(ARMS)}")
    elif document["schema"] != SCHEMA:
        problems.append(f"schema must be {SCHEMA}")
    elif document["synthetic"] is not True:
        problems.append("only synthetic windows are accepted")
    else:
        arms = {name: parse_arm(name, document[name], problems) for name in ARMS}
        # Partial windows get no quantiles: a p95 over them would look like evidence.
        if not problems:
            summary = compare(arms, problems)
    return {
        "schema": "quipu-latency-windows-report/v1",
        "status": "reject" if problems else "pass",
        "authorizes_traffic": False,
        "problems": problems,
        "p95_seconds": summary,
    }


def unique(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("duplicate JSON key")
    return result


def main(argv):
    if len(argv) != 2:
        print("usage: latency_windows.py WINDOWS.json", file=sys.stderr)
        return 2
    try:
        with open(argv[1], encoding="utf-8") as stream:
            document = json.load(stream, object_pairs_hook=unique)
    except (OSError, ValueError) as error:
        print(f"cannot read windows: {error}", file=sys.stderr)
        return 2
    report = validate(document)
    print(json.dumps(report, indent=2))
    return 0 if report["status"] == "pass" else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
