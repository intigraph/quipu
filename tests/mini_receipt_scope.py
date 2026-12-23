#!/usr/bin/env python3
"""Receipt lookup stays scoped when two owners reuse one fork name.

Standalone black-box check of an installed ``quipu mini``; nothing is built:

    python3 tests/mini_receipt_scope.py [--quipu PATH]

Each owner has its own home store, catalog and mini directory under one
temporary root, which is also HOME. No configured store or service is used.
The contract is docs/design/mini-quipu-cli.md, sections "receipt" and
"Exit status and zero-write proof".
"""

import argparse
import hashlib
import json
import os
import shutil
import sqlite3
import subprocess
import tempfile
from contextlib import closing
from pathlib import Path

TIME = "2026-01-01T00:00:00Z"
ROOT_GRAPH = "urn:quipu:graph:root"
WORK = "urn:work"
FORK = "seat"  # deliberately the same under both owners
OWNERS = ("owner-a", "owner-b")
FOREIGN_CURSOR, UNKNOWN = 27, 75


def private_json(path, value):
    path.write_text(json.dumps(value))
    path.chmod(0o600)


class Lab:
    def __init__(self, root, quipu):
        self.root, self.quipu = root, quipu
        self.home = root / "user-home"
        self.home.mkdir(mode=0o700)
        self.owners = root / "owners.json"
        private_json(self.owners, {
            "version": 1, "owners": {owner: self.provision(owner) for owner in OWNERS}})

    def run(self, *args):
        # A minimal environment: no inherited QUIPU_* setting can reach the CLI.
        return subprocess.run(
            [self.quipu, *map(str, args)], cwd=self.root, text=True,
            capture_output=True, timeout=120,
            env={"HOME": str(self.home), "PATH": "/usr/bin:/bin",
                 "QUIPU_MINI_OWNERS": str(self.owners)})

    def store(self, *args):
        result = self.run(*args)
        assert result.returncode == 0, (args, result.stdout, result.stderr)

    def load(self, db, subject, value):
        source = self.root / "input.ttl"
        source.write_text(f'<{subject}> <urn:value> "{value}" .\n')
        self.store("load", source, "--graph", WORK, "--timestamp", TIME, "--db", db)

    def provision(self, owner):
        """Create, seed and adopt one home; return its owner-map entry."""
        root = self.root / owner
        minis = root / "minis"
        for path in (root, minis):
            path.mkdir(mode=0o700)
        db = root / "home.db"
        self.store("graph", "create", WORK, "--timestamp", TIME, "--db", db)
        self.load(db, "urn:seed", "base")
        self.store("store", "adopt", "--db", db)
        # Adoption rotates the epoch, so the catalog can only be pinned afterward.
        adopted = json.loads((root / "home.db.ownership.json").read_text())
        pin = {"graph": ROOT_GRAPH, "file_id": "home", "store_id": adopted["store_id"],
               "log_epoch": adopted["adopted_epoch"], "generation": 1, "policy": "local-v1"}
        catalog = root / "catalog.json"
        private_json(catalog, {
            "version": 1, "revision": 1, "legacy_store_id": pin["store_id"],
            "max_graphs": 8, "sets": [],
            "legacy": {"participant": pin, "graphs": [ROOT_GRAPH, WORK]},
            "budget": {"max_owners": 1, "queued_per_owner": 1, "readers_per_owner": 1,
                       "max_queued": 1, "max_connections": 8}})
        return {"kind": "legacy", "catalog_file": str(catalog), "root": str(root),
                "graph": ROOT_GRAPH, "mini_directory": str(minis),
                "installed_policy": "local-v1", "catalog_revision": 1,
                "owner_generation": 1, "policy": {}, "actor": f"fixture-{owner}",
                "enrolled": None}

    def mini(self, owner, verb, *args, expect=0):
        result = self.run("mini", verb, "--owner", owner, "--name", FORK, *args)
        assert result.stdout.count("\n") == 1, (verb, result.stdout, result.stderr)
        value = json.loads(result.stdout)
        print(f"  {owner} {verb}: exit {result.returncode} {value['outcome']}")
        assert result.returncode == expect, (owner, verb, value, result.stderr)
        assert (value["owner"], value["fork_name"]) == (owner, FORK), value
        return value

    def snapshot(self):
        """Mode and digest of every entry below the root, sidecars included."""
        return {str(path.relative_to(self.root)): (
                    path.lstat().st_mode,
                    hashlib.sha256(path.read_bytes()).hexdigest() if path.is_file() else None)
                for path in sorted(self.root.rglob("*"))}

    def recorded(self, owner):
        """Merge IDs in one home, read without the CLI under test.

        ``immutable`` matters: a plain read-only connection leaves WAL sidecars,
        which the next receipt lookup correctly refuses.
        """
        uri = f"file:{self.root / owner / 'home.db'}?immutable=1"
        with closing(sqlite3.connect(uri, uri=True)) as db:
            if not db.execute("SELECT 1 FROM sqlite_master WHERE name='mini_quipu_merges'").fetchone():
                return []
            rows = db.execute("SELECT name, receipt FROM mini_quipu_merges ORDER BY rowid")
            return [(name, json.loads(receipt)["merge_id"]) for name, receipt in rows]

    def unchanged(self, owner, *args, expect=0):
        before = self.snapshot()
        value = self.mini(owner, "receipt", *args, expect=expect)
        after = self.snapshot()
        changed = sorted(k for k in before.keys() | after.keys() if before.get(k) != after.get(k))
        assert not changed, f"receipt lookup under {owner} changed {changed}"
        return value

    def refuses(self, owner, *args, code, expect):
        value = self.unchanged(owner, *args, expect=expect)
        assert value["error"]["code"] == code, value
        assert value["merge_id"] is None and value["receipt"] is None, value


