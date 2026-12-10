#!/usr/bin/env python3
"""Keep bindings/python in step with the core crate's version.

release-plz bumps only the root Cargo.toml/Cargo.lock. bindings/python is a
separate (non-workspace) crate, so after a bump its `version` and the
`quipu-ai` path entry in its Cargo.lock are stale: `--locked` builds refuse,
and the wheel would carry the old version. This script rewrites the binding's
`version` to the core's and edits ONLY the two local package versions in
Cargo.lock offline, leaving every registry pin and dependency list untouched.

    scripts/sync-python-binding.py           # sync in place
    scripts/sync-python-binding.py --check   # exit 1 if out of sync

Run it before any `--locked` binding build and in the release PR.
"""

from __future__ import annotations

import pathlib
import re
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parent.parent
BINDING = ROOT / "bindings/python"


def core_version() -> str:
    return tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]["version"]


def synced_lock(text: str, want: str) -> str:
    """Rewrite exact local identities without invoking Cargo's resolver."""
    found = set()

    def package(match: re.Match[str]) -> str:
        block = match.group(0)
        entry = tomllib.loads(block)["package"][0]
        name = entry["name"]
        if name not in {"quipu-ai", "quipu-kg"} or "source" in entry:
            return block
        if name in found:
            raise ValueError(f"duplicate local lock package: {name}")
        found.add(name)
        block, count = re.subn(
            r'(?m)^version = "[^"]*"', f'version = "{want}"', block, count=1
        )
        if count != 1:
            raise ValueError(f"missing lock version: {name}")
        return block

    tomllib.loads(text)  # Validate the entire lock before making any changes.
    result = re.sub(r"(?ms)^\[\[package\]\]\n.*?(?=^\[\[package\]\]|\Z)", package, text)
    if found != {"quipu-ai", "quipu-kg"}:
        raise ValueError("binding lock must contain both local release packages")
    return result


def main() -> int:
    want = core_version()
    manifest = BINDING / "Cargo.toml"
    text = manifest.read_text()
    have = tomllib.loads(text)["package"]["version"]
    lockfile = BINDING / "Cargo.lock"
    lock = lockfile.read_text()
    updated_lock = synced_lock(lock, want)
    if "--check" in sys.argv[1:]:
        if have == want and lock == updated_lock:
            return 0
        print(
            f"bindings/python out of sync with core {want}: "
            f"Cargo.toml version {have}, or local Cargo.lock versions differ. "
            "Run scripts/sync-python-binding.py",
            file=sys.stderr,
        )
        return 1
    if have != want:
        text, n = re.subn(
            r'(?m)^version = "[^"]*"', f'version = "{want}"', text, count=1
        )
        assert n == 1, "no [package] version line in bindings/python/Cargo.toml"
        manifest.write_text(text)
    if lock != updated_lock:
        lockfile.write_text(updated_lock)
    return 0


if __name__ == "__main__":
    sys.exit(main())
