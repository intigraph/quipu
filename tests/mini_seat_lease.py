"""Black-box recovery lease isolation between two sibling mini seats.

Run: python3 tests/mini_seat_lease.py [path/to/quipu]   (default: quipu on PATH)

Drives an installed binary against a synthetic home in a temporary HOME. Lease
tokens are secrets: no output, failure message or exception here may carry one,
so checks report labels, exit codes and error codes, never values or argv.
"""

import hashlib
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import unittest
from contextlib import closing
from pathlib import Path
from tempfile import TemporaryDirectory

TIME = "2026-01-01T00:00:00Z"
ROOT = "urn:quipu:graph:root"
GRAPH = "urn:mini-data"
BINARY = None


def check(condition, label):
    if not condition:
        raise AssertionError(label)


class Home:
    """One adopted legacy home with seats a and b, built through the CLI alone."""

    def __init__(self, root):
        self.root = root
        self.tokens = []
        self.env = {
            "HOME": str(root),
            "PATH": os.defpath,
            "QUIPU_MINI_OWNERS": str(root / "owners.json"),
        }
        triple = b'<urn:seed> <urn:value> "base" .\n'
        (root / "seed.nt").write_bytes(triple)
        self.setup("graph", "create", GRAPH, "--timestamp", TIME)
        self.setup(
            "ingest", "seed.nt", "--graph", GRAPH, "--timestamp", TIME,
            "--declare-count", "1",
            "--declare-sha256", hashlib.sha256(triple).hexdigest(),
        )
        # Adoption rotates the epoch, so the catalog is pinned only afterward.
        self.setup("store", "adopt")
        self.configure()
        for seat in ("a", "b"):
            self.ok("register", seat, "--writable", GRAPH, "--timestamp", TIME)

    def configure(self):
        with closing(self.read_home()) as db:
            (store,) = db.execute("SELECT store_id FROM store_identity").fetchone()
            (epoch,) = db.execute("SELECT epoch FROM log_epoch").fetchone()
        minis = self.root / "minis"
        minis.mkdir(mode=0o700)
        pin = {"graph": ROOT, "file_id": "home", "store_id": store,
               "log_epoch": epoch, "generation": 1, "policy": "local-v1"}
        self.private("catalog.json", {
            "version": 1, "revision": 1, "legacy_store_id": store,
            "max_graphs": 8, "sets": [],
            "legacy": {"participant": pin, "graphs": [ROOT, GRAPH]},
            "budget": {"max_owners": 1, "queued_per_owner": 1,
                       "readers_per_owner": 1, "max_queued": 1,
                       "max_connections": 8},
        })
        self.private("owners.json", {"version": 1, "owners": {"local": {
            "kind": "legacy", "catalog_file": str(self.root / "catalog.json"),
            "root": str(self.root), "graph": ROOT, "mini_directory": str(minis),
            "installed_policy": "local-v1", "catalog_revision": 1,
            "owner_generation": 1, "policy": {}, "actor": "fixture-owner",
            "enrolled": None,
        }}})

    def read_home(self):
        """Read the cold home without the sidecars that would make the CLI refuse it."""
        check(not (self.root / "home.db-wal").exists(), "home is not checkpointed")
        uri = (self.root / "home.db").as_uri() + "?mode=ro&immutable=1"
        return sqlite3.connect(uri, uri=True)

    def private(self, name, value):
        path = self.root / name
        path.touch(mode=0o600)
        path.write_text(json.dumps(value))

    def run(self, label, args):
        try:
            return subprocess.run([BINARY, *args], cwd=self.root, env=self.env,
                                  capture_output=True, text=True, timeout=60)
        except subprocess.TimeoutExpired:
            pass  # The exception carries argv, which may hold a token.
        raise AssertionError(f"{label}: timed out")

    def setup(self, *args):
        label = " ".join(args[:2])
        result = self.run(label, [*args, "--db", "home.db"])
        check(result.returncode == 0, f"setup {label}: exit {result.returncode}")

    def mini(self, verb, seat, *args):
        """Return (exit, result), proving no known token was echoed."""
        label = f"{verb} {seat}"
        result = self.run(label, ["mini", verb, "--owner", "local", "--name", seat, *args])
        output = result.stdout + result.stderr
        check(not any(t in output for t in self.tokens), f"{label}: echoed a token")
        check(len(result.stdout.splitlines()) == 1, f"{label}: not one JSON line")
        try:
            value = json.loads(result.stdout)
        except ValueError:
            value = None
        check(isinstance(value, dict), f"{label}: stdout is not a JSON object")
        code = (value.get("error") or {}).get("code")
        print(f"  {label}: exit {result.returncode}" + (f" {code}" if code else ""))
        return result.returncode, value

    def ok(self, verb, seat, *args):
        status, value = self.mini(verb, seat, *args)
        check(status == 0 and value["outcome"] == "OK", f"{verb} {seat}: exit {status}")
        return value

    def recover(self, seat):
        lease = self.ok("recover", seat, "--lease-seconds", "3600")["recovery"]
        token = lease["token"]
        check(isinstance(token, str) and token, f"recover {seat}: no token")
        check(token not in self.tokens, f"recover {seat}: token reused")
        self.tokens.append(token)
        check(lease["name"] == seat, f"recover {seat}: lease names another seat")
        return token

    def hold(self, seat, token):
        receipt = self.ok("hold", seat, "--lease-token", token)["recovery"]
        check(receipt["name"] == seat, f"hold {seat}: receipt names another seat")

    def refuses(self, code, verb, seat, *args):
        """Exit 44 with exactly this code, and no file or row changed."""
        before = self.snapshot()
        status, value = self.mini(verb, seat, *args)
        after = self.snapshot()
        label = f"{verb} {seat}"
        check(status == 44, f"{label}: exit {status}, expected 44")
        check(value["outcome"] == "REFUSED", f"{label}: outcome is not REFUSED")
        check(value["error"]["code"] == code, f"{label}: expected {code}")
        check(value["error"]["writes"] == "NONE", f"{label}: writes is not NONE")
        check(value.get("recovery") is None, f"{label}: refusal carries a receipt")
        changed = sorted(k for k in before.keys() | after.keys()
                         if before.get(k) != after.get(k))
        check(not changed, f"{label}: refusal changed {changed}")

    def snapshot(self):
        """Digests only: home rows include live tokens."""
        state = {
            str(path.relative_to(self.root)): hashlib.sha256(path.read_bytes()).hexdigest()
            for path in self.root.rglob("*") if path.is_file()
        }
        # Name the table when a refusal does write.
        with closing(self.read_home()) as db:
            tables = db.execute("SELECT name FROM sqlite_master WHERE type='table'")
            for (table,) in tables.fetchall():
                rows = sorted(map(repr, db.execute(f'SELECT * FROM "{table}"')))
                state[f"table {table}"] = hashlib.sha256("\n".join(rows).encode()).hexdigest()
        return state


