#!/usr/bin/env python3
"""Check that generated release notes cover nonconventional history.

Ordinary PRs use conventional titles and never edit CHANGELOG.md. Immutable
bare subjects need exact corrections in cliff.toml. With --section-stdin, also
prove the assembled release section retains those entries.
"""

import argparse
import re
import subprocess
import sys


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--range")
    parser.add_argument("--section-stdin", action="store_true")
    args = parser.parse_args()
    if git("rev-parse", "--is-shallow-repository") != "false":
        raise ValueError("full history is required to check the release window")
    window = args.range
    if not window:
        # Match the package's tags, not an unrelated crate or historical v-tag.
        tags = git("tag", "--list", "quipu-ai-v[0-9]*", "--sort=-v:refname").splitlines()
        previous = next((tag for tag in tags if subprocess.run(
            ["git", "merge-base", "--is-ancestor", tag, "HEAD"], check=False
        ).returncode == 0), None)
        if previous is None:
            raise ValueError("no package-qualified ancestor release tag")
        window = f"{previous}..HEAD"
    if args.section_stdin:
        section = sys.stdin.read()
    else:
        section = subprocess.check_output(
            ["git-cliff", "--config", "cliff.toml", window], text=True
        )
    documented = set(re.findall(r"\[([0-9a-f]{7})\]", section))
    prefix = re.compile(r"^[a-zA-Z]+(?:\([^\r\n()]+\))?!?: .+")
    bare = []
    for row in git("log", "--no-merges", "--format=%H%x09%s", window).splitlines():
        sha, subject = row.split("\t", 1)
        inner = subject
        while inner.startswith('Revert "') and inner.endswith('"'):
            inner = inner[len('Revert "'):-1]
        if not prefix.match(inner):
            bare.append((sha[:7], subject))
    missing = [(sha, subject) for sha, subject in bare if sha not in documented]
    if missing:
        print(f"FAIL — nonconventional commits omitted from release window {window}:", file=sys.stderr)
        for sha, subject in missing:
            print(f"  {sha} {subject}", file=sys.stderr)
        print("Use a conventional PR title; repair immutable bare subjects in cliff.toml, "
              "then regenerate on the release PR. Do not edit CHANGELOG.md in ordinary PRs.",
              file=sys.stderr)
        return 1
    print(f"release-window: {window}; {len(bare)} bare subjects explicitly documented", file=sys.stderr)
    for sha, _ in bare:
        print(sha)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(f"ERROR: release window could not be checked: {error}", file=sys.stderr)
        sys.exit(2)
