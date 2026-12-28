"""Export one new rdfs:comment against a local Quipu ROOT share."""

import argparse
import hashlib
import json
from pathlib import Path
import platform
import re
import shutil
import subprocess
import tarfile
import tempfile
import zipfile


COMMENT = "<http://www.w3.org/2000/01/rdf-schema#comment>"
PARENT = {"export.nt", "manifest.json", "manifest.ttl", "shapes.ttl",
          "queries.ttl", "alignments.ttl"}
REQUIRED = {"manifest.json", "manifest.ttl", "shapes.ttl", "delta.ru"}


def producer(path, pin):
    runtime = (platform.system(), platform.machine(), platform.libc_ver()[0])
    if runtime != ("Linux", "x86_64", "glibc"):
        raise ValueError(f"unsupported offline producer platform {runtime}")
    binary = path.resolve(strict=True)
    with binary.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != pin:
            raise ValueError("offline producer checksum mismatch")
    return binary


def snapshot(source, parent):
    parent.mkdir()
    if source.is_dir():
        for name in PARENT:
            member = source / name
            if member.is_symlink():
                raise ValueError("linked pendant member")
            if member.is_file():
                shutil.copyfile(member, parent / name)
    else:
        with tarfile.open(source, "r:gz") as archive:
            for member in archive:
                name = Path(member.name).name
                if name in PARENT:
                    if not member.isfile():
                        raise ValueError("non-file pendant member")
                    with archive.extractfile(member) as src, (parent / name).open("xb") as dst:
                        shutil.copyfileobj(src, dst)
    manifest = json.loads((parent / "manifest.json").read_bytes())
    if manifest["scope"]["kind"] != "root":
        raise ValueError("only ROOT shares are supported")
    return manifest


def count(receipt):
    return sum(receipt["triples"][key] for key in ("accepted", "quarantined"))


def record(args, work):
    binary = producer(args.quipu, args.sha256)

    def run(*command):
        return subprocess.run(
            [binary, *command], cwd=work, env={"HOME": str(work)},
            check=True, stdout=subprocess.PIPE, text=True,
        ).stdout.strip()

    parent, delta, db = work / "parent", work / "delta", work / "edited"
    if args.output.resolve().is_relative_to(args.parent.resolve()):
        raise ValueError("save the delta outside the original pendant")
    original = snapshot(args.parent, parent)
    before = json.loads(run("import", parent))
    if not re.fullmatch(r"(?:https?://|urn:)[^\s<>\x00-\x20\"{}|^\\`]+", args.subject):
        raise ValueError("expected an absolute subject IRI")
    if not args.comment.strip() or not args.comment.isprintable():
        raise ValueError("expected a nonempty single-line comment")
    subject = f"<{args.subject}>"
    triple = f"{subject} {COMMENT} {json.dumps(args.comment, ensure_ascii=False)} ."

    # Check the receiver catalogue before any parent facts can contribute.
    run("shapes", "load", "receiver", args.policy_shapes.resolve(), "--db", db)
    run("knot", args.policy.resolve(), "--graph", "urn:receiver:policy", "--db", db)
    run("share", "--db", db, "--output", work / "policy-check")
    run("shapes", "load", "parent", parent / "shapes.ttl", "--db", db)
    run("knot", parent / "export.nt", "--db", db)
    if run("read", f"ASK {{ {subject} ?p ?o }}", "--db", db) != "true":
        raise ValueError("subject missing from parent")
    edit = work / "edit.ttl"
    edit.write_text(triple + "\n", encoding="utf-8")
    run("knot", edit, "--db", db)
    if run("read", f"ASK {{ {triple} }}", "--db", db) != "true":
        raise ValueError("comment readback failed")

    options = []
    if (parent / "alignments.ttl").exists():
        options = ["--alignments", parent / "alignments.ttl"]
    run("share", "--since", parent, "--db", db, "--output", delta,
        "--shapes", "parent", *options)

    # Refuse unrelated changes, including any lost facts during reloading.
    lines = (delta / "delta.ru").read_text(encoding="utf-8").splitlines()
    if [s.strip() for s in lines if s and not s.startswith("#")] != [
        "INSERT DATA {", triple, "};"
    ]:
        raise ValueError("expected exactly one new comment")
    manifest = json.loads((delta / "manifest.json").read_bytes())
    receipt = json.loads(run("import", "delta", parent, delta))
    if not (manifest["parent_share"] == original["share_id"] == before["share_id"]
            and manifest["parent_graph_hash"] == original["graph_hash"]
            and receipt["share_id"] == manifest["result"]["share_id"]
            and count(receipt) == count(before) + 1):
        raise ValueError("delta verification failed")
    names = {p.name for p in delta.iterdir()}
    if not REQUIRED <= names <= REQUIRED | {"queries.ttl", "alignments.ttl"}:
        raise ValueError("unexpected delta members")
    with zipfile.ZipFile(args.output, "x", zipfile.ZIP_DEFLATED) as archive:
        for name in sorted(names):
            archive.write(delta / name, name)
    print(json.dumps({k: receipt[k] for k in ("share_id", "triples", "outcome")}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("parent", type=Path)
    parser.add_argument("subject")
    parser.add_argument("comment")
    parser.add_argument("--quipu", required=True, type=Path)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--policy", required=True, type=Path)
    parser.add_argument("--policy-shapes", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    try:
        with tempfile.TemporaryDirectory() as directory:
            record(args, Path(directory))
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError, tarfile.TarError) as exc:
        parser.error(str(exc))
