"""Read verified ROOT shares using the bundled RDFLib parser and engine."""

import argparse
import json
from pathlib import Path
import tempfile

from pyparsing import ParseResults
from rdflib import Graph, Literal, Namespace, RDF
from rdflib.namespace import DCTERMS
from rdflib.plugins.sparql.algebra import translateQuery
from rdflib.plugins.sparql.parser import parseQuery
from rdflib.plugins.sparql.parserutils import CompValue

from snapshot import snapshot

Q = Namespace("https://quipu.dev/ontology/")


def local_select(text):
    parsed = parseQuery(text)
    if parsed[1].name != "SelectQuery":
        raise ValueError("expected SELECT")
    # Inspect the complete parse tree, including subqueries and EXISTS,
    # then execute that same tree without reparsing the template.
    pending = [parsed]
    while pending:
        node = pending.pop()
        if isinstance(node, CompValue) and node.name in {
            "ServiceGraphPattern", "DatasetClause", "GraphGraphPattern",
        }:
            raise ValueError("expected local ROOT SELECT")
        if isinstance(node, dict):
            pending.extend(node.values())
        elif isinstance(node, (list, tuple, ParseResults)):
            pending.extend(node)
    return translateQuery(parsed)


def questions(path):
    if not path.exists():
        return {}
    graph = Graph().parse(data=path.read_bytes(), format="turtle")
    result = {}
    for subject in graph.subjects(RDF.type, Q.StoredQuery):
        if (subject, Q.parameter, None) in graph:
            raise ValueError("stored question parameters are unsupported")

        def field(predicate, optional=False):
            values = list(graph.objects(subject, predicate))
            if not values and optional:
                return ""
            if len(values) != 1 or not isinstance(values[0], Literal):
                raise ValueError(f"invalid question field {predicate}")
            return str(values[0])

        name = field(Q.queryName)
        if not name or name in result or field(Q.queryForm) != "SELECT":
            raise ValueError("expected a unique named SELECT")
        result[name] = (field(DCTERMS.description, True), local_select(field(Q.sparqlTemplate)))
    return result


def read(args, parent):
    manifest = snapshot(args.parent, parent)
    queries = questions(parent / "queries.ttl")
    result = {k: manifest.get(k) for k in ("share_id", "created_at", "producer")}
    if args.command == "questions":
        return dict(result, questions={k: v[0] for k, v in queries.items()})
    graph = Graph()
    with (parent / "export.nt").open("rb") as stream:
        graph.parse(source=stream, format="nt")
    result.update(engine="rdflib", facts=len(graph))
    if args.command == "info":
        return dict(result, questions=sorted(queries), shapes_hash_matches_manifest=True,
                    queries_hash_matches_manifest=True if "queries_hash" in manifest else None)
    if args.name not in queries or args.limit < 1:
        raise ValueError("expected a declared question and positive limit")
    description, query = queries[args.name]
    response = graph.query(query)
    rows = []
    for solution in response:
        rows.append({str(v): str(solution[v]) if solution[v] is not None else None
                     for v in response.vars})
        if len(rows) >= args.limit:
            break
    return dict(result, question=args.name, description=description, rows=rows,
                columns=list(map(str, response.vars)), row_count_shown=len(rows))


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    for command in ("info", "questions", "ask"):
        sub = commands.add_parser(command)
        sub.add_argument("parent", type=Path)
        if command == "ask":
            sub.add_argument("name")
            sub.add_argument("--limit", type=int, default=25)
    with tempfile.TemporaryDirectory() as directory:
        print(json.dumps(read(parser.parse_args(argv), Path(directory) / "parent")))


if __name__ == "__main__":
    raise SystemExit("use the verified offline.py launcher")
