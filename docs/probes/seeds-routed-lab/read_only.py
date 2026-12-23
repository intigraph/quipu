#!/usr/bin/env python3
"""Prove that no named read-only credential can write, on two live servers.

`central` is a split server: its board graphs live in an owner file and are read
through the composed path. `owner` is a separate writable server holding the
board graphs itself, with `read_auth = "bearer"`. Each kind of caller has its own
read-only credential on each server. Every registered route is tried with every
credential and the store files are compared around each attempt.

The route list comes from the router, not from this file: a registered route
with no entry in `read-only-routes.json` fails the run."""

import argparse
from contextlib import closing
import hashlib
import http.client
import json
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
import tempfile
import time
import urllib.parse

import probe
from probe import GRAPH, TOKEN, Lab, prepare, registry
from witness import Witness

HERE = Path(__file__).resolve().parent
SOURCE = HERE.parents[2]
ROOT = "urn:quipu:graph:root"
DECISIONS, RECORDS, PRIVATE = "urn:lab:decisions", "urn:lab:records", "urn:lab:private"
CENTRAL = [DECISIONS, RECORDS, PRIVATE]
EPHEMERAL, ARCHIVE, OPERATIONS = (GRAPH + s for s in ("#ephemeral", "#archive", "#operations-log"))
GRAPHS = [GRAPH, EPHEMERAL, ARCHIVE, OPERATIONS, *(
    GRAPH + s for s in ("#provenance", "#operations-log-archive", "#operations-log-ephemeral"))]
OWNER_FILE = "board"
OWNER_TOKEN = "FAKE_WRITE_owner_lab_only"
UNKNOWN_TOKEN = "FAKE_unknown_lab_only"
# Two workers write to the store on their own: vector retention soon after each
# start, and webhook delivery, which records its attempts. Both are off, so every
# change comes from a request. Without its signing key, delivery does not start.
QUIET = ("[quipu.embedding]\nsuperseded_retention_days = 0\n"
         '[quipu.events]\npush_signing_key_file = "/nonexistent/lab-has-no-key"\n')
SETTINGS = '[quipu]\nbase_ns = "https://example.org/lab/"\n' + QUIET
REASON = "missing_or_invalid_bearer_token"

# caller kind -> (board graphs it is granted, other central graphs it reads)
KINDS = {
    "deploy-gate": ([GRAPH], []),
    "alarm-scheduler": ([GRAPH, OPERATIONS], []),
    "crew-session": ([GRAPH, EPHEMERAL], []),
    "job-sandbox": ([GRAPH, EPHEMERAL], []),
    "rank-reader": ([GRAPH, EPHEMERAL], [ROOT]),
    "escalation-poller": ([GRAPH, EPHEMERAL], []),
    "metrics-exporter": ([GRAPH, EPHEMERAL, ARCHIVE], []),
    "choice-service": ([GRAPH], []),
    "browser-adapter": ([GRAPH, EPHEMERAL], [ROOT, DECISIONS]),
    "deck-adapter": ([GRAPH], [DECISIONS]),
    "search-indexer": ([GRAPH], []),
    "record-reconciler": ([GRAPH], [ROOT, RECORDS]),
    "shape-checker": ([GRAPH], []),
    "history-runner": ([GRAPH, ARCHIVE, OPERATIONS], []),
    "workflow-worker": ([GRAPH], []),
    "tool-client": ([GRAPH], []),
}


def registered():
    """`METHOD /path` for every route, and the subset the server calls a write.

    `http-methods.json` is held equal to the router source by a library test."""
    methods = json.loads((SOURCE / "src/read_authorization/http-methods.json").read_text())
    source = (SOURCE / "src/http_auth.rs").read_text()
    block = source[source.index("pub const WRITE_ENDPOINTS"):]
    paths = set(re.findall(r'^\s*"(/[^"]*)"', block[:block.index("\n];")], re.M))
    routes = {f"{method.upper()} {path}" for path, names in methods.items() for method in names}
    writes = {route for route in routes if route.split()[1] in paths
              or route in ("PUT /rdf-graph-store", "POST /rdf-graph-store", "DELETE /rdf-graph-store")}
    return routes, writes


