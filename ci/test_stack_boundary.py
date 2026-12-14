import json
from pathlib import Path
import subprocess
import sys
import unittest

import stack_boundary as scan


class BoundaryTest(unittest.TestCase):
    def setUp(self):
        self.policy = json.loads(Path(__file__).with_name("stack-boundaries.json").read_text())

    def test_projection(self):
        self.assertEqual([], self.policy["may_depend_on"])
        for token in ("BobbinClient", "desire_path", "seeds/", "st work", "~/.dp", "sd", "hank"):
            self.assertRegex(token, scan.pattern(self.policy))
        self.assertNotRegex("store postcard quipu", scan.pattern(self.policy))
        self.policy["repositories"].append("another-tool")
        self.assertRegex("another-tool", scan.pattern(self.policy))
        self.policy["may_depend_on"].append("another-tool")
        self.assertNotRegex("another-tool", scan.pattern(self.policy))

    def test_exception_is_local(self):
        recipe = "docs/book/src/recipes/knowledge-ingestion.md"
        lines = [(recipe, 1, "prometheus-sd"), (recipe, 2, "prometheus-sd sd"),
                 ("src/example.rs", 3, "prometheus-sd")]
        self.assertEqual(list(scan.findings(lines, self.policy)),
                         [(recipe, 2, "sd"), ("src/example.rs", 3, "sd")])

    def test_replay(self):
        commit = scan.git("log", "-1", "--format=%H", "--fixed-strings", "--grep=(#1642)",
                          "--", "shapes/desire-path.ttl").strip()
        self.assertTrue(commit, "replay requires full history")
        for advise in (False, True):
            cmd = [sys.executable, scan.__file__, commit + "^", commit]
            if advise:
                cmd.append("--advise")
            result = subprocess.run(cmd, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0 if advise else 1, result.stderr)
            for path in ("scripts/dp-desires-to-quipu.py", "shapes/desire-path.ttl",
                         "queries/desire-proposals.ttl", "docs/book/src/recipes/desire-path-feedback.md",
                         "shapes/MANIFEST"):
                self.assertIn(path, result.stdout)


if __name__ == "__main__":
    unittest.main()
