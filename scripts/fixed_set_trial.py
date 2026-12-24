#!/usr/bin/env python3
"""Check a fixed-set paired trial plan and score its synthetic outcomes offline.

Reads local JSON only. Plans must declare synthetic data; scoring real outcomes
needs a separately reviewed change. A result describes the fixed set only.
"""
from __future__ import annotations

import argparse
from collections import Counter
from fractions import Fraction
import hashlib
import json
from math import comb
from pathlib import Path
import re
import sys

ALPHA = Fraction(1, 20)
MIN_DISCORDANCES = 40
PLANNING_WIN_SHARE = Fraction(3, 4)
RULES = {
    "test": "mcnemar-exact-one-sided",
    "alpha": 0.05,
    "min_discordances": 40,
    "planning_win_share": 0.75,
    "ties": "report-separately",
    "passes": 1,
    "extensions": 0,
}
SCOPE = "this fixed synthetic set only; no project-level claim and no traffic authorization"
INFEASIBLE = "infeasible: fewer than 40 distinct task families"


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False)


def digest(value):
    return hashlib.sha256(canonical(value).encode()).hexdigest()


def query_set_digest(tasks):
    return digest(sorted(tasks, key=lambda task: task["id"]))


def upper_tail(wins, discordances, share=Fraction(1, 2)):
    """Exact P(X >= wins) for X ~ Binomial(discordances, share)."""
    return sum((comb(discordances, k) * share**k * (1 - share)**(discordances - k)
                for k in range(wins, discordances + 1)), Fraction(0))


def critical_wins(discordances):
    """Fewest wins that reach alpha, or None when no split can."""
    return next((wins for wins in range(discordances + 1)
                 if upper_tail(wins, discordances) <= ALPHA), None)


def require(condition, message):
    if not condition:
        raise ValueError(message)


def fields(value, names, where):
    require(isinstance(value, dict) and value.keys() == set(names),
            f"{where} must have exactly these fields: {', '.join(names)}")


def text(value, where):
    require(isinstance(value, str) and value.strip() == value and value, f"{where} must be a nonempty string")


def sha256(value, where):
    require(isinstance(value, str) and re.fullmatch(r"[0-9a-f]{64}", value), f"{where} must be a SHA-256")


def rows(value, names, where):
    require(isinstance(value, list) and value, f"{where} must be a nonempty list")
    for row in value:
        fields(row, names, where)
        for name in names:
            if name in ("answerable", "passed"):
                require(type(row[name]) is bool, f"{where} {name} must be true or false")
            else:
                text(row[name], f"{where} {name}")


def validate_plan(plan):
    """Raise on an invalid plan; return the reasons a valid one cannot support inference."""
    fields(plan, ("schema_version", "synthetic", "rules", "query_set_sha256", "tasks", "spent_families",
                  "independence", "controls", "baseline", "candidate", "scoring"), "plan")
    require(type(plan["schema_version"]) is int and plan["schema_version"] == 1, "expected schema_version=1")
    require(plan["synthetic"] is True, "only synthetic plans are supported")
    # Canonical text also separates true from 1, which compare equal in Python.
    require(canonical(plan["rules"]) == canonical(RULES), "rules differ from the fixed decision rule")

    tasks, controls = plan["tasks"], plan["controls"]
    rows(tasks, ("id", "family", "class", "answerable"), "tasks")
    require(len({task["id"] for task in tasks}) == len(tasks), "duplicate task id")
    sha256(plan["query_set_sha256"], "query_set_sha256")
    require(plan["query_set_sha256"] == query_set_digest(tasks), "query set does not match its digest")
    families = Counter(task["family"] for task in tasks)
    spent = plan["spent_families"]
    require(isinstance(spent, list) and spent, "spent_families must be a nonempty list")
    for family in spent:
        text(family, "spent family")
    require(not families.keys() & set(spent), "query set contains a spent family")

    for name in ("baseline", "candidate"):
        fields(plan[name], ("name", "sha256", "budget"), name)
        text(plan[name]["name"], f"{name} name")
        sha256(plan[name]["sha256"], f"{name} sha256")
        budget = plan[name]["budget"]
        require(isinstance(budget, dict) and budget
                and all(type(limit) is int and limit > 0 for limit in budget.values()),
                f"{name} budget must hold positive integer limits")
    require(plan["baseline"]["sha256"] != plan["candidate"]["sha256"], "arms must differ")
    require(plan["baseline"]["budget"] == plan["candidate"]["budget"], "arms must share one budget")
    fields(plan["scoring"], ("sha256", "blind"), "scoring")
    sha256(plan["scoring"]["sha256"], "scoring sha256")
    require(type(plan["scoring"]["blind"]) is bool, "scoring blind must be true or false")
    require(plan["independence"] in ("attested", "unknown"), "independence must be attested or unknown")

    require(isinstance(controls, list), "controls must be a list")
    if controls:
        rows(controls, ("family", "class", "answerable", "passed"), "controls")
    require(not families.keys() & {control["family"] for control in controls},
            "controls must not share a family with the query set")

    blocks = []
    if len(families) < MIN_DISCORDANCES:
        blocks.append(INFEASIBLE)
    if max(families.values()) > 1:
        blocks.append("dependent pairs: a family has more than one task")
    if plan["independence"] != "attested":
        blocks.append("independence between families is unknown")
    if not plan["scoring"]["blind"]:
        blocks.append("scoring is not blind")
    covered = {(control["class"], control["answerable"]) for control in controls}
    if not {(task["class"], task["answerable"]) for task in tasks} <= covered:
        blocks.append("a task class has no control")
    if all(answerable for _, answerable in covered):
        blocks.append("no abstention control")
    if not all(control["passed"] for control in controls):
        blocks.append("a control failed")
    return blocks


