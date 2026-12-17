#!/usr/bin/env python3
"""Default git revert subjects retain release coverage without admitting bare text.

# arming: ci; run by just changelog-verify-test.
"""
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]


class RevertWindow(unittest.TestCase):
    def check_subject(self, subject, accepted):
        with tempfile.TemporaryDirectory(prefix="release-revert-") as scratch:
            repo = Path(scratch)
            shutil.copy2(ROOT / "cliff.toml", repo / "cliff.toml")

            def git(*args):
                return subprocess.check_output(["git", *args], cwd=repo, text=True).strip()

            git("init", "-q")
            git("config", "user.name", "Release test")
            git("config", "user.email", "test@example.invalid")
            git("add", ".")
            git("commit", "-qm", "feat: released")
            git("tag", "quipu-ai-v1.0.0")
            git("commit", "--allow-empty", "-qm", subject)
            sha = git("rev-parse", "--short=7", "HEAD")
            command = [sys.executable, str(ROOT / "scripts/check-release-window.py")]
            result = subprocess.run(command, cwd=repo, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0 if accepted else 1, result.stderr)
            section = subprocess.check_output(
                ["git-cliff", "--config", "cliff.toml", "quipu-ai-v1.0.0..HEAD"],
                cwd=repo, text=True)
            if accepted:
                self.assertIn(sha, section)
                self.assertIn("### Reverted", section)
            else:
                self.assertNotIn(sha, section)
                self.assertIn("nonconventional commits omitted", result.stderr)
            supplied = subprocess.run(command + ["--section-stdin"], cwd=repo,
                                      input=section, capture_output=True, text=True)
            self.assertEqual(supplied.returncode, 0 if accepted else 1, supplied.stderr)

    def test_conventional_reverts(self):
        for inner in ("perf(filter): x (#1)", "fix!: breaking change", "feat(api)!: x"):
            for depth in (1, 2, 3):
                subject = inner
                for _ in range(depth):
                    subject = f'Revert "{subject}"'
                with self.subTest(subject=subject):
                    self.check_subject(subject, True)

    def test_nonconventional_reverts(self):
        for inner in ("random words", "fix: ", "fix(scope):"):
            for depth in (1, 2, 3):
                subject = inner
                for _ in range(depth):
                    subject = f'Revert "{subject}"'
                with self.subTest(subject=subject):
                    self.check_subject(subject, False)

                    self.check_subject(subject, False)

    def test_corrected_speedup_subject_reads_as_perf(self):
        with tempfile.TemporaryDirectory(prefix="release-perf-") as scratch:
            repo = Path(scratch)
            shutil.copy2(ROOT / "cliff.toml", repo / "cliff.toml")

            def git(*args):
                return subprocess.check_output(["git", *args], cwd=repo, text=True).strip()

            git("init", "-q")
            git("config", "user.name", "Release test")
            git("config", "user.email", "test@example.invalid")
            git("add", ".")
            git("commit", "-qm", "feat: released")
            git("tag", "quipu-ai-v1.0.0")
            git("commit", "--allow-empty", "-qm",
                "style(vector): satisfy clippy in the batched copy ranking (#1686)")
            section = subprocess.check_output(
                ["git-cliff", "--config", "cliff.toml", "quipu-ai-v1.0.0..HEAD"],
                cwd=repo, text=True)
            # The changelog's existing convention is git-cliff's default "Perf"
            # group; this correction must not introduce a parallel heading.
            self.assertIn("### Perf\n", section)
            perf = section.split("### Perf\n", 1)[1]
            self.assertIn("- *(vector)* Rank resolution candidates on the shared in-memory "
                          "vector copy (#1686)", perf)
            self.assertNotIn("### Style", section)
            self.assertNotIn("### Performance", section)
            self.assertNotIn("satisfy clippy", section)


if __name__ == "__main__":
    unittest.main()
