#!/usr/bin/env python3
"""Current-main lab: matrix, refusal controls and concurrent ROOT contention."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import math
from pathlib import Path
import statistics
import subprocess
import tempfile
import threading
import time
import urllib.error
import urllib.request

from current import current_matrix
from matrix import matrix
from probe import GRAPH, Lab, TOKEN, Witness, prepare


class TimedLab(Lab):
    def __init__(self, *args):
        self.save_lock = threading.RLock()
        super().__init__(*args)

    def save(self):
        with self.save_lock:
            super().save()


def controls(lab, routed, current=False):
    query = f"SELECT ?s WHERE {{ GRAPH <{GRAPH}> {{ ?s ?p ?o }} }}"
    cases = [("single_member", query, True, 200),
             ("no_authority", query, False, 403),
             ("unbounded_graph", "SELECT ?g WHERE { GRAPH ?g { ?s ?p ?o } }", True, 400),
             ("two_members", f"SELECT ?s WHERE {{ GRAPH <{GRAPH}> {{ ?s ?p ?o }} GRAPH <{GRAPH}#seeds-ephemeral> {{ ?s ?p ?o }} }}", True, 200)]
    lab.result["controls"] = {}
    for name, sparql, auth, status in cases:
        row = lab.http(routed, "/query", {"query": sparql}, auth)
        row["pass"] = row["status"] == status
        if current and name == "single_member":
            row["pass"] &= row["body"].get("count", 0) > 0
        lab.result["controls"][name] = row
    if current:
        row = lab.http(routed, "/query", {"query": query}, False,
                       {"Authorization": "Bearer invalid-lab-token"})
        row["pass"] = row["status"] in (401, 403)
        lab.result["controls"]["wrong_bearer"] = row
    owner = lab.root / "owners/seeds.db"
    missing = owner.with_suffix(".unavailable")
    owner.rename(missing)
    try:
        row = lab.http(routed, "/query", {"query": query})
        row["pass"] = row["status"] == 503 and row["body"].get("outcome") == "incomplete-read"
        lab.result["controls"]["unavailable_owner"] = row
        if current:
            reply = lab.sd(routed, "list", check=False)
            error = json.loads(reply.stdout).get("error", {}) if reply.returncode else {}
            lab.result["controls"]["missing_list"] = {
                "command": len(lab.result["commands"]) - 1,
                "pass": error.get("details", {}).get("http_status") == 503
                        and "incomplete-read" in error.get("message", "")}
    finally:
        missing.rename(owner)
    lab.save()
    if not current and not all(row["pass"] for row in lab.result["controls"].values()):
        raise RuntimeError("refusal controls failed")


def percentiles(rows):
    values = [row["seconds"] for row in rows if row["exit"] == 0]
    return {"successes": len(values), "p50_seconds": statistics.median(values) if values else None,
            "p95_seconds": sorted(values)[math.ceil(.95 * len(values)) - 1] if values else None}


def timed_pair(lab, servers):
    lab.result["timed_pair"] = {}
    turtle = "\n".join(f'<urn:publish:{i}> <urn:payload> "synthetic {i}" .' for i in range(20000))
    for name, url in zip(("legacy", "routed"), servers):
        items = [json.loads(lab.sd(url, "create", f"Timing control {i}",
                                  "--workflow-run", "urn:lab:timing", "--step", str(i),
                                  "--visit", "1").stdout)["id"] for i in range(20)]
        arm = lab.result["timed_pair"][name] = {"idle": [], "loaded": [], "facts": 20000}
        origin = time.monotonic()

        def update(i):
            start = time.monotonic()
            reply = lab.sd(url, "update", items[i % 20], "--title", f"Timing {i}", check=False)
            return {"start_seconds": start - origin, "end_seconds": time.monotonic() - origin,
                    "seconds": time.monotonic() - start, "exit": reply.returncode}

        for i in range(20):
            arm["idle"].append(update(i))

        def publish():
            start = time.monotonic()
            request = urllib.request.Request(url + "/knot", json.dumps({"turtle": turtle}).encode(),
                {"Content-Type": "application/json", "Authorization": "Bearer " + TOKEN})
            try:
                try:
                    response = urllib.request.urlopen(request, timeout=900)
                except urllib.error.HTTPError as error:
                    response = error
                with response:
                    result = {"status": response.status, "body": json.load(response)}
            except OSError as error:
                result = {"error": str(error)}
            result.update(start_seconds=start - origin, end_seconds=time.monotonic() - origin,
                          seconds=time.monotonic() - start)
            return result

        with ThreadPoolExecutor(max_workers=21) as executor:
            publication = executor.submit(publish)
            time.sleep(.2)
            # All 20 samples start during the same publish, including the legacy
            # control. Sequential legacy updates would measure just one blocked sample.
            updates = [executor.submit(update, i + 20) for i in range(20)]
            arm["loaded"] = [future.result() for future in updates]
            arm["publication"] = publication.result()
        arm["readback"] = lab.http(url, "/query", {"query":
            "SELECT (COUNT(?s) AS ?n) WHERE { ?s <urn:payload> ?o }"})
        arm["idle_summary"] = percentiles(arm["idle"])
        arm["loaded_summary"] = percentiles(arm["loaded"])
        pub = arm["publication"]
        arm["overlap_count"] = sum(pub["start_seconds"] < row["start_seconds"] < pub["end_seconds"]
                                   for row in arm["loaded"])
        lab.save()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binaries", type=Path, required=True)
    parser.add_argument("--seeds-client", type=Path, required=True)
    parser.add_argument("--seeds-sha", required=True)
    parser.add_argument("--quipu-sha", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--matrix-only", action="store_true")
    parser.add_argument("--current", action="store_true", help="require owner history parity")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="seeds-routing-") as scratch:
        lab = TimedLab(Path(scratch), args.binaries.resolve(), args.output.resolve(), args.seeds_client.resolve())
        witness = Witness(lab.root)
        try:
            lab.result.update(quipu_sha=args.quipu_sha,
                              probe_sha=subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip(),
                              seeds_source_sha=args.seeds_sha,
                              seeds=json.loads(lab.run([lab.client, "version", "--json"]).stdout))
            lab.result["binary_sha256"] = {}
            lab.result["probe_sha256"] = {name: hashlib.sha256(
                Path(__file__).with_name(name).read_bytes()).hexdigest()
                for name in ("acceptance.py", "probe.py", "matrix.py", "current.py", "witness.py")}
            lab.result["client_mode"] = "central /query and /update; explicit profile only for history refusal"
            for name, path in (("server", lab.binaries / "quipu-server"), ("seeds", Path(lab.client))):
                with path.open("rb") as binary:
                    lab.result["binary_sha256"][name] = hashlib.file_digest(binary, "sha256").hexdigest()
            servers = prepare(lab, witness, owner_history=args.current)
            if args.current:
                lab.result["client_mode"] = "central with named reader profile for owner history and extra pins"
                current_matrix(lab, servers)
                controls(lab, servers[1], current=True)
            else:
                controls(lab, servers[1])
                creates = [json.loads(lab.sd(url, "create", "Lab control", "--workflow-run", "urn:lab:run",
                                           "--step", "control", "--visit", "1").stdout) for url in servers]
                try:
                    matrix(lab, servers, creates, expected_history_refusal=True)
                except RuntimeError as error:
                    if str(error) != "history did not match the explicit routed refusal contract":
                        raise
                    lab.result["matrix_error"] = str(error)
            if not args.matrix_only:
                timed_pair(lab, servers)
            lab.result["status"] = "MEASURED_REQUIRES_REVIEW"
        except Exception as error:
            lab.result.update(status="BLOCKED", reason=str(error))
        finally:
            lab.close()
            witness.close()
        print(lab.result["status"], lab.result.get("reason", ""))
        return int(lab.result["status"] == "BLOCKED")


if __name__ == "__main__":
    raise SystemExit(main())