def check(plan):
    blocks = validate_plan(plan)
    wins = critical_wins(MIN_DISCORDANCES)
    return {
        "plan_sha256": digest(plan),
        "tasks": len(plan["tasks"]),
        "families": len({task["family"] for task in plan["tasks"]}),
        "inference_blocked_by": blocks,
        "wins_needed_at_minimum": wins,
        "power_at_minimum": float(upper_tail(wins, MIN_DISCORDANCES, PLANNING_WIN_SHARE)),
        "scope": SCOPE,
    }


def tally(pairs):
    counts = Counter(pairs)
    return {
        "candidate_only": counts[False, True],
        "baseline_only": counts[True, False],
        "ties_both_succeed": counts[True, True],
        "ties_both_fail": counts[False, False],
    }


def score(plan, results, plan_sha256):
    """Score one complete pass against the plan digest recorded before any outcome."""
    blocks = validate_plan(plan)
    require(digest(plan) == plan_sha256, "plan does not match the recorded digest")
    require(INFEASIBLE not in blocks, INFEASIBLE)
    fields(results, ("plan_sha256", "outcomes"), "results")
    require(results["plan_sha256"] == plan_sha256, "results belong to another plan")
    require(isinstance(results["outcomes"], list), "outcomes must be a list")
    outcomes = {}
    for row in results["outcomes"]:
        fields(row, ("task", "baseline", "candidate"), "outcome")
        text(row["task"], "outcome task")
        require(type(row["baseline"]) is bool and type(row["candidate"]) is bool,
                "outcomes must be true or false; count a timeout or overrun as false")
        require(row["task"] not in outcomes, "a task was scored twice")
        outcomes[row["task"]] = (row["baseline"], row["candidate"])
    # Equality refuses both an early stop and an extension.
    require(outcomes.keys() == {task["id"] for task in plan["tasks"]},
            "outcomes must cover the whole fixed set and nothing else")

    overall = tally(outcomes.values())
    wins = overall["candidate_only"]
    discordances = wins + overall["baseline_only"]
    p_value = None
    if blocks:
        verdict = "descriptive_only"
    elif discordances < MIN_DISCORDANCES:
        verdict = "inconclusive"
    else:
        exact = upper_tail(wins, discordances)
        p_value = float(exact)
        verdict = "candidate_better" if exact <= ALPHA else "advantage_not_shown"
    groups = {}
    for task in plan["tasks"]:
        key = (task["class"], "answer" if task["answerable"] else "abstain")
        groups.setdefault(key, []).append(outcomes[task["id"]])
    return {
        "plan_sha256": plan_sha256,
        "verdict": verdict,
        "inference_blocked_by": blocks,
        "discordances": discordances,
        "p_value": p_value,
        "overall": overall,
        "by_class": [{"class": name, "expected": expected, **tally(pairs)}
                     for (name, expected), pairs in sorted(groups.items())],
        "scope": SCOPE,
    }


def unique(pairs):
    value = dict(pairs)
    require(len(value) == len(pairs), "duplicate JSON key")
    return value


def load(path):
    return json.loads(Path(path).read_text(encoding="utf-8"), object_pairs_hook=unique)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    checker = commands.add_parser("check", help="validate a plan; exit 1 if it cannot support inference")
    checker.add_argument("plan")
    scorer = commands.add_parser("score", help="score one complete pass")
    scorer.add_argument("plan")
    scorer.add_argument("results")
    scorer.add_argument("--plan-sha256", required=True, help="digest recorded before any outcome was seen")
    args = parser.parse_args(argv)
    try:
        plan = load(args.plan)
        report = check(plan) if args.command == "check" else score(plan, load(args.results), args.plan_sha256)
    except (OSError, ValueError) as error:
        print(f"refused: {error}", file=sys.stderr)
        return 2
    print(json.dumps(report, indent=2))
    return int(args.command == "check" and bool(report["inference_blocked_by"]))


if __name__ == "__main__":
    sys.exit(main())
