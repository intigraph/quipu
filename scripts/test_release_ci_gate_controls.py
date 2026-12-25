#!/usr/bin/env python3
"""Prove combined shape coverage refuses missing, skipped and ignored checks.

# arming: ci Pre-commit checks; also agent-invoked with isolated fixture files.
"""
from pathlib import Path
import subprocess
import sys
import tempfile

root = Path(__file__).resolve().parents[1]
ci = (root / ".github/workflows/ci.yml").read_text()
release = (root / ".github/workflows/release.yml").read_text()
commands = (
    "python3 shapes/verify_shape_invariants.py --selftest",
    "python3 shapes/verify_shape_invariants.py",
)
cases = [("current combined job", ci, True)]


def write_class_map(directory):
    """The gate contract reads ci/change-classes.yml relative to its cwd (aegis-659)."""
    target = Path(directory) / "ci"
    target.mkdir()
    (target / "change-classes.yml").write_text((root / "ci/change-classes.yml").read_text())


# The prefix proof must remain an additional correctness dependency; dropping it
# cannot preserve a green publication contract.
# aegis-659: Release correctness needs classify + every mapped ci job.
needs = "needs: [classify, deploy-skip-proof, query-builders, fmt,"
assert needs in ci
cases.append(("missing deployment skip proof dependency", ci.replace(
    needs, needs.replace(" deploy-skip-proof,", ""), 1), False))
cases.append(("missing fmt dependency", ci.replace(needs, needs.replace(" fmt,", ""), 1), False))
guard = "needs.classify.outputs.ci_source_size == 'true' }}"
assert ci.count(guard) == 1
cases.append(("non-class condition on combined job", ci.replace(
    guard, "needs.classify.outputs.ci_source_size == 'true' && github.actor != 'x' }}", 1), False))
for command in commands:
    line = f"        run: {command}\n"
    assert line in ci
    cases.extend([
        (f"missing {command}", ci.replace(line, "", 1), False),
        (f"conditional {command}", ci.replace(line, "        if: false\n" + line, 1), False),
        (f"ignored failure {command}", ci.replace(line, line.rstrip() + " || true\n", 1), False),
        (f"commented {command}", ci.replace(line, "#" + line, 1), False),
    ])
# Key order is irrelevant to YAML: trailing keys govern the same step.
for command in commands:
    line = f"        run: {command}\n"
    for key in ("if: false", "continue-on-error: true", 'continue-on-error: "false"'):
        for order in ("before", "after"):
            extra = f"        {key}\n"
            replacement = extra + line if order == "before" else line + extra
            cases.append((f"{order} {key} {command}", ci.replace(line, replacement, 1), False))
    for order in ("before", "after"):
        extra = "        continue-on-error: false\n"
        replacement = extra + line if order == "before" else line + extra
        cases.append((f"safe boolean false {order} {command}", ci.replace(line, replacement, 1), True))
    duplicate = "        continue-on-error: true\n        continue-on-error: false\n"
    cases.append((f"duplicate step keys {command}", ci.replace(line, line + duplicate, 1), False))

name = "Self-test the invariant checker"
command = commands[0]
step = f"      - name: {name}\n        run: {command}\n"
assert step in ci
cases.append(("safe reordered step", ci.replace(step, f"      - run: {command}\n        name: {name}\n", 1), True))

needle = "  source-size:\n"
assert needle in ci
cases.append(("conditional combined job", ci.replace(needle, needle + "    if: false\n", 1), False))
needle = "needs: [extended-features, build-full, wasm, source-size, load-test, query-perf, kani, lint-markdown]"
assert needle in ci
cases.append(("missing aggregate dependency", ci.replace(needle, needle.replace("source-size, ", ""), 1), False))
for job in ("source-size", "extended-correctness"):
    start = ci.index(f"  {job}:\n")
    cases.append((f"safe job false {job}", ci[:start] + ci[start:].replace(f"  {job}:\n", f"  {job}:\n    continue-on-error: false\n", 1), True))
    for key in ("continue-on-error: true", 'continue-on-error: "false"'):
        cases.append((f"ignored {job} {key}", ci[:start] + ci[start:].replace(f"  {job}:\n", f"  {job}:\n    {key}\n", 1), False))
# False is a safe boolean, but a duplicate true followed by false is refused.
start = ci.index("  source-size:\n")
cases.append(("duplicate job keys", ci[:start] + ci[start:].replace("  source-size:\n", "  source-size:\n    continue-on-error: true\n    continue-on-error: false\n", 1), False))
for name, fixture, expected in cases:
    with tempfile.TemporaryDirectory(prefix="release-contract-") as directory:
        path = Path(directory) / ".github/workflows"
        path.mkdir(parents=True)
        write_class_map(directory)
        (path / "ci.yml").write_text(fixture)
        (path / "release.yml").write_text(release)
        for companion in ("release-ci-ready.yml", "release-pr-freshness.yml"):
            (path / companion).write_text((root / ".github/workflows" / companion).read_text())
        result = subprocess.run(
            [sys.executable, str(root / "scripts/test_release_ci_gate.py")],
            cwd=directory, capture_output=True, text=True,
        )
        assert (result.returncode == 0) == expected, (name, result.stderr)
        print("PASS:", name)
