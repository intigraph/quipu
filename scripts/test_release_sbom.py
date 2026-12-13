"""The release SBOM lists exactly what the release resolve builds, each with its pinned hash."""

import importlib.util
from pathlib import Path
import unittest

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
        import tempfile
        from unittest import mock
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            (tmp / "Cargo.lock").write_text(lock(*CRATES))
            archive = tmp / "quipu-x.tar.gz"
            archive.write_bytes(b"archive bytes")
            out = tmp / "quipu-x.cdx.json"
            ran = mock.Mock(stdout=json.dumps(metadata()))
            with mock.patch.object(MODULE.subprocess, "run", return_value=ran):
                self.assertEqual(MODULE.main(["--target", "x86_64-unknown-linux-gnu",
                                              "--archive-file", str(archive), "--out", str(out),
                                              "--manifest-dir", str(tmp)]), 0)
            top = json.loads(out.read_text())["metadata"]["component"]
            self.assertEqual(top["hashes"][0]["content"],
                             hashlib.sha256(b"archive bytes").hexdigest())
            properties = {p["name"]: p["value"] for p in top["properties"]}
            self.assertEqual(properties["quipu:release-archive"], "quipu-x.tar.gz")


if __name__ == "__main__":
    unittest.main()