def coverage(table):
    """Every difference between the router and the route table."""
    routes, writes = registered()
    return ([f"{r}: registered write has no matrix entry" for r in sorted(writes - table["writes"].keys())]
            + [f"{r}: registered read has no matrix entry" for r in sorted(routes - writes - table["reads"].keys())]
            + [f"{r}: matrix entry is not a registered write" for r in sorted(table["writes"].keys() - writes)]
            + [f"{r}: matrix entry is not a registered read" for r in sorted(table["reads"].keys() - (routes - writes))])


def send(url, route, token, entry=None, path=None, headers=None):
    """One request. A stream is judged by its headers; its body is not read."""
    entry = entry or {}
    method, target = route.split(" ", 1)
    target = (path or target).replace("{iri}", urllib.parse.quote("urn:lab:item", safe=""))
    if entry.get("query"):
        target += "?" + entry["query"]
    body = entry.get("body")
    if body is not None and not isinstance(body, str):
        body = json.dumps(body)
    sent = {"Content-Type": entry.get("type", "application/json"), **(headers or {})}
    if token:
        sent["Authorization"] = "Bearer " + token
    connection = http.client.HTTPConnection(urllib.parse.urlsplit(url).netloc, timeout=60)
    with closing(connection):
        connection.request(method, target, None if body is None else body.encode(), sent)
        response = connection.getresponse()
        if response.headers.get("Content-Type", "").startswith("text/event-stream"):
            if not route.endswith("/mcp"):
                return response.status, {}
            # An MCP reply is one event on a stream that then ends.
            events = response.read().decode().splitlines()
            return response.status, json.loads(next(e[5:] for e in events if e.startswith("data:") and e[5:].strip()))
        raw = response.read().decode(errors="replace")
    try:
        return response.status, json.loads(raw)
    except ValueError:
        return response.status, raw


def bundle(lab):
    """A real share of one fact, so that an ordinary writer can import it."""
    lab.write(lab.root / "shared.ttl", '<urn:lab:shared> <urn:lab:label> "shared" .\n')
    lab.qp("knot", lab.root / "shared.ttl", "--db", lab.root / "shared.db")
    lab.qp("share", "--db", lab.root / "shared.db", "--destination", "internal", "--no-shapes",
           "--output", lab.root / "share")
    return {name: (lab.root / "share" / name).read_text() for name in ("manifest.json", "export.nt", "shapes.ttl")}


def concrete(table, store_id, share):
    """The table with this server's own store identity and a real share in it."""
    manifest = json.loads(share["manifest.json"])
    text = json.dumps(table).replace('"$STORE"', json.dumps(store_id))
    text = text.replace('"$SHARE_ID"', json.dumps(manifest["share_id"]))
    table = json.loads(text)
    for entry in (table["writes"]["POST /import"], {"body": table["tools"]["quipu_import"]}):
        entry["body"].update(manifest=manifest, export_ntriples=share["export.nt"],
                             shapes_turtle=share["shapes.ttl"])
    return table


class Files:
    """The store files behind one server, opened read-only beside it."""

    def __init__(self, *paths):
        self.open = [(path.name, sqlite3.connect(f"file:{path}?mode=ro", uri=True)) for path in paths]
        self.versions = self.seen()
        self.content = self.digest()

    def seen(self):
        return [db.execute("PRAGMA data_version").fetchone()[0] for _, db in self.open]

    def digest(self):
        """Row count and content hash of every table, and the newest transaction."""
        content = {}
        for name, db in self.open:
            tables = [t for (t,) in db.execute("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")]
            for table in tables:
                rows = sorted(map(repr, db.execute(f'SELECT * FROM "{table}"')))
                content[f"{name}:{table}"] = (len(rows), hashlib.sha256("\n".join(rows).encode()).hexdigest())
        return content

    def rows(self):
        return sum(count for count, _ in self.content.values())

    def changed(self):
        """Tables that differ since the last call. A commit always moves data_version."""
        versions = self.seen()
        if versions == self.versions:
            return []
        self.versions, before, self.content = versions, self.content, self.digest()
        return sorted(k for k in before.keys() | self.content.keys() if before.get(k) != self.content.get(k))