print(f"{len(cases)} release-contract controls passed")

# Prove the new readiness and privileged-event boundaries fail closed, too.
rearm = (root / ".github/workflows/release-ci-ready.yml").read_text()
readiness_cases = [
    ("missing readiness publication gate", release.replace(
        " && needs.ci-correctness.outputs.ready == 'true'", "", 1), rearm),
    ("pending publication gate", release.replace(
        "needs.ci-correctness.outputs.ready == 'true'", "needs.ci-correctness.outputs.ready == 'false'", 1), rearm),
    ("missing readiness output", release.replace(
        "ready: ${{ steps.correctness.outputs.ready }}", "ready: 'true'", 1), rearm),
    ("foreign event admitted", release, rearm.replace(
        "github.event.workflow_run.head_repository.full_name == github.repository", "true", 1)),
    ("untrusted checkout", release, rearm.replace(
        "github.event.repository.default_branch", "github.event.workflow_run.head_sha", 1)),
]
for name, release_fixture, rearm_fixture in readiness_cases:
    with tempfile.TemporaryDirectory(prefix="readiness-contract-") as directory:
        path = Path(directory) / ".github/workflows"
        path.mkdir(parents=True)
        write_class_map(directory)
        (path / "ci.yml").write_text(ci)
        (path / "release.yml").write_text(release_fixture)
        (path / "release-ci-ready.yml").write_text(rearm_fixture)
        result = subprocess.run([sys.executable, str(root / "scripts/test_release_ci_gate.py")],
                                cwd=directory, capture_output=True, text=True)
        assert result.returncode != 0, name
        print("PASS:", name)
print(f"{len(readiness_cases)} readiness mutation controls passed")

# #910 review: a pull_request run must not replace a pending main-push freshness run.
fresh_wf = (root / ".github/workflows/release-pr-freshness.yml").read_text()
keyed = "  group: release-pr-freshness-${{ github.event_name }}-${{ github.event.pull_request.head.ref || github.ref }}\n"
assert fresh_wf.count(keyed) == 1, "freshness concurrency fixture moved"
freshness_cases = [
    ("current freshness group", fresh_wf, True),
    ("shared freshness group", fresh_wf.replace(keyed, "  group: release-pr-freshness\n", 1), False),
    ("event-only freshness group", fresh_wf.replace(
        keyed, "  group: release-pr-freshness-${{ github.event_name }}\n", 1), False),
    ("cancel-in-progress freshness", fresh_wf.replace(
        "  cancel-in-progress: false\n", "  cancel-in-progress: true\n", 1), False),
    ("job-level shared freshness group", fresh_wf.replace(
        "    name: Check release PR freshness\n",
        "    name: Check release PR freshness\n    concurrency:\n      group: release-pr-freshness\n", 1), False),
    # A job-level skip is what the merge gate cannot prove on an ordinary PR.
    ("job-level freshness skip", fresh_wf.replace(
        "    name: Check release PR freshness\n",
        "    name: Check release PR freshness\n    if: github.event_name == 'push'\n", 1), False),
    ("unscoped freshness check step", fresh_wf.replace(
        "      - name: Check the open release PR against current main\n        if: steps.scope.outputs.in_scope == 'true'\n",
        "      - name: Check the open release PR against current main\n", 1), False),
    ("scope without the release branch test", fresh_wf.replace(
        "             startsWith(github.event.pull_request.head.ref, 'release-plz')) }}",
        "             true) }}", 1), False),
]
for name, fresh_fixture, expected in freshness_cases:
    with tempfile.TemporaryDirectory(prefix="freshness-contract-") as directory:
        path = Path(directory) / ".github/workflows"
        path.mkdir(parents=True)
        write_class_map(directory)
        (path / "ci.yml").write_text(ci)
        (path / "release.yml").write_text(release)
        (path / "release-ci-ready.yml").write_text(
            (root / ".github/workflows/release-ci-ready.yml").read_text())
        (path / "release-pr-freshness.yml").write_text(fresh_fixture)
        result = subprocess.run([sys.executable, str(root / "scripts/test_release_ci_gate.py")],
                                cwd=directory, capture_output=True, text=True)
        assert (result.returncode == 0) == expected, (name, result.stderr[-400:])
        print("PASS:", name)
print(f"{len(freshness_cases)} freshness concurrency and scope controls passed")
