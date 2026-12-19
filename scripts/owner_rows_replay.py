"""Offline owner projection replay. Only starts disposable loopback processes."""

import argparse
import hashlib
import http.client
import json
import math
import socket
import subprocess
import tempfile
import threading
import time
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from pathlib import Path

# Synthetic vocabulary and data, query shapes pinned to the caller in the report.
GRAPHS = ("urn:example:board", "urn:example:board#ephemeral")
SCHEMA = "https://schema.org/"
STATUS = "urn:example:status"
OWNERS = ('"reader"', "<urn:example:principal/reader>")
FIELDS = (SCHEMA + "name", SCHEMA + "agent", STATUS)
STATES = ("open", "hooked", "in_progress", "blocked", "deferred", "closed")


def digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True).encode()).hexdigest()


def fixture(n):
    triples = []
    for graph in GRAPHS:
        rows = []
        for i in range(n):
            owner = OWNERS[i % 2] if i < 12 else f'"other-{i % 100}"'
            title = "inbox: hello" if i in (0, 1) else f"item {i}"
            state = "closed" if i % 3 == 2 else "open"
            rows.append(
                f"<urn:example:item:{i}> a <{SCHEMA}Action> ; "
                f'<{SCHEMA}name> "{title}" ; <{SCHEMA}agent> {owner} ; '
                f'<{STATUS}> "{state}" .'
            )
        triples.append(f"GRAPH <{graph}> {{ {' '.join(rows)} }}")
    return "INSERT DATA { " + " ".join(triples) + " }"


def queries(owner_first=False):
    candidates, counts, fields = [], [], []
    for graph in GRAPHS:
        for owner in OWNERS:
            agent = f"?s <{SCHEMA}agent> {owner} . "
            action = f"?s a <{SCHEMA}Action> . "
            for status in ("open", "in_progress"):
                state = f'?s <{STATUS}> "{status}" . '
                pattern = agent + state if owner_first else state + agent
                candidates.append(
                    f"{{ GRAPH <{graph}> {{ {pattern}"
                    f'FILTER EXISTS {{ {action} }} }} BIND("{graph}" AS ?graph) }}'
                )
            status = f"?s <{STATUS}> ?status . "
            active = ", ".join(map(json.dumps, STATES[:-1]))
            message = (
                f"{status}?s <{SCHEMA}name> ?message . FILTER(?status IN ({active})) "
                r'FILTER(REGEX(STR(?message), "^\\s*(inbox:|mail:)"))'
            )
            known = ", ".join(map(json.dumps, (*STATES, "tombstone")))
            valid = (
                status + "FILTER(isLiteral(?status) && sameTerm(?status, STR(?status)) "
                f"&& ?status IN ({known}))"
            )
            for kind, tail in (
                ("owned", ""),
                ("valid", valid),
                ("message", message),
                ("unique", message),
            ):
                group = "union" if kind == "unique" else graph
                counts.append(
                    f"{{ GRAPH <{graph}> {{ {agent}{action}{tail} }} "
                    f'BIND("{kind}" AS ?kind) BIND("{group}" AS ?graph) }}'
                )
        counts.append(
            f"{{ GRAPH <{graph}> {{ ?s <urn:example:revision> ?revision }} "
            f'BIND("legacy" AS ?kind) BIND("{graph}" AS ?graph) }}'
        )
        ids = " ".join(f"<urn:example:item:{i}>" for i in range(12) if i % 3 != 2)
        for predicate in FIELDS:
            fields.append(
                f"{{ VALUES ?s {{ {ids} }} GRAPH <{graph}> {{ ?s <{predicate}> ?value }} "
                f'BIND("{graph}" AS ?graph) BIND("{predicate}" AS ?predicate) }}'
            )
    return {
        "candidate": "SELECT (STR(?s) AS ?subject) ?graph WHERE { "
        + " UNION ".join(candidates)
        + " } LIMIT 10000",
        "inbox": "SELECT ?kind ?graph (COUNT(DISTINCT ?s) AS ?total) WHERE { "
        + " UNION ".join(counts)
        + " } GROUP BY ?kind ?graph",
        "fields": "SELECT (STR(?s) AS ?subject) ?graph ?predicate ?value WHERE { "
        + " UNION ".join(fields)
        + " } LIMIT 10000",
    }


def request(port, path, data=None):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=35)
    try:
        headers = {
            "Content-Type": "application/sparql-update"
            if path == "/update"
            else "application/json",
            "X-Quipu-Operation": "owner-rows",
            "X-Quipu-Client": "seeds",
        }
        conn.request("GET" if data is None else "POST", path, data, headers)
        response = conn.getresponse()
        return response.status, response.read()
    finally:
        conn.close()


@contextmanager
def server(root, binary, log):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    with log.open("wb") as stream:
        p = subprocess.Popen(
            [binary, "--bind", f"127.0.0.1:{port}", "--db", str(root / "store.db")],
            cwd=root,
            env={"HOME": str(root), "TOKIO_WORKER_THREADS": "4"},
            stdout=subprocess.DEVNULL,
            stderr=stream,
        )
        try:
            for _ in range(400):
                if p.poll() is not None:
                    raise RuntimeError(log.read_text()[-1200:])
                try:
                    if request(port, "/health")[0] == 200:
                        break
                except OSError:
                    pass
                time.sleep(0.05)
            else:
                raise RuntimeError("startup timeout")
            yield port
        finally:
            p.terminate()
            try:
                p.wait(timeout=10)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait()


