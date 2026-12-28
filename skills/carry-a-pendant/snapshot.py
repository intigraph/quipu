"""Copy and verify the exact ROOT members consumed by either command."""

import hashlib
import json
from pathlib import Path
import shutil
import tarfile


FILES = {"graph": "export.nt", "shapes": "shapes.ttl", "queries": "queries.ttl",
         "alignments": "alignments.ttl", "competency": "competency.toml",
         "commands": "commands.ttl"}
PARENT = set(FILES.values()) | {"manifest.json", "manifest.ttl"}


def unique(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("duplicate JSON key")
    return result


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
    manifest = json.loads((parent / "manifest.json").read_bytes(), object_pairs_hook=unique)
    if manifest["scope"]["kind"] != "root":
        raise ValueError("only ROOT shares are supported")
    identity = {k: v for k, v in manifest.items() if k not in ("share_id", "attestation")}
    canonical = json.dumps(identity, ensure_ascii=False, sort_keys=True,
                           separators=(",", ":"), allow_nan=False).encode()
    if manifest["share_id"] != "sha256:" + hashlib.sha256(canonical).hexdigest():
        raise ValueError("share_id mismatch")
    for key, name in FILES.items():
        path = parent / name
        field = key + "_hash"
        if (key not in ("graph", "shapes") and not path.exists()
                and key not in manifest["files"] and field not in manifest):
            continue
        if manifest["files"].get(key) != name or not path.is_file():
            raise ValueError(f"missing or undeclared {name}")
        with path.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        if manifest.get(field) != "sha256:" + digest:
            raise ValueError(f"{name} checksum mismatch")
    return manifest
