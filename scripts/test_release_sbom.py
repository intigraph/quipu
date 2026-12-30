"""The release SBOM lists exactly what the release resolve builds, each with its pinned hash."""

import importlib.util
from pathlib import Path
import os
import shutil
import subprocess
import tarfile
import tempfile
import tomllib
import unittest

import yaml

SCRIPT = Path(__file__).with_name("release-sbom.py")
SPEC = importlib.util.spec_from_file_location("release_sbom", SCRIPT)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)

REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"


def package(name, source=REGISTRY, kind="lib"):
    return {"id": f"{name} 1.0.0", "name": name, "version": "1.0.0",
            "source": source, "license": "MIT",
            "targets": [{"name": name, "kind": [kind]}]}


def dep(name, *kinds):
    return {"pkg": f"{name} 1.0.0", "dep_kinds": [{"kind": k} for k in kinds]}


def lock(*names, digest="a" * 64):
    entries = ['[[package]]\nname = "app"\nversion = "1.0.0"\n']
    for name in names:
        entries.append(f'[[package]]\nname = "{name}"\nversion = "1.0.0"\n'
                       f'source = "{REGISTRY}"\nchecksum = "{digest}"\n')
    return "\n".join(entries)


CRATES = ("serde", "serde_derive", "quote", "itoa", "cc", "criterion")


def metadata(extra_root_deps=(), packages=()):
    """What `cargo metadata` actually reports, including that a proc macro is a
    NORMAL edge recognised only by its target kind:
    app -> serde (normal) -> serde_derive (normal edge, proc-macro) -> quote, itoa
    app -> itoa (normal)        itoa is used at run time AND by the macro
    app -> cc (build)           a build-script dependency
    app -> criterion (dev)      never in the binary"""
    nodes = [
        {"id": "app 1.0.0", "deps": [dep("serde", None), dep("itoa", None), dep("cc", "build"),
                                     dep("criterion", "dev"), *extra_root_deps]},
        {"id": "serde 1.0.0", "deps": [dep("serde_derive", None)]},
        {"id": "serde_derive 1.0.0", "deps": [dep("quote", None), dep("itoa", None)]},
        {"id": "quote 1.0.0", "deps": []},
        {"id": "itoa 1.0.0", "deps": []},
        {"id": "cc 1.0.0", "deps": []},
        {"id": "criterion 1.0.0", "deps": []},
    ] + [{"id": p["id"], "deps": []} for p in packages]
    return {
        "packages": [package("app", None, "bin"), package("serde"),
                     package("serde_derive", kind="proc-macro"), package("quote"),
                     package("itoa"), package("cc"), package("criterion"), *packages],
        "resolve": {"root": "app 1.0.0", "nodes": nodes},
    }


def build(meta=None, lock_text=None):
    return MODULE.build(meta or metadata(), lock_text or lock(*CRATES),
                        target="x86_64-unknown-linux-gnu", artifact="app-x.tar.gz",
                        archive_sha256="c" * 64)


ROOT = SCRIPT.resolve().parents[1]


def workflow(name):
    return yaml.safe_load((ROOT / f".github/workflows/{name}.yml").read_text())["jobs"]


class ReleaseBundleTest(unittest.TestCase):
    def test_native_builds_and_sbom_match_runtime_probe_features(self):
        # The model-free bundled_runtime probe exercises Cargo defaults, including
        # an empty cache, a corrupt core and an invalid explicit ORT_DYLIB_PATH.
        defaults = tomllib.loads((ROOT / "Cargo.toml").read_text())["features"]["default"]
        self.assertEqual(set(defaults), {"full", "bundled-onnx"})
        self.assertEqual(MODULE.FEATURES, ("--no-default-features", "--features", "full,bundled-onnx"))
        for job in (workflow("release")["artifacts"], workflow("windows-native")["windows-native"]):
            builds = [step["run"] for step in job["steps"]
                      if step.get("run", "").startswith("cargo build --release")]
            self.assertEqual(len(builds), 1)
            self.assertIn("--locked " + " ".join(MODULE.FEATURES) + " ", builds[0])
            self.assertIn("--bin quipu --bin quipu-server", builds[0])

    def test_package_pinned_targets_without_external_runtime(self):
        job = workflow("release")["artifacts"]
        package = next(s["run"] for s in job["steps"] if s.get("id") == "package")
        catalogue = (ROOT / "build/onnx_catalogue.rs").read_text()
        note = (ROOT / "packaging/FEATURES.txt").read_bytes()
        for phrase in (b"bundled-onnx", b"CPU ONNX Runtime", b"ORT_DYLIB_PATH", b"model"):
            self.assertIn(phrase, note)
        targets = {entry["target"] for entry in job["strategy"]["matrix"]["include"]}
        self.assertEqual(targets, {"x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu",
                                   "x86_64-apple-darwin", "aarch64-apple-darwin",
                                   "x86_64-pc-windows-msvc"})
        for target in sorted(targets):
            self.assertIn(f'"{target}" => Distribution {{', catalogue)
            if "windows" in target:
                self.assertIn("python scripts/ci/windows-release.py", package)
                continue  # test-windows-release.py exercises the Windows packager.
            with self.subTest(target=target), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                for file in ("README.md", "LICENSE"):
                    shutil.copy(ROOT / file, root)
                shutil.copytree(ROOT / "packaging", root / "packaging")
                binaries = root / "target" / target / "release"
                binaries.mkdir(parents=True)
                for binary in ("quipu", "quipu-server"):
                    (binaries / binary).write_bytes(binary.encode())
                env = dict(PATH=os.environ["PATH"], TARGET=target, TAG="v1.0.0",
                           RUNNER_OS="macOS" if "darwin" in target else "Linux",
                           GITHUB_OUTPUT=str(root / "output"))
                subprocess.run(["bash", "-c", package], cwd=root, env=env,
                               check=True, stdout=subprocess.DEVNULL)
                name = f"quipu-v1.0.0-{target}"
                with tarfile.open(root / "dist" / f"{name}.tar.gz") as archive:
                    for binary in ("quipu", "quipu-server"):
                        self.assertEqual(archive.extractfile(f"{name}/{binary}").read(), binary.encode())
                    self.assertEqual(archive.getmember(f"{name}/qp").linkname, "quipu")
                    self.assertEqual(archive.extractfile(f"{name}/FEATURES.txt").read(), note)


