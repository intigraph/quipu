"""Match set members by whole IRI when their names overlap.

One member IRI is a prefix of the next. An unrelated legacy graph extends the longest
member in one case and is a prefix of every member in the other. Cutover and reverse
must move exactly the members and leave that graph alone.
Run with: python3 -IB tests/pilot_reverse_iri_boundary.py QUIPU
"""

import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from pilot_reverse_partial_tail import current, isolated, load, observe
from pilot_set_reverse import ROOT, cli, cutover

# The first graph is the owner's anchor, so try the shortest and the longest there.
OVERLAPPING = ["urn:member:a", "urn:member:ab", "urn:member:ab/c"]
CASES = [
    ("shortest first", OVERLAPPING, "urn:member:ab/c-other"),
    ("longest first", OVERLAPPING[::-1], "urn:member:"),
    ("control", ["urn:member:x", "urn:other:y", "urn:third:z"], "urn:unrelated:w"),
]


def rows(store, graph):
    """Every row of one graph, with the transactions that wrote and retracted it."""
    return [row for row in store["facts"] if row[0] == graph]


def run(stack, name, graphs, sibling):
    for graph in (*graphs, sibling):
        load(graph)
    cli("graph", "create", graphs[0], "--db", "owner.db")
    members = sorted(graphs)
    facts = [(g, g, "urn:p", b"\x01fact") for g in members]  # Tag 1 is Value::Str.
    original = rows(observe("legacy"), sibling)
    assert len(original) == 1 and not observe("owner")["facts"]

    *_, records, seals, reverse = cutover(stack, graphs)
    evidence = {}
    for record in records[1:]:
        evidence.setdefault(record["step"], []).append(record["member_graph_iri"])
    assert set(evidence) == {"Admitted", "Fenced", "Forwarded", "Published"}
    assert all(sorted(found) == members for found in evidence.values()), evidence
    live = json.loads(Path("live").read_bytes())
    assert [sorted(s["graphs"]) for s in live["sets"]] == [members]
    assert live["legacy"]["graphs"] == [ROOT]
    legacy, owner = observe("legacy"), observe("owner")
    assert sorted(legacy["fences"]) == members
    assert current(owner) == facts
    assert rows(legacy, sibling) == original

    for mode, state in (([], "planned"), (["--execute"], "lifted")):
        report = cli(*reverse, *mode)["reverse"]
        assert report["catalog_published"] == bool(mode)
        assert len(report["members"]) == len(members)
        assert {m["graph"]: m["multiset_sha256"] for m in report["members"]} == seals
        assert all(m["owner_facts"] == 1 and m["state"] == state for m in report["members"])
        assert observe("owner") == owner
        if not mode:
            assert observe("legacy") == legacy
            assert json.loads(Path("live").read_bytes()) == live
    returned = json.loads(Path("live").read_bytes())
    assert returned["sets"] == [] and returned["legacy"]["graphs"] == [ROOT, *graphs]
    after = observe("legacy")
    assert after["fences"] == [] and after["head"] > legacy["head"]
    assert rows(after, sibling) == original
    assert current(after) == sorted([*facts, (sibling, sibling, "urn:p", b"\x01fact")])
    return dict(case=name, members=members, unrelated=sibling,
                legacy_head=[legacy["head"], after["head"]])


if __name__ == "__main__":
    isolated(run, *CASES)
