"""Paired Seeds operations; raw client replies remain in the probe ledger."""

import json
import math
import statistics
import subprocess
import time


def logical(value):
    """Compare logical versions, excluding wall clock and physical-store cursors."""
    if isinstance(value, dict):
        return {key: logical(item) for key, item in value.items()
                if key not in {"tx", "created_at", "updated_at", "closed_at",
                               "timestamp", "when", "date", "duration_ms"}}
    if isinstance(value, list):
        return [logical(item) for item in value]
    return value


def matrix(lab, servers, creates, expected_history_refusal=False):
    item = creates[0]["id"]
    if item != creates[1]["id"]:
        raise RuntimeError("create IDs differ")
    lab.result["matrix"] = []
    def pair(name, *args):
        values = []
        for url in servers:
            reply = lab.sd(url, *args, check=False)
            if reply.returncode:
                raise RuntimeError(f"matrix {name}: client failed: {reply.stdout} {reply.stderr}")
            values.append(json.loads(reply.stdout))
        equal = logical(values[0]) == logical(values[1])
        lab.result["matrix"].append({"operation": name, "pass": equal,
                                     "legacy": values[0], "routed": values[1]})
        lab.save()
        if not equal:
            if name == "comments":
                lab.result["comment_diagnostics"] = {}
                subject = f"https://seeds.local/item/{item}/comment/1"
                for server, url in zip(("legacy", "routed"), servers):
                    lab.result["comment_diagnostics"][server] = [lab.http(url, "/query", {"query": q}) for q in (
                        f"SELECT ?p ?o WHERE {{ GRAPH <{lab.graph}> {{ <{subject}> ?p ?o }} }}",
                        f"SELECT ?s ?p ?o WHERE {{ GRAPH <{lab.graph}> {{ ?s <https://schema.org/parentItem> <https://seeds.local/item/{item}> . ?s ?p ?o }} }}",
                    )]
                lab.save()
            raise RuntimeError(f"matrix {name}: logical results differ")
        return values

    pair("show_created", "show", item)
    pair("update", "update", item, "--title", "Edited lab control", "--if-revision", "1")
    for url in servers:
        stale = lab.sd(url, "update", item, "--title", "Stale", "--if-revision", "1", check=False)
        if stale.returncode != 4:
            raise RuntimeError("stale revision did not return conflict exit 4")
    pair("show_updated", "show", item)
    pair("comment", "comments", "add", item, "Lab comment")
    pair("comments", "comments", "list", item)
    lab.result["comment_join"] = {}
    for name, url in zip(("legacy", "routed"), servers):
        row = lab.http(url, "/query", {"query":
            f"SELECT ?s ?p ?o WHERE {{ GRAPH <{lab.graph}> {{ ?s <https://schema.org/parentItem> <https://seeds.local/item/{item}> . ?s ?p ?o }} }}"})
        lab.result["comment_join"][name] = row
        if row["status"] != 200 or row["body"].get("count") != 6:
            raise RuntimeError(f"{name} comment join did not return six facts")
    substring(lab, servers)
    pair("search", "search", "Edited lab control")
    blockers = pair("create_blocker", "create", "Lab prerequisite", "--workflow-run",
                    "urn:lab:run", "--step", "blocker", "--visit", "1")
    blocker = blockers[0]["id"]
    pair("dependency_add", "dep", "add", item, blocker)
    pair("ready_blocked", "ready")
    pair("dependency_remove", "dep", "remove", item, blocker)
    pair("ready_unblocked", "ready")
    pair("list", "list")
    pair("show", "show", item)
    # Launch both contenders before waiting; each supplies the same observed revision.
    for name, url in zip(("legacy", "routed"), servers):
        shown = json.loads(lab.sd(url, "show", item).stdout)
        revision = (shown[0] if isinstance(shown, list) else shown)["revision"]
        started = time.monotonic()
        contenders = []
        for actor in ("race-a", "race-b"):
            argv = [lab.client, "--quipu", url, "--graph", lab.graph, "--json", "--actor", actor,
                    "update", item, "--claim", "--if-revision", str(revision)]
            contenders.append((argv, subprocess.Popen(argv, env=lab.env, cwd=lab.root,
                                                       stdout=subprocess.PIPE,
                                                       stderr=subprocess.PIPE, text=True)))
        results = []
        for argv, process in contenders:
            stdout, stderr = process.communicate(timeout=60)
            record = {"argv": [str(arg).replace(str(lab.root), "$LAB").replace(str(lab.binaries), "$BIN") for arg in argv],
                      "exit": process.returncode, "stdout": stdout,
                      "stderr": stderr, "seconds": time.monotonic() - started}
            lab.result["commands"].append(record)
            results.append(process.returncode)
        lab.result["matrix"].append({"operation": "claim_race", "server": name,
                                     "exits": results, "pass": sorted(results) == [0, 4]})
        lab.save()
        if sorted(results) != [0, 4]:
            raise RuntimeError(f"{name}: CAS race lacks exactly one winner: {results}")
        lab.sd(url, "update", item, "--assignee", "lab")
    pair("show_claimed", "show", item)
    pair("close", "close", item, "--reason", "Disposable lab complete")
    pair("show_closed", "show", item)
    if expected_history_refusal:
        replies = [lab.sd(servers[0], "history", item, check=False),
                   lab.run([lab.client, "--quipu", servers[1], "--graph", lab.graph,
                            "--actor", "lab", "--json", "history", item],
                           check=False, env={**lab.env, "SEEDS_GRAPH_SET_PROFILE":
                                            str(lab.root / "history-profile.json")})]
        passed = (replies[0].returncode == 0 and replies[1].returncode == 2
                  and "history_unsupported_routed" in (replies[1].stdout + replies[1].stderr))
        lab.result["matrix"].append({"operation": "history_refusal", "pass": passed,
            "legacy_exit": replies[0].returncode, "routed_exit": replies[1].returncode})
        lab.save()
        if not passed:
            raise RuntimeError("history did not match the explicit routed refusal contract")
    else:
        pair("history", "history", item)
    lab.result["matrix_complete"] = True
    lab.save()
    return item


def substring(lab, servers):
    query = (f'SELECT ?s WHERE {{ GRAPH <{lab.graph}> {{ ?s <https://schema.org/name> ?name '
             'FILTER(CONTAINS(STR(?name), "Edited lab control")) } }')
    lab.result["substring"] = {}
    for name, url in zip(("legacy", "routed"), servers):
        rows = [lab.http(url, "/query", {"query": query}, extra_headers={
            "X-Quipu-Require-Substring": "v6"}) for _ in range(20)]
        lab.result["substring"][name] = {
            "requests": rows,
            "p50_seconds": statistics.median(row["seconds"] for row in rows),
            "p95_seconds": sorted(row["seconds"] for row in rows)[math.ceil(len(rows) * .95) - 1],
            "refusal_rate": sum(row["status"] != 200 for row in rows) / len(rows)}
    lab.save()
