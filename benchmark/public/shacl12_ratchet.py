#!/usr/bin/env python3
"""Ratchet strictly compared SHACL 1.2 passing IDs, never a net pass count."""
from __future__ import annotations

import argparse
import copy
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile

from shacl12 import SUITE_REVISION

BASELINE = Path(__file__).with_name("shacl12-baseline.json")
SCHEMA = "quipu-shacl12-baseline/v1"
# The vacuous pass and its intended admission refusal are explained in
# shacl12-results/write-parity.json, admission_changes, uniqueValuesFor-004.
VACUOUS_UNIQUE_VALUES = (
    "https://w3c.github.io/data-shapes/shacl12-test-suite/tests/core/node/uniqueValuesFor-004"
)


def passing_ids(report):
    if report.get("schema") != "quipu-shacl12-results/v2":
        raise ValueError("expected strict SHACL 1.2 results/v2")
    if report.get("suite_revision") != SUITE_REVISION:
        raise ValueError("suite revision differs from pinned suite")
    rows = report["results"]
    ids = [row["id"] for row in rows]
    if len(ids) != 592 or len(set(ids)) != 592 or report.get("cases") != 592:
        raise ValueError("expected 592 unique approved test IDs")
    if {row["action"] for row in rows} != {"Validate", "EvalNodeExpr", "Infer"}:
        raise ValueError("action inventory must include Validate, EvalNodeExpr and Infer")
    for row in rows:
        if row["batch"]["status"] not in {"passed", "failed", "error", "unsupported"}:
            raise ValueError("unknown result status")
    # A Validate pass is judged on the complete report; report+fixture also
    # judges the fixture blank nodes and triple terms the report references.
    comparison = {"Validate": {"report", "report+fixture"}, "EvalNodeExpr": {"nodes"},
                  "Infer": {"inference"}}
    return sorted(row["id"] for row in rows if row["batch"]["status"] == "passed"
                  and row["batch"].get("comparison") in comparison[row["action"]])


def inventory_digest(report):
    inventory = sorted((row["id"], row["action"]) for row in report["results"])
    return hashlib.sha256(json.dumps(inventory, separators=(",", ":")).encode()).hexdigest()


def baseline_ids(baseline):
    if baseline.get("schema") != SCHEMA or baseline.get("suite_revision") != SUITE_REVISION:
        raise ValueError("invalid baseline schema or suite revision")
    ids = baseline["passing_ids"]
    if not ids or ids != sorted(set(ids)):
        raise ValueError("baseline must contain sorted unique passing IDs")
    return set(ids)


def check(report, baseline, previous=None):
    current, expected = set(passing_ids(report)), baseline_ids(baseline)
    errors = []
    if baseline.get("inventory_sha256") != inventory_digest(report):
        errors.append("test ID/action inventory differs from baseline")
    if previous is not None:
        removed = baseline_ids(previous) - expected - {VACUOUS_UNIQUE_VALUES}
        if removed:
            errors.append("baseline entries removed:\n" + "\n".join(sorted(removed)))
    lost, added = expected - current, current - expected
    if lost:
        errors.append("baseline tests no longer passing:\n" + "\n".join(sorted(lost)))
    if added:
        errors.append("new passes: update baseline in this change:\n" + "\n".join(sorted(added)))
    return errors


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("check", "update", "control"))
    parser.add_argument("--results", type=Path, default=Path("target/shacl12-results.json"))
    parser.add_argument("--baseline", type=Path, default=BASELINE)
    parser.add_argument("--previous-ref", help="protect IDs already present on the target branch")
    args = parser.parse_args(argv)
    try:
        report = json.loads(args.results.read_text())
        ids = passing_ids(report)
        previous = None
        if args.previous_ref:
            path = args.baseline.resolve().relative_to(Path.cwd()).as_posix()
            # A missing baseline is allowed only when the ref itself is valid and
            # its complete tree proves this is the initial introduction.
            tree = subprocess.check_output(["git", "ls-tree", args.previous_ref, "--", path], text=True)
            if tree:
                previous = json.loads(subprocess.check_output(
                    ["git", "show", f"{args.previous_ref}:{path}"], text=True))
        if args.command == "update":
            baseline = {"schema": SCHEMA, "suite_revision": SUITE_REVISION,
                        "inventory_sha256": inventory_digest(report), "passing_ids": ids}
            if args.baseline.exists():
                lost = baseline_ids(json.loads(args.baseline.read_text())) - set(ids)
                if lost:
                    raise ValueError("refusing to drop existing baseline passes")
            baseline_ids(baseline)
            args.baseline.write_text(json.dumps(baseline, indent=2) + "\n")
            print(f"baseline: {len(ids)} strictly compared passes")
            return 0
        baseline = json.loads(args.baseline.read_text())
        errors = check(report, baseline, previous)
        if errors:
            raise ValueError("\n".join(errors))
        if args.command == "control":
            planted = copy.deepcopy(report)
            identifier = baseline["passing_ids"][0]
            next(row for row in planted["results"] if row["id"] == identifier)["batch"]["status"] = "failed"
            with tempfile.TemporaryDirectory(dir=args.results.parent) as directory:
                candidate = Path(directory) / "regression.json"
                candidate.write_text(json.dumps(planted))
                result = subprocess.run([sys.executable, __file__, "check", "--results", str(candidate),
                                         "--baseline", str(args.baseline)], capture_output=True, text=True)
            if result.returncode != 1 or "no longer passing" not in result.stdout or identifier not in result.stdout:
                raise ValueError("planted regression did not make the check command fail")
            print(f"positive control: planted regression rejected: {identifier}")
        else:
            print(f"ratchet green: {len(ids)} strictly compared passes")
        return 0
    except (ValueError, KeyError, OSError, subprocess.CalledProcessError) as error:
        print(f"SHACL 1.2 ratchet: {error}")
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
