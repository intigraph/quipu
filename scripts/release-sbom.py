#!/usr/bin/env python3
"""Write the CycloneDX SBOM for one release archive, from the build's own resolve.

The binaries job builds `--locked --no-default-features --features full
--target <triple>`. This asks cargo for exactly that resolve (same lockfile,
same features, same target platform) and lists every package reachable from
quipu-ai over normal and build edges (dev-only packages are not in a release
binary). Each component carries the SHA-256 that Cargo.lock pins for its
crate archive. A reachable package without a pinned checksum (a path or git
dependency) is refused: an SBOM never invents or omits a hash.

Runtime crates have scope "required". Crates reached only through build
scripts or proc macros run at build time and have scope "excluded".

Usage: release-sbom.py --target <triple> --artifact <archive name> --out <file>
Stdlib only, deterministic for a given lockfile, feature set and target.
"""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tomllib
import uuid

FEATURES = ("--no-default-features", "--features", "full")


def lock_checksums(lock_text):
    """(name, version, source) -> SHA-256 from Cargo.lock."""
    pinned = {}
    for package in tomllib.loads(lock_text).get("package", []):
        if "checksum" in package:
            key = (package["name"], package["version"], package.get("source"))
            pinned[key] = package["checksum"].lower()
    return pinned


def reachable(metadata):
    """Package ids reachable from the root, and whether each is needed at run time."""
    root = metadata["resolve"]["root"]
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    runtime, seen = set(), set()

    def edges(node_id):
        for dep in nodes[node_id]["deps"]:
            kinds = {kind.get("kind") for kind in dep.get("dep_kinds", [])}
            if kinds - {"dev"}:
                yield dep["pkg"], None in kinds   # cargo's normal kind is null

    stack = [(root, True)]
    while stack:
        node_id, at_runtime = stack.pop()
        state = (node_id, at_runtime)
        if state in seen:
            continue
        seen.add(state)
        if at_runtime:
            runtime.add(node_id)
        for child, normal in edges(node_id):
            stack.append((child, at_runtime and normal))
    every = {node_id for node_id, _ in seen} - {root}
    return root, every, runtime


def build(metadata, lock_text, *, target, artifact):
    packages = {package["id"]: package for package in metadata["packages"]}
    pinned = lock_checksums(lock_text)
    root, every, runtime = reachable(metadata)
    components, unpinned = [], []
    for package_id in every:
        package = packages[package_id]
        key = (package["name"], package["version"], package.get("source"))
        checksum = pinned.get(key)
        if checksum is None:
            unpinned.append(f"{package['name']} {package['version']}")
            continue
        purl = f"pkg:cargo/{package['name']}@{package['version']}"
        component = {
            "type": "library",
            "bom-ref": purl,
            "name": package["name"],
            "version": package["version"],
            "purl": purl,
            "scope": "required" if package_id in runtime else "excluded",
            "hashes": [{"alg": "SHA-256", "content": checksum}],
        }
        if package.get("license"):
            component["licenses"] = [{"expression": package["license"]}]
        components.append(component)
    if unpinned:
        raise ValueError("reachable packages without a Cargo.lock checksum: "
                         + ", ".join(sorted(unpinned)))
    if not components:
        raise ValueError("the resolve lists no dependencies")
    components.sort(key=lambda c: (c["name"], c["version"]))
    top = packages[root]
    body = {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "version": 1,
        "metadata": {
            "component": {
                "type": "application",
                "bom-ref": f"pkg:cargo/{top['name']}@{top['version']}",
                "name": top["name"],
                "version": top["version"],
                "purl": f"pkg:cargo/{top['name']}@{top['version']}",
                "properties": [
                    {"name": "quipu:release-archive", "value": artifact},
                    {"name": "quipu:target", "value": target},
                    {"name": "quipu:cargo-features", "value": " ".join(FEATURES)},
                ],
            },
        },
        "components": components,
    }
    # Deterministic: the serial number is derived from the content itself.
    digest = hashlib.sha256(json.dumps(body, sort_keys=True).encode()).digest()
    body["serialNumber"] = "urn:uuid:" + str(uuid.UUID(bytes=digest[:16], version=5))
    return body


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--target", required=True)
    ap.add_argument("--artifact", required=True)
    ap.add_argument("--out", required=True, type=Path)
    ap.add_argument("--manifest-dir", type=Path, default=Path("."))
    args = ap.parse_args(argv)
    metadata = json.loads(subprocess.run(
        ["cargo", "metadata", "--locked", "--format-version", "1", *FEATURES,
         "--filter-platform", args.target],
        cwd=args.manifest_dir, check=True, capture_output=True, text=True).stdout)
    lock_text = (args.manifest_dir / "Cargo.lock").read_text(encoding="utf-8")
    try:
        sbom = build(metadata, lock_text, target=args.target, artifact=args.artifact)
    except ValueError as error:
        print(f"release-sbom: {error}", file=sys.stderr)
        return 1
    args.out.write_text(json.dumps(sbom, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(f"release-sbom: {len(sbom['components'])} components -> {args.out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
