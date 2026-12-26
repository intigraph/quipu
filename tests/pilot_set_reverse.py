"""Exercise the installed CLI against disposable WAL files and TLS witnesses."""

import json
import os
import sqlite3
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from threading import Event
from contextlib import ExitStack, closing
from pathlib import Path
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "docs/probes/seeds-routed-lab"))
from witness import Witness

GRAPHS = ["urn:member:a", "urn:member:b", "urn:member:c"]
ROOT = "urn:quipu:graph:root"


def cli(*args, error=None):
    result = subprocess.run([sys.argv[1], *args], capture_output=True, text=True, timeout=20)
    if error:
        assert result.returncode and error in result.stderr, (args, result.stderr)
    else:
        assert result.returncode == 0, (args, result.stderr)
        if args[0] == "pilot":
            return json.loads(result.stdout)


def pin(name, graph):
    with closing(sqlite3.connect(f"file:{name}.db?mode=ro", uri=True)) as db:
        assert db.execute("pragma journal_mode").fetchone()[0] == "wal"
        store, = db.execute("select store_id from store_identity").fetchone()
        epoch, = db.execute("select epoch from log_epoch").fetchone()
    return dict(graph=graph, file_id=name, store_id=store, log_epoch=epoch,
                generation=7, policy="lab-v1")


def enroll(stack, name, graph):
    root = Path.cwd()
    directory = root / name
    directory.mkdir()
    witness = Witness(directory)
    stack.callback(witness.close)
    Path(name + ".toml").write_text(f"""enabled = true
graph = "{graph}"
prefix = "lineage/{name}"
root = "{root}"
installed_policy = "lab-v1"
memory_mib = 1024
inventory = "{root}/{name}.inventory"
profile = "lab"
endpoint = "{witness.endpoint}"
bucket = "witness"
region = "us-east-1"
timeout_secs = 5
witness_ca_file = "{witness.der}"
credentials_file = "{root}/credentials.json"
catalog_file = "{root}/plan"
""")
    cli("pilot", "enroll", "--db", name + ".db", "--journal", name + ".journal",
        "--unit", "full-store", "--principal", "urn:lab:" + name, "--witness-config",
        name + ".toml", "--execute")
    return witness


def cutover(stack, graphs, after_adopt=None):
    for name in ("owner", "legacy"):
        cli("store", "adopt", "--db", name + ".db")
    if after_adopt:
        after_adopt()
    legacy = pin("legacy", ROOT)
    owner = pin("owner", graphs[0])
    plan = dict(version=1, revision=3, max_graphs=8, legacy_store_id=legacy["store_id"],
                budget=dict(max_owners=1, queued_per_owner=1, readers_per_owner=1,
                            max_queued=1, max_connections=4),
                sets=[dict(owner=owner, graphs=graphs)],
                legacy=dict(participant=legacy, graphs=[ROOT]))
    Path("plan").write_text(json.dumps(plan))
    plan.update(revision=4, sets=[])
    plan["legacy"]["graphs"].extend(graphs)
    Path("next").write_text(json.dumps(plan))
    Path("members").write_text(json.dumps(graphs))
    files = ["--db", "legacy.db", "--owner-file", "owner.db", "--graph-set", "plan"]
    member = ["--graph", graphs[0]]
    cli("pilot", "set-prepare", *files, *member, "--execute")
    Path("credentials.json").write_text(json.dumps(dict(
        access_key_id="AKIAIOSFODNN7EXAMPLE",
        secret_access_key="wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY")))
    witnesses = [enroll(stack, "legacy", ROOT), enroll(stack, "owner", graphs[0])]
    common = [*files, "--journal", str(Path.cwd() / "forward"),
              "--legacy-inventory", str(Path.cwd() / "legacy.inventory"),
              "--owner-inventory", str(Path.cwd() / "owner.inventory"), "--legacy-witness-config", "legacy.toml",
              "--owner-witness-config", "owner.toml", "--execute"]
    cli("pilot", "set-admit", *common, *member, "--members", "members")
    cli("pilot", "set-cutover", *common, "--publish-catalog", str(Path.cwd() / "live"))
    records = list(map(json.loads, Path("forward").read_text().splitlines()))
    seals = {r["member_graph_iri"]: r["legacy_current_digest"] for r in records[1:]
             if r["step"] == "Published"}
    assert set(seals) == set(graphs)
    reverse = ["pilot", "set-reverse", *files, *member, "--catalog", "live",
               "--next-catalog", "next", "--witness-config", "owner.toml",
               "--legacy-witness-config", "legacy.toml", "--set-journal", "forward"]
    return legacy, owner, witnesses, records, seals, reverse