class SeatLeaseIsolation(unittest.TestCase):
    def setUp(self):
        temporary = TemporaryDirectory(prefix="mini-seat-lease-")
        self.addCleanup(temporary.cleanup)
        print(f"\n{self._testMethodName}")
        self.home = Home(Path(temporary.name).resolve())

    def test_token_for_a_cannot_hold_an_unleased_b(self):
        home = self.home
        token_a = home.recover("a")
        home.refuses("recovery-lease-refused", "hold", "b", "--lease-token", token_a)
        # The misdirected token neither spent nor released A's lease.
        home.refuses("recovery-fenced", "recover", "a")
        home.hold("a", token_a)
        home.hold("b", home.recover("b"))

    def test_live_sibling_leases_do_not_cross(self):
        home = self.home
        token_a = home.recover("a")
        token_b = home.recover("b")  # A's fence does not reach B.
        home.refuses("recovery-lease-refused", "hold", "b", "--lease-token", token_a)
        home.refuses("recovery-lease-refused", "hold", "a", "--lease-token", token_b)
        home.refuses("recovery-fenced", "recover", "b")
        home.hold("a", token_a)
        # Finishing A leaves B fenced until B's own token is presented.
        home.refuses("recovery-fenced", "recover", "b")
        home.hold("b", token_b)
        home.hold("b", home.recover("b"))


def main():
    global BINARY
    if len(sys.argv) > 2:
        sys.exit("usage: mini_seat_lease.py [path/to/quipu]")
    found = shutil.which(sys.argv[1] if len(sys.argv) == 2 else "quipu")
    if not found:
        print("quipu binary not found", file=sys.stderr)
        sys.exit(2)
    BINARY = str(Path(found).resolve())
    print("binary sha256", hashlib.sha256(Path(BINARY).read_bytes()).hexdigest())
    with TemporaryDirectory() as empty:
        subprocess.run([BINARY, "--version"], cwd=empty, check=True, timeout=60,
                       env={"HOME": empty, "PATH": os.defpath})
    unittest.main(argv=sys.argv[:1])


if __name__ == "__main__":
    sys.stdout.reconfigure(line_buffering=True)
    main()
