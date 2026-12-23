"""Compare central operations and explicit owner history without stopping at a mismatch."""

from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
import json

from matrix import logical, substring


def facts(rows):
    """Unordered RDF triples, retaining typed literals except clock values."""
    def normalize(row):
        obj = row["o"]
        if isinstance(obj, dict) and obj.get("datatype") == "http://www.w3.org/2001/XMLSchema#dateTime":
            obj = {**obj, "value": "$TIME"}
        if row["p"] == "https://seeds.local/ontology/dependencyOrigin":
            origin = json.loads(obj)
            datetime.fromisoformat(origin[2])
            origin[2] = "$TIME"
            obj = json.dumps(origin)
        return row["s"], row["p"], json.dumps(obj, sort_keys=True)
    return sorted(map(normalize, rows))


def history(value, owner):
    if value.get("owner") != owner:
        return False
    versions = value["versions"]
    return ([v["revision"] for v in versions] == list(range(1, 1 + len(versions)))
            and len(versions) == 8 and versions[0]["title"] == "Lab control"
            and versions[-2]["status"] == "closed" and versions[-1]["status"] == "open"
            and all(a["tx"] < b["tx"] for a, b in zip(versions, versions[1:])))


def current_matrix(lab, servers):
    checks = lab.result["matrix"] = []
    profile = lab.root / "history-profile.json"
    config = json.loads(profile.read_text())
    owner = {k: config[k] for k in ("store_id", "log_epoch")}
    lab.result["history_owner"] = owner
    # Explicit graph-set requests use the primary token for reads too.
    directory = lab.root / "reader/seeds"
    directory.mkdir(parents=True)
    source = lab.root / "config/seeds/config.toml"
    lab.write(directory / "config.toml", source.read_text().replace("/token", "/read-token"))
    reader = dict(lab.env, XDG_CONFIG_HOME=str(directory.parent),
                  SEEDS_GRAPH_SET_PROFILE=str(profile))
    winners = [None, None]

    def command(index, args, actor="lab", qualified=False):
        url = servers[index]
        return lab.run([lab.client, "--quipu", url, "--graph", lab.graph, "--actor", actor,
                        "--json", *args], check=False, env=reader if index and qualified else lab.env)

    def normalize(index, text):
        text = text.replace(servers[index], "$SERVER").replace(str(lab.root), "$LAB")
        if winners[index]:
            loser = "race-b" if winners[index] == "race-a" else "race-a"
            text = text.replace(winners[index], "$WINNER").replace(loser, "$LOSER")
        return text

    def pair(name, *args, expected=0, qualified=False, test=bool):
        start = len(lab.result["commands"])
        replies = [command(i, [arg[i] if isinstance(arg, tuple) else arg for arg in args],
                           qualified=qualified) for i in range(2)]
        values = []
        ok = True
        for i, reply in enumerate(replies):
            try:
                value = json.loads(normalize(i, reply.stdout))
                values.append(value)
                if name == "history":
                    ok &= history(value, owner if i else None)
                    value.pop("owner", None)
                ok &= reply.returncode == expected and test(value)
            except (ValueError, IndexError, KeyError, TypeError):
                ok = False
        checks.append({"operation": name, "commands": [start, start + 1],
                       "profile": qualified, "pass": ok and logical(values[0]) == logical(values[1])})
        return values

    def snapshot(name):
        start = len(lab.result["requests"])
        query = f"SELECT ?s ?p ?o WHERE {{ GRAPH <{lab.graph}> {{ ?s ?p ?o }} }}"
        rows = [lab.http(url, "/query", {"query": query}) for url in servers]
        values = [facts(json.loads(normalize(i, json.dumps(row["body"].get("rows", [])))))
                  for i, row in enumerate(rows)]
        ok = all(r["status"] == 200 and not r["body"]["truncated"] for r in rows)
        checks.append({"operation": name, "requests": [start, start + 1],
                       "pass": ok and bool(values[0]) and values[0] == values[1]})
        return values

    def create(step, title, *options):
        return pair(step, "create", title, "--workflow-run", "urn:lab:run",
                    "--step", step, "--visit", "1", *options)

    created = create("control", "Lab control")
    item = created[0]["id"]
    pins = tuple(str(value["tx"]) for value in created)
    pair("show_created", "show", item)
    pair("update", "update", item, "--title", "Edited lab control", "--if-revision", "1")
    before = snapshot("updated_facts")
    pair("stale", "update", item, "--title", "Stale", "--if-revision", "1",
         expected=4, test=lambda v: v["error"]["code"] == "CONFLICT")
    for strict in (False, True):
        pair("strict" if strict else "duplicate", "create", "Edited lab control",
             *(["--strict"] if strict else []), expected=5,
             test=lambda v: "near-duplicate" in v["error"]["message"] and item in v["error"]["message"])
    after = snapshot("refusals_unchanged")
    checks[-1]["pass"] &= before == after
    for qualified in (False, True):
        suffix = "_profile" if qualified else ""
        for verb, args in (("list", []), ("show", [item])):
            def pinned(v):
                items = v["issues"] if verb == "list" else v
                return len(items) == 1 and items[0]["title"] == "Lab control" and items[0]["revision"] == 1
            pair("pinned_" + verb + suffix, verb, *args, "--at", pins, qualified=qualified, test=pinned)
    # Check the historical fact directly with the owner coordinate even if
    # the client refuses its scalar --at option.
    start = len(lab.result["requests"])
    query = (f"SELECT ?title FROM <{lab.graph}> WHERE {{ <https://seeds.local/item/{item}> "
             "<https://schema.org/name> ?title }")
    historical = [lab.http(url, "/query", {"query": query, "tx": tx})
                  for url, tx in zip(servers, (int(pins[0]), {**owner, "local_tx": int(pins[1])}))]
    checks.append({"operation": "historical_fact", "requests": [start, start + 1],
                   "pass": all(r["status"] == 200 and r["body"]["rows"] == [{"title": "Lab control"}]
                               for r in historical)})
    pair("show_updated", "show", item, test=lambda v: v[0]["revision"] == 2)
    pair("comment", "comments", "add", item, "Lab comment")
    pair("comments", "comments", "list", item, test=lambda v: v[0]["text"] == "Lab comment")
    rows = snapshot("comment_facts")
    for triples in rows:
        subject = f"https://seeds.local/item/{item}/comment/1"
        checks[-1]["pass"] &= sum(s == subject for s, p, o in triples) == 6
    join = (f"SELECT ?s ?p ?o WHERE {{ GRAPH <{lab.graph}> {{ ?s <https://schema.org/parentItem> "
            f"<https://seeds.local/item/{item}> . ?s ?p ?o }} }}")
    start = len(lab.result["requests"])
    joins = [lab.http(url, "/query", {"query": join}) for url in servers]
    checks.append({"operation": "comment_join", "requests": [start, start + 1],
                   "pass": all(r["status"] == 200 and r["body"]["count"] == 6 for r in joins)
                   and facts(joins[0]["body"]["rows"]) == facts(joins[1]["body"]["rows"])})
    substring(lab, servers)
    requests = lab.result["requests"][-40:]
    checks.append({"operation": "substring", "pass": len(requests) == 40 and all(
        r["status"] == 200 and r["substring_index"] == "v6" and r["body"]["count"] == 1
        and r["body"] == requests[0]["body"] for r in requests)})
    pair("search", "search", "Edited lab control", test=lambda v: v["issues"][0]["id"] == item)
    blocker = create("blocker", "Lab prerequisite")[0]["id"]
    pair("dependency_add", "dep", "add", item, blocker)
    blocked = snapshot("blocked_facts")
    pair("ready_blocked", "ready", test=lambda v: [x["id"] for x in v] == [blocker])
    pair("dependency_remove", "dep", "remove", item, blocker)
    unblocked = snapshot("unblocked_facts")
    checks[-1]["pass"] &= all(any(blocker in o and item in s and (s, p, o) not in b
                                  for s, p, o in a) for a, b in zip(blocked, unblocked))
    pair("ready_unblocked", "ready", test=lambda v: {x["id"] for x in v} == {item, blocker})
    pair("list", "list")
    pair("limited", "list", "--limit", "1", test=lambda v: len(v["issues"]) == 1 and v["has_more"])
    pair("stats", "stats", test=lambda v: v["summary"]["total_issues"] == 2)
    pair("info", "info", test=lambda v: v["issue_count"] == 2 and v["quipu_url"] == "$SERVER")
    revision = pair("show", "show", item)[0][0]["revision"]
    actors = ("race-a", "race-b")
    races = []
    start = len(lab.result["commands"])
    for i in range(2):
        args = ["update", item, "--claim", "--if-revision", str(revision)]
        with ThreadPoolExecutor(2) as pool:
            replies = list(pool.map(lambda actor: command(i, args, actor), actors))
        exits = [r.returncode for r in replies]
        if sorted(exits) == [0, 4]:
            winners[i] = actors[exits.index(0)]
            races.append([logical(json.loads(normalize(i, r.stdout)))
                          for r in sorted(replies, key=lambda r: r.returncode)])
    checks.append({"operation": "claim_race", "commands": list(range(start, start + 4)),
                   "pass": len(races) == 2 and races[0] == races[1]
                   and races[0][0][0]["assignee"] == "$WINNER"})
    pair("winner", "show", item, test=lambda v: v[0]["assignee"] == "$WINNER"
         and v[0]["revision"] == revision + 1)
    snapshot("claimed_facts")
    pair("reset", "update", item, "--assignee", "lab")
    pair("show_claimed", "show", item)
    pair("close", "close", item, "--reason", "Disposable lab complete")
    pair("show_closed", "show", item, test=lambda v: v[0]["status"] == "closed")
    snapshot("closed_facts")
    pair("reopen", "reopen", item)
    pair("show_reopened", "show", item, test=lambda v: v[0]["status"] == "open")
    snapshot("reopened_facts")
    pair("history", "history", item, qualified=True)
    child = pair("child", "create", "Lab branch", "--parent", blocker)[0]["id"]
    leaf = pair("grandchild", "create", "Lab leaf", "--parent", child)[0]["id"]
    pair("recursive", "ready", "--parent", blocker, "--recursive",
         test=lambda v: {x["id"] for x in v} == {child, leaf})
    snapshot("tree_facts")
    lab.result["matrix_complete"] = True
    lab.save()