def run(stack, graphs):
    for graph in graphs:
        cli("graph", "create", graph, "--db", "legacy.db")
        Path("input.ttl").write_text(f'<{graph}> <urn:p> "fact" .\n')
        cli("load", "input.ttl", "--graph", graph, "--db", "legacy.db")
    cli("graph", "create", graphs[0], "--db", "owner.db")
    legacy, owner, witnesses, records, seals, reverse = cutover(stack, graphs)
    retire = ["pilot", "set-retire", "--journal", "owner.journal", "--legacy-db", "legacy.db",
              "--root-principal", "urn:lab:legacy", "--operator", "urn:lab:operator",
              "--owner-file", "owner.db", "--catalog", "plan", "--next-catalog", "live",
              "--witness-config", "owner.toml"]
    # Cutover publishes the catalog before appending Published for each member.
    # Stop just before the last append, leaving one member at Forwarded.
    assert records[-1]["step"] == "Published"
    lines = Path("forward").read_bytes().splitlines(keepends=True)
    Path("partial").write_bytes(b"".join(lines[:-1]))
    # A hole in the middle instead jumps directly from Fenced to Published.
    Path("skipped").write_bytes(b"".join(line for line, r in zip(lines, records)
                                         if r.get("step") != "Forwarded"))
    records[-1]["owner_file_epoch"] = "stale"
    Path("stale").write_text("".join(json.dumps(r) + "\n" for r in records))
    stale = [*reverse[:-1], "stale"]

    def snapshot():
        files = {f: (f.stat().st_ino, f.stat().st_mtime_ns, f.read_bytes())
                 for f in Path.cwd().iterdir()
                 if f.is_file() and not f.name.endswith("-shm")
                 and (not f.name.endswith("-wal") or f.stat().st_size)}
        return files, [w.objects.copy() for w in witnesses]

    before = snapshot()
    status = cli("pilot", "set-status", "--owner-file", "owner.db", "--graph-set", "plan",
                 "--set-journal", "partial")
    assert status["next_command"] == "set-cutover"
    assert [m["last"]["step"] for m in status["members"]].count("Forwarded") == 1
    for mode in ([], ["--execute"]):
        cli(*stale, *mode, error="changed seal, epoch")
        cli(*reverse[:-1], "partial", *mode, error="unfinished forward crossing")
        cli(*reverse[:-1], "skipped", *mode, error="invalid coordinator transition")
        assert snapshot() == before

    with closing(sqlite3.connect("file:owner.db?mode=ro", uri=True)) as reader:
        reader.execute("select count(*) from facts").fetchone()
        cli(*stale, "--execute", error="changed seal, epoch")
        cli(*reverse, error="in use")
        cli(*reverse, "--execute", error="in use")

    for mode, state in [([], "planned"), (["--execute"], "lifted")]:
        report = cli(*reverse, *mode)["reverse"]
        assert report["catalog_published"] == bool(mode)
        assert {m["graph"]: m["multiset_sha256"] for m in report["members"]} == seals
        assert all(m["owner_facts"] == 1 and m["state"] == state for m in report["members"])
    assert Path("live").read_bytes() == Path("next").read_bytes()
    assert pin("legacy", ROOT) == legacy and pin("owner", graphs[0]) == owner
    old = Path("owner.journal").read_bytes()
    authority = json.loads(old.splitlines()[0])["payload"]["journal"]["authority"]
    preview = cli(*retire)
    assert preview["mode"] == "dry-run" and Path("owner.journal").read_bytes() == old
    plan = preview["retirement"]["plan"]
    assert plan["reversed_graphs"] == graphs
    assert plan["request"]["source"] == authority
    receipt = cli(*retire, "--execute")["retirement"]["receipt"]
    assert receipt["witness_state"] == receipt["journal_state"] == "RETIRED"
    assert receipt["successor_generation"] == authority["generation"] + 1 == 1
    retired = json.loads(Path("owner.journal").read_bytes().splitlines()[0])["payload"]["journal"]
    assert retired["certificate"]["request"] == plan["request"]
    assert cli(*retire, "--execute")["retirement"]["receipt"] == receipt
    cli(*reverse, "--execute", error="retiring or retired")
    # A restored local ACTIVE record cannot overrule the retired witness.
    retired_bytes = Path("owner.journal").read_bytes()
    Path("owner.journal").write_bytes(old)
    cli(*reverse, "--execute", error="witness is ahead of or different")
    Path("owner.journal").write_bytes(retired_bytes)

    activate = ["pilot", "set-activate", *retire[2:], "--legacy-witness-config", "legacy.toml"]
    successor = Path("owner.journal.successor")
    Path("changed").write_bytes(Path("live").read_bytes() + b" ")
    changed = ["changed" if part == "live" else part for part in activate]
    before = snapshot()
    for mode in ([], ["--execute"]):
        cli(*changed, *mode, error="different retirement request")
    remote = dict(witnesses[1].objects)
    assert cli(*activate)["mode"] == "dry-run"
    assert snapshot() == before and witnesses[1].objects == remote
    with closing(sqlite3.connect("file:legacy.db?mode=ro", uri=True)) as reader:
        reader.execute("select count(*) from facts").fetchone()
        cli(*activate, "--execute", error="in use")
    assert not successor.exists()
    # Only the retired source witness loses conditional-create enforcement.
    witnesses[1].overwrites = True
    cli(*activate, "--execute", error="witness does not keep the first record")
    witnesses[1].overwrites = False
    assert not successor.exists()
    assert snapshot()[0] == before[0] and witnesses[0].objects == before[1][0]
    assert {k: v for k, v in witnesses[1].objects.items() if "-probe/" not in k} == {
        k: v for k, v in remote.items() if "-probe/" not in k
    }
    # Lose the response after the conditional create. A contender must
    # refuse while the first process holds the lock. Recovery uses PENDING.
    received, release = Event(), Event()
    witnesses[1].interrupt_put = received, release
    with ThreadPoolExecutor(max_workers=1) as pool:
        attempt = pool.submit(cli, *activate, "--execute", error="activate is UNKNOWN")
        try:
            assert received.wait(10)
            cli(*activate, "--execute", error="in use")
        finally:
            release.set()
        attempt.result()
    pending = json.loads(successor.read_bytes().splitlines()[0])["payload"]["journal"]
    assert pending["certificate"] == retired["certificate"]
    active = cli(*activate, "--execute")["successor"]
    assert active["authority"] == pending["successor"]
    assert active["journal_state"] == active["witness_state"] == "ACTIVE"
    fresh = active["authority"]
    assert fresh["store_id"] == authority["store_id"] == owner["store_id"]
    assert fresh["generation"] == 1 and owner["generation"] == legacy["generation"] == 7
    assert fresh["epoch"] not in (authority["epoch"], owner["log_epoch"], legacy["log_epoch"])
    assert fresh["owner"] == plan["request"]["destination"]
    assert bytes(fresh["predecessor"]).hex() == receipt["certificate_sha256"]
    assert len(witnesses[1].objects) == len(remote) + 1
    saved = successor.read_bytes()
    successor.unlink()
    cli(*activate, "--execute", error="journal and witness disagree")
    successor.write_bytes(saved)
    assert cli(*activate, "--execute")["successor"] == active
    assert len(witnesses[1].objects) == len(remote) + 1

    Path("old.json").write_text(json.dumps(authority))
    Path("fresh.json").write_text(json.dumps(fresh))
    target = graphs[1] if len(graphs) > 1 else graphs[0]
    write = ["pilot", "set-write", *activate[2:], "--graph", target, "--subject",
             target, "--predicate", "urn:p", "--authority"]
    unique = "successor-" + fresh["epoch"]

    def fenced():
        before = snapshot()
        cli(*write, "old.json", "--value", "stale-write", "--execute",
            error="this handle's generation 0")
        assert snapshot() == before

    fenced()
    Path("wrong.json").write_text(json.dumps(dict(fresh, epoch=authority["epoch"])))
    before = snapshot()
    cli(*write, "wrong.json", "--value", "wrong-epoch", "--execute",
        error="this handle's generation 1")
    assert snapshot() == before
    assert cli(*write, "fresh.json", "--value", unique)["mode"] == "dry-run"
    tx = cli(*write, "fresh.json", "--value", unique, "--execute")["successor"]["transaction"]
    fenced()
    with closing(sqlite3.connect("file:legacy.db?mode=ro", uri=True)) as db:
        rows = db.execute("""
            SELECT graph.iri, subject.iri, predicate.iri, f.v
            FROM facts AS f
            LEFT JOIN terms AS graph ON graph.id = f.g
            LEFT JOIN terms AS subject ON subject.id = f.e
            LEFT JOIN terms AS predicate ON predicate.id = f.a
            WHERE f.tx = ? AND f.valid_to IS NULL
        """, (tx,)).fetchall()
        [(graph, subject, predicate, value)] = rows
        assert (graph, subject, predicate) == (target, target, "urn:p")
        assert value[0] == 1  # Value::Str tag
        assert value[1:].decode("utf-8") == unique
    assert cli(*activate, "--execute")["successor"] == active
    assert successor.read_bytes() == saved and len(witnesses[1].objects) == len(remote) + 1
    assert pin("legacy", ROOT) == legacy and pin("owner", GRAPHS[0]) == owner
    assert Path("owner.journal").read_bytes() == retired_bytes
    cli(*reverse, "--execute", error="previously proven member no longer equals owner")
    assert all(w.objects for w in witnesses)


if __name__ == "__main__":
    os.umask(0o077)
    sys.argv[1] = str(Path(sys.argv[1]).resolve())
    with TemporaryDirectory(dir=Path.home()) as tmp, ExitStack() as stack:
        os.chdir(tmp)
        run(stack, GRAPHS)
    with TemporaryDirectory(dir=Path.home()) as tmp, ExitStack() as stack:
        os.chdir(tmp)
        run(stack, GRAPHS[:1])
