#!/usr/bin/env python3
"""Show the feature test job check passing on this tree and firing on an uncovered file."""
import importlib.util
from pathlib import Path
import shutil
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("jobs", ROOT / "scripts/check-feature-test-jobs.py")
jobs = importlib.util.module_from_spec(spec)
spec.loader.exec_module(jobs)
GATED = '#![cfg(all(unix, feature = "ownership-witness-s3"))]\n#[test]\nfn t() {}\n'
CI = ".github/workflows/ci.yml"


class FeatureTestJobs(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        (self.root / ".github/workflows").mkdir(parents=True)
        (self.root / "tests").mkdir()
        shutil.copy(ROOT / CI, self.root / CI)
        for source in (ROOT / "tests").glob("*.rs"):
            shutil.copy(source, self.root / "tests")

    def problems(self):
        return jobs.report(self.root)[1]

    def edit_ci(self, old, new):
        text = (self.root / CI).read_text()
        self.assertIn(old, text)
        (self.root / CI).write_text(text.replace(old, new))

    def test_this_tree_passes_and_lists_the_move_and_reverse_commands(self):
        lines, problems = jobs.report(self.root)
        self.assertEqual(problems, [])
        for name in ("pilot_set_cli", "pilot_reverse_cli"):
            self.assertTrue(any(line.startswith(f"{name}: writer-ownership / ") for line in lines), lines)

    def test_an_invented_file_without_a_job_fails(self):
        for path in ("invented.rs", "invented_dir/main.rs"):
            with self.subTest(path=path):
                planted = self.root / "tests" / path
                planted.parent.mkdir(exist_ok=True)
                planted.write_text(GATED)
                found = self.problems()
                self.assertEqual(len(found), 1, found)
                self.assertIn("tests/invented", found[0])
                planted.unlink()

    def test_removing_a_target_from_the_step_fails(self):
        self.edit_ci("          pilot pilot_set_cli ", "          # pilot pilot_set_cli ")
        found = self.problems()
        self.assertEqual(len(found), 1, found)
        self.assertIn("tests/pilot_set_cli.rs", found[0])

    def test_naming_a_target_without_the_feature_does_not_count(self):
        (self.root / "tests/invented.rs").write_text(GATED)
        step = "cargo test --locked --no-default-features --test writer_lock"
        self.edit_ci(step, step + "\n      - run: cargo test --features shacl --test invented")
        self.assertEqual(len(self.problems()), 1)
        self.edit_ci("--features shacl --test invented", "--features shacl,ownership-witness-s3 --test invented")
        self.assertEqual(self.problems(), [])

    def test_a_job_that_cannot_block_a_merge_does_not_count(self):
        (self.root / "tests/invented.rs").write_text(GATED)
        ci = (self.root / CI).read_text()
        (self.root / CI).write_text(ci + "\n  unrequired:\n    steps:\n      - run: cargo test --features full --test invented\n")
        self.assertEqual(len(self.problems()), 1)

    def test_a_comment_or_a_negated_gate_needs_no_job(self):
        (self.root / "tests/invented.rs").write_text(
            '//! feature = "ownership-witness-s3"\n#![cfg(not(feature = "ownership-witness-s3"))]\n')
        self.assertEqual(self.problems(), [])

    def test_a_file_needs_no_job_only_while_every_test_is_ignored(self):
        planted = self.root / "tests/invented.rs"
        ignored = GATED.replace("#[test]\n", '#[test]\n#[ignore = "needs a tool"]\n')
        planted.write_text(ignored)
        lines, problems = jobs.report(self.root)
        self.assertEqual(problems, [])
        self.assertIn("invented: no job, every test in it is ignored", lines)
        planted.write_text(ignored + "#[test]\nfn runs() {}\n")
        self.assertEqual(len(self.problems()), 1)

    def test_a_filter_that_leaves_tests_unrun_fails(self):
        (self.root / "tests/invented.rs").write_text(GATED)
        step = "cargo test --locked --no-default-features --test writer_lock"
        run = "cargo test --features shacl,ownership-witness-s3"
        text = (self.root / CI).read_text()
        self.assertIn(step, text)
        for command, filtered in (
                (f"{run} --test invented mini_adapter -- --test-threads=1 | tee log", True),
                (f"{run} mini_adapter --test invented", True),
                (f"{run} --test invented -- --test-threads 2 mini_adapter", True),
                (f"{run} --test invented -- --skip slow", True),
                (f"{run} --test invented -- --ignored", True),
                (f'{run} --test invented -- --test-threads 2 --nocapture --color never | tee "$LOG"', False),
                (f"{run} --test invented 2>&1", False),
                (f"{run} --test invented t\n      - run: {run} --test invented", False)):
            with self.subTest(command=command):
                (self.root / CI).write_text(text.replace(step, f"{step}\n      - run: {command}"))
                found = self.problems()
                self.assertEqual(len(found), int(filtered), found)
                if filtered:
                    self.assertIn("tests/invented.rs runs only with a name filter", found[0])

    def test_the_old_enrollment_filter_and_a_filter_in_the_helper_fail(self):
        line = "          pilot pilot_cli_enroll mini_cli_enrolled::"
        self.edit_ci(line, "          cargo test --features shacl,onnx,server,ownership-witness-s3 "
                           "--test pilot_cli_enroll mini_adapter #")
        found = self.problems()
        self.assertEqual(len(found), 1, found)
        self.assertIn("tests/pilot_cli_enroll.rs runs only with a name filter (mini_adapter)", found[0])
        shutil.copy(ROOT / CI, self.root / CI)
        self.edit_ci('--test "$target" --', '--test "$target" mini_adapter --')
        self.assertTrue(any("tests/pilot_cli_enroll.rs" in p for p in self.problems()))

    def test_a_stale_exception_fails(self):
        (self.root / "tests/cli_help.rs").unlink()
        self.assertTrue(any("EXCEPTIONS" in p for p in self.problems()))


if __name__ == "__main__":
    unittest.main()
