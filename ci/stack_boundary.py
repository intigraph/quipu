"""Check additions against the offline projection of the repository boundary map."""

import argparse
import ast
import json
import os
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
SCOPE = ("src", "scripts", "queries", "shapes", "docs/book/src/recipes")


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT).decode(errors="replace")


def pattern(policy):
    repos = set(policy["repositories"])
    allowed = set(policy["may_depend_on"])
    if "quipu" not in repos or len(repos) < 2 or not allowed <= repos:
        raise ValueError("invalid boundary projection")
    names = (repos | set(policy["additional_names"])) - allowed - {"quipu"}
    if not policy["aliases"].keys() <= repos:
        raise ValueError("unknown alias owner")
    for name in list(names):
        names.update(policy["aliases"].get(name, []))
    if not names or any(not name.strip() for name in names):
        raise ValueError("empty boundary token set or token")
    whole_words = set(policy.get("whole_words", []))
    # Match long names in identifiers too. Short commands need word boundaries.
    # Longest first, so a name that prefixes another cannot hide the longer one.
    terms = []
    for name in sorted(names, key=lambda n: (-len(n), n)):
        token = re.escape(name)
        if len(name) <= 2 or name in whole_words:
            token = rf"(?<![a-z0-9]){token}(?![a-z0-9])"
        terms.append(token)
    return re.compile("|".join(terms), re.I)


def additions(base, head):
    # Empty and binary files need not have a +++ patch header.
    paths = git("diff", "--no-renames", "--diff-filter=A", "--name-only", "-z",
                base, head, "--", *SCOPE)
    for path in paths.split("\0"):
        if path:
            yield path, 0, path

    patch = git("-c", "core.quotePath=false", "diff", "--no-renames", "--no-ext-diff",
                "--no-color", "-U0", "--output-indicator-new=>", "--dst-prefix=b/",
                base, head, "--", *SCOPE)
    for line in patch.split("\n"):
        if line.startswith("+++ "):
            name = line[4:].rstrip("\t")
            if name == "/dev/null":
                continue
            if name.startswith('"'):
                name = ast.literal_eval(name)
            path = name.removeprefix("b/")
        elif line.startswith("@@ "):
            number = int(line.split()[2][1:].split(",")[0])
        elif line.startswith(">"):
            yield path, number, line[1:]
            number += 1


def is_test_path(path):
    file = Path(path)
    return (
        "tests" in file.parts[:-1] or "fixtures" in file.parts[:-1]
        or file.name == "tests.rs"
        or file.name.endswith(("_test.rs", "_tests.rs", "_test.ttl"))
        or (file.name.startswith(("test_", "test-")) and file.suffix == ".py")
    )


def findings(lines, policy):
    tokens = pattern(policy)
    exceptions = {}
    for entry in policy["allow"]:
        key = entry["path"], entry["token"]
        literal = entry["literal"]
        literals = exceptions.setdefault(key, set())
        if (not entry["reason"].strip() or literal in literals
                or not any(m.group().lower() == key[1] for m in tokens.finditer(literal))):
            raise ValueError(f"invalid exception for {key}")
        literals.add(literal)
    for path, number, line in lines:
        if is_test_path(path):
            continue
        for token in sorted(set(m.group().lower() for m in tokens.finditer(line))):
            remaining = line
            for literal in sorted(exceptions.get((path, token), ()), key=len, reverse=True):
                remaining = remaining.replace(literal, " ")
            if remaining != line and not any(m.group().lower() == token
                                             for m in tokens.finditer(remaining)):
                continue
            yield path, number, token


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base")
    parser.add_argument("head", nargs="?", default="HEAD")
    parser.add_argument("--advise", action="store_true")
    args = parser.parse_args()
    raw = os.environ.get("STACK_BOUNDARY_POLICY")
    if not raw:
        if args.advise:
            print("::warning::STACK_BOUNDARY_POLICY is unset. Boundary scan skipped.")
            return 0
        parser.error("STACK_BOUNDARY_POLICY is required")
    policy = json.loads(raw)
    hits = list(findings(additions(args.base, args.head), policy))
    for path, number, token in hits:
        print(f"  {path!r}:{number} references {token!r}")
    if hits:
        print(f"::warning::Quipu permits no stack dependencies. Review {len(hits)} "
              "reference(s) against the boundary map. Move tool ingress to its owner.")
    return int(bool(hits) and not args.advise)


if __name__ == "__main__":
    raise SystemExit(main())
