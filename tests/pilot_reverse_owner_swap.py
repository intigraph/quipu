"""Refuse a set reverse whose owner file was replaced after cutover.

The replacement is a different adopted store holding the same graphs and facts,
so only its identity is wrong.
Run with: python3 -IB tests/pilot_reverse_owner_swap.py QUIPU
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
from pilot_reverse_revision import current, observe, snapshot
from pilot_set_reverse import GRAPHS, ROOT, cli, cutover, pin

# A replacement prepared under its own catalog cannot match the live one.
FOREIGN = "preparation, catalog or legacy identity changed"
# A replacement carrying the real owner's preparation fails its own file pin.
DISGUISED = "destination file identity or ownership epoch changed"
PREPARATION = ("graph_set_prepare", "graph_set_prepare_chunks")


def rename(old, new):
    """Move a store with its sidecars, keeping every inode."""
    for path in list(Path.cwd().glob(old + ".db*")):
        target = path.with_name(new + path.name.removeprefix(old))
        assert not target.exists(), target
        path.rename(target)


def preparation(name):
    with closing(sqlite3.connect(f"file:{name}.db?mode=ro", uri=True)) as db:
        return {t: db.execute(f"SELECT * FROM {t} ORDER BY id").fetchall() for t in PREPARATION}


def count_connections(witnesses):
    """Count witness connections, to tell an identity refusal from a network one."""
    seen = []
    for witness in witnesses:
        def process(request, address, serve=witness.server.process_request):
            seen.append(address)
            serve(request, address)
        witness.server.process_request = process
    return seen


def run(stack, graphs):
    for graph in graphs:
        cli("graph", "create", graph, "--db", "legacy.db")
        Path("input.ttl").write_text(f'<{graph}> <urn:p> "fact" .\n')
        cli("load", "input.ttl", "--graph", graph, "--db", "legacy.db")
    for name in ("owner", "other"):
        cli("graph", "create", graphs[0], "--db", name + ".db")

    def prepare_other():
        # Import the same sealed members before enrollment closes the legacy store.
        cli("store", "adopt", "--db", "other.db")
        legacy = pin("legacy", ROOT)
        Path("other-plan").write_text(json.dumps(dict(
            version=1, revision=3, max_graphs=8, legacy_store_id=legacy["store_id"],
            budget=dict(max_owners=1, queued_per_owner=1, readers_per_owner=1,
                        max_queued=1, max_connections=4),
            sets=[dict(owner=pin("other", graphs[0]), graphs=graphs)],
            legacy=dict(participant=legacy, graphs=[ROOT]))))
        cli("pilot", "set-prepare", "--db", "legacy.db", "--owner-file", "other.db",
            "--graph-set", "other-plan", "--graph", graphs[0], "--execute")

    _, owner, witnesses, _, seals, reverse = cutover(stack, graphs, prepare_other)
    connections = count_connections(witnesses)

    # The two catalogs differ in the owner pin alone, and that pin is another store.
    other = pin("other", graphs[0])
    assert all(other[key] != owner[key] for key in ("store_id", "log_epoch"))
    plan, other_plan = (json.loads(Path(p).read_bytes()) for p in ("plan", "other-plan"))
    assert other_plan["sets"][0].pop("owner") == other
    assert plan["sets"][0].pop("owner") == owner
    assert other_plan == plan and plan["sets"][0]["graphs"] == graphs

    def dry_run():
        start = len(connections)
        report = cli(*reverse)["reverse"]
        assert not report["catalog_published"]
        assert {m["graph"]: m["multiset_sha256"] for m in report["members"]} == seals
        assert [(m["graph"], m["state"], m["owner_facts"]) for m in report["members"]] == [
            (g, "planned", 1) for g in graphs]
        assert len(connections) > start  # Acceptance needs reachable witnesses.

    # Control: the original owner is accepted before it is replaced.
    dry_run()
    before = snapshot(witnesses)
    expected = [(g, g, "urn:p", b"\x01fact") for g in graphs]  # Tag 1 is Value::Str.
    for store in (before["legacy"], before["owner"], observe("other")):
        assert sorted(current(store)) == expected, store
    live = json.loads(before["files"]["live"][2])
    assert (live["revision"], live["sets"][0]["graphs"]) == (3, graphs)
    assert before["fences"] == [(g, 3) for g in graphs]

    def refuse(error):
        offered = snapshot(witnesses)
        assert pin("owner", graphs[0]) == dict(other, file_id="owner")
        for part in ("legacy", "fences", "witnesses"):
            assert offered[part] == before[part], part
        for name in ("live", "forward", "legacy.db", "owner.journal", "owner.inventory"):
            assert offered["files"][name] == before["files"][name], name
        start = len(connections)
        for mode in ([], ["--execute"]):
            cli(*reverse, *mode, error=error)
            assert snapshot(witnesses) == offered, (error, mode)
        assert len(connections) == start  # Refused before contacting a witness.
        return 2

    rename("owner", "original")
    rename("other", "owner")
    refusals = refuse(FOREIGN)
    genuine = preparation("original")
    assert preparation("owner") != genuine
    with closing(sqlite3.connect("owner.db")) as db, db:
        for table, rows in genuine.items():
            db.execute(f"DELETE FROM {table}")
            db.executemany(f"INSERT INTO {table} VALUES (?, ?)", rows)
    assert preparation("owner") == genuine
    refusals += refuse(DISGUISED)

    # Restoring the original file makes the same command succeed.
    rename("owner", "other")
    rename("original", "owner")
    restored = snapshot(witnesses)
    replaced = {"other.db"}  # Only the disguise edited a file.
    assert {n for n in before["files"].keys() | restored["files"].keys()
            if before["files"].get(n) != restored["files"].get(n)} == replaced
    assert dict(restored, files=None) == dict(before, files=None)
    dry_run()
    after = snapshot(witnesses)
    assert dict(after, files=None) == dict(before, files=None)
    assert after["files"]["live"] == before["files"]["live"]
    return dict(members=len(graphs), dry_runs=2, refusals=refusals,
                witness_connections=len(connections),
                legacy_head=[s["legacy"]["transaction_head"] for s in (before, after)],
                legacy_facts=[len(current(s["legacy"])) for s in (before, after)],
                owner_facts=[len(current(s["owner"])) for s in (before, after)],
                catalog_sha256=[hashlib.sha256(s["files"]["live"][2]).hexdigest()
                                for s in (before, after)])


if __name__ == "__main__":
    os.umask(0o077)
    sys.argv[1] = str(Path(sys.argv[1]).resolve(strict=True))
    binary = hashlib.sha256(Path(sys.argv[1]).read_bytes()).hexdigest()
    path = os.environ["PATH"]
    for members in (GRAPHS, GRAPHS[:1]):
        with TemporaryDirectory() as home, ExitStack() as stack:
            # Never let the installed CLI see the caller's HOME or Quipu settings.
            os.environ.clear()
            os.environ.update(PATH=path, HOME=home)
            stack.callback(os.chdir, "/")
            os.chdir(home)
            print(json.dumps(dict(run(stack, members), binary_sha256=binary), sort_keys=True))
