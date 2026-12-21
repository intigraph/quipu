import hashlib
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).with_name("verify-pilot-freeze.py")
GRAPH = "urn:test:pilot"


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def execute(path, sql):
    db = sqlite3.connect(path)
    try:
        db.executescript(sql)
    finally:
        db.close()


class FreezeTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.evidence = {"version": 1}
        for role, head in (("legacy", 81), ("owner", 4)):
            path = self.root / role
            execute(path, f"""
                CREATE TABLE store_identity(id INTEGER PRIMARY KEY, store_id TEXT);
                INSERT INTO store_identity VALUES(1, '{role}');
                CREATE TABLE log_epoch(id INTEGER PRIMARY KEY, epoch TEXT);
                INSERT INTO log_epoch VALUES(1, '{role}-epoch');
                CREATE TABLE transactions(id INTEGER PRIMARY KEY);
                INSERT INTO transactions VALUES({head});
            """)
            if role == "legacy":
                execute(path, f"""
                    CREATE TABLE routed_graph_fence(iri TEXT PRIMARY KEY,
                        catalog_revision INTEGER, generation INTEGER, fenced_at TEXT);
                    INSERT INTO routed_graph_fence VALUES('{GRAPH}', 7, 2, 'earlier');
                """)
            else:
                execute(path, f"""
                    CREATE TABLE graphs(g INTEGER PRIMARY KEY, class TEXT);
                    CREATE TABLE terms(id INTEGER PRIMARY KEY, iri TEXT);
                    INSERT INTO graphs VALUES(1, 'committed');
                    INSERT INTO terms VALUES(1, '{GRAPH}');
                """)
            self.evidence[role] = dict(graph=GRAPH, freeze_tx="coordinated-cut",
                                       catalog_revision=7, generation=2, head_tx=head,
                                       store_id=role, log_epoch=role + "-epoch", sha256=sha(path))

    def check_pair(self, error=None, pin=None):
        evidence = self.root / "freeze.json"
        evidence.write_text(json.dumps(self.evidence))
        before = {p: (sha(p), p.stat().st_mtime_ns) for p in self.root.iterdir()}
        result = subprocess.run([
            sys.executable, SCRIPT, "--legacy", self.root / "legacy",
            "--owner", self.root / "owner", "--graph", GRAPH,
            "--evidence", evidence, "--evidence-sha256", pin or sha(evidence),
        ], capture_output=True, text=True)
        self.assertEqual(before, {p: (sha(p), p.stat().st_mtime_ns) for p in self.root.iterdir()})
        self.assertEqual(result.returncode, int(error is not None), result)
        report = json.loads(result.stdout)
        self.assertEqual(report["result"], "FAIL" if error else "PASS")
        if error:
            self.assertIn(error, report["error"])
        if "owner" in report or not error:
            for role in ("legacy", "owner"):
                self.assertEqual(report[role]["sha256"], sha(self.root / role))

    def test_common_freeze_with_independent_local_heads(self):
        self.check_pair()

    def test_skew(self):
        for key, value in (("freeze_tx", "another-cut"), ("generation", 3)):
            old = self.evidence["owner"][key]
            self.evidence["owner"][key] = value
            self.check_pair("different freeze markers")
            self.evidence["owner"][key] = old

    def test_advanced_heads(self):
        for role in ("legacy", "owner"):
            path = self.root / role
            execute(path, "INSERT INTO transactions DEFAULT VALUES")
            self.evidence[role]["sha256"] = sha(path)
            self.check_pair(role + " transaction head")
            self.evidence[role]["head_tx"] += 1

    def test_unlogged_change(self):
        execute(self.root / "owner", "CREATE TABLE extra(x)")
        self.check_pair("owner digest mismatch")

    def test_missing_fence(self):
        execute(self.root / "legacy", "DELETE FROM routed_graph_fence")
        self.check_pair("legacy fence")

    def test_sidecar(self):
        (self.root / "owner-wal").touch()
        self.check_pair("standalone")

    def test_missing_or_untrusted_evidence(self):
        self.check_pair("unreviewed", pin="0" * 64)
        del self.evidence["owner"]["freeze_tx"]
        self.check_pair("missing")

    def test_wrong_owner_epoch(self):
        self.evidence["owner"]["log_epoch"] = "stale"
        self.check_pair("owner lineage")


if __name__ == "__main__":
    unittest.main()
