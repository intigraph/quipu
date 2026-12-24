"""Kill the real binaries at every durable boundary of an ingress owner handoff.

Admission, cutover and reverse each die by SIGKILL at their first, second, ... sync.
Every death is inspected, reopened by the documented identical retry, and compared
with an uninterrupted run from the same bytes. The owner server also dies between and
during ingress writes. All files, credentials and witnesses are disposable fixtures.
Run with: python3 -IB tests/pilot_recovery.py QUIPU QUIPU_SERVER
"""

import http.client
import json
import os
import signal
import sqlite3
import subprocess
import sys
import urllib.error
import urllib.request
from contextlib import ExitStack, closing
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import pilot_set_reverse
from pilot_episode import NS, provision, seed, servers
from pilot_set_reverse import GRAPHS, ROOT, cli, cutover
from probe import TOKEN, Lab

MEMBERS = GRAPHS[:2]
FORWARD = ["Admitted", "Fenced", "Forwarded", "Published"]
REVERSE = ["Reconciling", "Reversed"]
GENERATED_AT = "http://www.w3.org/ns/prov#generatedAtTime"

# SQLite and the journals sync through libc, so each call is one durable boundary.
# The process dies before the call returns. A killed process loses no page cache,
# so this proves process-crash recovery, not power-loss recovery.
SHIM = r"""
#define _GNU_SOURCE
#include <fcntl.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdlib.h>
#include <sys/syscall.h>
#include <unistd.h>
static long boundary(long call, int fd) {
    static atomic_int seen;
    const char *arm = getenv("CRASH_ARM"), *at = getenv("CRASH_AT");
    if (arm && at && access(arm, F_OK) == 0) {
        int log = open(arm, O_WRONLY | O_APPEND);
        if (log < 0 || write(log, ".", 1) != 1) abort();
        close(log);
        if (atomic_fetch_add(&seen, 1) + 1 == atoi(at)) {
            kill(getpid(), SIGKILL);
            for (;;) pause();
        }
    }
    return syscall(call, fd);
}
int fsync(int fd) { return boundary(SYS_fsync, fd); }
int fdatasync(int fd) { return boundary(SYS_fdatasync, fd); }
"""


def build_shim():
    """Compile the shim beside, not inside, the packet directory."""
    source, library = Path.home() / "crash.c", Path.home() / "crash.so"
    source.write_text(SHIM)
    subprocess.run(["cc", "-shared", "-fPIC", "-o", library, source], check=True)
    return dict(LD_PRELOAD=str(library), CRASH_ARM=str(Path.home() / "armed"))


def killed_at(shim, args, at):
    """Run one CLI command, dying at sync `at` (0 never dies). Return exit code and syncs."""
    armed = Path(shim["CRASH_ARM"])
    armed.write_bytes(b"")
    done = subprocess.run([sys.argv[1], *args], capture_output=True, text=True, timeout=60,
                          env=dict(os.environ, **shim, CRASH_AT=str(at)))
    syncs = armed.stat().st_size
    armed.unlink()
    assert done.returncode == (-signal.SIGKILL if at else 0), (args, at, done.stderr)
    return syncs


def packet(witnesses):
    """Every file byte and witness object. The -shm index is rebuilt from the WAL."""
    return ({p: p.read_bytes() for p in Path.cwd().iterdir()
             if p.is_file() and not p.name.endswith("-shm")},
            [dict(w.objects) for w in witnesses])


def restore(saved, witnesses):
    """Rewind in place: preparation pins each database inode, so never replace a file."""
    files, objects = saved
    for path in list(Path.cwd().iterdir()):
        if path.is_file() and path not in files:
            path.unlink()
    for path, data in files.items():
        with open(path, "r+b" if path.exists() else "wb") as file:
            file.truncate(0)
            file.write(data)
        path.chmod(0o600)
    for witness, kept in zip(witnesses, objects):
        witness.objects.clear()
        witness.objects.update(kept)


