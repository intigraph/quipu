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


def _blanks(term):
    """Blank nodes in a term, including those nested inside triple terms."""
    if term["kind"] == "blank":
        yield term["value"]
    elif term["kind"] == "triple":
        for part in ("subject", "predicate", "object"):
            yield from _blanks(term[part])


class UnanchoredReference(ValueError):
    """A report references a blank node the fixture graph does not contain.

    Anonymous blank nodes (``[]``, collections, reifiers) get a fresh random
    identifier on every parse, so a report from one parse cannot be joined to
    a fixture from another. Without the anchor, the comparison would fall back
    to free blank-node isomorphism of the report alone. That is the unsound
    pass fixture identity exists to refuse, so the result is UNKNOWN, never a
    pass or a fail.
    """


def fixture_rows(report_rows, fixture, sh):
    """The part of the fixture graph that gives report references their identity.

    A report that names a fixture blank node (focusNode, value, sourceShape, ...)
    or a triple term containing one only means something together with that
    node's neighbourhood in the fixture. Starting from the blank nodes the
    report references, take every fixture triple that mentions one of them,
    and repeat through any further blank nodes those triples mention. IRIs and
    literals anchor the component, so one shared bijection over report plus
    component decides whether the engine pointed at the same fixture node.
    """
    references = {sh + name for name in ("focusNode", "value", "sourceShape", "sourceConstraint")}
    wanted = {b for _, predicate, obj in report_rows
              if predicate["value"] in references for b in _blanks(obj)}
    rows = [(s, {"kind": "iri", "value": p}, o) for s, p, o in fixture]
    present = {b for s, _, o in rows for b in (*_blanks(s), *_blanks(o))}
    if missing := wanted - present:
        raise UnanchoredReference(
            f"report references {len(missing)} blank node(s) absent from the fixture graph")
    taken, chosen = set(), []
    while True:
        added = False
        for index, (s, p, o) in enumerate(rows):
            if index in taken:
                continue
            mentioned = set(_blanks(s)) | set(_blanks(o))
            if mentioned & wanted:
                taken.add(index)
                chosen.append((s, p, o))
                wanted |= mentioned
                added = True
        if not added:
            return chosen


def compare_reports(expected, actual, sh, expected_fixture=None, actual_fixture=None):
    """Strict complete-report isomorphism, including messages, paths and nested details.

    With both fixtures given, references to fixture blank nodes and triple terms
    are judged too: report and referenced fixture neighbourhood must match under
    ONE blank-node bijection, so a report that points at the wrong blank node
    fails even when its shape is right.
    """
    rdf_type = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type"
    roots = [s for s, p, o in actual if p == rdf_type and
             o == {"kind": "iri", "value": sh + "ValidationReport"}]
    if len(roots) != 1:
        return False
    observed = report_graph(actual, roots[0], sh)
    if (expected_fixture is None) != (actual_fixture is None):
        raise ValueError("fixture identity needs both fixtures or neither")
    if expected_fixture is not None:
        expected = expected + fixture_rows(expected, expected_fixture, sh)
        observed = observed + fixture_rows(observed, actual_fixture, sh)
    # Grounded predicates first makes wrong reports fail before exploring bnode permutations.
    expected = sorted(expected, key=lambda row: (row[1]["value"], row[2]["kind"] == "blank"))
    return compare_rows(expected, observed)


def needs_fixture_identity(rows, sh):
    references = {sh + name for name in ("focusNode", "value", "sourceShape", "sourceConstraint")}
    return any(predicate["value"] in references and obj["kind"] in ("blank", "triple")
               for _, predicate, obj in rows)
