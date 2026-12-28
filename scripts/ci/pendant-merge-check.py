#!/usr/bin/env python3
"""Replay pendant merge from immutable Git parents; no local merge driver needed."""
import argparse
import json
import os
import subprocess
from pathlib import Path


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


# Keep in sync with dirs, pack and check_snapshots in src/git_merge_repo.rs.
REQUIRED = {b"export.nt", b"manifest.json", b"shapes.ttl"}
INPUTS = REQUIRED | {b"manifest.ttl", b"decisions.json"}


def history_entries(commit):
    # Include trees so a directory in place of a file cannot look absent.
    raw = subprocess.check_output(["git", "ls-tree", "-rtz", commit])
    entries = {}
    for record in raw.split(b"\0"):
        if record:
            metadata, path = record.split(b"\t", 1)
            directory, _, name = path.rpartition(b"/")
            if directory and name in INPUTS:
                entries[directory, name] = metadata.split()
    return entries


def identical_history(commits):
    snapshots = [history_entries(commit) for commit in commits]
    paths = set().union(*snapshots)
    blobs = set()
    for directory, filename in paths:
        # History ignores export fixtures that never declared a pack.
        if filename != b"export.nt" or (directory, b"manifest.json") not in paths:
            continue
        for name in INPUTS:
            key = directory, name
            if name not in REQUIRED and key not in paths:
                continue
            entry = snapshots[0].get(key)
            if not entry or any(tree.get(key) != entry for tree in snapshots[1:]):
                return False
            mode, kind, oid = entry
            if mode not in (b"100644", b"100755") or kind != b"blob":
                return False
            blobs.add(oid)
    # Tree entries can still refer to missing objects.
    if not blobs:
        return True
    objects = sorted(blobs)
    types = subprocess.check_output(
        ["git", "cat-file", "--batch-check=%(objectname) %(objecttype)"],
        input=b"\n".join(objects) + b"\n"
    ).splitlines()
    return types == [oid + b" blob" for oid in objects]


def history_refs(merge, left, right):
    context = f"{merge} (parents {left} {right})"
    try:
        bases = git("merge-base", "--all", left, right).splitlines()
        if len(bases) == 1:
            return bases[0], left, right, merge
        if bases and identical_history([*bases, left, right, merge]):
            print(f"{context}: identical pendant inputs across all bases, parents and result")
            # Rust requires a unique merge base. Comparing the proven identical
            # result with itself satisfies that contract and still validates packs.
            return merge, merge, merge, merge
    except (subprocess.CalledProcessError, ValueError) as error:
        raise SystemExit(f"refusing: incomplete history for {context}; fetch full history and retry") from error
    raise SystemExit(
        f"refusing: ambiguous historical merge base for {context}; "
        "cannot prove identical pendant inputs. Recreate the merge with a single base "
        "or rebase the topic branch."
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default="target/debug/quipu")
    parser.add_argument("--preflight", action="store_true", help="only check Git history before building")
    args = parser.parse_args()
    event_name = os.environ.get("GITHUB_EVENT_NAME", "")
    result = git("rev-parse", "HEAD")
    if event_name == "pull_request":
        event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
        theirs = event["pull_request"]["head"]["sha"]
        parents = git("rev-list", "--parents", "-n", "1", result).split()
        if len(parents) != 3 or parents[2] != theirs:
            raise SystemExit("refusing: checkout must be the PR's synthetic merge commit")
        ours = parents[1]
    elif event_name == "push":
        event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
        ours = event["before"]
        if set(ours) == {"0"}:
            ours = result
        theirs = result
    elif event_name == "merge_group":
        # A merge-queue group commit sits on the queue's base; check exactly that
        # range, like a push. HEAD must be the group the event names.
        event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
        group = event["merge_group"]
        if group["head_sha"] != result:
            raise SystemExit("refusing: checkout must be the merge group's head commit")
        ours = group["base_sha"]
        theirs = result
    elif event_name in ("schedule", "workflow_dispatch"):
        ours = theirs = result
    else:
        raise SystemExit("refusing: expected a supported GitHub event, not an unbound check")
    base = git("merge-base", "--all", ours, theirs)
    if "\n" in base:
        raise SystemExit("refusing: ambiguous merge base")
    # Replaying only the synthetic PR merge misses unsafe text merges already
    # committed on the topic branch: the new base may be an ancestor of its tip.
    for merge in git("rev-list", "--reverse", "--merges", f"{ours}..{theirs}").splitlines():
        parents = git("rev-list", "--parents", "-n", "1", merge).split()
        if len(parents) != 3:
            raise SystemExit("refusing: pendant verification requires two-parent merges")
        left, right = parents[1:]
        refs = history_refs(merge, left, right)
        if not args.preflight:
            subprocess.run([args.binary, "pendant-check", "--history", *refs], check=True)
    if not args.preflight:
        subprocess.run([args.binary, "pendant-check", base, ours, theirs, result], check=True)


if __name__ == "__main__":
    main()
