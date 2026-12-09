#!/usr/bin/env python3
"""Git-backed controls for the release cut point (repair release commits).

# arming: ci; changelog-verify-test.
"""
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

import release_commit_guard as guard


def sh(cwd, *args):
    return subprocess.run(["git", *args], cwd=cwd, check=True, capture_output=True,
                          text=True).stdout.strip()


class CutPoint(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.repo = Path(self.tmp.name)
        sh(self.repo, "init", "-q", "-b", "main")
        sh(self.repo, "config", "user.email", "test@example.invalid")
        sh(self.repo, "config", "user.name", "test")
        self.old = os.getcwd()
        os.chdir(self.repo)
        self.commit("0.1.0", "feat: start")

    def tearDown(self):
        os.chdir(self.old)
        self.tmp.cleanup()

    def commit(self, version, subject, extra=None):
        (self.repo / "Cargo.toml").write_text(f'[package]\nname = "x"\nversion = "{version}"\n')
        if extra:
            (self.repo / extra).write_text(subject)
        sh(self.repo, "add", "-A")
        sh(self.repo, "commit", "-q", "-m", subject)
        return sh(self.repo, "rev-parse", "HEAD")

    def test_release_commit_is_the_cut_point_without_a_repair(self):
        rel = self.commit("0.2.0", "chore: release v0.2.0 (#10)")
        later = self.commit("0.2.0", "feat: after", "a.txt")
        self.assertEqual(guard.cut_point(later, "0.2.0"), rel)

    def test_repair_commit_for_the_same_version_becomes_the_cut_point(self):
        self.commit("0.2.0", "chore: release v0.2.0 (#10)")
        self.commit("0.2.0", "feat: merged under the release", "a.txt")
        repair = self.commit("0.2.0", "chore: release v0.2.0 (#12)", "CHANGELOG.md")
        self.assertEqual(guard.cut_point(repair, "0.2.0"), repair)
        self.assertEqual(guard.decide(tagged=False, head=repair, rel=repair,
                                      rel_pending=False), "release")
        later = self.commit("0.2.0", "feat: after the repair", "b.txt")
        self.assertEqual(guard.cut_point(later, "0.2.0"), repair)
        self.assertEqual(guard.decide(tagged=False, head=later, rel=repair,
                                      rel_pending=False), "untagged")

    def test_repair_subject_for_another_version_is_ignored(self):
        rel = self.commit("0.2.0", "chore: release v0.2.0 (#10)")
        other = self.commit("0.2.0", "chore: release v0.2.1 (#12)", "CHANGELOG.md")
        self.assertEqual(guard.cut_point(other, "0.2.0"), rel)

    def test_non_canonical_subject_is_ignored(self):
        rel = self.commit("0.2.0", "chore: release v0.2.0 (#10)")
        odd = self.commit("0.2.0", "docs: repair the v0.2.0 release notes", "CHANGELOG.md")
        self.assertEqual(guard.cut_point(odd, "0.2.0"), rel)

    def test_original_path_is_unchanged_at_the_release_commit(self):
        rel = self.commit("0.2.0", "chore: release v0.2.0 (#10)")
        self.assertEqual(guard.cut_point(rel, "0.2.0"), rel)
        self.assertEqual(guard.decide(tagged=False, head=rel, rel=rel,
                                      rel_pending=False), "release")


if __name__ == "__main__":
    unittest.main()
