#!/usr/bin/env python3
"""Disposable Seeds routing qualification. Never accepts an external URL."""

import argparse
import hashlib
from contextlib import closing
import json
import os
from pathlib import Path
import socket
import sqlite3
import subprocess
import tempfile
import time
import urllib.error
import urllib.request

from witness import Witness
from matrix import matrix

GRAPH = "https://example.org/project/lab"
GRAPHS = [GRAPH + suffix for suffix in (
    "", "#seeds-ephemeral", "#seeds-provenance", "#seeds-archive",
    "#operations-log", "#operations-log-seeds-archive", "#operations-log-seeds-ephemeral")]
TOKEN = "FAKE_WRITE_disposable_lab_only"
READ_TOKEN = "FAKE_READ_disposable_lab_only"


def port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


class Lab:
    graph = GRAPH
    def __init__(self, root, binaries, output, client="sd"):
        self.root, self.binaries, self.output = root, binaries, output
        self.client = str(client)
        self.env = {key: value for key, value in os.environ.items()
                    if not key.startswith(("SEEDS_", "QUIPU_", "XDG_", "BR_"))}
        self.env.update(HOME=str(root), XDG_CONFIG_HOME=str(root / "config"),
                        XDG_STATE_HOME=str(root / "state"))
        self.processes, self.logs = [], []
        self.result = {"status": "RUNNING", "commands": [], "requests": [],
                       "timings": {"legacy": [], "routed": []}}

    def save(self):
        self.output.write_text(json.dumps(self.result, indent=2) + "\n")

    def run(self, args, cwd=None, check=True, env=None):
        start = time.monotonic()
        completed = subprocess.run([str(arg) for arg in args], env=env or self.env,
                                   cwd=cwd or self.root, capture_output=True,
                                   text=True, timeout=900)
        record = {"argv": [str(arg).replace(str(self.root), "$LAB").replace(str(self.binaries), "$BIN") for arg in args],
                  "exit": completed.returncode, "seconds": time.monotonic() - start,
                  "stdout": completed.stdout.replace(str(self.root), "$LAB"),
                  "stderr": completed.stderr.replace(str(self.root), "$LAB")}
        self.result["commands"].append(record)
        self.save()
        if check and completed.returncode:
            raise RuntimeError(f"command failed: {record}")
        return completed

    def qp(self, *args):
        return self.run([self.binaries / "quipu", *args])

    def write(self, path, value):
        path.write_text(value if isinstance(value, str) else json.dumps(value))
        path.chmod(0o600)

    def http(self, url, endpoint, body, authenticated=True, extra_headers=None):
        headers = {"Content-Type": "application/json"}
        headers.update(extra_headers or {})
        if authenticated:
            headers["Authorization"] = "Bearer " + (READ_TOKEN if endpoint == "/query" else TOKEN)
        request = urllib.request.Request(url + endpoint, json.dumps(body).encode(), headers)
        start = time.monotonic()
        try:
            response = urllib.request.urlopen(request, timeout=60)
        except urllib.error.HTTPError as error:
            response = error
        with response:
            data = json.loads(response.read())
            record = {"endpoint": endpoint, "input": body, "status": response.status,
                      "body": data, "seconds": time.monotonic() - start,
                      "request_headers": extra_headers or {},
                      "substring_index": response.headers.get("X-Quipu-Substring-Index")}
        self.result["requests"].append(record)
        self.save()
        return record

    def start(self, name, config, db):
        directory = self.root / name
        (directory / ".bobbin").mkdir(parents=True)
        self.write(directory / ".bobbin/config.toml", config)
        address = "127.0.0.1:" + str(port())
        log = open(directory / "server.log", "w+")
        self.logs.append(log)
        process = subprocess.Popen([str(self.binaries / "quipu-server"), "--db", str(db),
                                    "--bind", address], cwd=directory, env=self.env,
                                   stdout=log, stderr=log)
        self.processes.append(process)
        url = "http://" + address
        for _ in range(100):
            if process.poll() is not None:
                log.seek(0)
                raise RuntimeError("startup refused: " + log.read())
            try:
                with urllib.request.urlopen(url + "/health", timeout=1) as response:
                    if response.status == 200:
                        return url
            except (OSError, urllib.error.URLError):
                time.sleep(0.1)
        raise RuntimeError("startup deadline exceeded")

    def sd(self, url, *args, check=True):
        return self.run([self.client, "--quipu", url, "--graph", GRAPH, "--actor", "lab",
                         "--json", *args], check=check)

    def close(self):
        for process in self.processes:
            process.terminate()
        for process in self.processes:
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
        for log in self.logs:
            log.seek(0)
            self.result.setdefault("startup_evidence", []).extend(
                line for line in log.read().splitlines() if line.startswith("graph sets ENABLED:"))
            log.close()
        self.save()