class Matrix:
    def __init__(self, table):
        self.tables, self.failures = {"central": table, "owner": table}, []
        self.routes = {"central": {}, "owner": {}}
        self.controls = []

    def check(self, ok, message):
        if not ok:
            self.failures.append(message)
            print("FAIL", message, file=sys.stderr)
        return ok

    def control(self, name, server, got, want, extra=True):
        self.check(got == want and extra, f"{server} {name}: got {got}, want {want}, rows/reason ok={extra}")
        self.controls.append({"server": server, "control": name, "status": got})

    def refused(self, server, url, files, kind, token):
        """Every write route, then every read route, with one read-only bearer."""
        for route, entry in self.tables[server]["writes"].items():
            status, body = send(url, route, token, entry)
            reason = body.get("reason") if isinstance(body, dict) else None
            changed = files.changed()
            # The pilot's own routes are not mounted here; the server has no such path.
            want = (404, None) if entry.get("unmounted") else (401, REASON)
            self.check((status, reason, changed) == (*want, []),
                       f"{server} {kind} {route}: {status} {reason} changed={changed}")
            row = self.routes[server].setdefault(route, {"route": route, "class": "write", "attempts": 0,
                                                         "status": status, "reason": reason, "unchanged": True})
            row["attempts"] += 1
            row["unchanged"] &= not changed
        for route, entry in self.tables[server]["reads"].items():
            status, _ = send(url, route, token, entry)
            changed = files.changed()
            self.check(not changed, f"{server} {kind} {route}: a read changed {changed}")
            row = self.routes[server].setdefault(route, {"route": route, "class": "read", "attempts": 0,
                                                         "status": status, "unchanged": True})
            row["attempts"] += 1
            row["unchanged"] &= not changed

    def respelled(self, server, url, files, token):
        """A write path spelled so that the classifier might miss it."""
        for route, entry in self.tables[server]["writes"].items():
            path = route.split()[1]
            for spelling in (path + "/", "/" + path, f"/%{ord(path[1]):02x}" + path[2:], path.upper()):
                status, _ = send(url, route, token, entry, spelling)
                changed = files.changed()
                self.check(status >= 400 and not changed,
                           f"{server} {route} as {spelling}: {status} changed={changed}")

    def tools(self, server, url, files, tokens):
        """The MCP endpoint reaches the same routes. Its tool list says which ones write."""
        def call(method, params, token):
            entry = {"body": {"jsonrpc": "2.0", "id": 1, "method": method, "params": params}}
            status, body = send(url, "POST /mcp", token, entry,
                                headers={"Accept": "application/json, text/event-stream"})
            return body
        listed = call("tools/list", {}, tokens[0])["result"]["tools"]
        writers = [t["name"] for t in listed if not t["annotations"]["readOnlyHint"]]
        self.check(len(writers) >= 20, f"{server} mcp: only {len(writers)} write tools listed")
        for name in writers:
            for token in tokens:
                reply = call("tools/call", {"name": name, "arguments": self.tables[server]["tools"].get(name, {})}, token)
                changed = files.changed()
                self.check(reply.get("result", {}).get("isError") is True and REASON in json.dumps(reply) and not changed,
                           f"{server} mcp {name}: {json.dumps(reply)[:300]} changed={changed}")
        return writers

    def writer(self, server, url, files, token):
        """The same requests with an ordinary writer, so a 401 above is the credential."""
        index = ("central", "owner").index(server)
        built = send(url, "GET /version", token)[1]["features"]
        for route, entry in self.tables[server]["writes"].items():
            status, body = send(url, route, token, entry)
            changed = files.changed()
            # A build without the route's feature refuses it to everyone who may write.
            want = entry["writer"][index] if built.get(entry.get("feature"), True) else 400
            self.check(status == want, f"{server} writer {route}: {status}, want {want}: {str(body)[:300]}")
            self.routes[server][route].update(writer_status=status, writer_changed_store=bool(changed))


def seed(url, token, graphs):
    for graph in graphs:
        fact = f'<urn:lab:item> <urn:lab:label> "{graph}"'
        update = f"INSERT DATA {{ {fact} }}" if graph == ROOT else f"INSERT DATA {{ GRAPH <{graph}> {{ {fact} }} }}"
        status, body = send(url, "POST /update", token, {"body": update, "type": "application/sparql-update"})
        if status != 200:
            raise RuntimeError(f"seed {graph}: {status} {body}")


def label(graph):
    return f"SELECT ?o FROM <{graph}> WHERE {{ <urn:lab:item> <urn:lab:label> ?o }}"


def holds(body, graph):
    """The seeded label came back, in either result format."""
    return isinstance(body, dict) and graph in json.dumps(body.get("rows", body.get("results")))


