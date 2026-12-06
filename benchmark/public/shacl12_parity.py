#!/usr/bin/env python3
"""Assert whole-graph/write-gate parity against the pinned SHACL 1.2 suite.

Complete documents are tested through every atomic split. Independent commits
are measured separately; each disagreement/refusal needs an exact ledger entry.
This compares booleans, not complete W3C reports or expression evaluation actions.
"""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import subprocess

import shacl12 as h

REFUSAL = "incremental SHACL targetWhere, node expressions or reifiers require a complete graph"


def judgement(write):
    """Operational failures never count as a SHACL rejection."""
    accepted = write.get("accepted")
    if accepted is True:
        return True
    if accepted is False and write.get("rejection") == "shacl":
        return False
    return None


def classify(case, out, error):
    row = {"id": case["id"].removeprefix(h.SUITE_BASE), "expected": case["expected"],
           "batch": (out or {}).get("batch", {}).get("conforms"),
           "batch_error": (out or {}).get("batch", {}).get("error", error),
           "triples": (out or {}).get("triples"), "atomic": {}, "independent": {},
           "refusals": [], "errors": []}
    if error:
        row["errors"].append(error)
        return row
    if set(out.get("modes", {})) != h.MODES:
        row["errors"].append("split mode inventory mismatch")
    for mode, result in out.get("modes", {}).items():
        atomic = result.get("atomic", {})
        row["atomic"][mode] = judgement(atomic)
        if row["triples"] == 0:
            row["atomic"][mode] = None
            row["refusals"].append(["atomic", mode, "empty document has no write judgement"])
        elif row["atomic"][mode] is None:
            row["errors"].append(f"{mode}: atomic write unjudged: {atomic.get('error', '')}")
        elif row["atomic"][mode] and atomic.get("count") != row["triples"]:
            row["errors"].append(f"{mode}: atomic write count mismatch")
        writes = result.get("writes", [])
        verdicts = [judgement(write) for write in writes]
        if not writes or None in verdicts:
            row["independent"][mode] = None
            for write in writes or [{}]:
                if judgement(write) is not None:
                    continue
                message = write.get("error", "empty document has no write judgement")
                # Preserve the stable reason, not a random blank shape label.
                reason = REFUSAL if REFUSAL in message else message
                row["refusals"].append(["independent", mode, reason])
        else:
            row["independent"][mode] = all(verdicts)
        if result.get("conforms") != row["independent"][mode]:
            row["errors"].append(f"{mode}: independent verdict disagrees with writes")
    row["refusals"] = sorted(map(list, set(map(tuple, row["refusals"]))))
    return row


def measure(case, adapter, timeout):
    out, error = h.invoke(adapter, "--write-path", "--atomic-document",
        "--shapes", case["shapes"], "--data", case["data"],
        "--base", case["data"].as_uri(), "--shapes-base", case["shapes"].as_uri(),
        timeout=timeout)
    return classify(case, out, error)


def inventory(rows):
    """Exact evidence inventory; a lost whole-graph pass cannot shrink coverage."""
    matched, differences, refusals = [], [], []
    for row in rows:
        batch = row["batch"]
        if not isinstance(batch, bool):
            continue
        if isinstance(row["expected"], bool) and batch == row["expected"]:
            matched.append(row["id"])
        for path in ("atomic", "independent"):
            differences += [[row["id"], path, mode, value, batch]
                            for mode, value in row[path].items()
                            if isinstance(value, bool) and value != batch]
        refusals += [[row["id"], *refusal] for refusal in row["refusals"]]
    return {"whole_graph_passes": sorted(matched), "differences": sorted(differences),
            "refusals": sorted(refusals)}


def gate(rows, ledger):
    failures = []
    if len(rows) != 274 or len({row["id"] for row in rows}) != 274:
        failures.append("expected exactly 274 unique Validate cases")
    for row in rows:
        if isinstance(row["batch"], bool):
            failures += [f"{row['id']}: {error}" for error in row["errors"]]
            if row["batch"] == row["expected"]:
                for mode, value in row["atomic"].items():
                    if value is not row["batch"]:
                        failures.append(f"{row['id']}: completed {mode} gate != whole graph")
            for path in ("atomic", "independent"):
                if set(row[path]) != h.MODES:
                    failures.append(f"{row['id']}: missing {path} modes")
    current = inventory(rows)
    for name, values in current.items():
        known = ledger.get(name, [])
        if values != known:
            before = {json.dumps(v) for v in known}
            after = {json.dumps(v) for v in values}
            failures += [f"NEW {name}: {value}" for value in sorted(after - before)]
            failures += [f"STALE {name}: {value}" for value in sorted(before - after)]
    # Every exception must be an explicit, case-specific refusal to claim parity.
    exceptions = {value[0] for name in ("differences", "refusals") for value in current[name]}
    reasons = ledger.get("limitations", {})
    for case in sorted(exceptions | set(reasons)):
        if case not in exceptions or not reasons.get(case):
            failures.append(f"{case}: missing or stale limitation explanation")
    return failures


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--suite", type=Path, required=True)
    parser.add_argument("--adapter", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--ledger", type=Path, required=True)
    parser.add_argument("--timeout", type=float, default=300)
    args = parser.parse_args()
    suite, adapter = args.suite.resolve(), args.adapter.resolve()
    revision = subprocess.check_output(["git", "-C", str(suite), "rev-parse", "HEAD"], text=True).strip()
    dirty = subprocess.check_output(["git", "-C", str(suite), "status", "--porcelain"], text=True)
    if revision != h.SUITE_REVISION or dirty:
        parser.error("suite must be clean at the pinned revision")
    cases = h.discover(suite, adapter)
    if len(cases) != 592:
        parser.error("expected 592 approved manifest-reachable cases")
    cases = [case for case in cases if case["action"] == "Validate"]
    with ThreadPoolExecutor(max_workers=4) as pool:
        rows = list(pool.map(lambda case: measure(case, adapter, args.timeout), cases))
    current = inventory(rows)
    report = {"suite_revision": revision, **current, "results": rows}
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    failures = gate(rows, json.loads(args.ledger.read_text()))
    for failure in failures:
        print(f"FAIL: {failure}")
    print(json.dumps({"cases": len(rows), **{key: len(value) for key, value in current.items()},
                      "failures": len(failures)}))
    return bool(failures)


if __name__ == "__main__":
    raise SystemExit(main())
