"""Refuse a set reverse whose forward journal lost part of its last record.

A crash or a short copy can cut the final Published record anywhere. The reverse
must not guess that member's state, repair the journal, or return the other members.
Run with: python3 -IB tests/pilot_reverse_partial_tail.py QUIPU
"""

import json
import os
import sqlite3
import sys
from contextlib import ExitStack, closing
from pathlib import Path
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parent))
from pilot_set_reverse import GRAPHS, cli, cutover

TORN = "journal is oversized or has a torn record"
UNFINISHED = "unfinished forward crossing"
FACTS = """
    SELECT graph.iri, subject.iri, predicate.iri, f.v, f.tx, f.valid_to, f.retracted_tx
    FROM facts AS f
    LEFT JOIN terms AS graph ON graph.id = f.g
    LEFT JOIN terms AS subject ON subject.id = f.e
    LEFT JOIN terms AS predicate ON predicate.id = f.a
    ORDER BY f.tx, graph.iri, subject.iri, predicate.iri, f.v
"""


def observe(name):
    """Read one store's facts, transaction head and write fences through SQLite."""
    with closing(sqlite3.connect(f"file:{name}.db?mode=ro", uri=True)) as db:
        # The table is created with the first fence; None means this store never had one.
        fenced = db.execute("SELECT 1 FROM sqlite_master WHERE name = 'routed_graph_fence'")
        return dict(facts=db.execute(FACTS).fetchall(),
                    head=db.execute("SELECT max(id) FROM transactions").fetchone()[0],
                    fences=fenced.fetchone() and [iri for iri, in db.execute(
                        "SELECT iri FROM routed_graph_fence ORDER BY iri")])


def current(store):
    """Facts still in force, without the transaction that wrote them."""
    return sorted(row[:4] for row in store["facts"] if row[5] is None)


def load(graph):
    cli("graph", "create", graph, "--db", "legacy.db")
    Path("input.ttl").write_text(f'<{graph}> <urn:p> "fact" .\n')
    cli("load", "input.ttl", "--graph", graph, "--db", "legacy.db")


def snapshot(witnesses):
    """Observed state, every durable file and the remote witness objects."""
    # Opening a WAL store may leave an empty -wal and a -shm; neither holds data.
    files = {f.name: (f.stat().st_ino, f.stat().st_mtime_ns, f.read_bytes())
             for f in Path.cwd().iterdir()
             if f.is_file() and not f.name.endswith("-shm")
             and (not f.name.endswith("-wal") or f.stat().st_size)}
    return dict(legacy=observe("legacy"), owner=observe("owner"), files=files,
                witnesses=[dict(w.objects) for w in witnesses])


def isolated(probe, *cases):
    """Run each case in its own HOME, hidden from the caller's Quipu settings."""
    os.umask(0o077)
    sys.argv[1] = str(Path(sys.argv[1]).resolve(strict=True))
    path = os.environ["PATH"]
    for case in cases:
        with TemporaryDirectory() as home, ExitStack() as stack:
            os.environ.clear()
            os.environ.update(PATH=path, HOME=home)
            os.chdir(home)
            print(json.dumps(probe(stack, *case)))
            os.chdir("/")


def run(stack):
    for graph in GRAPHS:
        load(graph)
    cli("graph", "create", GRAPHS[0], "--db", "owner.db")
    _, _, witnesses, records, seals, reverse = cutover(stack, GRAPHS)

    intact = Path("forward").read_bytes()
    last = intact.splitlines(keepends=True)[-1]
    assert records[-1]["step"] == "Published" and intact.endswith(last) and last.endswith(b"\n")
    # The first cut loses only the newline, so what is left still parses as the record.
    assert json.loads(last[:-1]) == records[-1]
    # The last case loses the whole record, which is a clean but unfinished journal.
    cuts = {"newline": 1, "brace": 2, "half": len(last) // 2, "one byte left": len(last) - 1}
    cases = [*((name, cut, TORN) for name, cut in cuts.items()),
             ("whole record", len(last), UNFINISHED)]

    start = snapshot(witnesses)
    assert start["legacy"]["fences"] == GRAPHS
    expected = [(g, g, "urn:p", b"\x01fact") for g in GRAPHS]  # Tag 1 is Value::Str.
    assert current(start["legacy"]) == current(start["owner"]) == expected

    copied = [*reverse[:-1], "copy"]
    status = ["pilot", "set-status", "--owner-file", "owner.db", "--graph-set", "plan",
              "--set-journal"]
    refusals = 0
    for name, cut, reason in cases:
        Path("copy").write_bytes(intact[:-cut])
        before = snapshot(witnesses)
        for mode in ([], ["--execute"]):
            cli(*copied, *mode, error=reason)
            # Includes the copy itself, so a silent repair would also show here.
            assert snapshot(witnesses) == before, (name, mode)
            refusals += 1
        if reason == TORN:
            cli(*status, "copy", error=TORN)
        else:
            assert cli(*status, "copy")["next_command"] == "set-cutover"
        assert snapshot(witnesses) == before, (name, "status")
    Path("copy").unlink()
    assert snapshot(witnesses) == start

    # Control: only the journal differed, so the intact one must complete the reverse.
    report = cli(*reverse)["reverse"]
    assert not report["catalog_published"]
    assert {m["graph"]: m["state"] for m in report["members"]} == dict.fromkeys(GRAPHS, "planned")
    planned = snapshot(witnesses)
    assert planned["legacy"] == start["legacy"] and planned["owner"] == start["owner"]
    assert planned["files"]["live"] == start["files"]["live"]
    report = cli(*reverse, "--execute")["reverse"]
    assert report["catalog_published"]
    assert {m["graph"]: m["multiset_sha256"] for m in report["members"]} == seals
    assert {m["graph"]: m["state"] for m in report["members"]} == dict.fromkeys(GRAPHS, "lifted")
    after = snapshot(witnesses)
    # The control must move what the refusals left alone, or those checks prove nothing.
    assert after["files"]["live"][2] == Path("next").read_bytes() != start["files"]["live"][2]
    assert after["legacy"]["head"] > start["legacy"]["head"]
    assert after["legacy"]["fences"] == []
    assert after["owner"] == start["owner"] and current(after["legacy"]) == expected
    return dict(members=len(GRAPHS), cuts=[name for name, *_ in cases], refusals=refusals,
                legacy_head=[start["legacy"]["head"], after["legacy"]["head"]])


if __name__ == "__main__":
    isolated(run, ())