def owned(graphs, *also):
    selected = [*graphs, *also]
    values = " ".join(f"<{g}>" for g in selected)
    return {"body": {"graphs": selected, "query":
                     f"SELECT ?g ?o WHERE {{ VALUES ?g {{ {values} }} GRAPH ?g {{ <urn:lab:item> <urn:lab:label> ?o }} }}"}}


def reads(matrix, central, owner, tokens):
    """What each credential may read, and what is refused by name."""
    for kind, (board, extra) in KINDS.items():
        here, there = tokens["central"][kind], tokens["owner"][kind]
        for graph in (*board, *extra):
            status, body = send(central, "POST /query", here, {"body": {"query": label(graph)}})
            matrix.control(f"{kind} reads {graph}", "central", status, 200, holds(body, graph))
        status, body = send(central, "POST /graph-sets/query", here, owned(board))
        matrix.control(f"{kind} reads its granted set", "central", status, 200,
                       all(holds(body, graph) for graph in board))
        for graph in GRAPHS:
            if graph not in board:
                for name, entry in (("alone", owned([graph])), ("beside a granted graph", owned(board, graph))):
                    status, body = send(central, "POST /graph-sets/query", here, entry)
                    matrix.control(f"{kind} is refused {graph} {name}", "central", status, 403,
                                   body == {"error": "composed read denied"})
        for graph in board:
            status, body = send(owner, "POST /query", there, {"body": {"query": label(graph)}})
            matrix.control(f"{kind} reads {graph}", "owner", status, 200, holds(body, graph))


def limits(central, tokens):
    """Observed, not required: `read_only` refuses writes, it does not select graphs."""
    status, body = send(central, "POST /query", tokens["central"]["deploy-gate"], {"body": {"query": label(PRIVATE)}})
    beyond, board = send(central, "POST /query", tokens["central"]["deploy-gate"], {"body": {"query": label(ARCHIVE)}})
    return {"central_query_of_a_legacy_graph_outside_the_grant": {"status": status, "rows": holds(body, PRIVATE)},
            "central_query_of_a_board_graph_outside_the_grant": {"status": beyond, "rows": holds(board, ARCHIVE)}}


def strangers(matrix, name, central, owner, files, here, there):
    """Bearers each server does not know: revoked, unknown, or the other server's."""
    routed = {"body": {"query": label(GRAPH)}}
    for server, url, token in (("central", central, here), ("owner", owner, there)):
        for route, entry in matrix.tables[server]["writes"].items():
            if entry.get("unmounted"):
                continue
            status, body = send(url, route, token, entry)
            changed = files[server].changed()
            matrix.check((status, body.get("reason"), changed) == (401, REASON, []),
                         f"{server} {name} {route}: {status} {body} changed={changed}")
        matrix.control(f"{name} on every write route", server, status, 401)
    status, body = send(owner, "POST /query", there, routed)
    matrix.control(f"{name} reads the board", "owner", status, 401, body.get("reason") == REASON)
    # Composed reads refuse with 403, as documented, instead of the 401 of the auth layer.
    status, body = send(central, "POST /query", here, routed)
    matrix.control(f"{name} reads the board", "central", status, 403, not holds(body, GRAPH))
    status, body = send(central, "POST /graph-sets/query", here, owned([GRAPH]))
    matrix.control(f"{name} reads the board set", "central", status, 403, not holds(body, GRAPH))


