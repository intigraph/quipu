#!/usr/bin/env python3
"""Refuse a Python source package that lacks a file its Rust code embeds.

    scripts/check-python-sdist.py                 # pack the working tree, then check
    scripts/check-python-sdist.py --sdist FILE    # check an existing archive

`include_bytes!`/`include_str!` read a file at compile time, so a path that
exists in the checkout but not in the archive breaks only the build from source.
Packing takes seconds and compiles nothing; the nightly still builds and tests
the wheel from the real archive.

# arming: ci pre-commit hook python-sdist-inputs, on every PR and push.
"""

from __future__ import annotations

import argparse
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
from pathlib import Path, PurePosixPath

ROOT = Path(__file__).resolve().parent.parent
INCLUDE = re.compile(r'\binclude_(?:bytes|str)!\s*\(\s*"([^"]+)"\s*,?\s*\)')
LOCKS = re.compile(r"const LOCKS: \[&str; \d+\] = \[([^\]]*)\]")


def is_test_source(path: PurePosixPath) -> bool:
    """Tests, examples and benches ship but are never compiled into the wheel."""
    return (
        bool({"tests", "examples", "benches"} & set(path.parts[:-1]))
        or path.name == "tests.rs"
        or path.name.endswith("_tests.rs")
    )


def missing_inputs(package: Path) -> list[str]:
    """Problems with the unpacked archive; empty when it can compile."""
    problems = []
    embeds = 0
    for source in sorted(package.rglob("*.rs")):
        shown = PurePosixPath(source.relative_to(package).as_posix())
        if is_test_source(shown):
            continue
        for target in INCLUDE.findall(source.read_text(encoding="utf-8")):
            embeds += 1
            if not (source.parent / target).is_file():
                problems.append(f"{shown} embeds {target}, which is not in the package")
    if not embeds:
        problems.append("found no compile-time includes; the scan saw no source")
    staging = package / "build/dependency_lock.rs"
    listed = LOCKS.search(staging.read_text(encoding="utf-8")) if staging.is_file() else None
    locks = re.findall(r'"([^"]+)"', listed[1]) if listed else []
    if not locks:
        problems.append("build/dependency_lock.rs with its LOCKS list is not in the package")
    elif not any((package / lock).is_file() for lock in locks):
        problems.append(f"none of the lockfiles build.rs stages is in the package: {locks}")
    return problems


def pin_problems(root: Path) -> list[str]:
    """Every place that names a maturin version must name the same exact one."""
    requires = tomllib.loads((root / "bindings/python/pyproject.toml").read_text())
    exact = re.fullmatch(
        r"maturin==(\d+\.\d+\.\d+)", " ".join(requires["build-system"]["requires"])
    )
    if not exact:
        return ["bindings/python/pyproject.toml must pin exactly one maturin==X.Y.Z"]
    want = exact[1]
    workflow = (root / ".github/workflows/python-bindings.yml").read_text()
    hooks = (root / ".pre-commit-config.yaml").read_text()
    uses = workflow.count("uses: PyO3/maturin-action@")
    pinned = workflow.count("maturin-version: ${{ env.MATURIN_VERSION }}")
    problems = []
    if re.findall(r"MATURIN_VERSION: (\S+)", workflow) != [f"v{want}"]:
        problems.append(f"python-bindings.yml MATURIN_VERSION must be v{want}")
    if not uses or uses != pinned:
        problems.append(f"python-bindings.yml pins {pinned} of {uses} maturin-action steps")
    if re.findall(r"maturin==([\w.]+)", hooks) != [want]:
        problems.append(f".pre-commit-config.yaml must install maturin=={want}")
    return problems


def unpack(archive: Path, into: Path) -> Path:
    with tarfile.open(archive) as tar:
        tar.extractall(into, filter="data")
    tops = list(into.iterdir())
    if len(tops) != 1 or not tops[0].is_dir():
        raise SystemExit(f"{archive.name}: expected one top-level directory")
    return tops[0]


def pack(root: Path, work: Path) -> Path:
    """Pack a copy of the tracked files, so nothing is written to the checkout."""
    tree = work / "tree"
    tracked = subprocess.run(
        ["git", "ls-files", "-z"], cwd=root, check=True, capture_output=True, text=True
    ).stdout
    for name in filter(None, tracked.split("\0")):
        source = root / name
        if source.is_file():
            (tree / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(source, tree / name)
    # The release job syncs the binding version before packing; do the same.
    subprocess.run([sys.executable, "scripts/sync-python-binding.py"], cwd=tree, check=True)
    result = subprocess.run(
        ["maturin", "sdist", "--out", str(work / "dist")],
        cwd=tree / "bindings/python", capture_output=True, text=True, timeout=300,
    )
    if result.returncode:
        raise SystemExit(f"maturin sdist failed:\n{result.stderr}")
    (archive,) = (work / "dist").glob("*.tar.gz")
    return archive


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--sdist", type=Path, help="check this archive; pack nothing")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as folder:
        work = Path(folder)
        problems = [] if args.sdist else pin_problems(ROOT)
        archive = args.sdist or pack(ROOT, work)
        (work / "unpacked").mkdir()
        problems += missing_inputs(unpack(archive, work / "unpacked"))
    for problem in problems:
        print(f"python source package: {problem}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
