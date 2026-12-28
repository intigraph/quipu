"""Exercise real criss-cross DAGs with a double for Rust's unique-base check."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

CHECK = Path(__file__).with_name("pendant-merge-check.py").resolve()


class MergeCheck(unittest.TestCase):
    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.repo, text=True).strip()

    def commit(self, name, *parents, tree=None):
        flags = [arg for parent in parents for arg in ("-p", parent)]
        return self.git("commit-tree", tree or self.tree, "-m", name, *flags)

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.repo = Path(temp.name)
        self.git("init", "-q")
        self.git("config", "user.name", "Test")
        self.git("config", "user.email", "test@example.org")
        self.pack = self.repo / "nested pack"
        self.pack.mkdir()
        for name in ("manifest.json", "shapes.ttl", "export.nt", "manifest.ttl"):
            (self.pack / name).write_text(name)
        self.git("add", ".")
        self.tree = self.git("write-tree")
        self.root = self.commit("root")
        self.binary = self.repo / "binary"
        self.binary.write_text("""#!/bin/sh
set -eu
echo "$@" >> calls
test "$1" = pendant-check
shift
if [ "$1" = --history ]; then shift; fi
test "$#" = 4
bases=$(git merge-base --all "$2" "$3")
if [ "$bases" != "$1" ]; then
    echo "requires the unique Git merge-base: got $bases, expected $1" >&2
    exit 1
fi
""")
        self.binary.chmod(0o755)

    def cross(self, **trees):
        a = self.commit("a", self.root, tree=trees.get("a"))
        b = self.commit("b", self.root, tree=trees.get("b"))
        self.left = self.commit("left", a, b, tree=trees.get("left"))
        self.right = self.commit("right", b, a, tree=trees.get("right"))
        self.merge = self.commit("merge", self.left, self.right, tree=trees.get("merge"))
        self.assertCountEqual(self.git("merge-base", "--all", self.left, self.right).split(), [a, b])

    def check(self, *flags, before=None, head=None):
        self.git("update-ref", "HEAD", head or self.merge)
        event = self.repo / "event"
        event.write_text(json.dumps({"before": before or self.root}))
        return subprocess.run(
            [sys.executable, CHECK, "--binary", self.binary, *flags],
            cwd=self.repo, capture_output=True, text=True,
            env=dict(os.environ, GITHUB_EVENT_NAME="push", GITHUB_EVENT_PATH=str(event)),
        )

    def test_equivalent_history(self):
        # No packs: the real checker still enforces refs before discovering packs.
        self.git("read-tree", "--empty")
        self.tree = self.git("write-tree")
        self.root = self.commit("empty root")
        self.check_equivalent_history()

    def test_equivalent_pack_inputs(self):
        # Synthetic blobs exercise input comparison only, not Rust pack parsing.
        self.check_equivalent_history()

    def check_equivalent_history(self):
        (self.repo / "other").write_text("unrelated")
        self.git("add", "other")
        self.cross(left=self.git("write-tree"))
        pre = self.check("--preflight")
        self.assertEqual(pre.returncode, 0, pre.stderr)
        self.assertFalse((self.repo / "calls").exists())
        full = self.check()
        self.assertEqual(full.returncode, 0, full.stderr)
        self.assertIn("identical", full.stdout)
        calls = (self.repo / "calls").read_text().splitlines()
        ordinary = [
            f"pendant-check --history {self.root} {self.git('show', '-s', '--format=%P', side)} {side}"
            for side in (self.left, self.right)
        ]
        self.assertCountEqual(calls[:-2], ordinary)
        self.assertEqual(calls[-2], "pendant-check --history " + " ".join([self.merge] * 4))
        self.assertEqual(calls[-1], f"pendant-check {self.root} {self.root} {self.merge} {self.merge}")

    def test_equivalent_snapshot_validation_failure_stops_replay(self):
        self.cross()
        with self.binary.open("a") as binary:
            binary.write('if [ "$1" = "$4" ]; then echo "invalid pack" >&2; exit 1; fi\n')
        result = self.check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("invalid pack", result.stderr)
        calls = (self.repo / "calls").read_text().splitlines()
        self.assertEqual(calls[-1], "pendant-check --history " + " ".join([self.merge] * 4))

    def test_changed_parent(self):
        (self.pack / "export.nt").write_text("changed")
        self.git("add", "nested pack")
        self.cross(right=self.git("write-tree"))
        for flags in (("--preflight",), ()):
            result = self.check(*flags)
            if flags:
                self.assertFalse((self.repo / "calls").exists())
            self.assertNotEqual(result.returncode, 0)
            for detail in ("ambiguous historical merge base", self.merge, self.left, self.right, "rebase"):
                self.assertIn(detail, result.stderr)

    def test_all_snapshots_and_inputs(self):
        for side, name, change in [
            ("a", "shapes.ttl", "edit"), ("b", "manifest.json", "delete"),
            ("merge", "manifest.ttl", "delete"), ("left", "decisions.json", "add"),
            ("right", "export.nt", "mode"), ("merge", "export.nt", "delete"),
        ]:
            with self.subTest(side=side, name=name):
                self.git("read-tree", self.tree)
                path = f"nested pack/{name}"
                if change == "mode":
                    self.git("update-index", "--chmod=+x", path)
                elif change == "delete":
                    self.git("update-index", "--force-remove", path)
                else:
                    (self.repo / path).write_text("different")
                    self.git("add", path)
                self.cross(**{side: self.git("write-tree")})
                self.assertIn("refusing: ambiguous historical", self.check("--preflight").stderr)

    def test_identically_incomplete_or_nonregular_packs(self):
        path = "nested pack/shapes.ttl"
        oid = self.git("rev-parse", self.root + ":" + path)
        self.git("update-index", "--force-remove", path)
        for mode in ("absent", "symlink"):
            with self.subTest(mode=mode):
                if mode == "symlink":
                    self.git("update-index", "--add", "--cacheinfo", "120000", oid, path)
                self.tree = self.git("write-tree")
                self.cross()
                self.assertIn("refusing: ambiguous historical", self.check("--preflight").stderr)

    def test_missing_blob(self):
        self.cross()
        oid = self.git("rev-parse", self.root + ":nested pack/shapes.ttl")
        (self.repo / ".git/objects" / oid[:2] / oid[2:]).unlink()
        self.assertIn("refusing: ambiguous historical", self.check("--preflight").stderr)

    def test_tip_ambiguity_still_refused(self):
        self.cross()
        result = self.check(before=self.left, head=self.right)
        self.assertIn("refusing: ambiguous merge base", result.stderr)
        self.assertFalse((self.repo / "calls").exists())


if __name__ == "__main__":
    unittest.main()
