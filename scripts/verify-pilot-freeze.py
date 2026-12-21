#!/usr/bin/env python3
"""Check two offline SQLite snapshots against independently pinned freeze evidence."""

import argparse
from contextlib import closing
import hashlib
import json
from pathlib import Path
import sqlite3
import sys


def require(condition, message):
    if not condition:
        raise ValueError(message)


def unique_fields(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), "duplicate evidence field")
    return result


def fingerprint(path):
    stat = path.stat()
    require(path.is_file(), "expected a regular database file")
    for suffix in ("-wal", "-shm", "-journal"):
        sidecar = Path(str(path) + suffix)
        try:
            sidecar.lstat()
        except FileNotFoundError:
            continue
        raise ValueError(f"not a standalone backup: found {suffix}")
    return stat.st_dev, stat.st_ino, stat.st_size, stat.st_mtime_ns, stat.st_ctime_ns


def digest(path):
    sha = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            sha.update(block)
    return sha.hexdigest()


def marker(record):
    strings = {"graph", "freeze_tx", "store_id", "log_epoch", "sha256"}
    numbers = {"catalog_revision", "generation", "head_tx"}
    require(isinstance(record, dict) and record.keys() == strings | numbers,
            "missing or unknown freeze fields")
    for key in strings:
        value = record[key]
        require(isinstance(value, str) and value and value == value.strip(),
                f"invalid {key}")
    for key in numbers:
        value = record[key]
        require(type(value) is int and 0 < value < 2**63, f"invalid {key}")
    return record["graph"], record["freeze_tx"], record["catalog_revision"], record["generation"]


def inspect(path, role, record, observed):
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro&immutable=1", uri=True)) as db:
        db.execute("PRAGMA query_only=ON")
        db.execute("PRAGMA trusted_schema=OFF")
        identity = db.execute(
            "SELECT store_id, epoch FROM store_identity AS s CROSS JOIN log_epoch AS l "
            "WHERE s.id=1 AND l.id=1"
        ).fetchall()
        require(identity == [(record["store_id"], record["log_epoch"])],
                f"{role} lineage mismatch")
        head = db.execute("SELECT max(id) FROM transactions").fetchone()[0]
        observed["head_tx"] = head
        require(head == record["head_tx"], f"{role} transaction head differs from freeze")
        if role == "legacy":
            fence = db.execute(
                "SELECT catalog_revision, generation FROM routed_graph_fence WHERE iri=?",
                (record["graph"],),
            ).fetchall()
            require(fence == [(record["catalog_revision"], record["generation"])],
                    "missing or mismatched legacy fence")
        else:
            graph = db.execute(
                "SELECT 1 FROM graphs JOIN terms ON terms.id=graphs.g "
                "WHERE iri=? AND class='committed' AND g>0", (record["graph"],)
            ).fetchall()
            require(graph == [(1,)], "owner lacks committed graph")
    require(observed["sha256"] == record["sha256"], f"{role} digest mismatch")


def verify(args, report):
    raw = args.evidence.read_bytes()
    report["evidence_sha256"] = hashlib.sha256(raw).hexdigest()
    require(report["evidence_sha256"] == args.evidence_sha256, "unreviewed evidence digest")
    evidence = json.loads(raw, object_pairs_hook=unique_fields)
    require(isinstance(evidence, dict) and evidence.keys() == {"version", "legacy", "owner"}
            and type(evidence["version"]) is int and evidence["version"] == 1,
            "invalid freeze evidence format")
    paths = {"legacy": args.legacy.resolve(strict=True), "owner": args.owner.resolve(strict=True)}
    before = {role: fingerprint(path) for role, path in paths.items()}
    require(before["legacy"][:2] != before["owner"][:2], "same database supplied twice")
    for role, path in paths.items():
        report[role] = {"sha256": digest(path)}
    legacy, owner = evidence["legacy"], evidence["owner"]
    require(marker(legacy) == marker(owner), "different freeze markers")
    require(legacy["graph"] == args.graph, "wrong graph")
    require(legacy["store_id"] != owner["store_id"], "same store identity")
    for role, path in paths.items():
        inspect(path, role, evidence[role], report[role])
    for role, path in paths.items():
        require(fingerprint(path) == before[role], f"{role} changed during verification")
    report.update({k: legacy[k] for k in ("graph", "freeze_tx", "catalog_revision", "generation")})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("legacy", "owner", "evidence"):
        parser.add_argument("--" + option, required=True, type=Path)
    parser.add_argument("--graph", required=True)
    parser.add_argument("--evidence-sha256", required=True)
    args = parser.parse_args()
    report = {"result": "FAIL"}
    try:
        verify(args, report)
    except (ValueError, OSError, RuntimeError, sqlite3.Error) as error:
        report["error"] = str(error)
    else:
        report["result"] = "PASS"
    print(json.dumps(report, sort_keys=True))
    return int(report["result"] != "PASS")


if __name__ == "__main__":
    sys.exit(main())
