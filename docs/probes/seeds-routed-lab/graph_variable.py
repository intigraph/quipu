#!/usr/bin/env python3
"""Compare `GRAPH ?g` on one store and on a split store, then the Seeds inbox.

Both arms hold the same synthetic messages. The split arm keeps this week's
message window in the owner file and last week's in the legacy file. Every
request and client command is recorded whole. The run passes only when the
known message IDs come back, so HTTP 200 with no rows is a failure."""

import argparse
from datetime import datetime, timedelta, timezone
import json
from pathlib import Path
import re
import tempfile
import urllib.request

import probe
from probe import GRAPH, Lab, Witness, prepare

SCHEMA = "https://schema.org/"
READER = "lab-reader"


def window(day):
    year, week, _ = day.isocalendar()
    return f"{GRAPH}/messages/{year}-W{week:02}"


def pairs(owned, central, owned_empty, central_empty, ids):
    """(name, query, expected (graph, message) rows or a refusal status)."""
    here = [(owned, ids["owned-1"]), (owned, ids["owned-2"])]
    there = [(central, ids["central-1"])]
    message = f"?m a <{SCHEMA}Message>"

    def query(values, dataset=()):
        named = " ".join(f"FROM NAMED <{g}>" for g in dataset)
        listed = " ".join(f"<{g}>" for g in values)
        return f"SELECT ?g ?m {named} WHERE {{ VALUES ?g {{ {listed} }} GRAPH ?g {{ {message} }} }}"

    for name, graphs, rows in (
            ("owned", [owned], here), ("central", [central], there),
            ("both", [owned, central], here + there),
            ("owned_empty", [owned_empty], []), ("central_empty", [central_empty], []),
            ("all", [owned, central, owned_empty, central_empty], here + there)):
        yield "values_" + name, query(graphs), rows
        yield "values_from_named_" + name, query(graphs, graphs), rows
    for name, graph, rows in (("owned", owned, here), ("central", central, there),
                              ("owned_empty", owned_empty, []), ("central_empty", central_empty, [])):
        yield ("fixed_" + name, f"SELECT ?g ?m WHERE {{ GRAPH <{graph}> {{ {message} }} "
               f"BIND(<{graph}> AS ?g) }}", rows)
    everything = [owned, central, owned_empty, central_empty]
    named = " ".join(f"FROM NAMED <{g}>" for g in everything)
    yield "variable_from_named", f"SELECT ?g ?m {named} WHERE {{ GRAPH ?g {{ {message} }} }}", here + there
    # Only the split arm refuses: one store can enumerate its own graphs.
    yield "variable_unbounded", f"SELECT ?g ?m WHERE {{ GRAPH ?g {{ {message} }} }}", 400


def compare(lab, servers, cases):
    checks = lab.result["pairs"] = []
    for name, query, expected in cases:
        rows = [lab.http(url, "/query", {"query": query}) for url in servers]
        want = expected if isinstance(expected, int) else sorted(map(list, expected))
        found = [sorted([r["g"], r["m"].rsplit("/", 1)[-1]] for r in row["body"].get("rows", []))
                 for row in rows]
        single = rows[0]["status"] == 200 and (isinstance(want, int) or found[0] == want)
        split = (rows[1]["status"] == want and "error" in rows[1]["body"] if isinstance(want, int)
                 else rows[1]["status"] == 200 and found[1] == want)
        checks.append({"name": name, "query": query, "expected": expected,
                       "single": {k: rows[0][k] for k in ("status", "body")},
                       "split": {k: rows[1][k] for k in ("status", "body")},
                       "single_pass": single, "split_pass": split})
    row = lab.http(servers[1], "/query", {"query": cases[0][1]}, authenticated=False)
    checks.append({"name": "no_authority", "query": cases[0][1], "expected": 403,
                   "split": {k: row[k] for k in ("status", "body")}, "single_pass": True,
                   "split_pass": row["status"] == 403 and "error" in row["body"]})


def update(lab, url, text):
    """`/update` takes SPARQL text, unlike the JSON endpoints of `Lab.http`."""
    request = urllib.request.Request(url + "/update", text.encode(), {
        "Content-Type": "application/sparql-update", "Authorization": "Bearer " + probe.TOKEN})
    with urllib.request.urlopen(request, timeout=60) as response:
        lab.result.setdefault("updates", []).append(
            {"update": text, "status": response.status, "body": response.read().decode()})


def seed(lab, servers, central, sent_at):
    """Send two messages with the client; write one into last week's window."""
    ids = {"central-1": "msg-00000000000000000001"}
    subject = f"https://seeds.local/message/{ids['central-1']}"
    facts = " ; ".join((
        f"a <{SCHEMA}Message>", f'<{SCHEMA}identifier> "{ids["central-1"]}"',
        '<http://www.w3.org/2000/01/rdf-schema#label> "Synthetic central-1"',
        f'<{SCHEMA}text> "Synthetic central-1"',
        f"<{SCHEMA}recipient> <https://seeds.local/principal/{READER}>",
        f"<{SCHEMA}sender> <https://seeds.local/principal/lab>",
        '<https://seeds.local/ontology/messageKind> "note"',
        f'<{SCHEMA}dateSent> "{sent_at}"^^<http://www.w3.org/2001/XMLSchema#dateTime>'))
    sends = lab.result["sends"] = []
    for url in servers:
        for key in ("owned-1", "owned-2"):
            reply = lab.sd(url, "msg", "send", "--to", READER, "--key", key,
                           "Synthetic " + key, check=False)
            sends.append({"key": key, "exit": reply.returncode, "output": json.loads(reply.stdout)})
            # A key fixes the message ID. The split arm's receipt read is
            # refused (see `refused`), so its message is proved by the listing.
            if url == servers[0]:
                ids[key] = sends[-1]["output"]["id"]
        update(lab, url, f"INSERT DATA {{ GRAPH <{central}> {{ <{subject}> {facts} }} }}")
    lab.result["message_ids"] = ids
    return ids


