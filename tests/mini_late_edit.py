"""Refuse final mini retirement after a late edit, then merge it and retire.

Black-box regression for an installed CLI. Every store is synthetic and lives
with HOME in one temporary directory; nothing is built and no service is used.
SQLite is opened read-only, to pin the catalog and to compare snapshots.

    python3 -IB tests/mini_late_edit.py [path/to/quipu]

Without a path, the first `quipu` on PATH is tested. The last line of stdout
is a JSON evidence record: binary digest, version, and each command with its
exit code. See docs/design/mini-quipu-cli.md for the contract.
"""

import hashlib
import json
import shutil
import sqlite3
import subprocess
import sys
from contextlib import closing
from pathlib import Path
from tempfile import TemporaryDirectory

TIME = "2026-01-01T00:00:00Z"
ROOT_GRAPH = "urn:quipu:graph:root"
GRAPH = "urn:fixture:work"
UNMERGED = 41


def check(condition, message):
    """Assert, but also under `python -O`."""
    if not condition:
        raise AssertionError(message)


def rows(path, sql):
    with closing(sqlite3.connect(f"{path.as_uri()}?immutable=1", uri=True)) as db:
        return db.execute(sql).fetchall()


def cursor(head):
    return f"{head['store_id']}@{head['log_epoch']}#{head['tx']}"


class Lab:
    def __init__(self, binary, root):
        self.binary, self.root, self.commands = binary, root, []
        self.home, self.minis = root / "home.db", root / "minis"
        self.mini = self.minis / "seat.db"
        for directory in (self.minis, root / "user"):
            directory.mkdir(mode=0o700)
        # Replaces the caller's environment, so no real store or owner map leaks in.
        self.env = {
            "HOME": str(root / "user"),
            "PATH": "/usr/bin:/bin",
            "QUIPU_MINI_OWNERS": str(root / "owners.json"),
        }

    def cli(self, *args, expect=0):
        args = [str(arg) for arg in args]
        result = subprocess.run(
            [self.binary, *args], check=False, cwd=self.root, env=self.env,
            capture_output=True, text=True, timeout=60,
        )
        shown = " ".join(args).replace(str(self.root), "$LAB")
        self.commands.append({"argv": f"quipu {shown}", "exit": result.returncode})
        check(
            result.returncode == expect,
            f"{shown}: exit {result.returncode}, expected {expect}\n{result.stdout}{result.stderr}",
        )
        return result.stdout

    def lifecycle(self, verb, *args, expect=0):
        out = self.cli("mini", verb, "--owner", "local", "--name", "seat", *args, expect=expect)
        check(len(out.splitlines()) == 1, f"mini {verb} must print one JSON line: {out!r}")
        return json.loads(out)

    def edit(self, db, subject):
        data = f'<urn:fixture:{subject}> <urn:fixture:value> "{subject}" .\n'.encode()
        source = self.root / f"{subject}.nt"
        source.write_bytes(data)
        self.cli(
            "ingest", source, "--graph", GRAPH, "--timestamp", TIME, "--declare-count", 1,
            "--declare-sha256", hashlib.sha256(data).hexdigest(), "--db", db,
        )

    def private_json(self, name, value):
        path = self.root / name
        path.write_text(json.dumps(value))
        path.chmod(0o600)

    def create_home(self):
        self.cli("graph", "create", GRAPH, "--timestamp", TIME, "--db", self.home)
        self.edit(self.home, "seed")
        # Adoption rotates the epoch, so the catalog pin is read only afterward.
        self.cli("store", "adopt", "--db", self.home)
        ((store,),) = rows(self.home, "SELECT store_id FROM store_identity")
        ((epoch,),) = rows(self.home, "SELECT epoch FROM log_epoch")
        self.private_json("catalog.json", {
            "version": 1, "revision": 1, "legacy_store_id": store, "max_graphs": 8, "sets": [],
            "legacy": {
                "participant": {
                    "graph": ROOT_GRAPH, "file_id": "home", "store_id": store,
                    "log_epoch": epoch, "generation": 1, "policy": "local-v1",
                },
                "graphs": [ROOT_GRAPH, GRAPH],
            },
            "budget": {
                "max_owners": 1, "queued_per_owner": 1, "readers_per_owner": 1,
                "max_queued": 1, "max_connections": 8,
            },
        })
        self.private_json("owners.json", {"version": 1, "owners": {"local": {
            "kind": "legacy", "catalog_file": str(self.root / "catalog.json"),
            "root": str(self.root), "graph": ROOT_GRAPH, "mini_directory": str(self.minis),
            "installed_policy": "local-v1", "catalog_revision": 1, "owner_generation": 1,
            "policy": {}, "actor": "fixture-owner", "enrolled": None,
        }}})

    def registry(self):
        return rows(self.home, "SELECT * FROM mini_quipu_forks")

    def files(self):
        """Path and digest of every file, including SQLite sidecars."""
        return {
            str(path.relative_to(self.root)): hashlib.sha256(path.read_bytes()).hexdigest()
            for path in self.root.rglob("*") if path.is_file()
        }

    def merge(self):
        """Merge the current head and return its retained receipt."""
        head = cursor(self.lifecycle("status")["mini_head"])
        result = self.lifecycle("merge", "--timestamp", TIME)
        receipt = result["receipt"]
        check(result["outcome"] == "OK", result)
        check(receipt["incoming"] == head and receipt["held"] == 0, receipt)
        check(receipt["merge_id"] == result["merge_id"], result)
        check(any(receipt["receive_tx"]), f"merge wrote nothing: {receipt}")
        return receipt

    def verify(self, receipt):
        """Read the receipt back by both keys and require the retained one."""
        for key in (("--merge-id", receipt["merge_id"]), ("--incoming", receipt["incoming"])):
            result = self.lifecycle("receipt", *key)
            check(result["outcome"] == "OK" and result["receipt"] == receipt, result)

    def values(self):
        found = self.cli(
            "read", f"SELECT ?v WHERE {{ GRAPH <{GRAPH}> {{ ?s <urn:fixture:value> ?v }} }}",
            "--db", self.home,
        )
        return {name for name in ("seed", "first", "second") if name in found}


