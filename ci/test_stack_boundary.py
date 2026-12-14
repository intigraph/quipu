import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import stack_boundary as scan


class BoundaryTest(unittest.TestCase):
    def setUp(self):
        self.policy = {
            "repositories": ["quipu", "example-tool", "orchard"],
            "may_depend_on": [],
            "additional_names": ["sampleclient"],
            "aliases": {"example-tool": ["example_tool", "xt", "pear"]},
            "whole_words": ["orchard", "pear"],
            "allow": [{"path": "src/demo.rs", "token": "xt", "literal": "format-xt",
                       "reason": "Unrelated format"}],
        }

    def test_projection(self):
        for token in ("Example-ToolClient", "example_tool", "orchard/", "xt", "pear", "sampleclient"):
            self.assertRegex(token, scan.pattern(self.policy))
        self.assertNotRegex("text appear orchards quipu", scan.pattern(self.policy))
        self.policy["may_depend_on"].append("example-tool")
        self.assertNotRegex("example-tool example_tool xt pear", scan.pattern(self.policy))

    def test_exception_is_local(self):
        path = "src/demo.rs"
        lines = [(path, 1, "format-xt"), (path, 2, "format-xt xt"),
                 ("src/example.rs", 3, "format-xt")]
        self.assertEqual(list(scan.findings(lines, self.policy)),
                         [(path, 2, "xt"), ("src/example.rs", 3, "xt")])

    def run_scan(self, policy, *flags):
        env = dict(os.environ, STACK_BOUNDARY_POLICY=policy)
        return subprocess.run([sys.executable, scan.__file__, "HEAD", "HEAD", *flags],
                              capture_output=True, text=True, env=env)

    def test_policy_required_for_enforcement(self):
        self.assertEqual(self.run_scan("").returncode, 2)
        result = self.run_scan("", "--advise")
        self.assertEqual(result.returncode, 0)
        self.assertIn("::warning::", result.stdout)
        self.assertNotEqual(self.run_scan("{}", "--advise").returncode, 0)
        self.assertEqual(self.run_scan(json.dumps(self.policy)).returncode, 0)

    def test_added_paths_and_lines(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(scan, "ROOT", Path(directory)):
            scan.git("init", "-q")
            shapes = scan.ROOT / "shapes"
            shapes.mkdir()
            existing = shapes / "existing.ttl"
            existing.write_text("orchard\n")
            scan.git("add", "shapes")
            base = scan.git("write-tree").strip()
            existing.write_text("orchard\npear\n")
            (shapes / "orchard empty.ttl").write_bytes(b"")
            (shapes / "orchard\nbinary.ttl").write_bytes(b"\0data")
            (shapes / "example-tool.ttl").write_text("xt\n")
            scan.git("add", "shapes")
            head = scan.git("write-tree").strip()
            self.assertCountEqual(scan.findings(scan.additions(base, head), self.policy), [
                ("shapes/orchard empty.ttl", 0, "orchard"),
                ("shapes/orchard\nbinary.ttl", 0, "orchard"),
                ("shapes/example-tool.ttl", 0, "example-tool"),
                ("shapes/example-tool.ttl", 1, "xt"),
                ("shapes/existing.ttl", 2, "pear"),
            ])


if __name__ == "__main__":
    unittest.main()
