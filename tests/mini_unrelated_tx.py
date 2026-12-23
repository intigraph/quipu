"""A mini merge plan goes stale when an unrelated home graph advances.

Black-box check of an installed CLI against synthetic stores. It builds
nothing and uses a temporary HOME, owner map and working directory:

    python3 tests/mini_unrelated_tx.py [path/to/quipu]
"""

import hashlib
import json
import os
import shutil
import sqlite3
import subprocess
import sys
from contextlib import closing
from pathlib import Path
from tempfile import TemporaryDirectory

TIME = "2026-01-01T00:00:00Z"
ROOT = "urn:quipu:graph:root"
WORK = "urn:work"
UNRELATED = "urn:unrelated"
STALE = 37
UNKNOWN = 75


class Lab:
    def __init__(self, binary, root):
        self.binary, self.root, self.calls = binary, root, []
        for name in ("userhome", "minis"):
            (root / name).mkdir(mode=0o700)
        # Nothing is inherited, so no real store, server or credential is named.
        self.env = {"HOME": str(root / "userhome"), "PATH": os.defpath,
                    "QUIPU_MINI_OWNERS": str(root / "owners.json")}

    def cli(self, *args, code=0):
        result = subprocess.run([self.binary, *args], cwd=self.root, env=self.env,
                                capture_output=True, text=True, timeout=60)
        self.calls.append({"argv": ["quipu", *args], "exit": result.returncode})
        assert result.returncode == code, (args, result.returncode, result.stdout, result.stderr)
        return result.stdout

    def mini(self, verb, *args, code=0):
        out = self.cli("mini", verb, "--owner", "local", "--name", "seat", *args, code=code)
        assert len(out.splitlines()) == 1, out
        return json.loads(out)

    def private(self, name, value):
        path = self.root / name
        path.write_text(json.dumps(value))
        path.chmod(0o600)

    def ingest(self, db, graph, subject, value):
        data = f'<{subject}> <urn:value> "{value}" .\n'.encode()
        (self.root / "input.nt").write_bytes(data)
        self.cli("ingest", "input.nt", "--graph", graph, "--timestamp", TIME,
                 "--declare-count", "1", "--declare-sha256", hashlib.sha256(data).hexdigest(),
                 "--db", db)

    def values(self, graph):
        """Live home (subject, value) rows of one graph, read through the CLI."""
        out = self.cli("read", f"SELECT ?s ?o WHERE {{ GRAPH <{graph}> {{ ?s <urn:value> ?o }} }}",
                       "--db", "home.db")
        rows = [tuple(line.split("\t")) for line in out.splitlines() if "\t" in line]
        assert rows[0] == ("s", "o"), out
        return set(rows[1:])

    def tables(self):
        """Every home table: facts, transactions, terms, mini registry and receipts."""
        wal = self.root / "home.db-wal"
        assert not wal.exists() or not wal.stat().st_size, "home was not checkpointed"
        with closing(sqlite3.connect(f"file:{self.root}/home.db?immutable=1", uri=True)) as db:
            names = [n for n, sql in db.execute(
                "SELECT name, sql FROM sqlite_master WHERE type='table'")
                if not (sql or "").upper().startswith("CREATE VIRTUAL")]
            return {n: sorted(map(repr, db.execute(f'SELECT * FROM "{n}"'))) for n in names}

    def files(self):
        return {str(p.relative_to(self.root)): p.read_bytes()
                for p in self.root.rglob("*") if p.is_file()}

    def setup(self):
        for graph in (WORK, UNRELATED):
            self.cli("graph", "create", graph, "--timestamp", TIME, "--db", "home.db")
            self.ingest("home.db", graph, "urn:seed", "base")
        # Adoption rotates the epoch, so the catalog pins it afterward.
        self.cli("store", "adopt", "--db", "home.db")
        with closing(sqlite3.connect(f"file:{self.root}/home.db?immutable=1", uri=True)) as db:
            store, = db.execute("SELECT store_id FROM store_identity").fetchone()
            epoch, = db.execute("SELECT epoch FROM log_epoch").fetchone()
        pin = dict(graph=ROOT, file_id="home", store_id=store, log_epoch=epoch,
                   generation=1, policy="local-v1")
        self.private("catalog.json", dict(
            version=1, revision=1, legacy_store_id=store, max_graphs=8, sets=[],
            legacy=dict(participant=pin, graphs=[ROOT, WORK, UNRELATED]),
            budget=dict(max_owners=1, queued_per_owner=1, readers_per_owner=1,
                        max_queued=1, max_connections=8)))
        self.private("owners.json", dict(version=1, owners=dict(local=dict(
            kind="legacy", catalog_file=str(self.root / "catalog.json"), root=str(self.root),
            graph=ROOT, mini_directory=str(self.root / "minis"), installed_policy="local-v1",
            catalog_revision=1, owner_generation=1, policy={}, actor="fixture-owner",
            enrolled=None))))
        self.mini("register", "--writable", WORK, "--timestamp", TIME)

    def plan(self):
        before = self.files()
        plan = self.mini("plan", "--timestamp", TIME)["plan"]
        assert self.files() == before, "plan wrote to a store"
        assert plan["conflicts"] == [] and plan["receive_count"] > 0, plan
        return plan

    def merge(self, plan, code=0):
        # No decision rows: the digest is the only thing that can be refused.
        self.private("decisions.json", dict(version=1, plan_digest=plan["plan_digest"],
                                            reviewer="fixture-reviewer", decisions=[]))
        before = self.files()
        result = self.mini("merge", "--timestamp", TIME, "--decisions",
                           str(self.root / "decisions.json"), code=code)
        return result, before

    def stale_round(self, number):
        item, other = (f"urn:item:{number}", '"pending"'), (f"urn:other:{number}", '"advanced"')
        self.ingest("minis/seat.db", WORK, item[0], "pending")
        merged_head = self.mini("status")["descriptor"]["merged_head"]
        assert (merged_head is None) == (number == 1), merged_head
        original = self.plan()

        planned = self.tables()
        work, unrelated = self.values(WORK), self.values(UNRELATED)
        self.ingest("home.db", UNRELATED, other[0], "advanced")
        advanced = self.tables()
        # Control: the snapshot sees a home write, and the member graph is untouched.
        assert len(advanced["transactions"]) == len(planned["transactions"]) + 1
        assert advanced["facts"] != planned["facts"]
        assert self.values(WORK) == work and item not in work
        assert self.values(UNRELATED) == unrelated | {other} != unrelated

        refused, before = self.merge(original, code=STALE)
        assert refused["outcome"] == "REFUSED", refused
        assert refused["error"]["code"] == "invalid-decision-slot", refused
        assert refused["error"]["writes"] == "NONE", refused
        assert refused["receipt"] is None and refused["merge_id"] is None, refused
        assert self.tables() == advanced, "refusal changed home rows or receipts"
        assert self.files() == before, "refusal changed a file"
        lookup = self.mini("receipt", "--incoming", original["incoming"], code=UNKNOWN)
        assert lookup["receipt"] is None, lookup

        # Only home moved, so only the digest differs in the fresh plan.
        fresh = self.plan()
        assert fresh["plan_digest"] != original["plan_digest"]
        assert {**fresh, "plan_digest": None} == {**original, "plan_digest": None}
        merged, _ = self.merge(fresh)
        assert merged["outcome"] == "OK" and merged["receipt"]["held"] == 0, merged
        assert merged["receipt"]["incoming"] == original["incoming"], merged
        assert self.values(WORK) == work | {item}
        assert self.values(UNRELATED) == unrelated | {other}, "merge lost the unrelated home change"


def main():
    binary = shutil.which(sys.argv[1] if len(sys.argv) > 1 else "quipu")
    assert binary, "no installed quipu found"
    binary = Path(binary).resolve()
    with TemporaryDirectory(prefix="quipu-mini-") as directory:
        lab = Lab(str(binary), Path(directory).resolve())
        version = lab.cli("--version").splitlines()
        lab.setup()
        # Round 1 plans from the home base, round 2 from the mini's merged head.
        for number in (1, 2):
            lab.stale_round(number)
        calls = json.loads(json.dumps(lab.calls).replace(str(lab.root), "$LAB"))
    print(json.dumps({"binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
                      "version": version, "calls": calls, "result": "PASS"}, indent=1))


if __name__ == "__main__":
    main()
