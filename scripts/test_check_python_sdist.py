#!/usr/bin/env python3
"""Offline controls for the Python source-package check."""
import importlib.util
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("sdist", ROOT / "scripts/check-python-sdist.py")
sdist = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sdist)

STAGING = 'const LOCKS: [&str; 2] = ["Cargo.lock", "bindings/python/Cargo.lock"];\n'


class Case(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)

    def write(self, name, text=""):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)


class PackageTests(Case):
    def setUp(self):
        super().setUp()
        self.write("build/dependency_lock.rs", STAGING)
        self.write("bindings/python/Cargo.lock")
        self.write("src/a.rs", 'const X: &str = include_str!("a.txt");\n')
        self.write("src/a.txt")

    def test_complete_package_passes_with_either_lock(self):
        self.assertEqual(sdist.missing_inputs(self.root), [])
        (self.root / "bindings/python/Cargo.lock").rename(self.root / "Cargo.lock")
        self.assertEqual(sdist.missing_inputs(self.root), [])

    def test_the_nightly_failure_is_refused(self):
        self.write("src/store/v/snapshot.rs", 'x(include_bytes!("../../../Cargo.lock"))')
        self.assertEqual(
            sdist.missing_inputs(self.root),
            ["src/store/v/snapshot.rs embeds ../../../Cargo.lock, which is not in the package"],
        )

    def test_multiline_include_is_seen(self):
        self.write("src/b.rs", 'include_bytes!(\n    "gone.bin",\n)')
        self.assertEqual(len(sdist.missing_inputs(self.root)), 1)

    def test_uncompiled_sources_are_ignored(self):
        for name in ["tests/t.rs", "examples/e.rs", "src/x/tests.rs", "src/x_tests.rs",
                     "src/x/tests/deep.rs"]:
            self.write(name, 'include_str!("gone")')
        self.assertEqual(sdist.missing_inputs(self.root), [])

    def test_no_lock_or_no_staging_list_is_refused(self):
        (self.root / "bindings/python/Cargo.lock").unlink()
        self.assertIn("none of the lockfiles", sdist.missing_inputs(self.root)[0])
        (self.root / "build/dependency_lock.rs").unlink()
        self.assertIn("LOCKS list", sdist.missing_inputs(self.root)[0])

    def test_an_empty_scan_is_not_a_pass(self):
        (self.root / "src/a.rs").unlink()
        self.assertIn("saw no source", sdist.missing_inputs(self.root)[0])


class PinTests(Case):
    FILES = ["bindings/python/pyproject.toml", ".github/workflows/python-bindings.yml",
             ".pre-commit-config.yaml"]

    def setUp(self):
        super().setUp()
        for name in self.FILES:
            self.write(name, (ROOT / name).read_text())

    def test_repository_pins_agree(self):
        self.assertEqual(sdist.pin_problems(ROOT), [])

    def test_each_drifted_pin_is_refused(self):
        for name in self.FILES:
            original = (self.root / name).read_text()
            self.write(name, original.replace("1.17.0", "1.18.0"))
            with self.subTest(name=name):
                self.assertTrue(sdist.pin_problems(self.root))
            self.write(name, original)

    def test_a_range_or_an_unpinned_action_is_refused(self):
        name = "bindings/python/pyproject.toml"
        original = (self.root / name).read_text()
        self.write(name, original.replace("maturin==1.17.0", "maturin>=1.9,<2"))
        self.assertIn("pin exactly", sdist.pin_problems(self.root)[0])
        self.write(name, original)
        name = ".github/workflows/python-bindings.yml"
        text = (self.root / name).read_text()
        self.write(name, text.replace(
            "          maturin-version: ${{ env.MATURIN_VERSION }}\n", "", 1))
        self.assertIn("pins 1 of 2", sdist.pin_problems(self.root)[0])


if __name__ == "__main__":
    unittest.main()
