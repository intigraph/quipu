"""Release competency gates against the pendant's own imported registry."""

import json
import re


def definitions(path, minter):
    queries = json.loads(path.read_text())
    if not isinstance(queries, list) or not queries:
        raise ValueError("repository competency definitions missing")
    names = set()
    # Ask the entity minter itself; never duplicate the public namespace here.
    prefixes = [minter("http://aegis.gastown.local/ontology/" + kind + "/quipu/scope")[:-5]
                for kind in ("doc", "code")]
    for query in queries:
        name = query.get("name")
        if not isinstance(name, str) or not re.fullmatch(r"repository_[a-z_]+", name) or name in names:
            raise ValueError("repository competency name invalid or duplicate")
        names.add(name)
        template = query.get("template", "")
        if any('STRSTARTS(STR(?s), "' + prefix + '")' not in template for prefix in prefixes):
            raise ValueError("repository competency filters differ from the entity minter: " + name)
    return queries


def verify_receiver(binary, database, queries, namespace, mcp):
    if not isinstance(namespace, str) or not re.fullmatch(r"[A-Za-z0-9._-]+", namespace):
        raise ValueError("repository competency import namespace missing")
    names = [namespace + "/" + query["name"] for query in queries]
    # Ask the imported definitions, not separately registered replacement text.
    results = mcp(binary, database, [("quipu_ask", {"name": name}) for name in names])
    if len(results) != len(queries):
        raise ValueError("repository competency results incomplete")
    counts = {}
    for query, name, result in zip(queries, names, results):
        rows = result.get("rows")
        count = result.get("count")
        if (result.get("query") != name or result.get("sparql") != query["template"]
                or result.get("truncated") is not False or result.get("error") is not None
                or any(result.get(key, False) is not False for key in ("partial", "has_more"))
                or not isinstance(rows, list) or not rows
                or type(count) is not int or count != len(rows)):
            raise ValueError("repository competency query empty or incomplete: " + query["name"])
        counts[query["name"]] = count
    return counts
