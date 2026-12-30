"""Follow one legacy store's replication stream through set-cutover and set-reverse.

A reader copies and follows two graphs before the cutover. The enrolled legacy store
must keep serving the graphs that stayed, refuse the moved ones, and after the reverse
either resume a cursor or refuse it by name. It must never skip a change silently.
All files, credentials and witnesses are disposable fixtures.
Run with: python3 -IB tests/pilot_set_stream.py QUIPU QUIPU_SERVER
"""

import http.client
import json
import os
import sys
import urllib.error
import urllib.request
from contextlib import ExitStack
from pathlib import Path
from typing import NamedTuple

sys.path.insert(0, str(Path(__file__).resolve().parent))
from pilot_set_reverse import GRAPHS, cli, cutover, pin
from probe import TOKEN, Lab

MEMBERS = GRAPHS[:2]
MEMBER = MEMBERS[0]
AUTH = {"Authorization": "Bearer " + TOKEN}
SESSION, TX, COVERAGE = ("quipu.replicate." + kind for kind in ("session", "tx", "coverage"))


class Events:
    """The server-sent events of one POST, or the body of its refusal."""

    def __init__(self, url, path, body):
        self.link = http.client.HTTPConnection(url.removeprefix("http://"), timeout=20)
        self.link.request("POST", path, json.dumps(body),
                          {"Content-Type": "application/json", **AUTH})
        self.response = self.link.getresponse()
        self.status = self.response.status
        self.refusal = None if self.status == 200 else self.response.read().decode()

    def next(self):
        """The next (event, data), or None once the server has closed the stream."""
        event = data = None
        while line := self.response.readline().decode():
            line = line.rstrip("\n")
            if line.startswith("event: "):
                event = line[7:]
            elif line.startswith("data: "):
                data = json.loads(line[6:])
            elif not line and event:
                return event, data
        return None

    def until(self, wanted):
        """Records received up to the first coverage frame that `wanted` accepts."""
        records = []
        while True:
            event, data = self.next() or (None, None)
            assert event in (TX, COVERAGE), (event, data)
            if event == TX:
                records += data["records"]
            elif wanted(data):
                return records, data["watermark"]

    def close(self):
        self.response.close()
        self.link.close()


def post(url, path, body, content="application/json"):
    data = body.encode() if isinstance(body, str) else json.dumps(body).encode()
    request = urllib.request.Request(url + path, data, {"Content-Type": content, **AUTH})
    try:
        with urllib.request.urlopen(request, timeout=20) as response:
            return response.status, response.read().decode()
    except urllib.error.HTTPError as error:
        with error:
            return error.code, error.read().decode()


def update(url, graph, subject, verb="INSERT"):
    triple = f'<{subject}> <urn:p> "fact" .'
    if graph != "ROOT":
        triple = f"GRAPH <{graph}> {{ {triple} }}"
    status, body = post(url, "/update", f"{verb} DATA {{ {triple} }}",
                        "application/sparql-update")
    assert status == 200, (status, body)


def scope(graph, **more):
    return dict(graphs=[graph], expected_store_id=pin("legacy", graph)["store_id"], **more)


class Cursor(NamedTuple):
    store_id: str
    log_epoch: str
    since: int

    def open_stream(self, url, graph):
        return Events(url, "/replicate/stream", dict(
            graphs=[graph], expected_store_id=self.store_id,
            expected_log_epoch=self.log_epoch, since=self.since))


def follow(url, graph, cursor):
    """Open a stream that must be admitted, and read its opening frame."""
    events = cursor.open_stream(url, graph)
    assert events.status == 200, (graph, cursor, events.status, events.refusal)
    event, session = events.next()
    assert event == SESSION and session["since"] == cursor.since, (event, session)
    assert session["source"] == dict(store_id=cursor.store_id, log_epoch=cursor.log_epoch)
    return events, session["session"]


def refused(url, graph, cursor):
    events = cursor.open_stream(url, graph)
    assert events.status != 200, (graph, cursor)
    return events.status, events.refusal


def copy(url, graph, **options):
    """A first copy: its records and the cursor to follow it from."""
    events = Events(url, "/share/asof", scope(graph, **options))
    assert events.status == 200, (events.status, events.refusal)
    event, data = events.next()
    events.close()
    assert event == "quipu.asof", event
    manifest = data["manifest"]
    source = manifest["source"]
    return data["records"], Cursor(source["store_id"], source["log_epoch"], manifest["watermark_tx"])


def facts(records):
    return sorted((r["op"], r["entity"]) for r in records)


def challenge(url, session, nonce):
    return post(url, "/replicate/challenge", dict(session=session, nonce=nonce))


def drain(url, graph, cursor):
    """Everything after `cursor`, proven complete by an answered challenge."""
    events, session = follow(url, graph, cursor)
    nonce = os.urandom(16).hex()
    status, body = challenge(url, session, nonce)
    assert status == 202, (status, body)
    records, watermark = events.until(lambda frame: frame["nonce"] == nonce)
    events.close()
    return facts(records), cursor._replace(since=watermark)


def config(witness=None, routed=False):
    root = Path.cwd()
    text = f'[quipu]\nbase_ns = "https://example.org/"\n[quipu.server]\nauth_token = "{TOKEN}"\n'
    if witness is None:
        return text
    prefixes = f'"{MEMBER}" = "lineage/owner"\n' if routed else ""
    return text + f"""read_pool_size = 2
[quipu.graph_sets]
enabled = true
legacy_witness_config = "{root}/legacy.toml"
root = "{root}"
installed_policy = "lab-v1"
memory_mib = 1024
inventory = "{root}/owner.inventory"
profile = "lab"
endpoint = "{witness.endpoint}"
bucket = "witness"
region = "us-east-1"
timeout_secs = 5
witness_ca_file = "{witness.der}"
credentials_file = "{root}/credentials.json"
catalog_file = "{root}/live"
[quipu.graph_sets.prefixes]
{prefixes}"""


