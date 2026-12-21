"""Disposable single-owner episode and composed-read rehearsal."""

import hashlib
import os
import sqlite3
import sys
import time
import urllib.request
from contextlib import ExitStack, closing
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from pilot_set_reverse import ROOT, cli, cutover
from probe import Lab, READ_TOKEN, TOKEN

GRAPH = "urn:member:a"
NS = "https://example.org/"
SHAPE = f"""@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ex: <{NS}> .
ex:Required a sh:NodeShape ; sh:targetClass ex:Document ;
 sh:property [ sh:path ex:inCollection ; sh:class ex:Collection ] .
"""


def seed(db):
    cli("graph", "create", GRAPH, "--db", db)
    Path("root.ttl").write_text(f'<{NS}collection> <urn:mode> "public" .\n'
                                f'<{NS}foreign> a <{NS}Collection> .\n')
    cli("load", "root.ttl", "--db", db)
    Path("catalog.ttl").write_text(f'<{NS}collection> a <{NS}Collection> .\n'
                                  f'<{NS}doc> <urn:label> "pending" .\n')
    cli("load", "catalog.ttl", "--graph", GRAPH, "--db", db)


def provision():
    Path("rules.ttl").write_text(SHAPE)
    for db in ("legacy.db", "owner.db", "control.db"):
        cli("shapes", "load", "catalog", "rules.ttl", "--db", db)
        with closing(sqlite3.connect(f"file:{db}?mode=ro", uri=True)) as conn:
            assert conn.execute("SELECT name, turtle FROM shapes").fetchall() == [("catalog", SHAPE)]


def check_enrolled_registry(lab, url):
    # Keep the same connections open so data_version detects any external commit.
    with ExitStack() as stack:
        stores = [stack.enter_context(closing(sqlite3.connect(f"file:{db}?mode=ro", uri=True)))
                  for db in ("legacy.db", "owner.db")]

        def versions():
            return [db.execute("PRAGMA data_version").fetchone() for db in stores]

        before = versions()
        result = lab.http(url, "/shapes", dict(action="load", name="extra", turtle=SHAPE))
        assert result["status"] == 400 and "constraint failed" in result["body"]["error"], result
        assert versions() == before


def servers(lab, witness):
    root = lab.root
    now = int(time.time())
    lab.write(root / "grant.json", dict(
        version=1, id="urn:lab:grant", principal="urn:lab:reader", graphs=[GRAPH],
        operations=["query"], valid_from=now - 1, valid_until=now + 3600,
        max_offline_seconds=300, issuer="urn:lab:owner", revision=1, revoked=False))
    cli("pilot", "read-policy", "--file", str(root / "policy.db"), "--owner", "urn:lab:owner",
        "--grant-file", str(root / "grant.json"), "--source", "lab", "--execute")
    lab.write(root / "registry.json", {"version": 1, "credentials": []})
    lab.write(root / "crew.json", {"version": 1, "credentials": [{
        "credential_id": "lab-reader", "principal": "urn:lab:reader", "audience": "quipu",
        "token_sha256": hashlib.sha256(READ_TOKEN.encode()).hexdigest()}]})
    base = f"""[quipu]
base_ns = "{NS}"
[quipu.server]
auth_token = "{TOKEN}"
crew_credentials_file = "{root}/crew.json"
"""
    routed = base + f"""[quipu.graph_sets]
enabled = true
episodes = true
central_reads = true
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
"{GRAPH}" = "lineage/owner"
[quipu.graph_sets.reads]
policy_file = "{root}/policy.db"
owner = "urn:lab:owner"
registry_file = "{root}/registry.json"
timeout_secs = 10
concurrency = 1
runtime_mib = 16
view_mib = 16
query_mib = 64
max_response_mib = 1
"""
    return (lab.start("control-server", base, root / "control.db"),
            lab.start("routed-server", routed, root / "legacy.db"))