def observe(name):
    """Logical state of one store, free of file-local term IDs and wall-clock times."""
    with closing(sqlite3.connect(f"file:{name}?mode=ro", uri=True)) as db:
        terms = dict(db.execute("SELECT id, iri FROM terms"))
        terms[0] = ROOT

        def value(raw):
            return terms[int.from_bytes(raw[1:], "little")] if raw[0] == 0 else raw

        def table(sql, name):
            found = db.execute("SELECT 1 FROM sqlite_master WHERE name = ?", (name,)).fetchone()
            return db.execute(sql).fetchall() if found else []

        history = [(tx, terms[g], terms[e], terms[a], value(v), op, start, source, end is None)
                   for tx, g, e, a, v, op, start, source, end in db.execute(
                       "SELECT f.tx, f.g, f.e, f.a, f.v, f.op, f.valid_from, t.source, f.valid_to"
                       " FROM facts f JOIN transactions t ON t.id = f.tx")]
        return dict(
            history=sorted(history, key=repr),
            head=db.execute("SELECT count(*), max(id) FROM transactions").fetchone(),
            fences=table("SELECT iri FROM routed_graph_fence ORDER BY iri", "routed_graph_fence"),
            crossings=table("SELECT * FROM member_migration_boundaries ORDER BY 1, 3",
                            "member_migration_boundaries"),
            reversals=table("SELECT iri, multiset_sha256, facts, state FROM routed_graph_reconcile"
                            " ORDER BY iri", "routed_graph_reconcile"))


def current(store, graph, times=True):
    """The member's claims in force, with the producer that wrote each."""
    rows = [(e, a, v, start, source) for _, g, e, a, v, op, start, source, live
            in store["history"] if g == graph and op == 1 and live]
    if not times:  # For the control, which accepted the same ingress at another moment.
        rows = [(e, a, "<time>" if a == GENERATED_AT else v, source)
                for e, a, v, _, source in rows]
    return sorted(rows, key=repr)


def journal(raw=None):
    """Coordinator records without their wall-clock time; the first line is the binding."""
    raw = Path("forward").read_bytes() if raw is None else raw
    return [{k: v for k, v in json.loads(line).items() if k != "ts"}
            for line in raw.splitlines()[1:]]


def steps(records):
    return {g: [r["step"] for r in records if r["member_graph_iri"] == g] for g in MEMBERS}


def outcome(witnesses):
    """Everything an interrupted and an uninterrupted run must agree on."""
    live = Path("live")
    return dict(legacy=observe("legacy.db"), owner=observe("owner.db"), journal=journal(),
                live=live.read_bytes() if live.exists() else None,
                witnesses=[dict(w.objects) for w in witnesses])


class Crashes:
    """Interpose on the shared packet helper so its own commands are the ones killed."""

    def __init__(self, shim):
        self.shim, self.witnesses, self.deaths, self.partial = shim, [], {}, None

    def __call__(self, *args, error=None):
        if args[1] in ("set-admit", "set-cutover") and "--execute" in args:
            self.sweep(args)
        return cli(*args, error=error)

    def enroll(self, *args):
        witness = ENROLL(*args)
        self.witnesses.append(witness)
        return witness

    def sweep(self, args):
        verb = args[1]
        saved = packet(self.witnesses)
        before = outcome(self.witnesses) if Path("forward").exists() else None
        syncs = killed_at(self.shim, args, 0)
        expected = outcome(self.witnesses)
        assert syncs, verb
        seen = set()
        for at in range(1, syncs + 1):
            restore(saved, self.witnesses)
            killed_at(self.shim, args, at)
            log = Path("forward")
            kept = log.read_bytes() if log.exists() else b""
            seen.add(self.inspect(verb, before, expected, kept))
            cli(*args)
            # No lost receipt: recovery appends to what survived, never rewrites it.
            assert Path("forward").read_bytes().startswith(kept), (verb, at)
            # No repeated crossing, transaction, record or authority, and no missing fact.
            assert outcome(self.witnesses) == expected, (verb, at)
        self.deaths[verb] = dict(deaths=syncs, states=len(seen))
        # Identical retry after completion adds nothing either.
        cli(*args)
        assert outcome(self.witnesses) == expected, verb

    def inspect(self, verb, before, expected, kept):
        """Check one dead process's files before anything repairs them."""
        legacy, owner = observe("legacy.db"), observe("owner.db")
        live = Path("live").read_bytes() if Path("live").exists() else None
        plan, successor = Path("plan").read_bytes(), Path("next").read_bytes()
        reached = steps(journal(kept)) if kept else {g: [] for g in MEMBERS}
        fenced = {iri for iri, in legacy["fences"]}
        # Neither handoff nor reverse may mint, move or drop witnessed authority.
        assert [dict(w.objects) for w in self.witnesses] == expected["witnesses"]
        for graph, done in reached.items():
            assert done == (FORWARD + REVERSE)[:len(done)], (graph, done)
        if verb == "set-admit":
            assert live is None
            # A recorded fence is a committed fence, never the other way round.
            assert {g for g, done in reached.items() if "Fenced" in done} <= fenced
            assert all(current(legacy, g) == current(expected["legacy"], g) for g in MEMBERS)
        elif verb == "set-cutover":
            assert fenced == set(MEMBERS) and live in (None, plan)
            for graph, done in reached.items():
                assert current(legacy, graph) == current(before["legacy"], graph)
                if live or "Forwarded" in done:
                    assert current(owner, graph) == current(legacy, graph)
            if live:
                assert all("Forwarded" in done for done in reached.values())
            else:
                assert not any("Published" in done for done in reached.values())
        else:
            assert owner == before["owner"] and live in (plan, successor)
            for graph, done in reached.items():
                held = current(legacy, graph)
                # A member is wholly the sealed copy or wholly the owner's, never a mixture.
                assert held in (current(before["legacy"], graph), current(owner, graph))
                if graph not in fenced or "Reversed" in done:
                    assert graph not in fenced and held == current(owner, graph)
            if live == successor:
                assert not fenced and all("Reversed" in d for d in reached.values())
            elif len(fenced) == 1 and self.partial is None:
                self.partial = packet(self.witnesses)
        return json.dumps([reached, sorted(fenced), legacy["reversals"], legacy["head"],
                           owner["head"], live == plan, live == successor])


