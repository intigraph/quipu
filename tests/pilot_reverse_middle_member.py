"""Refuse a set reverse whose next catalog drops only the middle member.

Run: python3 -IB tests/pilot_reverse_middle_member.py QUIPU
Uses a disposable HOME, WAL files and loopback witnesses. Builds nothing.
"""

import hashlib
import json
import os
import sqlite3
import sys
from contextlib import ExitStack, closing
from pathlib import Path
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parent))
from pilot_set_reverse import GRAPHS, ROOT, cli, cutover, pin

REFUSAL = "successor legacy membership must add the complete set"


def head(name):
    """Read a store's identity, newest transaction and current facts by graph."""
    with closing(sqlite3.connect(f"file:{name}.db?mode=ro", uri=True)) as db:
        tx, = db.execute("SELECT max(id) FROM transactions").fetchone()
        rows = db.execute("""
            SELECT coalesce(graph.iri, ?), subject.iri, predicate.iri, f.v
            FROM facts AS f
            LEFT JOIN terms AS graph ON graph.id = f.g
            JOIN terms AS subject ON subject.id = f.e
            JOIN terms AS predicate ON predicate.id = f.a
            WHERE f.op = 1 AND f.valid_to IS NULL ORDER BY 1, 2, 3, 4
        """, (ROOT,)).fetchall()
    return dict(pin=pin(name, ROOT), tx=tx, facts=rows)


def observe(witnesses):
    return dict(legacy=head("legacy"), owner=head("owner"),
                catalog=Path("live").read_bytes(), journal=Path("forward").read_bytes(),
                witnesses=[dict(w.objects) for w in witnesses])


def member_facts(store):
    # Value::Str is a one-byte tag followed by UTF-8.
    return [(g, s, p, v[1:].decode()) for g, s, p, v in store["facts"] if g in GRAPHS]


def run(stack):
    a, b, c = GRAPHS
    expected = [(g, g, "urn:p", "fact-" + g[-1]) for g in GRAPHS]
    for graph, _, _, value in expected:
        cli("graph", "create", graph, "--db", "legacy.db")
        Path("input.ttl").write_text(f'<{graph}> <urn:p> "{value}" .\n')
        cli("load", "input.ttl", "--graph", graph, "--db", "legacy.db")
    cli("graph", "create", a, "--db", "owner.db")
    _, _, witnesses, _, seals, reverse = cutover(stack, GRAPHS)

    complete = Path("next").read_bytes()
    published = json.loads(Path("live").read_bytes())
    assert (published["revision"], published["sets"][0]["graphs"]) == (3, GRAPHS)
    assert published["legacy"]["graphs"] == [ROOT]
    before = observe(witnesses)
    assert member_facts(before["legacy"]) == member_facts(before["owner"]) == expected

    def dry_run():
        report = cli(*reverse)["reverse"]
        assert not report["catalog_published"]
        assert {m["graph"]: m["multiset_sha256"] for m in report["members"]} == seals
        assert [(m["graph"], m["state"], m["owner_facts"]) for m in report["members"]] == [
            (g, "planned", 1) for g in GRAPHS]
        assert observe(witnesses) == before

    # Control: the complete successor is accepted before anything is dropped.
    dry_run()

    dropped = json.loads(complete)
    dropped["legacy"]["graphs"].remove(b)
    assert dropped["legacy"]["graphs"] == [ROOT, a, c]
    Path("next").write_text(json.dumps(dropped))
    refusals = 0
    for mode in ([], ["--execute"]):
        cli(*reverse, *mode, error=REFUSAL)
        assert observe(witnesses) == before
        refusals += 1

    # Restoring only the omitted member makes the same command succeed.
    Path("next").write_bytes(complete)
    dry_run()
    return dict(members=len(GRAPHS), dry_runs=2, refusals=refusals,
                legacy_tx=before["legacy"]["tx"], owner_tx=before["owner"]["tx"],
                legacy_member_facts=len(member_facts(before["legacy"])),
                owner_member_facts=len(member_facts(before["owner"])),
                catalog_sha256=hashlib.sha256(before["catalog"]).hexdigest())


if __name__ == "__main__":
    os.umask(0o077)
    sys.argv[1] = str(Path(sys.argv[1]).resolve())
    binary = hashlib.sha256(Path(sys.argv[1]).read_bytes()).hexdigest()
    with TemporaryDirectory() as home, ExitStack() as stack:
        # Children inherit no caller credentials, configuration or real HOME.
        path = os.environ["PATH"]
        os.environ.clear()
        os.environ.update(PATH=path, HOME=home)
        stack.callback(os.chdir, "/")
        os.chdir(home)
        print(json.dumps(dict(run(stack), binary_sha256=binary), sort_keys=True))