def burst(port, inputs, copies):
    tasks = list(inputs.items()) * copies
    barrier = threading.Barrier(len(tasks))

    def read(task):
        kind, query = task
        barrier.wait(timeout=5)
        start = time.monotonic()
        code, data = request(port, "/query", json.dumps({"query": query}))
        wall = (time.monotonic() - start) * 1000
        if code != 200:
            return kind, code, wall, None
        answer = json.loads(data)
        if answer.get("truncated") or not answer.get("rows"):
            raise ValueError(f"incomplete {kind} result")
        return (
            kind,
            code,
            wall,
            digest(sorted(json.dumps(row, sort_keys=True) for row in answer["rows"])),
        )

    with ThreadPoolExecutor(len(tasks)) as pool:
        start = time.monotonic()
        results = list(pool.map(read, tasks))
        elapsed = time.monotonic() - start
    codes = Counter(r[1] for r in results)
    successes = sorted(r[2] for r in results if r[1] == 200)
    return results, {
        "success_p95_ms": successes[math.ceil(0.95 * len(successes)) - 1]
        if successes
        else None,
        "status": {c: codes[c] for c in sorted(set(codes) | {200, 408, 429, 499})},
        "attempts_per_read": 1,
        "success_per_sec": codes[200] / elapsed,
        "p95_ms": sorted(r[2] for r in results)[math.ceil(0.95 * len(tasks)) - 1],
    }


def replay(binary, size, copies, owner_first=False):
    data, inputs = fixture(size), queries(owner_first)
    report = {
        "caller_revision": "610abdd8547ce8d86e6f6fb4207382c2cb42342e",
        "fixture": digest(data),
        "queries": digest(inputs),
        "size_per_graph": size,
        "copies": copies,
        "owner_first": owner_first,
    }
    report["server"] = subprocess.check_output(
        [binary, "--version"], text=True, stderr=subprocess.STDOUT
    ).strip()
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root / ".bobbin").mkdir()
        (root / ".bobbin/config.toml").write_text("""[quipu.server]
read_pool_size=4
heavy_read_operations=["owner-rows"]
heavy_read_permits=1
log_query_admission=true
log_query_phases=true
[quipu.events]
retention_days=0
[quipu.embedding]
superseded_retention_days=0
""")
        with server(root, binary, root / "seed.log") as port:
            code, body = request(port, "/update", data)
            if code != 200:
                raise RuntimeError((code, body[:400]))
            reference, _ = burst(port, queries(), 1)
            expected = {kind: rows for kind, code, _, rows in reference if code == 200}
            if expected.keys() != inputs.keys():
                raise RuntimeError(reference)
            report["answers"] = expected
        log = root / "recycle.log"
        observed = []
        with server(root, binary, log) as port:
            for phase in ("cold", "warm"):
                offset = log.stat().st_size
                results, summary = burst(port, inputs, copies)
                with log.open("rb") as stream:
                    stream.seek(offset)
                    events = [
                        json.loads(line) for line in stream if line.startswith(b"{")
                    ]
                for event in events:
                    if event.get("event") == "query_observation_end":
                        observed.append(dict(event, phase=phase))
                summary["correct"] = sum(
                    rows == expected[kind] for kind, _, _, rows in results
                )
                report[phase] = summary
        names = {hashlib.sha256(q.encode()).hexdigest(): k for k, q in inputs.items()}
        report["timings"] = [
            dict(
                phase=e["phase"],
                kind=names[e["query_sha256"]],
                **{
                    k: e.get(k)
                    for k in (
                        "admission_ms",
                        "store_wait_ms",
                        "store_held_ms",
                        "sqlite_ms",
                        "sqlite_statements",
                        "sqlite_rows",
                    )
                },
            )
            for e in observed
        ]
        report["complete"] = (
            Counter((e["phase"], names[e["query_sha256"]]) for e in observed)
            == Counter({(p, k): copies for p in ("cold", "warm") for k in inputs})
            and all(
                all(
                    e.get(k) is not None
                    for k in (
                        "store_held_ms",
                        "store_wait_ms",
                        "admission_ms",
                        "sqlite_rows",
                        "sqlite_statements",
                    )
                )
                for e in observed
            )
            and all(
                report[p]["correct"] == len(inputs) * copies for p in ("cold", "warm")
            )
        )
        return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument(
        "--size", type=int, default=1000, choices=range(12, 10001), metavar="12..10000"
    )
    parser.add_argument("--copies", type=int, default=3, choices=range(1, 9))
    parser.add_argument(
        "--owner-first",
        action="store_true",
        help="swap the two candidate triple patterns, retaining the default answer oracle",
    )
    args = parser.parse_args()
    output = replay(
        args.binary.resolve(strict=True), args.size, args.copies, args.owner_first
    )
    print(json.dumps(output, indent=2))
    raise SystemExit(0 if output["complete"] else 1)