def previous_release(matrix, lab, server, crew):
    """A release that predates `read_only`, given the same registry."""
    version = subprocess.run([server, "--version"], capture_output=True, text=True, check=True).stdout.splitlines()
    result = {"version": version[:2]}
    for name, extra in (("read_auth_bearer", 'read_auth = "bearer"\n'), ("read_auth_open", "")):
        directory = lab.root / ("previous-" + name)
        (directory / ".bobbin").mkdir(parents=True)
        config = directory / ".bobbin/config.toml"
        lab.write(config, f'[quipu.server]\nauth_token = "{OWNER_TOKEN}"\ncrew_credentials_file = "{crew}"\n{extra}'
                          + QUIET)
        store = directory / "store.db"
        checked = subprocess.run([server, "--check-config", str(config)], cwd=directory, env=lab.env,
                                 capture_output=True, text=True, timeout=60)
        address = "127.0.0.1:" + str(probe.port())
        with open(directory / "log", "w+") as log:
            process = subprocess.Popen([server, "--db", str(store), "--bind", address], cwd=directory,
                                       env=lab.env, stdout=log, stderr=log)
            lab.processes.append(process)
            started = False
            for _ in range(200):
                if process.poll() is not None:
                    break
                try:
                    started = send("http://" + address, "GET /health", None)[0] == 200
                except OSError:
                    pass
                if started:
                    break
                time.sleep(0.1)
            log.seek(0)
            said = [line.replace(str(lab.root), "$LAB") for line in log if "credential" in line]
        row = {"check_config_exit": checked.returncode, "started": started, "exit": process.poll(), "log": said}
        if started:
            files = Files(store)
            statuses = set()
            for route, entry in matrix.tables["owner"]["writes"].items():
                status, _ = send("http://" + address, route, "FAKE_READ_owner_deploy-gate", entry)
                statuses.add(status)
                matrix.check(not files.changed(), f"previous release {name} {route}: store changed")
            row["reader_write_statuses"] = sorted(statuses)
            process.terminate()
            process.wait(timeout=20)
        result[name] = row
    matrix.check(result["read_auth_bearer"]["started"] is False and result["read_auth_bearer"]["exit"] == 2,
                 f"previous release accepted the registry: {result}")
    # Without read_auth the release starts, but drops the registry: no entry is a writer.
    unsafe = [s for s in result["read_auth_open"].get("reader_write_statuses", []) if s < 400]
    matrix.check(not unsafe, f"previous release treated a reader as a writer: {result}")
    return result


def compact(value, depth=1):
    """JSON with one route or control on each line."""
    if depth > 3 or not isinstance(value, (dict, list)) or not value:
        return json.dumps(value)
    pad, last = " " * depth, " " * (depth - 1)
    if isinstance(value, list):
        return "[\n" + ",\n".join(pad + json.dumps(item) for item in value) + f"\n{last}]"
    return "{\n" + ",\n".join(f"{pad}{json.dumps(k)}: {compact(v, depth + 1)}" for k, v in value.items()) + f"\n{last}}}"


def stop(lab, process):
    process.terminate()
    process.wait(timeout=20)
    lab.processes.remove(process)


