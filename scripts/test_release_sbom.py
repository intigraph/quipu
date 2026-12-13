"""The release SBOM lists exactly what the release resolve builds, each with its pinned hash."""

import importlib.util
from pathlib import Path
import unittest

SCRIPT = Path(__file__).with_name("release-sbom.py")
SPEC = importlib.util.spec_from_file_location("release_sbom", SCRIPT)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)

REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"


def package(name, source=REGISTRY):
    return {"id": f"{name} 1.0.0", "name": name, "version": "1.0.0",
            "source": source, "license": "MIT"}


def dep(name, *kinds):
    return {"pkg": f"{name} 1.0.0", "dep_kinds": [{"kind": k} for k in kinds]}


def lock(*names, digest="a" * 64):
    entries = ['[[package]]\nname = "app"\nversion = "1.0.0"\n']
    for name in names:
        entries.append(f'[[package]]\nname = "{name}"\nversion = "1.0.0"\n'
                       f'source = "{REGISTRY}"\nchecksum = "{digest}"\n')
    return "\n".join(entries)


def metadata(extra_root_deps=(), packages=()):
    """app -> serde (normal) -> serde_derive (build only); app -> criterion (dev only)."""
    nodes = [
        {"id": "app 1.0.0", "deps": [dep("serde", None), dep("criterion", "dev"),
                                     *extra_root_deps]},
        {"id": "serde 1.0.0", "deps": [dep("serde_derive", "build")]},
        {"id": "serde_derive 1.0.0", "deps": []},
        {"id": "criterion 1.0.0", "deps": []},
    ] + [{"id": p["id"], "deps": []} for p in packages]
    return {
        "packages": [package("app", None), package("serde"), package("serde_derive"),
                     package("criterion"), *packages],
        "resolve": {"root": "app 1.0.0", "nodes": nodes},
    }


def build(meta=None, lock_text=None):
    return MODULE.build(meta or metadata(), lock_text or lock("serde", "serde_derive", "criterion"),
                        target="x86_64-unknown-linux-gnu", artifact="app-x.tar.gz")


class ReleaseSbomTest(unittest.TestCase):
    def test_runtime_and_build_crates_are_listed_and_dev_crates_are_not(self):
        scopes = {c["name"]: c["scope"] for c in build()["components"]}
        self.assertEqual(scopes, {"serde": "required", "serde_derive": "excluded"})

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

    def test_the_same_resolve_gives_the_same_document(self):
        self.assertEqual(build(), build())
        self.assertNotEqual(build()["serialNumber"],
                            build(lock_text=lock("serde", "serde_derive", "criterion",
                                                 digest="b" * 64))["serialNumber"])

    def test_the_document_is_cyclonedx_1_5(self):
        sbom = build()
        self.assertEqual((sbom["bomFormat"], sbom["specVersion"]), ("CycloneDX", "1.5"))
        self.assertTrue(sbom["serialNumber"].startswith("urn:uuid:"))


if __name__ == "__main__":
    unittest.main()
