"""Offline integration against an independently pinned native Quipu."""

import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile


SKILL = Path(__file__).resolve().parents[1]
POLICY = SKILL.parents[1] / "examples/sharing-demo"
ALPHA = "http://example.org/alpha"


class Offline(unittest.TestCase):
    def test_round_trip(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        binary = Path(os.environ["QUIPU_BIN"]).resolve()
        pin = os.environ["QUIPU_SHA256"]
        with binary.open("rb") as stream:
            self.assertEqual(hashlib.file_digest(stream, "sha256").hexdigest(), pin)

        def run(*args, fails=False):
            result = subprocess.run(args, text=True, capture_output=True, cwd=root,
                                    env={"HOME": str(root), "TMPDIR": str(root)})
            self.assertEqual(result.returncode != 0, fails, result.stderr)
            return result.stderr if fails else result.stdout

        package = Path(os.environ["SKILL_ZIP"]).resolve()
        with package.open("rb") as stream:
            self.assertEqual(hashlib.file_digest(stream, "sha256").hexdigest(),
                             os.environ["SKILL_SHA256"])
        with zipfile.ZipFile(package) as archive:
            archive.extractall(root)
        launcher = root / "carry-a-pendant/offline.py"
        reader = [sys.executable, "-IS", launcher, "run", os.environ["PINS_SHA256"]]
        fixtures = SKILL / "tests"
        run(binary, "shapes", "load", "widget", fixtures / "shapes.ttl", "--db", "db")
        run(binary, "knot", fixtures / "seed.ttl", "--db", "db")
        shapes, policy = POLICY / "policy-shapes.ttl", POLICY / "policy.ttl"
        run(binary, "shapes", "load", "policy", shapes, "--db", "db")
        run(binary, "knot", policy, "--graph", "urn:demo:policy", "--db", "db")
        run(binary, "share", "--output", "P", "--db", "db")
        parent = root / "P"
        # Seal a declared question into the synthetic share before freezing P.
        queries = (fixtures / "queries.ttl").read_bytes()
        (parent / "queries.ttl").write_bytes(queries)
        path = parent / "manifest.json"
        data = json.loads(path.read_bytes())
        old = data.pop("share_id")
        data["files"]["queries"] = "queries.ttl"
        data["queries_hash"] = "sha256:" + hashlib.sha256(queries).hexdigest()
        canonical = json.dumps(data, separators=(",", ":"), sort_keys=True).encode()
        data["share_id"] = "sha256:" + hashlib.sha256(canonical).hexdigest()
        path.write_text(json.dumps(data, separators=(",", ":"), sort_keys=True) + "\n")
        view = parent / "manifest.ttl"
        view.write_text(view.read_text().replace(old, data["share_id"]))
        original = {p.name: p.read_bytes() for p in parent.iterdir()}
        archive = root / "original.pendant.tar.gz"
        with tarfile.open(archive, "w:gz") as tar:
            tar.add(parent, "pendant")
        saved = archive.read_bytes()
        info = json.loads(run(*reader, "info", archive))
        self.assertEqual(info["facts"], 5)

        self.assertTrue(info["queries_hash_matches_manifest"])
        self.assertIn("labels", json.loads(run(*reader, "questions", archive))["questions"])
        answer = json.loads(run(*reader, "ask", archive, "labels"))
        self.assertEqual(answer["rows"], [{"label": "Alpha"}])
        run(*reader, "ask", archive, "unknown", fails=True)

        def record(cli=binary, policy=policy, comment='Reviewed "Alpha"', fails=False):
            return run(*reader, "record", archive, ALPHA, comment,
                       "--quipu", cli, "--policy-shapes", shapes,
                       "--policy", policy, "--output", "result.zip", fails=fails)

        (root / "empty.ttl").write_text("# empty catalogue\n")
        self.assertIn("checksum mismatch", record(cli=root / "empty.ttl", fails=True))
        self.assertIn("policy checksum mismatch", record(policy=root / "empty.ttl", fails=True))
        output = root / "result.zip"
        record(comment="private.example", fails=True)
        self.assertFalse(output.exists())
        record()
        self.assertIn("File exists", record(fails=True))
        with zipfile.ZipFile(output) as result:
            self.assertEqual(set(result.namelist()),
                             {"manifest.json", "manifest.ttl", "shapes.ttl", "delta.ru"})
            result.extractall(root / "D")
        self.assertEqual(archive.read_bytes(), saved)
        manifest = json.loads((root / "D/manifest.json").read_bytes())
        self.assertTrue(manifest["schema"].endswith("/share-delta/v1"))
        self.assertTrue(manifest["delta_id"] and manifest["delta_hash"])
        self.assertEqual(manifest["parent_share"], info["share_id"])
        self.assertEqual(manifest["parent_graph_hash"],
                         json.loads(original["manifest.json"])["graph_hash"])
        receipt = json.loads(run(binary, "import", "delta", "P", "D"))
        self.assertTrue(receipt["share_id"])
        self.assertEqual(receipt["share_id"], manifest["result"]["share_id"])
        counts = receipt["triples"]
        self.assertEqual(counts["accepted"] + counts["quarantined"], 6)
        print(receipt["outcome"], counts)

        run(binary, "knot", fixtures / "seed.ttl", "--graph", "urn:other", "--db", "db")
        run(binary, "share", "--output", "wrong", "--db", "db")
        run(binary, "import", "delta", "wrong", "D", fails=True)
        update = root / "D/delta.ru"
        self.assertIn(b"Reviewed", update.read_bytes())
        update.write_bytes(update.read_bytes().replace(b"Reviewed", b"Modified"))
        run(binary, "import", "delta", "P", "D", fails=True)
        self.assertEqual(original, {p.name: p.read_bytes() for p in parent.iterdir()})


if __name__ == "__main__":
    unittest.main()