def inbox(lab, servers, ids):
    checks = lab.result["inbox"] = []
    live = sorted(ids.values())
    for name, args, expected in (
            ("list", ["msg", "list", "--to", READER], live),
            ("list_unread", ["msg", "list", "--unread", "--to", READER], live),
            # Three windows: the client probes them with VALUES + GRAPH ?window.
            ("list_unread_no_ttl", ["msg", "list", "--unread", "--to", READER, "--ttl", "0", "--weeks", "3"], live),
            ("list_everyone", ["msg", "list"], live),
            ("inbox", ["msg", "inbox", "--to", READER], live),
            ("count", ["msg", "count", "--to", READER], len(live)),
            ("nobody", ["msg", "list", "--to", "lab-nobody"], [])):
        row = {"name": name, "expected": expected}
        for arm, url in zip(("single", "split"), servers):
            reply = lab.sd(url, *args, check=False)
            try:
                value = json.loads(reply.stdout)
            except ValueError:
                value = None
            row[arm] = {"exit": reply.returncode, "ids": message_ids(value), "output": value}
            found = value.get("count") if name == "count" and isinstance(value, dict) else row[arm]["ids"]
            row[arm + "_pass"] = reply.returncode == 0 and found == expected
        checks.append(row)


def refused(lab):
    """Client reads whose graph comes from data: refused with the reason.

    `sd msg send` checks its own delivery with such a read, so on the split
    arm it writes the message and then reports that it cannot confirm it."""
    sends = lab.result["sends"]
    lab.result["refused"] = [{
        "name": "send_receipt", "single_pass": all(s["exit"] == 0 for s in sends[:2]),
        "split_pass": all(s["exit"] == 8 and "GRAPH ?g would omit graphs" in s["output"]["error"]["message"]
                          for s in sends[2:])}]


def message_ids(value):
    """Every message ID in a client answer, whatever its envelope."""
    found = set()
    pending = [value]
    while pending:
        node = pending.pop()
        if isinstance(node, dict):
            if str(node.get("id", "")).startswith("msg-"):
                found.add(node["id"])
            pending.extend(node.values())
        elif isinstance(node, list):
            pending.extend(node)
    return sorted(found)


def mask_digests(path):
    """Mask file digests in command output; they identify only scratch files."""
    path.write_text(re.sub(r"\b[0-9a-f]{64}\b", "$SHA256", path.read_text()))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binaries", type=Path, required=True)
    parser.add_argument("--seeds-client", type=Path, required=True)
    parser.add_argument("--quipu-sha", required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    now = datetime.now(timezone.utc)
    # Last Sunday is always in last week's window and inside the 7-day default.
    sunday = (now - timedelta(days=now.isoweekday())).replace(hour=23, minute=0, second=0, microsecond=0)
    owned, central = window(now), window(sunday)
    central_empty, owned_empty = window(sunday - timedelta(days=7)), GRAPH + "#lab-empty"
    # A send writes the window, its provenance graph and the bindings together.
    probe.GRAPHS.extend([owned, owned + "#seeds-provenance", GRAPH + "/message-bindings", owned_empty])
    with tempfile.TemporaryDirectory(prefix="graph-variable-") as scratch:
        root = Path(scratch)
        lab = Lab(root, args.binaries.resolve(), args.output.resolve(), args.seeds_client.resolve())
        witness = Witness(root)
        try:
            lab.result.update(quipu_sha=args.quipu_sha,
                              seeds=json.loads(lab.run([lab.client, "version", "--json"]).stdout),
                              graphs={"owned": owned, "central": central, "owned_empty": owned_empty,
                                      "central_empty": central_empty})
            servers = prepare(lab, witness, central=(central, central_empty))
            lab.result["server_versions"] = [
                json.load(urllib.request.urlopen(url + "/version", timeout=10)) for url in servers]
            ids = seed(lab, servers, central, sunday.strftime("%Y-%m-%dT%H:%M:%SZ"))
            compare(lab, servers, list(pairs(owned, central, owned_empty, central_empty, ids)))
            inbox(lab, servers, ids)
            refused(lab)
            failed = [row["name"] for kind in ("pairs", "inbox", "refused") for row in lab.result[kind]
                      if not (row["single_pass"] and row["split_pass"])]
            lab.result.update(failed=failed, status="FAIL" if failed else "PASS")
        except Exception as error:
            lab.result.update(status="BLOCKED", reason=str(error))
        finally:
            lab.close()
            witness.close()
            mask_digests(args.output)
        print(lab.result["status"], lab.result.get("reason", ""), " ".join(lab.result.get("failed", [])))
        return int(lab.result["status"] != "PASS")


if __name__ == "__main__":
    raise SystemExit(main())