def exercise(lab, url, routed=False):
    def query(sparql):
        result = lab.http(url, "/query", {"query": sparql, "verbose": True})
        assert result["status"] == 200, result
        return result["body"]["rows"]

    def selected(pattern):
        return query(f"SELECT * FROM NAMED <{GRAPH}> WHERE {{ GRAPH <{GRAPH}> {{ {pattern} }} }}")

    assert selected('?doc <urn:label> "pending"') == [{"doc": NS + "doc"}]
    # The referenced collection already exists in the member.
    payload = dict(name="insert", graph=GRAPH, source="catalog:insert",
                   group_id="catalog",
                   nodes=[dict(name="doc", type="Document")],
                   edges=[dict(source="doc", target="collection", relation="inCollection")])
    if routed:
        # Legacy validation can consult ROOT. Routed validation must refuse
        # the same reference when the collection is absent from the member.
        bad = dict(payload, name="invalid", nodes=[dict(name="bad", type="Document")],
                   edges=[dict(source="bad", target="foreign", relation="inCollection")])
        refused = lab.http(url, "/episode", bad)
        assert refused["status"] >= 400 and refused["body"].get("violations"), refused
        assert not selected(f"<{NS}bad> ?p ?o")
    for expected in ("created", "unchanged"):
        response = lab.http(url, "/episode", payload)
        assert response["status"] == 200 and response["body"]["outcome"] == expected, response

    delete = f'DELETE DATA {{ GRAPH <{GRAPH}> {{ <{NS}doc> <urn:label> "pending" . }} }}'
    request = urllib.request.Request(url + "/update", delete.encode(), headers={
        "Content-Type": "application/sparql-update", "Authorization": "Bearer " + TOKEN})
    with urllib.request.urlopen(request, timeout=20) as response:
        assert response.status == 200
    assert not selected("?doc <urn:label> ?label")
    link = f"?doc <{NS}inCollection> ?collection"
    assert not query(f"SELECT * WHERE {{ {link} }}")
    rows = query(f"SELECT ?doc ?collection ?mode FROM <{ROOT}> FROM NAMED <{GRAPH}> WHERE {{ "
                 f"?collection <urn:mode> ?mode . GRAPH <{GRAPH}> {{ {link} }} }}")
    assert rows == [{"doc": NS + "doc", "collection": NS + "collection", "mode": "public"}], rows
    bounded = query(f"SELECT ?g ?doc ?collection FROM NAMED <{GRAPH}> WHERE {{ GRAPH ?g {{ {link} }} }}")
    assert bounded == [{"g": GRAPH, "doc": NS + "doc", "collection": NS + "collection"}], bounded
    # Named nodes and activity IRIs are deterministic. Only transaction time varies.
    facts = selected("?s ?p ?o")
    assert len(facts) == 11, facts
    times = [row for row in facts if row["p"] == "http://www.w3.org/ns/prov#generatedAtTime"]
    assert len(times) == 1 and times[0]["o"], times
    times[0]["o"] = "<transaction time>"
    return sorted(facts, key=lambda row: (row["s"], row["p"], row["o"]))


def run(stack):
    seed("legacy.db")
    seed("control.db")
    cli("graph", "create", GRAPH, "--db", "owner.db")
    cli("db", "respace", "--db", "owner.db", "--into", "3", "--out", "new.db")
    Path("new.db").replace("owner.db")
    _, _, witnesses, _, seals, reverse = cutover(stack, [GRAPH], after_adopt=provision)
    lab = Lab(Path.cwd(), Path(sys.argv[2]).parent, Path("requests.json"))
    try:
        control, routed = servers(lab, witnesses[1])
        expected = exercise(lab, control)
        check_enrolled_registry(lab, routed)
        assert exercise(lab, routed, routed=True) == expected
        unbounded = lab.http(routed, "/query", {"query": "SELECT ?g WHERE { GRAPH ?g { ?s ?p ?o } }"})
        assert unbounded["status"] == 400, unbounded
    finally:
        lab.close()

    preview = cli(*reverse)["reverse"]
    assert not preview["catalog_published"]
    member, = preview["members"]
    assert member["graph"] == GRAPH and member["multiset_sha256"] != seals[GRAPH]
    assert member["owner_facts"] > 2
    result = cli(*reverse, "--execute")["reverse"]
    assert result["catalog_published"] and result["members"] == [dict(member, state="lifted")]
    assert Path("live").read_bytes() == Path("next").read_bytes()


if __name__ == "__main__":
    os.umask(0o077)
    sys.argv[1:3] = [str(Path(arg).resolve()) for arg in sys.argv[1:3]]
    with ExitStack() as stack:
        tmp = Path.home() / "round-trip"
        tmp.mkdir()
        os.chdir(tmp)
        run(stack)
