"""Negative controls for the Deploy-skip prefix census.

The census is only worth trusting if it demonstrably fails: each case plants a
reference to docs/design/, docs/book/ or tests/ into a temporary copy and
proves the check refuses it, while test-only code stays allowed.
"""

import importlib.util
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("deploy-skip-census.py")
REPO = SCRIPT.resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("deploy_skip_census", SCRIPT)
CENSUS = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CENSUS)


def write(root, path, text, append=False):
    target = root / path
    target.parent.mkdir(parents=True, exist_ok=True)
    with target.open("a" if append else "w") as handle:
        handle.write(text)


class RealTreeNegativeControl(unittest.TestCase):
    """The repository's own build inputs, copied, then deliberately broken."""

    @classmethod
    def setUpClass(cls):
        cls.temp = tempfile.TemporaryDirectory()
        cls.base = Path(cls.temp.name) / "base"
        tracked = subprocess.run(
            ["git", "-C", str(REPO), "ls-files", "-z", "Cargo.toml", "build.rs", "build", "src"],
            capture_output=True, check=True,
        ).stdout.decode().split("\0")
        for path in filter(None, tracked):
            (cls.base / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(REPO / path, cls.base / path)

    @classmethod
    def tearDownClass(cls):
        cls.temp.cleanup()

    def copy(self):
        root = Path(tempfile.mkdtemp(dir=self.temp.name))
        shutil.copytree(self.base, root, dirs_exist_ok=True)
        return root

    def run_cli(self, root):
        return subprocess.run([sys.executable, str(SCRIPT), "--root", str(root)],
                              capture_output=True, text=True)

    def test_unmodified_copy_passes_with_positive_control(self):
        result = self.run_cli(self.copy())
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('"check": "Deploy-skip prefix census"', result.stdout)

    def test_planted_docs_design_include_str_fails(self):
        root = self.copy()
        write(root, "src/lib.rs",
              '\npub const PLANTED: &str = include_str!("../docs/design/x.md");\n', append=True)
        result = self.run_cli(root)
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("src/lib.rs: include_str! -> docs/design/x.md", result.stderr)

    def test_planted_tests_include_bytes_in_server_root_fails(self):
        root = self.copy()
        write(root, "src/server.rs",
              '\nstatic PLANTED: &[u8] = include_bytes!("../tests/fixtures/x.bin");\n', append=True)
        result = self.run_cli(root)
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("include_bytes! -> tests/fixtures/x.bin", result.stderr)


class FixtureCases(unittest.TestCase):
    """A minimal crate exercising every censused input kind."""

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        write(self.root, "Cargo.toml",
              '[package]\nname = "fixture"\nexclude = ["docs/"]\n\n'
              '[[bin]]\nname = "fixture-server"\npath = "src/server.rs"\n\n'
              '[[test]]\nname = "it"\npath = "tests/it.rs"\n\n'
              '[dev-dependencies]\nhelper = { path = "tests/helper" }\n')
        write(self.root, "build.rs", 'fn main() { println!("cargo:rerun-if-changed=build.rs"); }\n')
        write(self.root, "src/lib.rs",
              '//! Design: docs/design/fixture.md (a comment, not an embed).\n'
              'pub mod a;\npub const SHAPE: &str = include_str!("../shapes/x.ttl");\n'
              'pub const HELP: &str = "see docs/book/src/x.md";\n')
        write(self.root, "src/a.rs", "pub fn a() {}\n")
        write(self.root, "src/server.rs", "fn main() {}\n")

    def assert_passes(self):
        return CENSUS.census(self.root)

    def assert_fails(self, pattern):
        with self.assertRaisesRegex(CENSUS.CensusError, pattern):
            CENSUS.census(self.root)

    def test_fixture_passes_and_comments_strings_tests_are_not_embeds(self):
        self.assertEqual(self.assert_passes()["includes"], 1)

    def test_each_embed_kind_fails(self):
        cases = [
            ("src/a.rs", 'const X: &str = include_str!("../docs/design/x.md");', "docs/design/x.md"),
            ("src/a.rs", 'const X: &[u8] = include_bytes!("../tests/x.bin");', "tests/x.bin"),
            ("src/a.rs", 'include!("../tests/gen.rs");', "include! -> tests/gen.rs"),
            ("src/a.rs", 'const X: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), '
                         '"/docs/book/src/x.md"));', "docs/book/src/x.md"),
            ("src/a.rs", 'const X: &str = include_str!(r#"../docs/book/x.md"#);', "docs/book/x.md"),
            ("src/a.rs", 'mod inner { const X: &str = include_str!("../tests/x"); }', "tests/x"),
            ("src/a.rs", '#[cfg(any(test, feature = "x"))]\nconst X: &str = include_str!("../tests/x");',
             "tests/x"),
            ("src/lib.rs", '#[path = "../tests/shared.rs"]\nmod shared;', "#\\[path\\] mod shared"),
            ("build.rs", 'fn f() { println!("cargo:rerun-if-changed=docs/design/x.md"); }',
             "build script literal"),
            ("build.rs", 'fn g() -> String { "tests".to_owned() + "/x" }', "build script literal"),
        ]
        for path, text, pattern in cases:
            with self.subTest(text=text):
                original = (self.root / path).read_text()
                for planted in ("src/shared.rs", "tests/shared.rs"):
                    write(self.root, planted, "")
                write(self.root, path, "\n" + text + "\n", append=True)
                self.assert_fails(pattern)
                write(self.root, path, original)

    def test_each_manifest_reference_fails(self):
        cases = [
            ('[package]\nname = "fixture"\nbuild = "tests/build.rs"\n', "package.build"),
            ('[package]\nname = "fixture"\n[lib]\npath = "tests/lib.rs"\n', "\\[lib\\] path"),
            ('[package]\nname = "fixture"\n[[bin]]\nname = "s"\npath = "tests/s.rs"\n',
             "\\[\\[bin\\]\\] s path"),
            ('[package]\nname = "fixture"\ninclude = ["docs/"]\n', "package.include"),
            ('[package]\nname = "fixture"\ninclude = ["**/*.md"]\n', "package.include"),
            ('[package]\nname = "fixture"\nexclude = ["tests/fixtures/"]\n', "package.exclude"),
            ('[package]\nname = "fixture"\n[build-dependencies]\nh = { path = "tests/h" }\n',
             "dependency h path"),
            ('[package]\nname = "fixture"\n[target.\'cfg(unix)\'.dependencies]\n'
             'h = { path = "docs/book/h" }\n', "dependency h path"),
        ]
        write(self.root, "tests/build.rs", "fn main() {}\n")
        write(self.root, "tests/lib.rs", "")
        write(self.root, "tests/s.rs", "fn main() {}\n")
        for manifest, pattern in cases:
            with self.subTest(manifest=manifest):
                write(self.root, "Cargo.toml", manifest)
                self.assert_fails(pattern)

    def test_shipping_path_dependency_is_censused(self):
        write(self.root, "Cargo.toml", '[package]\nname = "fixture"\n'
              '[dependencies]\ndep = { path = "crates/dep" }\n')
        write(self.root, "crates/dep/Cargo.toml", '[package]\nname = "dep"\n')
        write(self.root, "crates/dep/src/lib.rs", 'const X: &str = include_str!("../../../tests/x");\n')
        self.assert_fails("crates/dep/src/lib.rs: include_str! -> tests/x")

    def test_patch_and_replace_path_entries_fail(self):
        cases = [
            ('[package]\nname = "fixture"\n[dependencies]\nh = "1"\n'
             '[patch.crates-io]\nh = { path = "tests/h" }\n', "dependency h path -> tests/h"),
            ('[package]\nname = "fixture"\n[patch."https://example.invalid/h"]\n'
             'h = { path = "docs/design/h" }\n', "patch.https://example.invalid/h.h.path"),
            ('[package]\nname = "fixture"\n[replace]\n"h:1.0.0" = { path = "docs/book/h" }\n',
             "dependency h:1.0.0 path -> docs/book/h"),
            ('[package]\nname = "fixture"\n[package.metadata.x]\npath = "tests/x"\n',
             "package.metadata.x.path -> tests/x"),
        ]
        for manifest, pattern in cases:
            with self.subTest(manifest=manifest):
                write(self.root, "Cargo.toml", manifest)
                self.assert_fails(pattern)

    def test_shipping_patch_crate_is_censused(self):
        write(self.root, "Cargo.toml", '[package]\nname = "fixture"\n'
              '[dependencies]\ndep = "1"\n[patch.crates-io]\ndep = { path = "crates/dep" }\n')
        write(self.root, "crates/dep/Cargo.toml", '[package]\nname = "dep"\n')
        write(self.root, "crates/dep/src/lib.rs", 'const X: &str = include_str!("../../../tests/x");\n')
        self.assert_fails("crates/dep/src/lib.rs: include_str! -> tests/x")

    def test_cargo_config_patch_fails(self):
        write(self.root, ".cargo/config.toml", '[patch.crates-io]\nh = { path = "tests/h" }\n')
        self.assert_fails(r"\.cargo/config\.toml: .*tests/h")

    def test_test_only_code_may_embed_tests(self):
        write(self.root, "src/lib.rs",
              '\n#[cfg(test)]\nmod tests { const X: &str = include_str!("../tests/x"); }\n'
              '#[cfg(all(test, unix))]\n#[path = "../tests/shared.rs"]\nmod shared;\n'
              '#[cfg(test)]\nconst Y: &str = include_str!("../docs/design/y.md");\n'
              '#[cfg(test)]\nmod gated;\n', append=True)
        write(self.root, "src/gated.rs", '#![cfg(test)]\nconst Z: &str = include_str!("../tests/z");\n')
        self.assertGreaterEqual(self.assert_passes()["test_only_items_skipped"], 3)

    def test_outer_cfg_test_after_inner_attribute_covers_only_its_item(self):
        write(self.root, "src/tests.rs", "")
        write(self.root, "src/a.rs",
              '#![allow(dead_code)]\n#[cfg(test)]\nmod tests;\n'
              'pub const X: &str = include_str!("../docs/design/x.md");\n')
        self.assert_fails("src/a.rs: include_str! -> docs/design/x.md")

    def test_inner_cfg_test_after_other_inner_attributes_still_skips_module(self):
        write(self.root, "src/a.rs",
              '#![allow(dead_code)]\n#![cfg(test)]\nconst X: &str = include_str!("../tests/x");\n')
        self.assertGreaterEqual(self.assert_passes()["test_only_items_skipped"], 1)

    def test_inner_cfg_test_after_items_does_not_skip_module(self):
        write(self.root, "src/a.rs",
              'pub const X: &str = include_str!("../docs/book/x.md");\n'
              'fn f() { #![cfg(test)] }\n')
        self.assert_fails("include_str! -> docs/book/x.md")

    def test_include_of_non_rs_file_is_censused(self):
        write(self.root, "src/payload.inc", 'pub const X: &[u8] = include_bytes!("../tests/x");\n')
        write(self.root, "src/a.rs", 'include!("payload.inc");\n')
        self.assert_fails("src/payload.inc: include_bytes! -> tests/x")

    def test_include_of_missing_non_rs_file_fails_closed(self):
        write(self.root, "src/a.rs", 'include!("absent.inc");\n')
        self.assert_fails("missing source")

    def test_symlinked_include_target_is_resolved(self):
        write(self.root, "docs/book/src/help.md", "help\n")
        (self.root / "src/help.md").symlink_to("../docs/book/src/help.md")
        write(self.root, "src/a.rs", 'pub const HELP: &str = include_str!("help.md");\n')
        self.assert_fails(r"include_str! -> docs/book/src/help.md \(via src/help.md\)")

    def test_symlinked_directory_include_and_module_are_resolved(self):
        write(self.root, "tests/gen/x.bin", "x")
        write(self.root, "tests/gen/mod.rs", "")
        (self.root / "src/gen").symlink_to("../tests/gen")
        write(self.root, "src/a.rs", 'const X: &[u8] = include_bytes!("gen/x.bin");\n')
        self.assert_fails(r"include_bytes! -> tests/gen/x.bin \(via src/gen/x.bin\)")
        write(self.root, "src/a.rs", "")
        write(self.root, "src/lib.rs", "mod gen;\n", append=True)
        self.assert_fails("shipped source -> tests/gen/mod.rs")

    def test_conditional_module_path_cannot_hide_behind_fallback(self):
        write(self.root, "src/shared.rs", "")
        write(self.root, "tests/shared.rs", "")
        for attr in ['path = "../tests/shared.rs"', 'cfg_attr(unix, path = "../tests/shared.rs")']:
            with self.subTest(attr=attr):
                write(self.root, "src/lib.rs",
                      f'#[cfg_attr(not(test), {attr})] mod shared;\n'
                      'const SAFE: &str = include_str!("shared.rs");\n')
                self.assert_fails("conditional module path")

    def test_inline_module_path_selects_child_directory(self):
        write(self.root, "src/lib.rs", '#[path = "alt"] mod outer { mod child; }', append=True)
        write(self.root, "src/outer/child.rs", "")
        write(self.root, "src/alt/child.rs", 'const X: &str = include_str!("../../tests/x");')
        self.assert_fails("src/alt/child.rs: include_str! -> tests/x")

    def test_escaped_include_paths(self):
        for target in [r"../\x64ocs/design/x.md", r"../\u{0_064}ocs/design/x.md",
                       "../do\\\n   cs/design/x.md"]:
            with self.subTest(target=target):
                write(self.root, "src/a.rs", f'const X: &str = include_str!("{target}");')
                self.assert_fails("include_str! -> docs/design/x.md")

    def test_deep_source_chain_fails_closed(self):
        write(self.root, "src/a.rs", 'include!("0.inc");')
        for i in range(64):
            write(self.root, f"src/{i}.inc", f'include!("{i + 1}.inc");')
        write(self.root, "src/64.inc", 'const X: &str = include_str!("../tests/x");')
        self.assert_fails("source depth limit")

    def test_fail_closed_inputs(self):
        cases = [
            ("src/a.rs", 'const X: &str = include_str!(PATH);', "unresolvable include argument"),
            ("src/a.rs", 'const X: &str = include_str!(concat!(env!("HOME"), "/x"));',
             "unresolvable include env"),
            ("src/a.rs", "mod missing;", "missing source"),
            ("src/a.rs", 'const X: &str = include_str!("../../outside");', "escapes the repository"),
        ]
        for path, text, pattern in cases:
            with self.subTest(text=text):
                original = (self.root / path).read_text()
                write(self.root, path, "\n" + text + "\n", append=True)
                self.assert_fails(pattern)
                write(self.root, path, original)

    def test_missing_positive_control_refuses(self):
        write(self.root, "src/lib.rs", "pub mod a;\n")
        self.assert_fails("positive control missing")


if __name__ == "__main__":
    unittest.main()
