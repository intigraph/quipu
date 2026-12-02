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

GRAPH = "https://example.org/project/lab"
GRAPHS = [GRAPH + suffix for suffix in (
    "", "#seeds-ephemeral", "#seeds-provenance", "#seeds-archive",
    "#operations-log", "#operations-log-seeds-archive", "#operations-log-seeds-ephemeral")]
TOKEN = "disposable-lab-fixture-only"


def port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


class Lab:
    def __init__(self, root, binaries, output):
        self.root, self.binaries, self.output = root, binaries, output
        self.env = {key: value for key, value in os.environ.items()
                    if not key.startswith(("SEEDS_", "QUIPU_", "XDG_", "BR_"))}
        self.env.update(HOME=str(root), XDG_CONFIG_HOME=str(root / "config"),
                        XDG_STATE_HOME=str(root / "state"))
        self.processes, self.logs = [], []
        self.result = {"status": "RUNNING", "commands": [], "requests": [],
                       "timings": {"legacy": [], "routed": []}}

    def save(self):
        self.output.write_text(json.dumps(self.result, indent=2) + "\n")

    def run(self, args, cwd=None, check=True):
        start = time.monotonic()
        completed = subprocess.run([str(arg) for arg in args], env=self.env,
                                   cwd=cwd or self.root, capture_output=True,
                                   text=True, timeout=60)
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

    def http(self, url, endpoint, body, authenticated=True):
        headers = {"Content-Type": "application/json"}
        if authenticated:
            headers["Authorization"] = "Bearer " + TOKEN
        request = urllib.request.Request(url + endpoint, json.dumps(body).encode(), headers)
        start = time.monotonic()
        try:
            response = urllib.request.urlopen(request, timeout=60)
        except urllib.error.HTTPError as error:
            response = error
        with response:
            data = json.loads(response.read())
            record = {"endpoint": endpoint, "input": body, "status": response.status,
                      "body": data, "seconds": time.monotonic() - start}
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
        return self.run(["sd", "--quipu", url, "--graph", GRAPH, "--actor", "lab",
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


def prepare(lab, witness):
    root = lab.root
    owners = root / "owners"
    owners.mkdir(mode=0o700)
    for name in ("legacy", "control", "seeds"):
        db = owners / (name + ".db")
        for graph in GRAPHS:
            lab.qp("graph", "create", graph, "--db", db)
        lab.qp("store", "adopt", "--db", db)
    legacy, legacy_epoch = pins(owners / "legacy.db")
    owner, owner_epoch = pins(owners / "seeds.db")
    route = {"graph": GRAPH, "file_id": "seeds", "store_id": owner,
             "log_epoch": owner_epoch, "generation": 1, "policy": "lab-v1"}
    catalog = {"version": 1, "revision": 1, "legacy_store_id": legacy, "max_graphs": 16,
               "budget": {"max_owners": 1, "queued_per_owner": 32, "readers_per_owner": 4,
                          "max_queued": 32, "max_connections": 6},
               "sets": [{"owner": route, "graphs": GRAPHS}],
               "legacy": {"participant": {"graph": "urn:quipu:graph:root", "file_id": "legacy",
                                           "store_id": legacy, "log_epoch": legacy_epoch,
                                           "generation": 1, "policy": "lab-v1"},
                          "graphs": ["urn:quipu:graph:root"]}}
    lab.write(owners / "catalog.json", catalog)
    lab.write(owners / "credentials.json", {
        "access_key_id": "AKIAIOSFODNN7EXAMPLE",
        "secret_access_key": "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"})
    common = (f'root = "{owners}"\ninstalled_policy = "lab-v1"\nmemory_mib = 1024\n'
              f'inventory = "{owners}/seeds.inventory"\nprofile = "lab"\n'
              f'endpoint = "{witness.endpoint}"\nbucket = "witness"\nregion = "us-east-1"\n'
              f'timeout_secs = 5\nwitness_ca_file = "{witness.der}"\n'
              f'credentials_file = "{owners}/credentials.json"\ncatalog_file = "{owners}/catalog.json"\n')
    lab.write(owners / "enroll.toml", f'enabled = true\ngraph = "{GRAPH}"\nprefix = "lineage/seeds"\n' + common)
    lab.qp("pilot", "enroll", "--db", owners / "seeds.db", "--journal", owners / "seeds.journal",
           "--unit", "full-store", "--principal", "urn:lab:owner", "--witness-config",
           owners / "enroll.toml", "--execute")
    for graph in GRAPHS:
        lab.qp("pilot", "fence", "--db", owners / "legacy.db", "--graph", graph,
               "--revision", "1", "--generation", "1", "--execute")
    now = int(time.time())
    lab.write(owners / "grant.json", {"version": 1, "id": "urn:lab:grant", "principal": "urn:lab:reader",
              "graphs": GRAPHS, "operations": ["query", "metadata"], "valid_from": now - 1,
              "valid_until": now + 7200, "max_offline_seconds": 300, "issuer": "urn:lab:owner",
              "revision": 1, "revoked": False})
    lab.qp("pilot", "read-policy", "--file", owners / "policy.db", "--owner", "urn:lab:owner",
           "--grant-file", owners / "grant.json", "--source", "disposable lab", "--execute")
    lab.write(owners / "registry.json", {"version": 1, "credentials": []})
    base = f'[quipu.server]\nauth_token = "{TOKEN}"\n'
    routed = (base + '[quipu.graph_sets]\nenabled = true\ncentral_reads = true\n' + common +
              f'[quipu.graph_sets.prefixes]\n"{GRAPH}" = "lineage/seeds"\n' +
              f'[quipu.graph_sets.reads]\npolicy_file = "{owners}/policy.db"\nowner = "urn:lab:owner"\n'
              f'registry_file = "{owners}/registry.json"\ntimeout_secs = 10\nconcurrency = 4\n'
              'runtime_mib = 16\nview_mib = 16\nquery_mib = 64\nmax_response_mib = 1\n')
    config = root / "config/seeds"
    config.mkdir(parents=True)
    lab.write(config / "token", TOKEN)
    lab.write(config / "config.toml", f'[quipu]\ntoken_file = "{config}/token"\nallow_plain_http_hosts = ["127.0.0.1"]\n')
    return (lab.start("legacy", base, owners / "control.db"),
            lab.start("routed", routed, owners / "legacy.db"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binaries", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--expect-blocked", action="store_true",
                        help="succeed only when the recorded create/count/auth blocker reproduces")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="seeds-routing-") as scratch:
        root = Path(scratch)
        lab = Lab(root, args.binaries.resolve(), args.output.resolve())
        witness = Witness(root)
        try:
            lab.result["quipu_sha"] = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
            lab.result["seeds"] = json.loads(lab.run(["sd", "version", "--json"]).stdout)
            with open(lab.binaries / "quipu-server", "rb") as binary:
                lab.result["server_sha256"] = hashlib.file_digest(binary, "sha256").hexdigest()
            legacy, routed = prepare(lab, witness)
            lab.result["servers_started"] = True
            controls = [
                ("single_member", f"SELECT ?s WHERE {{ GRAPH <{GRAPH}> {{ ?s ?p ?o }} }}", True, 200),
                ("two_members", f"SELECT ?s WHERE {{ GRAPH <{GRAPH}> {{ ?s ?p ?o }} GRAPH <{GRAPH}#seeds-ephemeral> {{ ?s ?p ?o }} }}", True, 400),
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
            for name, url in (("legacy", legacy), ("routed", routed)):
                result = lab.sd(url, "create", "Lab control", "--workflow-run", "urn:lab:run",
                                "--step", "control", "--visit", "1", check=False)
                if result.returncode:
                    raise RuntimeError(f"{name} create failed; matrix stopped")
            lab.result["status"] = "CREATE_PASS_MATRIX_REMAINS"
        except Exception as error:
            lab.result["status"] = "BLOCKED"
            lab.result["reason"] = str(error)
        finally:
            lab.close()
            witness.close()
        print(lab.result["status"], lab.result.get("reason", ""))
        if args.expect_blocked:
            creates = [record for record in lab.result["commands"] if record["argv"][:1] == ["sd"] and "create" in record["argv"]]
            reproduced = (len(creates) == 2 and creates[0]["exit"] == 0 and
                          creates[1]["exit"] == 1 and
                          "composed read selects 3 graphs; the limit is 2" in creates[1]["stdout"] and
                          lab.result["controls"]["single_member"]["status"] == 403)
            return 0 if reproduced else 1
        return 0 if lab.result["status"] == "PASS" else 1


if __name__ == "__main__":
    raise SystemExit(main())
