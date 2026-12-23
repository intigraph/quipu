"""Exercise installed `quipu mini` refresh after reference-only home changes.

Run: python3 tests/mini_reference_refresh.py [QUIPU_BINARY]

Standalone and offline. Every store, configuration file and HOME is synthetic
and lives in one private temporary directory that is removed afterwards. Only
the installed CLI writes to the stores; this script reads them through
read-only connections. Exit 0 means every check passed.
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

ROOT = "urn:quipu:graph:root"
WORK = "urn:fixture:work"
REFERENCE = "urn:fixture:reference"
VALUE = "urn:fixture:value"
CREATED = "2026-01-01T00:00:00Z"
CHANGED = "2026-01-02T00:00:00Z"
REFRESHED = "2026-01-03T00:00:00Z"
REPEATED = "2026-01-04T00:00:00Z"

# Refresh bookkeeping in the seat: the recorded cut, the head paired with that
# cut, and the emptied writer fence. Every other table must keep the same rows.
BOOKKEEPING = {"mini_quipu_identity", "mini_refresh_heads", "mini_refresh_fence"}
# The home records the seat's registration and the retained refresh intent.
REGISTRY = {"mini_quipu_forks", "mini_refresh_intents"}


class Rehearsal:
    def __init__(self, binary, root):
        self.binary = binary
        self.root = root
        self.home = root / "home.db"
        self.seat = root / "minis/seat.db"
        user = root / "user"
        user.mkdir(mode=0o700)
        self.seat.parent.mkdir(mode=0o700)
        # Nothing is inherited, so no configured store or service is reachable.
        self.env = {
            "HOME": str(user),
            "PATH": "/usr/bin:/bin",
            "TMPDIR": str(user),
            "QUIPU_MINI_OWNERS": str(root / "owners.json"),
        }

    def cli(self, *args):
        done = subprocess.run([self.binary, *args], env=self.env, cwd=self.root,
                              capture_output=True, text=True, timeout=60)
        print(f"exit {done.returncode}: quipu {' '.join(args[:2])}")
        assert done.returncode == 0, (args, done.stdout, done.stderr)
        return done.stdout

    def mini(self, verb, *args):
        out = self.cli("mini", verb, "--owner", "local", "--name", "seat", *args)
        assert len(out.splitlines()) == 1, out
        assert str(self.root) not in out, "result disclosed a local path"
        result = json.loads(out)
        assert result["outcome"] == "OK" and result["error"] is None, result
        return result

    def ingest(self, graph, subject, value, timestamp):
        source = self.root / "ingest.nt"
        source.write_text(f'<{subject}> <{VALUE}> "{value}" .\n')
        self.cli("ingest", str(source), "--graph", graph, "--timestamp", timestamp,
                 "--declare-count", "1", "--declare-sha256",
                 hashlib.sha256(source.read_bytes()).hexdigest(), "--db", str(self.home))

    def private_json(self, name, value):
        path = self.root / name
        path.write_text(json.dumps(value))
        path.chmod(0o600)

    def bind(self):
        """Adopt the home, then publish the catalog and owner map that bind it."""
        self.cli("store", "adopt", "--db", str(self.home))
        store_id, = query(self.home, "SELECT store_id FROM store_identity")[0]
        epoch, = query(self.home, "SELECT epoch FROM log_epoch")[0]
        self.private_json("catalog.json", {
            "version": 1, "revision": 1, "legacy_store_id": store_id,
            "max_graphs": 8, "sets": [],
            "legacy": {
                "participant": {"graph": ROOT, "file_id": "home", "store_id": store_id,
                                "log_epoch": epoch, "generation": 1, "policy": "local-v1"},
                "graphs": [ROOT, WORK, REFERENCE],
            },
            "budget": {"max_owners": 1, "queued_per_owner": 1, "readers_per_owner": 1,
                       "max_queued": 1, "max_connections": 8},
        })
        self.private_json("owners.json", {"version": 1, "owners": {"local": {
            "kind": "legacy", "catalog_file": str(self.root / "catalog.json"),
            "root": str(self.root), "graph": ROOT,
            "mini_directory": str(self.seat.parent), "installed_policy": "local-v1",
            "catalog_revision": 1, "owner_generation": 1, "policy": {},
            "actor": "fixture-owner", "enrolled": None,
        }}})
        return {"store_id": store_id, "log_epoch": epoch}

    def home_values(self, graph, cut):
        """Fixture values the home serves for one graph at a recorded cut."""
        out = self.cli("read", f"SELECT ?v FROM <{graph}> WHERE {{ ?s <{VALUE}> ?v }}",
                       "--tx", str(cut), "--db", str(self.home))
        return {line.strip() for line in out.splitlines() if line.startswith('"')}


def inspect(path):
    """Open a cold store without creating the WAL sidecars that seats refuse."""
    assert not Path(f"{path}-wal").exists(), "store still has a write-ahead log"
    return closing(sqlite3.connect(f"{path.as_uri()}?mode=ro&immutable=1", uri=True))


def query(path, sql):
    with inspect(path) as db:
        return db.execute(sql).fetchall()


def contents(path):
    """Every table's schema and rows, independent of page layout."""
    with inspect(path) as db:
        tables = db.execute("SELECT name, sql FROM sqlite_master WHERE type='table'").fetchall()
        return {name: (sql, sorted(map(repr, db.execute(f'SELECT * FROM "{name}"'))))
                for name, sql in tables}