class ReleaseSbomTest(unittest.TestCase):
    def test_proc_macros_and_build_deps_are_excluded_runtime_required_dev_absent(self):
        scopes = {c["name"]: c["scope"] for c in build()["components"]}
        self.assertEqual(scopes, {"serde": "required", "itoa": "required",
                                  "serde_derive": "excluded", "quote": "excluded",
                                  "cc": "excluded"})

    def test_a_crate_only_a_proc_macro_uses_is_excluded_even_on_a_normal_edge(self):
        meta = metadata()
        for p in meta["packages"]:
            if p["name"] == "serde_derive":
                p["targets"][0]["kind"] = ["lib"]       # the same graph, not a macro
        scopes = {c["name"]: c["scope"] for c in build(meta)["components"]}
        self.assertEqual((scopes["serde_derive"], scopes["quote"]), ("required", "required"))

    def test_every_component_carries_exactly_one_pinned_sha256(self):
        for component in build()["components"]:
            self.assertEqual(component["hashes"], [{"alg": "SHA-256", "content": "a" * 64}])

    def test_a_reachable_package_without_a_pinned_checksum_is_refused(self):
        git = package("forked", "git+https://example.test/forked#abc")
        meta = metadata(extra_root_deps=[dep("forked", None)], packages=[git])
        with self.assertRaisesRegex(ValueError, "forked 1.0.0"):
            build(meta)

    def test_the_artifact_is_the_metadata_component_not_a_dependency(self):
        sbom = build()
        self.assertEqual(sbom["metadata"]["component"]["name"], "app")
        self.assertNotIn("app", {c["name"] for c in sbom["components"]})
        properties = {p["name"]: p["value"] for p in sbom["metadata"]["component"]["properties"]}
        self.assertEqual(properties["quipu:target"], "x86_64-unknown-linux-gnu")
        self.assertEqual(properties["quipu:release-archive"], "app-x.tar.gz")
        self.assertEqual(sbom["metadata"]["component"]["hashes"],
                         [{"alg": "SHA-256", "content": "c" * 64}])

    def test_the_same_resolve_gives_the_same_document(self):
        self.assertEqual(build(), build())
        self.assertNotEqual(build()["serialNumber"],
                            build(lock_text=lock(*CRATES, digest="b" * 64))["serialNumber"])

    def test_the_document_is_cyclonedx_1_5(self):
        sbom = build()
        self.assertEqual((sbom["bomFormat"], sbom["specVersion"]), ("CycloneDX", "1.5"))
        self.assertTrue(sbom["serialNumber"].startswith("urn:uuid:"))

    def test_main_records_the_archive_file_name_and_its_sha256(self):
        import hashlib
        import json
        from unittest import mock
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            (tmp / "Cargo.lock").write_text(lock(*CRATES))
            archive = tmp / "quipu-x.tar.gz"
            archive.write_bytes(b"archive bytes")
            out = tmp / "quipu-x.cdx.json"
            ran = mock.Mock(stdout=json.dumps(metadata()))
            with mock.patch.object(MODULE.subprocess, "run", return_value=ran) as cargo:
                self.assertEqual(MODULE.main(["--target", "x86_64-unknown-linux-gnu",
                                              "--archive-file", str(archive), "--out", str(out),
                                              "--manifest-dir", str(tmp)]), 0)
            self.assertEqual(cargo.call_args.args[0][5:8], list(MODULE.FEATURES))
            top = json.loads(out.read_text())["metadata"]["component"]
            self.assertEqual(top["hashes"][0]["content"],
                             hashlib.sha256(b"archive bytes").hexdigest())
            properties = {p["name"]: p["value"] for p in top["properties"]}
            self.assertEqual(properties["quipu:cargo-features"], " ".join(MODULE.FEATURES))
            self.assertEqual(properties["quipu:release-archive"], "quipu-x.tar.gz")


if __name__ == "__main__":
    unittest.main()
