"""Check bounded merge answers against fresh native scratch stores."""

import json
from pathlib import Path
import subprocess
import sys

import asof_cases
import oracle
import temporal_cases
from native_recipe import recipe


def check(case, path, envelope):
    """Fail closed on the wrong experiment, even with matching final facts."""
    if (envelope["schema"], envelope["path"], envelope["case"],
            envelope["native"]["outcome"]) != (
            "quipu-native-capture/v1", path, case["case"], "promoted"):
        raise ValueError("wrong capture identity or unsuccessful merge")
    capture = envelope["capture"]
    result = oracle.evaluate(case, capture)
    if not result["correct"]:
        raise ValueError(result)

    # Q1: bind the expected trace to the actual native transaction range.
    before, after = envelope["before_tx"], envelope["after_tx"]
    roles = [tx["role"] for tx in case["expected_transactions"]]
    actual = [(tx["id"], tx["role"]) for tx in capture["native_transactions"]]
    if after != before + len(roles) or actual != list(enumerate(roles, before + 1)):
        raise ValueError("wrong transaction sequence")
    for tx, role in actual:
        if capture["pins"][role] != tx:
            raise ValueError("wrong transaction pin")

    # Q7/Q8: one cardinality-one slot, canonical UTC timestamps, [from,to).
    check_intervals(capture["history"])


def check_intervals(history):
    live = []
    for row in history:
        start, end = row["from"], row["to"]
        if end is not None and end < start:
            raise ValueError("negative interval")
        if start != end:
            live.append(row)
    live.sort(key=lambda row: row["from"])
    for left, right in zip(live, live[1:]):
        if left["to"] is None or left["to"] > right["from"]:
            raise ValueError("overlapping intervals")


def run(binary):
    ours = next(c for c in temporal_cases.CASES if c["case"] == "C4-ours")
    for path in ("fork-promote", "share"):
        gate = json.loads(Path(__file__).with_name("native-c4-input.json").read_text())
        gate["path"] = path
        if path == "share":
            gate["decision"] = "value"
        for case, request in [(ours, recipe(ours, path)), (asof_cases.CASE, gate)]:
            process = subprocess.run([binary], input=json.dumps(request), text=True,
                                     stdout=subprocess.PIPE, check=True, timeout=120)
            check(case, path, json.loads(process.stdout))
            print(path, case["case"], "PASS")


if __name__ == "__main__":
    run(sys.argv[1])