def ingress(graph, number):
    """One synthetic forge event, posted as its own episode."""
    name = f"event-{graph[-1]}-{number}"
    return dict(name=name, graph=graph, source="forge:" + name, group_id="forge",
                nodes=[dict(name=name, type="Document", description="synthetic")],
                edges=[dict(source=name, target="collection", relation="inCollection")])


def restart(lab, name, config):
    return lab.start(name, config, lab.root / "legacy.db")


def kill(lab):
    lab.processes[-1].kill()
    assert lab.processes[-1].wait(timeout=10) == -signal.SIGKILL


def exercise_owner(lab, witness, shim):
    """Accept ingress on the owner, killing its server between and during writes."""
    control, routed = servers(lab, witness)
    config = (lab.root / "routed-server/.bobbin/config.toml").read_text()

    def post(url, body, *allowed):
        response = lab.http(url, "/episode", body)
        assert response["status"] == 200 and response["body"]["outcome"] in allowed, response

    accepted = [ingress(g, n) for g in MEMBERS for n in (1, 2)]
    unsure = ingress(MEMBERS[1], 3)
    for body in [*accepted, unsure]:
        post(control, body, "created")
    for body in accepted:
        post(routed, body, "created")
    # Ingress also withdraws a fact the retained copy still holds.
    delete = f'DELETE DATA {{ GRAPH <{MEMBERS[0]}> {{ <{NS}doc> <urn:label> "pending" . }} }}'
    for url in (control, routed):
        request = urllib.request.Request(url + "/update", delete.encode(), headers={
            "Content-Type": "application/sparql-update", "Authorization": "Bearer " + TOKEN})
        with urllib.request.urlopen(request, timeout=20) as response:
            assert response.status == 200
    settled = observe("owner.db")
    kill(lab)

    # Reopen from the WAL that the dead owner left. Every acknowledged event is still
    # there, so a sender that repeats it gets no second transaction.
    lab.env.update(shim, CRASH_AT="1")
    routed = restart(lab, "reopened", config)
    for body in accepted:
        post(routed, body, "unchanged")
    assert observe("owner.db") == settled

    # Die inside one write, so the sender has no answer. Replay must settle it once.
    Path(shim["CRASH_ARM"]).write_bytes(b"")
    try:
        lab.http(routed, "/episode", unsure)
        raise AssertionError("the owner answered after its fault point")
    except (urllib.error.URLError, http.client.HTTPException, ConnectionError):
        pass
    assert lab.processes[-1].wait(timeout=10) == -signal.SIGKILL
    Path(shim["CRASH_ARM"]).unlink()
    for name in shim:
        del lab.env[name]
    routed = restart(lab, "replayed", config)
    post(routed, unsure, "created", "unchanged")
    settled = observe("owner.db")
    for body in [*accepted, unsure]:
        post(routed, body, "unchanged")
    assert observe("owner.db") == settled
    # Leave the owner dead rather than stopped: the reverse must recover its WAL.
    kill(lab)
    assert Path("owner.db-wal").stat().st_size
    return config