def pins(database):
    with closing(sqlite3.connect(f"file:{database}?mode=ro", uri=True)) as connection:
        store = connection.execute("SELECT store_id FROM store_identity WHERE id=1").fetchone()[0]
        epoch = connection.execute("SELECT epoch FROM log_epoch WHERE id=1").fetchone()[0]
    return store, epoch


def principal(reader):
    return "urn:lab:reader" if reader["id"] == "lab-reader" else "urn:lab:reader:" + reader["id"]


def registry(readers, read_only=False):
    return {"version": 1, "credentials": [{
        "credential_id": reader["id"], "principal": principal(reader), "audience": "quipu",
        "token_sha256": hashlib.sha256(reader["token"].encode()).hexdigest(),
        **({"read_only": True} if read_only and not reader.get("writer") else {})} for reader in readers]}


def prepare(lab, witness, *, owner_history=False, central=(), readers=None, settings="",
            graphs=GRAPHS, owner_file="seeds", substring_index=True):
    """Start both arms. `central` graphs stay in the legacy file as set members.

    `readers` replaces the one lab reader with read-only credentials, each a
    dict of `id`, `token` and the owner `graphs` it is granted. An entry with
    `writer` set is an ordinary named credential instead, with no grant.
    `settings` is appended to both server configurations. `graphs` are the
    graphs routed to the owner store, which is named `owner_file`.
    `substring_index` builds that index in each store. The CLI refuses to build
    it during UTC minutes 10 to 20, so a caller that does not search passes False."""
    root = lab.root
    owners = root / "owners"
    owners.mkdir(mode=0o700)
    for name in ("legacy", "control", owner_file):
        db = owners / (name + ".db")
        source = root / "unspaced.db" if name == owner_file else db
        for graph in [*graphs, *(() if name == owner_file else central)]:
            lab.qp("graph", "create", graph, "--db", source)
        if name == owner_file:
            lab.qp("db", "respace", "--db", source, "--into", "3", "--out", db)
        lab.qp("store", "adopt", "--db", db)
        if substring_index:
            lab.qp("search-index", "backfill", "--kind", "substring", "--batch-size", "10000", "--db", db)
    legacy, legacy_epoch = pins(owners / "legacy.db")
    owner, owner_epoch = pins(owners / f"{owner_file}.db")
    route = {"graph": GRAPH, "file_id": owner_file, "store_id": owner,
             "log_epoch": owner_epoch, "generation": 1, "policy": "lab-v1"}
    catalog = {"version": 1, "revision": 1, "legacy_store_id": legacy, "max_graphs": 16,
               "budget": {"max_owners": 1, "queued_per_owner": 32, "readers_per_owner": 4,
                          "max_queued": 32, "max_connections": 6},
               "sets": [{"owner": route, "graphs": graphs}],
               "legacy": {"participant": {"graph": "urn:quipu:graph:root", "file_id": "legacy",
                                           "store_id": legacy, "log_epoch": legacy_epoch,
                                           "generation": 1, "policy": "lab-v1"},
                          "graphs": ["urn:quipu:graph:root", *central]}}
    lab.write(owners / "catalog.json", catalog)
    lab.write(owners / "credentials.json", {
        "access_key_id": "AKIAIOSFODNN7EXAMPLE",
        "secret_access_key": "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"})
    common = (f'root = "{owners}"\ninstalled_policy = "lab-v1"\nmemory_mib = 1024\n'
              f'inventory = "{owners}/{owner_file}.inventory"\nprofile = "lab"\n'
              f'endpoint = "{witness.endpoint}"\nbucket = "witness"\nregion = "us-east-1"\n'
              f'timeout_secs = 5\nwitness_ca_file = "{witness.der}"\n'
              f'credentials_file = "{owners}/credentials.json"\ncatalog_file = "{owners}/catalog.json"\n')
    lab.write(owners / "enroll.toml", f'enabled = true\ngraph = "{GRAPH}"\nprefix = "lineage/{owner_file}"\n' + common)
    lab.qp("pilot", "enroll", "--db", owners / f"{owner_file}.db", "--journal", owners / f"{owner_file}.journal",
           "--unit", "full-store", "--principal", "urn:lab:owner", "--witness-config",
           owners / "enroll.toml", "--execute")
    for graph in graphs:
        lab.qp("pilot", "fence", "--db", owners / "legacy.db", "--graph", graph,
               "--revision", "1", "--generation", "1", "--execute")
    now = int(time.time())
    granted = readers or [{"id": "lab-reader", "token": READ_TOKEN, "graphs": graphs}]
    for reader in granted:
        if reader.get("writer"):
            continue
        name = "grant" if readers is None else "grant-" + reader["id"]
        lab.write(owners / "grant.json", {"version": 1, "id": "urn:lab:" + name,
                  "principal": principal(reader),
                  "graphs": reader["graphs"], "operations": ["query", "metadata"], "valid_from": now - 1,
                  "valid_until": now + 7200, "max_offline_seconds": 300, "issuer": "urn:lab:owner",
                  "revision": 1, "revoked": False})
        lab.qp("pilot", "read-policy", "--file", owners / "policy.db", "--owner", "urn:lab:owner",
               "--grant-file", owners / "grant.json", "--source", "disposable lab", "--execute")
    lab.write(owners / "crew.json", registry(granted, read_only=readers is not None))
    # The graph-set read registry holds readers only and has no read_only key.
    lab.write(owners / "registry.json", registry([r for r in granted if not r.get("writer")])
              if owner_history or readers else registry([]))
    base = (f'[quipu.server]\nauth_token = "{TOKEN}"\n'
            f'crew_credentials_file = "{owners}/crew.json"\n')
    routed = (base + '[quipu.graph_sets]\nenabled = true\ncentral_reads = true\n' + common +
              f'[quipu.graph_sets.prefixes]\n"{GRAPH}" = "lineage/{owner_file}"\n' +
              f'[quipu.graph_sets.reads]\npolicy_file = "{owners}/policy.db"\nowner = "urn:lab:owner"\n'
              f'registry_file = "{owners}/registry.json"\ntimeout_secs = 10\nconcurrency = 4\n'
              'runtime_mib = 16\nview_mib = 16\nquery_mib = 64\nmax_response_mib = 1\n')
    config = root / "config/seeds"
    config.mkdir(parents=True)
    lab.write(config / "token", TOKEN)
    lab.write(config / "read-token", READ_TOKEN)
    lab.write(config / "config.toml", f'[quipu]\ntoken_file = "{config}/token"\n'
              f'read_token_file = "{config}/read-token"\ntrusted_hosts = ["127.0.0.1"]\n'
              'allow_plain_http_hosts = ["127.0.0.1"]\n')
    servers = (lab.start("legacy", base + settings, owners / "control.db"),
               lab.start("routed", routed + settings, owners / "legacy.db"))
    lab.write(root / "history-profile.json", {
        "base": servers[1], "project": GRAPH, "store_id": owner,
        "log_epoch": owner_epoch, "principal": "urn:lab:reader",
        "credential_id": "lab-reader", "denied_control_graph": "urn:lab:denied",
        "state_dir": str(root / "state/seeds/attempts"), "read_graphs": graphs})
    return servers


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binaries", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--seeds-client", type=Path, required=True)
    parser.add_argument("--seeds-sha", required=True)
    parser.add_argument("--quipu-sha", required=True)
    parser.add_argument("--expect-comment-gap", action="store_true",
                        help="succeed only when controls pass and the precise comment join gap reproduces")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="seeds-routing-") as scratch:
        root = Path(scratch)
        lab = Lab(root, args.binaries.resolve(), args.output.resolve(), args.seeds_client.resolve())
        witness = Witness(root)
        try:
            lab.result["quipu_sha"] = args.quipu_sha
            lab.result["probe_sha"] = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
            lab.result["seeds"] = json.loads(lab.run([lab.client, "version", "--json"]).stdout)
            lab.result["seeds_source_sha"] = args.seeds_sha
            with open(lab.client, "rb") as binary:
                lab.result["seeds_sha256"] = hashlib.file_digest(binary, "sha256").hexdigest()
            with open(lab.binaries / "quipu-server", "rb") as binary:
                lab.result["server_sha256"] = hashlib.file_digest(binary, "sha256").hexdigest()
            legacy, routed = prepare(lab, witness)
            lab.result["servers_started"] = True
            lab.run([lab.client, "config", "list", "--json"])
            controls = [
                ("single_member", f"SELECT ?s WHERE {{ GRAPH <{GRAPH}> {{ ?s ?p ?o }} }}", True, 200),
                ("two_members", f"SELECT ?s WHERE {{ GRAPH <{GRAPH}> {{ ?s ?p ?o }} GRAPH <{GRAPH}#seeds-ephemeral> {{ ?s ?p ?o }} }}", True, 200),
                ("no_authority", f"SELECT ?s WHERE {{ GRAPH <{GRAPH}> {{ ?s ?p ?o }} }}", False, 403),
                ("unbounded_graph", "SELECT ?g WHERE { GRAPH ?g { ?s ?p ?o } }", True, 400),
            ]
            lab.result["controls"] = {}
            for name, query, authenticated, expected in controls:
                record = lab.http(routed, "/query", {"query": query}, authenticated)
                lab.result["controls"][name] = record
                record["expected_status"] = expected
                record["pass"] = record["status"] == expected
            owner = root / "owners/seeds.db"
            unavailable = root / "owners/seeds.unavailable"
            owner.rename(unavailable)
            try:
                record = lab.http(routed, "/query", {"query": controls[0][1]})
                lab.result["controls"]["unavailable_owner"] = record
                record["expected_status"] = 503
                record["pass"] = record["status"] == 503 and record["body"].get("outcome") == "incomplete-read"
            finally:
                unavailable.rename(owner)
            if not all(row["pass"] for row in lab.result["controls"].values()):
                raise RuntimeError("HTTP controls failed; matrix stopped")
            creates = []
            for name, url in (("legacy", legacy), ("routed", routed)):
                result = lab.sd(url, "create", "Lab control", "--workflow-run", "urn:lab:run",
                                "--step", "control", "--visit", "1", check=False)
                if result.returncode:
                    raise RuntimeError(f"{name} create failed; matrix stopped")
                creates.append(json.loads(result.stdout))
            matrix(lab, (legacy, routed), creates)
            lab.result["status"] = "MATRIX_PASS_TIMINGS_REMAIN"
        except Exception as error:
            lab.result["status"] = "BLOCKED"
            lab.result["reason"] = str(error)
        finally:
            lab.close()
            witness.close()
        print(lab.result["status"], lab.result.get("reason", ""))
        if args.expect_comment_gap:
            checks = lab.result.get("matrix", [])
            diagnostics = lab.result.get("comment_diagnostics", {})
            reproduced = (lab.result.get("reason") == "matrix comments: logical results differ"
                          and all(row["pass"] for row in lab.result["controls"].values())
                          and len(checks) == 5 and all(row["pass"] for row in checks[:-1])
                          and checks[-1]["legacy"][0]["text"] == "Lab comment"
                          and checks[-1]["routed"] == []
                          and [row["body"].get("count") for row in diagnostics.get("legacy", [])] == [6, 6]
                          and [row["body"].get("count") for row in diagnostics.get("routed", [])] == [6, 0])
            return 0 if reproduced else 1
        return 0 if lab.result["status"] == "PASS" else 1


if __name__ == "__main__":
    raise SystemExit(main())
