#!/usr/bin/env python3
"""Pending regeneration must preserve the previous release's published bytes.

# arming: ci; invoked alongside the changelog guard's hermetic controls.
"""
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
TAG = "quipu-ai-v0.19.10"
MARKER = b"## [0.19.10]"


class ReleasedHistory(unittest.TestCase):
    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory(prefix="changelog-history-")
        self.addCleanup(self.scratch.cleanup)
        self.repo = Path(self.scratch.name)
        (self.repo / "scripts").mkdir()
        (self.repo / "src").mkdir()
        for name in ("fix-changelog.sh", "filter-packaged-commits.py",
                     "check-release-window.py", "check-release-mechanics.py",
                     "python-binding-sync-only.py", "changelog-duplicates.py"):
            shutil.copy2(ROOT / "scripts" / name, self.repo / "scripts" / name)
        shutil.copy2(ROOT / "cliff.toml", self.repo / "cliff.toml")
        (self.repo / "Cargo.toml").write_text(
            '[package]\nname="history-probe"\nversion="0.19.10"\nedition="2021"\n')
        (self.repo / "src/lib.rs").write_text("pub fn released() {}\n")
        self.frozen = (b"## [0.19.10] - 2026-12-02\n\n### Fixed\n\n"
                       b"- Published wording and spacing must stay unchanged.\n\n"
                       b"## [0.19.9] - 2026-12-01\n\n### Added\n\n- Older notes.\n")
        self.changelog = self.repo / "CHANGELOG.md"
        self.changelog.write_bytes(b"# Changelog\n\n## [Unreleased]\n\n" + self.frozen)
        self.git("init", "-q")
        self.git("config", "user.name", "Release test")
        self.git("config", "user.email", "test@example.invalid")
        self.git("add", ".")
        self.git("commit", "-qm", "fix: released change")
        self.git("tag", TAG)
        (self.repo / "src/lib.rs").write_text("pub fn released() {}\npub fn pending() {}\n")
        self.git("commit", "-qam", "fix: pending change")
        self.pending = self.git("rev-parse", "--short=7", "HEAD").strip().encode()
        # release-plz has selected the next package version and opened its section.
        self.prefix = b"# Changelog\n\n## [0.19.11] - 2026-12-03\n\n### Fixed\n\n- Draft\n\n"

    def git(self, *args):
        return subprocess.run(["git", *args], cwd=self.repo, check=True,
                              capture_output=True, text=True).stdout

    def fix(self, *args):
        return subprocess.run(["bash", "scripts/fix-changelog.sh", "--version", "0.19.11", *args],
                              cwd=self.repo, capture_output=True, text=True)

    def assert_generated(self):
        result = self.fix()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        generated = self.changelog.read_bytes()
        self.assertEqual(generated[generated.index(MARKER):], self.frozen)
        pending = generated[:generated.index(MARKER)]
        self.assertIn(b"## [0.19.11] - 2026-12-03", pending)
        self.assertIn(self.pending, pending)
        self.assertEqual(pending.count(b"### Fixed"), 1)
        self.assertNotIn(b"Misfiled", generated)
        result = self.fix("--check")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(self.changelog.read_bytes(), generated)

    def test_new_commits_open_next_section_without_changing_released_bytes(self):
        self.changelog.write_bytes(self.prefix + self.frozen)
        self.assert_generated()

    def test_misfiled_post_release_notes_are_recovered_from_tag(self):
        damaged = self.frozen.replace(b"## [0.19.9]", b"### Fixed\n\n- Misfiled pending note.\n\n## [0.19.9]")
        self.changelog.write_bytes(self.prefix + damaged)
        before = self.changelog.read_bytes()
        result = self.fix("--check")
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertEqual(self.changelog.read_bytes(), before)
        self.assert_generated()

    def test_missing_history_boundary_refuses_without_overwriting(self):
        self.changelog.write_bytes(self.prefix + b"## [0.19.9]\n\n- Incomplete history\n")
        before = self.changelog.read_bytes()
        result = self.fix()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("missing 0.19.10 section", result.stderr)
        self.assertEqual(self.changelog.read_bytes(), before)


if __name__ == "__main__":
    unittest.main()
