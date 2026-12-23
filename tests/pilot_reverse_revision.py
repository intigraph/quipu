"""Refuse a set reverse whose next catalog does not advance the live revision.

Every candidate names the correct members and stores, so the revision is the only
thing wrong with it. Run with: python3 -IB tests/pilot_reverse_revision.py QUIPU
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

REFUSAL = "successor must remove exactly this owner at revision R+1"
FACTS = """
    SELECT graph.iri, subject.iri, predicate.iri, f.v, f.tx, f.valid_to, f.retracted_tx
    FROM facts AS f
    LEFT JOIN terms AS graph ON graph.id = f.g
    LEFT JOIN terms AS subject ON subject.id = f.e
    LEFT JOIN terms AS predicate ON predicate.id = f.a
    ORDER BY f.tx, graph.iri, subject.iri, predicate.iri, f.v
"""


def observe(name):
    """Read one store's facts and heads through SQLite."""
    with closing(sqlite3.connect(f"file:{name}.db?mode=ro", uri=True)) as db:
        return dict(
            facts=db.execute(FACTS).fetchall(),
            transaction_head=db.execute("SELECT max(id) FROM transactions").fetchone()[0],
            event_head=db.execute('SELECT max("offset") FROM events').fetchone()[0])


def fences():
    """Read the routed graphs that legacy refuses to write."""
    with closing(sqlite3.connect("file:legacy.db?mode=ro", uri=True)) as db:
        return db.execute("SELECT iri, catalog_revision FROM routed_graph_fence"
                          " ORDER BY iri").fetchall()


def snapshot(witnesses):
    """Capture observed state, every durable file and the remote witness objects."""
    # Opening a WAL store may create an empty -wal and a -shm; neither holds data.
    files = {f.name: (f.stat().st_ino, f.stat().st_mtime_ns, f.read_bytes())
             for f in Path.cwd().iterdir()
             if f.is_file() and not f.name.endswith("-shm")
             and (not f.name.endswith("-wal") or f.stat().st_size)}
    return dict(legacy=observe("legacy"), owner=observe("owner"), fences=fences(),
                files=files, witnesses=[dict(w.objects) for w in witnesses])


def current(store):
    return [row[:4] for row in store["facts"] if row[5] is None]


def run(stack, graphs):
    for graph in graphs:
        cli("graph", "create", graph, "--db", "legacy.db")
        Path("input.ttl").write_text(f'<{graph}> <urn:p> "fact" .\n')
        cli("load", "input.ttl", "--graph", graph, "--db", "legacy.db")
    cli("graph", "create", graphs[0], "--db", "owner.db")
    _, _, witnesses, _, seals, reverse = cutover(stack, graphs)

    valid = Path("next").read_bytes()
    document = json.loads(valid)
    live = json.loads(Path("live").read_bytes())["revision"]
    assert document["revision"] == live + 1
    expected = [(g, g, "urn:p", b"\x01fact") for g in graphs]  # Tag 1 is Value::Str.
    before = snapshot(witnesses)
    for store in (before["legacy"], before["owner"]):
        assert sorted(current(store)) == expected, store
    assert before["fences"] == [(g, live) for g in graphs]

    refusals = 0
    for revision in (live, live - 1):
        # Change nothing but the revision, so no other check can explain a refusal.
        Path("next").write_text(json.dumps(dict(document, revision=revision)))
        offered = snapshot(witnesses)
        assert {k: v for k, v in offered["files"].items() if k != "next"} == {
            k: v for k, v in before["files"].items() if k != "next"}
        for mode in ([], ["--execute"]):
            cli(*reverse, *mode, error=REFUSAL)
            assert snapshot(witnesses) == offered, (revision, mode)
            refusals += 1

    # Control: the same command succeeds once only the revision is restored.
    Path("next").write_bytes(valid)
    planned = snapshot(witnesses)
    for part in ("legacy", "owner", "fences", "witnesses"):
        assert planned[part] == before[part]
    assert planned["files"]["live"] == before["files"]["live"]
    report = cli(*reverse)["reverse"]
    assert not report["catalog_published"] and report["catalog_revision"] == live + 1
    previewed = snapshot(witnesses)
    # An accepted dry run admits both writers afresh, which the refusals never reached.
    receipts = {"legacy.journal.startup-receipt", "owner.journal.startup-receipt"}
    assert {n for n in planned["files"].keys() | previewed["files"].keys()
            if planned["files"].get(n) != previewed["files"].get(n)} == receipts
    assert dict(previewed, files=None) == dict(planned, files=None)
    report = cli(*reverse, "--execute")["reverse"]
    assert report["catalog_published"] and report["catalog_revision"] == live + 1
    assert {m["graph"]: m["multiset_sha256"] for m in report["members"]} == seals
    assert all(m["state"] == "lifted" and m["owner_facts"] == 1 for m in report["members"])
    after = snapshot(witnesses)
    # The control must move what the refusals left alone, or the checks prove nothing.
    assert after["files"]["live"][2] == valid != before["files"]["live"][2]
    assert after["files"]["forward"][2] != before["files"]["forward"][2]
    assert after["legacy"]["transaction_head"] > before["legacy"]["transaction_head"]
    assert after["fences"] == []
    assert after["owner"] == before["owner"]
    assert sorted(current(after["legacy"])) == expected
    return dict(members=len(graphs), live_revision=live, refused_revisions=[live, live - 1],
                refusals=refusals, control_revision=report["catalog_revision"],
                legacy_transaction_head=[before["legacy"]["transaction_head"],
                                         after["legacy"]["transaction_head"]])


if __name__ == "__main__":
    os.umask(0o077)
    sys.argv[1] = str(Path(sys.argv[1]).resolve(strict=True))
    path = os.environ["PATH"]
    for members in (GRAPHS, GRAPHS[:1]):
        with TemporaryDirectory() as home, ExitStack() as stack:
            # Never let the installed CLI see the caller's HOME or Quipu settings.
            os.environ.clear()
            os.environ.update(PATH=path, HOME=home)
            os.chdir(home)
            print(json.dumps(run(stack, members)))
            os.chdir("/")