def cursor(head):
    return f"{head['store_id']}@{head['log_epoch']}#{head['tx']}"


def check(lab):
    a, b = OWNERS
    incoming = {}
    for owner in OWNERS:
        descriptor = lab.mini(owner, "register", "--writable", WORK, "--timestamp", TIME)
        assert descriptor["error"] is None, descriptor
        # Same subject, predicate and value: only store identity tells them apart.
        lab.load(lab.root / owner / "minis" / f"{FORK}.db", "urn:item", "proposed")
        incoming[owner] = cursor(lab.mini(owner, "status")["mini_head"])
    assert incoming[a] != incoming[b]

    def merge(owner):
        value = lab.mini(owner, "merge", "--timestamp", TIME)
        assert value["outcome"] == "OK" and any(value["receipt"]["receive_tx"]), value
        assert value["receipt"]["incoming"] == incoming[owner], value
        return value["receipt"]

    def reads(owner, receipt):
        for key in (("--merge-id", receipt["merge_id"]), ("--incoming", incoming[owner])):
            value = lab.unchanged(owner, *key)
            assert value["outcome"] == "OK" and value["receipt"] == receipt, value

    def foreign(owner, other, receipt):
        lab.refuses(owner, "--merge-id", receipt["merge_id"],
                    code="receipt-unknown", expect=UNKNOWN)
        lab.refuses(owner, "--incoming", incoming[other],
                    code="X8 foreign-cursor", expect=FOREIGN_CURSOR)

    print("merged under A only")
    original = merge(a)
    assert lab.recorded(a) == [(FORK, original["merge_id"])] and lab.recorded(b) == []
    reads(a, original)
    foreign(b, a, original)
    reads(a, original)

    print("merged under both: B now holds its own receipt for the same fork name")
    sibling = merge(b)
    assert sibling["merge_id"] != original["merge_id"], sibling
    assert lab.recorded(a) == [(FORK, original["merge_id"])]
    assert lab.recorded(b) == [(FORK, sibling["merge_id"])]
    foreign(b, a, original)
    foreign(a, b, sibling)
    reads(b, sibling)
    reads(a, original)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--quipu", default="quipu", help="installed binary (default: from PATH)")
    found = shutil.which(parser.parse_args().quipu)
    assert found, "quipu is not installed"
    quipu = Path(found).resolve()
    print(f"binary sha256 {hashlib.sha256(quipu.read_bytes()).hexdigest()}")
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="mini-receipt-scope-") as root:
        lab = Lab(Path(root).resolve(), str(quipu))
        print(lab.run("--version").stdout.strip())
        check(lab)
    print("PASS")


if __name__ == "__main__":
    main()
