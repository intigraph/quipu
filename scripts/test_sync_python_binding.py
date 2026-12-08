#!/usr/bin/env python3
"""Generate a release offline and prove both release-mechanics guards accept it."""

import importlib.util
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("binding_sync", ROOT / "scripts/sync-python-binding.py")
sync = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sync)


class BindingSyncTests(unittest.TestCase):
    def test_local_identities_only(self):
        lock = ('version = 4\n\n[[package]]\nname = "quipu-ai"\nversion = "1.0.0"\n'
                'dependencies = ["windows-sys 0.59.0"]\n\n'
                '[[package]]\nname = "quipu-kg"\nversion = "1.0.0"\n\n'
                '[[package]]\nname = "quipu-ai"\nversion = "2.0.0"\n'
                'source = "registry+https://example.test/index"\nchecksum = "abc"\n')
        updated = sync.synced_lock(lock, "1.0.1")
        self.assertEqual(updated, lock.replace('version = "1.0.0"', 'version = "1.0.1"'))
        self.assertEqual(sync.synced_lock(updated, "1.0.1"), updated)
        for broken in (lock.replace('name = "quipu-kg"', 'name = "other"'),
                       lock + '\n[[package]]\nname = "quipu-kg"\nversion = "1"\n'):
            with self.assertRaises(ValueError):
                sync.synced_lock(broken, "1.0.1")

    def test_generated_release_passes_both_guards(self):
        with tempfile.TemporaryDirectory(prefix="binding-release-") as directory:
            repo = Path(directory)
            env = dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
            for key in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"):
                env.pop(key, None)

            def run(*args, expected=0):
                result = subprocess.run(args, cwd=repo, env=env, text=True, capture_output=True)
                self.assertEqual(result.returncode, expected, result.stdout + result.stderr)
                return result.stdout

            for path in ("Cargo.toml", "Cargo.lock", "bindings/python/Cargo.toml",
                         "bindings/python/Cargo.lock", "scripts/sync-python-binding.py"):
                target = repo / path
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(ROOT / path, target)
            # Real checked-in dependency graph: no Cargo or network needed.
            run("git", "init", "-q")
            run("git", "config", "user.name", "Release fixture")
            run("git", "config", "user.email", "fixture@example.test")
            run("git", "add", ".")
            run("git", "commit", "-qm", "fixture initial")
            previous = sync.core_version()
            want = "0.99.0"
            for path in ("Cargo.toml", "Cargo.lock"):
                target = repo / path
                text = target.read_text()
                if path.endswith("toml"):
                    text = text.replace(f'version = "{previous}"', f'version = "{want}"', 1)
                else:
                    text = text.replace(f'name = "quipu-ai"\nversion = "{previous}"',
                                        f'name = "quipu-ai"\nversion = "{want}"')
                target.write_text(text)
            command = (sys.executable, "scripts/sync-python-binding.py")
            run(*command, "--check", expected=1)
            run(*command)
            run(*command, "--check")
            # Checking only the core lock entry would miss a stale wheel identity.
            lockfile = repo / "bindings/python/Cargo.lock"
            good = lockfile.read_text()
            lockfile.write_text(good.replace(f'name = "quipu-kg"\nversion = "{want}"',
                                            f'name = "quipu-kg"\nversion = "{previous}"'))
            run(*command, "--check", expected=1)
            run(*command)
            self.assertEqual(lockfile.read_text(), good)
            run("git", "add", ".")
            run("git", "commit", "-qm", "chore: release v0.99.0")
            guards = (("check-release-mechanics.py", "HEAD", want),
                      ("python-binding-sync-only.py", "HEAD"))
            for guard in guards:
                run(sys.executable, str(ROOT / "scripts" / guard[0]), *guard[1:])
            run(*command)
            self.assertEqual(run("git", "diff", "--exit-code"), "")
            # A registry dependency refresh must remain content under both guards.
            self.assertIn('"windows-sys 0.61.2"', good)
            lockfile.write_text(good.replace('"windows-sys 0.61.2"', '"windows-sys 0.59.0"', 1))
            run("git", "add", ".")
            run("git", "commit", "--amend", "--no-edit", "-q")
            for guard in guards:
                run(sys.executable, str(ROOT / "scripts" / guard[0]), *guard[1:], expected=1)


if __name__ == "__main__":
    unittest.main()
