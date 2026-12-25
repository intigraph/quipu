#!/usr/bin/env python3
"""Fail when a test file needs `ownership-witness-s3` and no required CI job runs it.

No general `cargo test` job enables that feature, so such a file compiles to an
empty target there and passes with zero tests. It runs only where a step names
it: `cargo test --features ...,ownership-witness-s3 --test <file>`, or a shell
helper in the step that wraps that command (`pilot <file>`). Only jobs that
`release-correctness` needs count, because only those can block a merge.

At least one such command must run the whole file. A test name filter, `--skip`,
`--exact` or `--ignored` leaves tests unrun, and a test added later is left out
without notice, so a file that runs only that way is refused.

Prints each file with its job and step. Exit 0 = every file is covered.
1 = a file is named nowhere or runs only in part, or an exception is out of
date. 2 = cannot read.
A file in which every test is `#[ignore]` needs no job; it is only listed.

# arming: ci pre-commit hook feature-test-jobs, on every PR and push.
"""
from __future__ import annotations

import re
import shlex
import sys
from pathlib import Path

import yaml

FEATURE = "ownership-witness-s3"
# `full` includes the feature (Cargo.toml).
ENABLES = {FEATURE, "full"}
# Files that use the feature and are deliberately not run with it, with the reason.
EXCEPTIONS = {
    "cli_help": "runs without the feature in the Shacl and OWL test suites; "
                "it only adjusts its expectations when the feature is on",
}

GATE = re.compile(rf'feature\s*=\s*"{FEATURE}"')
NEGATED = re.compile(rf'not\(\s*feature\s*=\s*"{FEATURE}"\s*\)')
HELPER = re.compile(r"^[ \t]*(\w+)\(\) \{\n(.*?)^[ \t]*\}", re.M | re.S)
TEST = re.compile(r"^\s*#\[(?:\w+::)?test\b", re.M)
IGNORE = re.compile(r"^\s*#\[ignore\b", re.M)
TARGET = re.compile(r"--test[ =]([\w-]+)")
# Options of `cargo test` and of the test binary whose value is the next word.
TAKES_VALUE = set("--test --features --bin --bench --example --package -p --exclude --jobs -j "
                  "--target --target-dir --profile --manifest-path --message-format --config "
                  "--color --test-threads --format --logfile -F -Z".split())
SELECTS = {"--skip", "--exact", "--ignored"}


def gated_files(root: Path) -> dict[str, bool]:
    """Test targets whose code asks for the feature; comments and not(..) do not count.

    The value says whether every test in the target is ignored.
    """
    found = {}
    for path in [*root.glob("tests/*.rs"), *root.glob("tests/*/main.rs")]:
        code = re.sub(r"^\s*//.*$", "", path.read_text(), flags=re.M)
        if GATE.search(NEGATED.sub("", code)):
            name = path.parent.name if path.name == "main.rs" else path.stem
            tests = len(TEST.findall(code))
            found[name] = 0 < tests == len(IGNORE.findall(code))
    return found


def enables_feature(command: str) -> bool:
    values = re.findall(r"--features[ =](\S+)", command)
    return "cargo test" in command and any(ENABLES & set(v.split(",")) for v in values)


def name_filter(command: str) -> str:
    """The words of one `cargo test` command that select tests by name; "" when all run."""
    # The command ends at a pipe, a redirection (`2>&1`) or the next command.
    command = re.split(r"\s\d+[<>]|[<>|;&]", command[command.index("cargo test"):])[0]
    selects, skip_value = [], False
    for word in shlex.split(command, comments=True)[2:]:
        if skip_value:
            skip_value = False
        elif word.split("=")[0] in SELECTS or not word.startswith("-"):
            selects.append(word)
        else:
            skip_value = word in TAKES_VALUE
    return " ".join(selects)


def targets_in(run: str) -> list[tuple[str, str]]:
    """(target, name filter) for each run in one step's script; "" = the whole target."""
    script = re.sub(r"^\s*#.*$", "", run.replace("\\\n", " "), flags=re.M)
    found = []
    for helper, body in HELPER.findall(script):
        for line in body.splitlines():
            if enables_feature(line) and '--test "$' in line:
                only = name_filter(line)
                found += [(name, only) for name in re.findall(rf"^\s*{helper} +([\w-]+)", script, re.M)]
    for line in script.splitlines():
        if enables_feature(line):
            found += [(name, name_filter(line)) for name in TARGET.findall(line)]
    return found


def coverage(ci: dict) -> dict[str, list[tuple[str, str]]]:
    """Target -> (job and step, name filter) of each required run with the feature."""
    jobs, found = ci["jobs"], {}
    for job in jobs["release-correctness"]["needs"]:
        for step in jobs[job].get("steps", []):
            for name, only in targets_in(step.get("run", "")):
                found.setdefault(name, []).append((f"{job} / {step.get('name', 'unnamed step')}", only))
    return found


def report(root: Path) -> tuple[list[str], list[str]]:
    gated = gated_files(root)
    runs = coverage(yaml.safe_load((root / ".github/workflows/ci.yml").read_text()))
    lines, problems = [], []
    for name in sorted(gated):
        if name in runs:
            lines.append(f"{name}: " + "; ".join(
                where + (f" (only tests matching {only})" if only else "") for where, only in runs[name]))
            if all(only for _, only in runs[name]):
                problems.append(
                    f"tests/{name}.rs runs only with a name filter ({runs[name][0][1]}), so its other tests "
                    f"never run. Remove the filter, or add `pilot {name} <its most important test>` to the "
                    "step that defines `pilot`.")
        elif name in EXCEPTIONS:
            lines.append(f"{name}: exception, {EXCEPTIONS[name]}")
        elif gated[name]:
            lines.append(f"{name}: no job, every test in it is ignored")
        else:
            problems.append(
                f"tests/{name}.rs needs the feature {FEATURE}, but no required job in "
                f".github/workflows/ci.yml runs it, so its tests never run. Add `pilot {name} "
                "<its most important test>` to the step that defines `pilot`.")
    for name in sorted(EXCEPTIONS):
        if name not in gated or name in runs:
            problems.append(f"{name} is listed in EXCEPTIONS but no longer needs to be; remove it.")
    return lines, problems


def main() -> int:
    root = Path(__file__).resolve().parents[1]
    try:
        lines, problems = report(root)
    except (OSError, KeyError, ValueError, yaml.YAMLError) as error:
        print(f"feature test jobs: cannot check: {error!r}", file=sys.stderr)
        return 2
    print("\n".join(lines))
    for problem in problems:
        print(f"feature test jobs: {problem}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