def stop(lab):
    lab.processes[-1].terminate()
    lab.processes[-1].wait(timeout=20)


def revoked_admission_ends_the_stream(url, cursor):
    """The journal withdraws the admission while a reader is connected."""
    events, session = follow(url, "ROOT", cursor)
    events.until(lambda _: True)
    journal = Path("legacy.journal")
    saved = journal.read_bytes()
    journal.write_bytes(b"withdrawn\n")
    status, body = challenge(url, session, "ab" * 16)
    assert status == 403 and "ownership journal" in body, (status, body)
    status, body = refused(url, "ROOT", cursor)
    assert status == 403 and "enrolled startup" in body, (status, body)
    # Restoring the journal does not revive this process's admission.
    journal.write_bytes(saved)
    status, body = refused(url, "ROOT", cursor)
    assert status == 403 and "enrolled startup" in body, (status, body)
    # The open stream sends nothing more, not even its idle heartbeat, and closes.
    assert events.next() is None
    events.close()


def run(stack):
    lab = Lab(Path.cwd(), Path(sys.argv[2]).parent, Path("requests.json"))
    stack.callback(lab.close)
    for graph in MEMBERS:
        cli("graph", "create", graph, "--db", "legacy.db")
        Path("input.ttl").write_text(f'<{graph}:first> <urn:p> "fact" .\n')
        cli("load", "input.ttl", "--graph", graph, "--db", "legacy.db")
    cli("load", "input.ttl", "--db", "legacy.db")
    cli("graph", "create", MEMBER, "--db", "unspaced.db")
    cli("db", "respace", "--db", "unspaced.db", "--into", "3", "--out", "owner.db")
    cursors = {}

    def before_cutover():
        """An unenrolled store serves its stream as before; keep two cursors."""
        url = lab.start("before", config(), lab.root / "legacy.db")
        records, cursor = copy(url, MEMBER)
        assert facts(records) == [("assert", MEMBER + ":first")]
        update(url, MEMBER, "urn:before")
        got, cursors[MEMBER] = drain(url, MEMBER, cursor)
        assert got == [("assert", "urn:before")]
        _, cursors["ROOT"] = drain(url, "ROOT", cursor)
        stop(lab)

    _, _, witnesses, _, _, reverse = cutover(stack, MEMBERS, after_adopt=before_cutover)

    # Cutover: the enrolled legacy store still serves the graphs that stayed.
    url = lab.start("routed", config(witnesses[1], routed=True), lab.root / "legacy.db")
    events, _ = follow(url, "ROOT", cursors["ROOT"])
    _, seen = events.until(lambda _: True)
    update(url, "ROOT", "urn:root-during")
    records, _ = events.until(lambda frame: frame["watermark"] > seen)
    assert facts(records) == [("assert", "urn:root-during")]
    events.close()
    # The moved graphs are refused at the old cursor and at the head.
    head = drain(url, "ROOT", cursors["ROOT"])[1]
    for graph in MEMBERS:
        for cursor in (head._replace(since=0), cursors[MEMBER], head):
            status, body = refused(url, graph, cursor)
            assert status == 400 and "moved to another owner" in body, (status, body)
    # Only a pinned copy can read the retained member, sealed at cutover.
    status, body = post(url, "/share/asof", scope(MEMBER))
    assert status == 400, (status, body)
    body = json.loads(body)
    assert body["code"] == "graph_moved" and body["graph"] == MEMBER, body
    retained, sealed = copy(url, MEMBER, tx=head.since)
    assert facts(retained) == [("assert", "urn:before"), ("assert", MEMBER + ":first")]
    update(url, MEMBER, "urn:on-owner")
    update(url, MEMBER, "urn:before", "DELETE")
    stop(lab)

    # Back: the reversed members return to the legacy store with the owner's writes.
    assert cli(*reverse, "--execute")["reverse"]["catalog_published"]
    url = lab.start("returned", config(witnesses[1]), lab.root / "legacy.db")
    # A cursor of a graph that never moved resumes and misses nothing.
    got, cursor = drain(url, "ROOT", cursors["ROOT"])
    assert got == [("assert", "urn:root-during")]
    # A member cursor from before the cutover, or from the retained copy, is refused
    # by name. It is neither resumed over a gap nor opened and then closed.
    for old in (cursors[MEMBER], sealed):
        status, body = refused(url, MEMBER, old)
        assert status == 409, (old, status, body)
        body = json.loads(body)
        assert body["code"] == "member_migration_boundary", body
        assert body["graph"] == MEMBER and body["restart"]["since"] > old.since, body
    # The new first copy holds the owner's writes once, and the stream continues it.
    records, copied = copy(url, MEMBER)
    assert facts(records) == [("assert", MEMBER + ":first"), ("assert", "urn:on-owner")]
    update(url, MEMBER, "urn:after")
    assert drain(url, MEMBER, copied)[0] == [("assert", "urn:after")]
    revoked_admission_ends_the_stream(url, cursor)


if __name__ == "__main__":
    os.umask(0o077)
    sys.argv[1:3] = [str(Path(arg).resolve(strict=True)) for arg in sys.argv[1:3]]
    with ExitStack() as stack:
        packet = Path.home() / "stream"
        packet.mkdir()
        os.chdir(packet)
        run(stack)