def without(tables, names):
    return {name: table for name, table in tables.items() if name not in names}


def at_cut(descriptor, cut):
    """The same descriptor with only its recorded home cut replaced."""
    moved = json.loads(json.dumps(descriptor))
    moved["base"]["local_tx"] = cut
    for member in moved["writable"] + moved["references"]:
        member["pinned_tx"] = cut
    return moved


def seat_entry(path):
    """The seat's own identity row, split into its recorded cut and the rest."""
    (store_id, entry, version), = query(
        path, "SELECT store_id, entry, declaration_binding_version FROM mini_quipu_identity")
    entry = json.loads(entry)
    return entry["base"].pop("local_tx"), (store_id, entry, version)


def rehearse(run):
    run.ingest(WORK, "urn:fixture:item", "work-base", CREATED)
    run.ingest(REFERENCE, "urn:fixture:note", "reference-base", CREATED)
    home = run.bind()

    created = run.mini("materialize", "--writable", WORK, "--reference", REFERENCE,
                       "--timestamp", CREATED)
    assert created["home"] == home, created
    assert created["mini"]["store_id"] != home["store_id"], created
    assert [m["iri"] for m in created["writable"]] == [WORK], created
    assert [(m["iri"], m["owner_store_id"]) for m in created["references"]] == [
        (REFERENCE, home["store_id"])], created
    first = created["base"]["local_tx"]
    assert created == at_cut(created, first), created
    seat = contents(run.seat)
    cut, identity = seat_entry(run.seat)
    assert cut == first and identity[0] == created["mini"]["store_id"], (cut, identity)
    assert any("work-base" in row for row in seat["facts"][1]), seat["facts"]

    # The home changes in the reference graph and nowhere else.
    run.ingest(REFERENCE, "urn:fixture:later", "reference-new", CHANGED)
    changed_home = contents(run.home)

    result = run.mini("refresh", "--timestamp", REFRESHED)
    second = result["refresh"]["through"]
    assert second > first, result
    assert result["refresh"]["from"] == first, result
    assert result["refresh"]["rows_applied"] == 0, result
    # Whole-descriptor equality covers seat and home identity, members, the
    # writable digest, the seat head and the shape pin.
    assert result["descriptor"] == at_cut(created, second), (created, result)
    assert result["mini_head"] == created["mini_head"], result
    assert result["state"] == {"mini_fenced": False, "registry": "open"}, result
    refreshed = contents(run.seat)
    assert without(refreshed, BOOKKEEPING) == without(seat, BOOKKEEPING), "seat data changed"
    assert seat_entry(run.seat) == (second, identity), "seat identity changed"
    assert refreshed["mini_refresh_fence"][1] == [], "seat is still fenced"
    assert without(contents(run.home), REGISTRY) == without(changed_home, REGISTRY), (
        "refresh changed home data")

    # The new reference cut admits the new row; the old one does not. The
    # writable member reads the same at both.
    assert run.home_values(REFERENCE, first) == {'"reference-base"'}
    assert run.home_values(REFERENCE, second) == {'"reference-base"', '"reference-new"'}
    assert run.home_values(WORK, first) == run.home_values(WORK, second) == {'"work-base"'}

    repeat = run.mini("refresh", "--timestamp", REPEATED)
    receipt = repeat["refresh"]
    assert (receipt["from"], receipt["through"], receipt["rows_applied"]) == (
        second, second, 0), repeat
    assert {**repeat, "refresh": None} == {**result, "refresh": None}, (result, repeat)
    assert contents(run.seat) == refreshed, "repeated refresh changed the seat"
    assert without(contents(run.home), REGISTRY) == without(changed_home, REGISTRY), (
        "repeated refresh changed home data")

    status = run.mini("status")
    assert status["descriptor"] == result["descriptor"], (result, status)
    assert contents(run.seat) == refreshed, "status changed the seat"
    print(f"PASS reference cut {first} -> {second}; seat identity and writable data unchanged")


def main():
    binary = shutil.which(sys.argv[1] if len(sys.argv) > 1 else "quipu")
    assert binary, "installed quipu not found"
    binary = Path(binary).resolve()
    print(f"sha256 {hashlib.sha256(binary.read_bytes()).hexdigest()}")
    with TemporaryDirectory(prefix="mini-reference-refresh-") as directory:
        run = Rehearsal(str(binary), Path(directory).resolve())
        print(run.cli("--version").strip())
        rehearse(run)


if __name__ == "__main__":
    main()