def run(args, matrix, root):
    lab = Lab(root, args.server.parent, root / "lab-log.json")
    lab.save = lambda: None
    lab.qp = lambda *rest: lab.run([args.quipu, *rest])
    witness = Witness(root)
    tokens = {server: {kind: f"FAKE_READ_{server}_{kind}" for kind in KINDS} for server in ("central", "owner")}
    # The writer control is an ordinary entry of the same registry: only `read_only` differs.
    writers = {server: f"FAKE_WRITE_{server}_named" for server in tokens}
    readers = {server: [{"id": kind, "token": tokens[server][kind], "graphs": KINDS[kind][0]} for kind in KINDS]
               + [{"id": "named-writer", "token": writers[server], "writer": True}] for server in tokens}
    try:
        _, central = prepare(lab, witness, central=CENTRAL, readers=readers["central"],
                             settings=SETTINGS, graphs=GRAPHS, owner_file=OWNER_FILE,
                             substring_index=False)  # no request here needs it
        owners = root / "owners"
        board = root / "board.db"
        for graph in GRAPHS:
            lab.qp("graph", "create", graph, "--db", board)
        crew = root / "board-readers.json"
        lab.write(crew, registry(readers["owner"], read_only=True))
        config = (f'[quipu.server]\nauth_token = "{OWNER_TOKEN}"\ncrew_credentials_file = "{crew}"\n'
                  'read_auth = "bearer"\n' + SETTINGS)
        owner = lab.start("owner", config, board)
        seed(central, TOKEN, [*GRAPHS, *CENTRAL, ROOT])
        seed(owner, OWNER_TOKEN, GRAPHS)
        files = {"central": Files(owners / "legacy.db", owners / f"{OWNER_FILE}.db", owners / "policy.db"),
                 "owner": Files(board)}
        servers = (("central", central, TOKEN), ("owner", owner, OWNER_TOKEN))
        share = bundle(lab)
        for server, url, token in servers:
            store_id = send(url, "GET /watermark", token)[1]["store_id"]
            matrix.tables[server] = concrete(matrix.tables[server], store_id, share)
        before = {s: (send(url, "GET /watermark", token)[1], files[s].rows()) for s, url, token in servers}

        for server, url, _ in servers:
            for kind, token in tokens[server].items():
                matrix.refused(server, url, files[server], kind, token)
            matrix.respelled(server, url, files[server], tokens[server]["crew-session"])
            matrix.write_tools = matrix.tools(server, url, files[server], list(tokens[server].values()))
        reads(matrix, central, owner, tokens)
        matrix.limits = limits(central, tokens)
        strangers(matrix, "unknown token", central, owner, files, UNKNOWN_TOKEN, UNKNOWN_TOKEN)
        strangers(matrix, "other server's reader", central, owner, files,
                  tokens["owner"]["crew-session"], tokens["central"]["crew-session"])

        matrix.store = {}
        for server, url, token in servers:
            after = send(url, "GET /watermark", token)[1], files[server].rows()
            matrix.check(before[server] == after, f"{server} watermark or rows: {before[server]} -> {after}")
            matrix.store[server] = {"watermark_tx": [before[server][0]["watermark_tx"], after[0]["watermark_tx"]],
                                    "rows": [before[server][1], after[1]]}
        for server, url, _ in servers:
            matrix.writer(server, url, files[server], writers[server])

        # Revoke one reader: composed reads drop it at once, the rest at the restart.
        gone = "crew-session"
        for path, group, flag in ((owners / "crew.json", "central", True), (owners / "registry.json", "central", False),
                                  (crew, "owner", True)):
            lab.write(path, registry([r for r in readers[group] if r["id"] != gone], read_only=flag))
        status, body = send(central, "POST /query", tokens["central"][gone], {"body": {"query": label(GRAPH)}})
        matrix.control("revoked reader before the restart", "central", status, 403, not holds(body, GRAPH))
        stop(lab, lab.processes[-1])
        stop(lab, lab.processes[-1])
        central = lab.start("central-restarted", (root / "routed/.bobbin/config.toml").read_text(), owners / "legacy.db")
        owner = lab.start("owner-restarted", config, board)
        for each in files.values():
            each.changed()
        strangers(matrix, "revoked token", central, owner, files, tokens["central"][gone], tokens["owner"][gone])
        kept = "job-sandbox"
        status, body = send(central, "POST /query", tokens["central"][kept], {"body": {"query": label(GRAPH)}})
        matrix.control("reader kept after a revocation", "central", status, 200, holds(body, GRAPH))
        status, body = send(owner, "POST /query", tokens["owner"][kept], {"body": {"query": label(GRAPH)}})
        matrix.control("reader kept after a revocation", "owner", status, 200, holds(body, GRAPH))
        if args.previous_server:
            matrix.previous = previous_release(matrix, lab, str(args.previous_server.resolve()), crew)
    finally:
        lab.close()
        witness.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--quipu", type=Path, required=True)
    parser.add_argument("--server", type=Path, required=True)
    parser.add_argument("--previous-server", type=Path, help="quipu-server of a release without read_only")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    args.quipu, args.server = args.quipu.resolve(), args.server.resolve()
    table = json.loads((HERE / "read-only-routes.json").read_text())
    missing = coverage(table)
    if missing:
        print("\n".join(missing), file=sys.stderr)
        return 1
    matrix = Matrix(table)
    with tempfile.TemporaryDirectory(prefix="read-only-lab-") as scratch:
        run(args, matrix, Path(scratch))
    version = subprocess.run([args.server, "--version"], capture_output=True, text=True, check=True).stdout
    report = {"status": "FAIL" if matrix.failures else "PASS", "server": version.splitlines()[:3],
              "readers": sorted(KINDS), "store": matrix.store, "write_tools": matrix.write_tools,
              "routes": {s: list(rows.values()) for s, rows in matrix.routes.items()},
              "controls": matrix.controls, "limits": matrix.limits, "failures": matrix.failures}
    if args.previous_server:
        report["previous_release"] = matrix.previous
    args.output.write_text(compact(report) + "\n")
    print(report["status"], f"{len(KINDS)} readers,", f"{len(table['writes'])} write routes,",
          f"{len(table['reads'])} read routes,", f"{len(matrix.controls)} controls")
    return 1 if matrix.failures else 0


if __name__ == "__main__":
    raise SystemExit(main())