def run(stack):
    shim = build_shim()
    for db in ("legacy.db", "control.db"):
        seed(db)
        cli("graph", "create", MEMBERS[1], "--db", db)
        Path("second.ttl").write_text(f'<{NS}collection> a <{NS}Collection> .\n'
                                      f'<{NS}old> <urn:label> "retained" .\n')
        cli("load", "second.ttl", "--graph", MEMBERS[1], "--db", db)
    cli("graph", "create", MEMBERS[0], "--db", "unspaced.db")
    cli("db", "respace", "--db", "unspaced.db", "--into", "3", "--out", "owner.db")

    crashes = Crashes(shim)
    pilot_set_reverse.cli, pilot_set_reverse.enroll = crashes, crashes.enroll
    try:
        _, _, witnesses, _, seals, reverse = cutover(stack, MEMBERS, after_adopt=provision)
    finally:
        pilot_set_reverse.cli, pilot_set_reverse.enroll = cli, ENROLL
    before = observe("legacy.db")

    lab = Lab(Path.cwd(), Path(sys.argv[2]).parent, Path("requests.json"))
    try:
        config = exercise_owner(lab, witnesses[1], shim)
        lab.processes[0].terminate()
        lab.processes[0].wait(timeout=10)
        owner = observe("owner.db")
        # The fence held: nothing the owner accepted reached the retained copy.
        assert observe("legacy.db") == before
        assert all(current(owner, g) != current(before, g) for g in MEMBERS)

        crashes.sweep([*reverse, "--execute"])
        # Half reversed, one member is lifted while the live catalog still names the
        # owner. The routed server must refuse, or both files could accept that member.
        assert crashes.partial, "no death left the set half reversed"
        finished = packet(witnesses)
        restore(crashes.partial, witnesses)
        try:
            restart(lab, "half-reversed", config)
            raise AssertionError("a half-reversed set was served")
        except RuntimeError as refusal:
            assert "startup refused" in str(refusal) and "fence" in str(refusal), refusal
        # Nor can an ordinary writer adopt either file without fresh witnessed admission.
        for db in ("legacy.db", "owner.db"):
            cli("load", "second.ttl", "--graph", MEMBERS[1], "--db", db,
                error="enrolled startup requires a protected journal")
        restore(finished, witnesses)
    finally:
        lab.close()

    after, control = observe("legacy.db"), observe("control.db")
    assert observe("owner.db") == owner and after["fences"] == []
    assert Path("live").read_bytes() == Path("next").read_bytes()
    assert steps(journal()) == dict.fromkeys(MEMBERS, FORWARD + REVERSE)
    for graph in MEMBERS:
        # Exact restored contents, and the same contents as a store never split.
        assert current(after, graph) == current(owner, graph)
        assert current(after, graph, times=False) == current(control, graph, times=False)
        sealed = {r["legacy_current_digest"] for r in journal()
                  if r["member_graph_iri"] == graph and r["step"] != "Admitted"}
        assert sealed == {seals[graph]}
    # Everything outside the set, and all earlier history, is untouched.
    assert current(after, ROOT) == current(before, ROOT)
    def rows(store):
        return {row[:-1] for row in store["history"]}  # A withdrawn row stays, no longer live.
    assert rows(before) <= rows(after)
    return dict(members=len(MEMBERS), **crashes.deaths)


ENROLL = pilot_set_reverse.enroll

if __name__ == "__main__":
    os.umask(0o077)
    sys.argv[1:3] = [str(Path(arg).resolve(strict=True)) for arg in sys.argv[1:3]]
    with ExitStack() as stack:
        packet_dir = Path.home() / "recovery"
        packet_dir.mkdir()
        os.chdir(packet_dir)
        print(json.dumps(run(stack)))