def late_edit(lab):
    final = ("--reason", "final-merge", "--timestamp", TIME)
    lab.create_home()
    lab.lifecycle("register", "--writable", GRAPH, "--timestamp", TIME)
    lab.edit(lab.mini, "first")
    first = lab.merge()

    # The merged head no longer covers the mini, so final retirement must refuse.
    lab.edit(lab.mini, "second")
    registry, files = lab.registry(), lab.files()
    check(len(registry) == 1, registry)
    refused = lab.lifecycle("retire", *final, expect=UNMERGED)
    check(refused["outcome"] == "REFUSED", refused)
    check(refused["error"]["code"] == "unmerged-local-writes", refused)
    check(refused["error"]["writes"] == "NONE", refused)
    check(refused["state"] == {"registry": "open", "mini_fenced": False}, refused)
    check(refused["retirement"] is None, refused)
    check(lab.registry() == registry, "refused retirement changed the registry")
    check(lab.files() == files, "refused retirement changed a file")
    check(lab.values() == {"seed", "first"}, "home must not hold the unmerged edit")

    second = lab.merge()
    check(second["merge_id"] != first["merge_id"], second)
    check(second["incoming"] != first["incoming"], second)
    retired = lab.lifecycle("retire", *final)
    check(retired["outcome"] == "OK", retired)
    check(retired["state"] == {"registry": "retired", "mini_fenced": True}, retired)
    check(retired["retirement"]["last_merge"] == second["merge_id"], retired)
    check(retired["receipts"] == [first, second], retired)

    # Home alone must prove both merges once the mini and its sidecars are gone.
    for path in lab.minis.iterdir():
        path.unlink()
    lab.verify(first)
    lab.verify(second)
    check(not list(lab.minis.iterdir()), "receipt lookup recreated the mini")
    check(lab.values() == {"seed", "first", "second"}, "home lost a merged edit")


def main():
    binary = sys.argv[1] if len(sys.argv) > 1 else shutil.which("quipu")
    check(binary, "no quipu on PATH; pass the binary path")
    binary = Path(binary).resolve(strict=True)
    with TemporaryDirectory(prefix="mini-late-edit-") as directory:
        lab = Lab(binary, Path(directory).resolve())
        passed, version = False, []
        try:
            version = lab.cli("--version").splitlines()
            late_edit(lab)
            passed = True
        finally:
            print(json.dumps({
                "passed": passed,
                "binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
                "version": version,
                "commands": lab.commands,
            }))


if __name__ == "__main__":
    main()
