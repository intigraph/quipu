import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import yaml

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

    def test_prefix_name_does_not_hide_longer_name(self):
        self.policy["additional_names"].append("sampleclientkit")
        found = scan.pattern(self.policy).search("use sampleclientkit")
        self.assertEqual(found.group(), "sampleclientkit")
        self.policy["allow"] = [{"path": "src/demo.rs", "token": "sampleclientkit",
                                 "literal": "sampleclientkit", "reason": "Cited"}]
        lines = [("src/demo.rs", 1, "sampleclientkit"), ("src/demo.rs", 2, "sampleclient")]
        self.assertEqual(list(scan.findings(lines, self.policy)),
                         [("src/demo.rs", 2, "sampleclient")])

    def test_exception_is_local(self):
        path = "src/demo.rs"
        lines = [(path, 1, "format-xt"), (path, 2, "format-xt xt"),
                 ("src/example.rs", 3, "format-xt")]
        self.assertEqual(list(scan.findings(lines, self.policy)),
                         [(path, 2, "xt"), ("src/example.rs", 3, "xt")])

    def test_test_paths_skip_names_and_content(self):
        paths = ["src/tests/orchard.rs", "scripts/fixtures/orchard.txt",
                 "src/orchard_test.rs", "src/orchard_tests.rs", "src/orchard/tests.rs",
                 "scripts/test_orchard.py", "scripts/test-orchard.py", "shapes/orchard_test.ttl"]
        lines = [(path, n, text) for path in paths for n, text in [(0, path), (1, "orchard")]]
        self.assertEqual(list(scan.findings(lines, self.policy)), [])

    def test_comments_and_similar_production_paths_still_count(self):
        paths = ["src/contests/demo.rs", "src/fixtures.rs", "src/test_demo.rs",
                 "scripts/tester.py", "scripts/test-demo.py.in", "shapes/demo_test.ttl.in"]
        lines = [(path, 1, "// orchard") for path in paths]
        self.assertEqual(list(scan.findings(lines, self.policy)),
                         [(path, 1, "orchard") for path in paths])

    def test_distinct_citations_for_same_token(self):
        path = "src/demo.rs"
        self.policy["allow"].append(dict(self.policy["allow"][0], literal="other-xt"))
        lines = [(path, 1, "format-xt other-xt"), (path, 2, "Format-xt"),
                 (path, 3, "other-xt orchard"), (path, 4, "other-xt xt")]
        self.assertEqual(list(scan.findings(lines, self.policy)),
                         [(path, 2, "xt"), (path, 3, "orchard"), (path, 4, "xt")])

    def test_exception_requires_reason_and_matching_token(self):
        entry = self.policy["allow"][0]
        for change in ({"reason": " "}, {"literal": "text"}, {"token": "XT"}, {}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.policy["allow"] = [dict(entry, **change)] if change else [entry, entry]
                list(scan.findings([], self.policy))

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

    def test_workflow_scans_event_diff(self):
        workflow = yaml.safe_load((scan.ROOT / ".github/workflows/ci.yml").read_text())
        steps = workflow["jobs"]["classify"]["steps"]
        script = next(step["run"] for step in steps
                      if step.get("name") == "Check repository boundaries")
        # Capture the scanner arguments without recursively running this suite.
        stub = 'python3() { if [[ $1 == ci/stack_boundary.py ]]; then echo "$@"; return 1; fi; }'
        for base, expected in [("", "HEAD^"), ("0" * 40, "HEAD^"), ("a" * 40, "a" * 40)]:
            with self.subTest(base=base):
                result = subprocess.run(["bash", "-ec", stub + "\n" + script],
                                        env=dict(os.environ, BASE=base),
                                        capture_output=True, text=True)
                # The documented rollback changes only the scanner's reporting mode.
                self.assertIn(result.stdout.strip(), (
                    f"ci/stack_boundary.py {expected} HEAD",
                    f"ci/stack_boundary.py --advise {expected} HEAD",
                ))
                self.assertEqual(result.returncode, 1)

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
