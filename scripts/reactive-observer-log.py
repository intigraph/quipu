#!/usr/bin/env python3
"""Summarize reactive observer cost from a quipu-server log on stdin.

Reads the JSON write lines the server prints (journald or container prefixes
before the JSON are ignored) and prints one JSON object. The same command works
on a log from before and after per-observer fields existed: `hooks_ms` is there
in both, `observers` only in the second.

    journalctl -u quipu-server --since ... --until ... -o cat \\
        | python3 scripts/reactive-observer-log.py
"""

import json
import sys

# One line per write. `write_stage_*` lines repeat the same durations.
WRITE_EVENTS = {"write_observation_end", "write_observation", "update_observation"}
SLOW_MS = 100.0


def summary(values):
    ordered = sorted(values)
    if not ordered:
        return {"writes": 0}

    def rank(q):
        # Nearest rank: always a value that was measured.
        return ordered[max(0, -(-len(ordered) * q // 100) - 1)]

    return {
        "writes": len(ordered),
        "p50": round(rank(50), 3),
        "p95": round(rank(95), 3),
        "p99": round(rank(99), 3),
        "max": round(ordered[-1], 3),
        "sum": round(sum(ordered), 3),
        "over_100ms": sum(v > SLOW_MS for v in ordered),
    }


def read(lines):
    held, hooks, observers, rules, writes = [], [], {}, {}, 0
    for line in lines:
        start = line.find("{")
        if start < 0:
            continue
        try:
            event = json.loads(line[start:])
        except ValueError:
            continue
        if not isinstance(event, dict) or event.get("event") not in WRITE_EVENTS:
            continue
        writes += 1
        durations = event.get("durations_ms") or {}
        if "hooks" in durations:
            hooks.append(durations["hooks"])
        lock = durations.get("store_held", event.get("store_held_ms"))
        if lock is not None:
            held.append(lock)
        for name, cost in (event.get("observers") or {}).items():
            seen = observers.setdefault(
                name, {"ms": [], "asserted": 0, "retracted": 0}
            )
            seen["ms"].append(cost["elapsed_ms"])
            seen["asserted"] += cost["asserted"]
            seen["retracted"] += cost["retracted"]
            for outcome in ("woken", "skipped", "failed"):
                for rule in cost[f"rules_{outcome}"]:
                    tally = rules.setdefault(
                        rule, {"woken": 0, "skipped": 0, "failed": 0}
                    )
                    tally[outcome] += 1
    return {
        "write_lines": writes,
        "store_held_ms": summary(held),
        "hooks_ms": summary(hooks),
        "observers": {
            name: {
                "elapsed_ms": summary(seen["ms"]),
                "asserted": seen["asserted"],
                "retracted": seen["retracted"],
            }
            for name, seen in sorted(observers.items())
        },
        # Writes that name the rule, not evaluations: one write can wake a rule
        # more than once. The /metrics counters count evaluations.
        "rule_writes": dict(sorted(rules.items())),
    }


if __name__ == "__main__":
    json.dump(read(sys.stdin), sys.stdout, indent=2)
    print()
