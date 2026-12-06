"""RDF term and graph comparison without erasing datatypes or blank-node identity."""
from __future__ import annotations


def match_term(expected, actual, forward, reverse):
    if expected["kind"] != actual["kind"]:
        return False
    kind = expected["kind"]
    if kind == "blank":
        left, right = expected["value"], actual["value"]
        if left in forward:
            return forward[left] == right
        if right in reverse:
            return False
        forward[left], reverse[right] = right, left
        return True
    if kind == "literal":
        return all(expected.get(k) == actual.get(k) for k in ("value", "datatype", "language"))
    if kind == "triple":
        return all(match_term(expected[k], actual[k], forward, reverse)
                   for k in ("subject", "predicate", "object"))
    return expected["value"] == actual["value"]


def compare_rows(expected, actual, ordered=False):
    """Compare multisets of term tuples with one shared blank-node bijection."""
    if len(expected) != len(actual):
        return False
    def search(position, remaining, forward, reverse):
        if position == len(expected):
            return True
        wanted = expected[position]
        candidates = range(len(remaining)) if not ordered else range(min(1, len(remaining)))
        for index in candidates:
            observed = remaining[index]
            f, r = forward.copy(), reverse.copy()
            if len(wanted) == len(observed) and all(
                    match_term(left, right, f, r) for left, right in zip(wanted, observed)):
                if search(position + 1, remaining[:index] + remaining[index + 1:], f, r):
                    return True
        return False
    return search(0, list(actual), {}, {})


def compare_nodes(expected, actual, ignore_order=False):
    return compare_rows([(node,) for node in expected], [(node,) for node in actual],
                        ordered=not ignore_order)


def report_graph(graph, root, sh):
    """Follow report structure, paths and RDF lists; source/focus/value nodes are references."""
    pending, visited, rows = [root], set(), []
    structural = {sh + "result", sh + "detail", sh + "resultPath",
                  sh + "alternativePath", sh + "inversePath", sh + "zeroOrMorePath",
                  sh + "oneOrMorePath", sh + "zeroOrOnePath",
                  "http://www.w3.org/1999/02/22-rdf-syntax-ns#first",
                  "http://www.w3.org/1999/02/22-rdf-syntax-ns#rest"}
    while pending:
        subject = pending.pop()
        identity = (subject["kind"], subject["value"])
        if identity in visited:
            continue
        visited.add(identity)
        for s, predicate, obj in graph:
            if (s["kind"], s["value"]) == identity:
                rows.append((s, {"kind": "iri", "value": predicate}, obj))
                if predicate in structural and obj["kind"] == "blank":
                    pending.append(obj)
    return rows


def compare_reports(expected, actual, sh):
    """Strict complete-report isomorphism, including messages, paths and nested details."""
    rdf_type = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type"
    roots = [s for s, p, o in actual if p == rdf_type and
             o == {"kind": "iri", "value": sh + "ValidationReport"}]
    if len(roots) != 1:
        return False
    observed = report_graph(actual, roots[0], sh)
    # Grounded predicates first makes wrong reports fail before exploring bnode permutations.
    expected = sorted(expected, key=lambda row: (row[1]["value"], row[2]["kind"] == "blank"))
    return compare_rows(expected, observed)


def needs_fixture_identity(rows, sh):
    references = {sh + name for name in ("focusNode", "value", "sourceShape", "sourceConstraint")}
    return any(predicate["value"] in references and obj["kind"] in ("blank", "triple")
               for _, predicate, obj in rows)
