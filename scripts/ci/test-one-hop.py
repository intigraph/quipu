"""Offline model of a scope-partitioned relationship projection."""

import unittest
from collections.abc import Mapping
from collections import defaultdict
from dataclasses import dataclass, replace
from struct import Struct
from types import MappingProxyType

DISPLAY = 100
ROW = Struct(">QQ")  # subject and object resource IDs, in assertion order


@dataclass(frozen=True)
class Evidence:
    generation: int
    observed_at: str


@dataclass(frozen=True)
class Relation:
    graph: str
    predicate: str
    subject_type: str
    object_type: str


@dataclass(frozen=True)
class Scope:
    audience: str
    relation: Relation
    direction: str


@dataclass(frozen=True)
class Assertion:
    evidence: Evidence
    audience: str
    graph: str
    predicate: str
    subject: int
    object: int


@dataclass(frozen=True)
class Answer:
    evidence: Evidence
    scope: Scope
    selected: int
    edges: tuple
    truncated: bool


@dataclass
class Meter:
    seeks: int = 0
    rows: int = 0
    octets: int = 0

    def read(self, data, offset):
        record = data[offset:offset + ROW.size]
        self.rows += 1
        self.octets += len(record)
        return ROW.unpack(record)


class Cancelled(Exception):
    pass


def resource_type(resources, key):
    # Python otherwise aliases e.g. False and 0 in dictionary keys.
    if type(key) is not int or not 0 <= key < 2**64 or key not in resources:
        raise PermissionError("unmapped resource")
    return resources[key]


@dataclass(frozen=True)
class Projection:
    evidence: Evidence
    grants: frozenset
    resources: Mapping[int, str]
    index: Mapping[tuple[Scope, int], bytes]

    @classmethod
    def build(cls, evidence, resources, grants, assertions):
        """Trusted offline compiler. Grants and resource map belong to this generation."""
        resources = dict(resources)
        for key in resources:
            resource_type(resources, key)
        grants = frozenset(grants)
        scopes = {scope for _, scope in grants}
        if any(scope.direction not in ("in", "out") for scope in scopes):
            raise ValueError("unknown direction")
        buckets = defaultdict(set)
        for edge in assertions:
            if edge.evidence != evidence:
                raise ValueError("mixed snapshots")
            relation = Relation(edge.graph, edge.predicate,
                                resource_type(resources, edge.subject),
                                resource_type(resources, edge.object))
            for direction, selected in (("out", edge.subject), ("in", edge.object)):
                scope = Scope(edge.audience, relation, direction)
                if scope in scopes:
                    buckets[scope, selected].add((edge.subject, edge.object))
        index = {key: b"".join(ROW.pack(*pair) for pair in sorted(pairs))
                 for key, pairs in buckets.items()}
        return cls(evidence, grants, MappingProxyType(resources), MappingProxyType(index))

    def lookup(self, principal, scope, selected, expected, cancelled, meter):
        if (principal, scope) not in self.grants:
            raise PermissionError("no exact grant")
        if expected != self.evidence:
            raise ValueError("snapshot mismatch")
        kind = (scope.relation.subject_type if scope.direction == "out"
                else scope.relation.object_type)
        if resource_type(self.resources, selected) != kind:
            raise PermissionError("unmapped or wrong resource type")
        if cancelled():
            raise Cancelled
        meter.seeks += 1
        data = self.index.get((scope, selected), b"")
        rows = []
        for offset in range(0, min(len(data), ROW.size * (DISPLAY + 1)), ROW.size):
            if cancelled():
                raise Cancelled
            rows.append(meter.read(data, offset))
        if cancelled():
            raise Cancelled
        return Answer(self.evidence, scope, selected, tuple(rows[:DISPLAY]),
                      len(rows) > DISPLAY)


STAMP = Evidence(7, "2025-01-01T00:00:00Z")
REL = Relation("urn:g", "urn:links", "urn:resource", "urn:resource")
OUT = Scope("public", REL, "out")
IN = replace(OUT, direction="in")
PRIVATE = replace(OUT, audience="private")
GRANTS = {("reader", OUT), ("reader", IN), ("editor", PRIVATE)}


def edge(subject, obj):
    return Assertion(STAMP, "public", REL.graph, REL.predicate, subject, obj)


def fixture(degree):
    resources = dict.fromkeys(range(2 * degree + 1), REL.subject_type)
    assertions = (row for i in range(degree, 0, -1)
                  for row in (edge(0, i), edge(degree + i, 0)))
    return Projection.build(STAMP, resources, GRANTS, assertions)


class LookupTests(unittest.TestCase):
    def test_cost_and_order(self):
        for name, degree in (("empty", 0), ("typical", 8), ("full", 100),
                             ("overflow", 101), ("high", 50_000)):
            projection = fixture(degree)
            for scope in (OUT, IN):
                with self.subTest(name=name, direction=scope.direction):
                    meter = Meter()
                    answer = projection.lookup("reader", scope, 0, STAMP, lambda: False, meter)
                    expected = tuple((0, i) if scope == OUT else (degree + i, 0)
                                     for i in range(1, min(degree, 100) + 1))
                    self.assertEqual(answer, Answer(STAMP, scope, 0, expected, degree > 100))
                    examined = min(degree, 101)
                    self.assertEqual(meter, Meter(1, examined, examined * 16))
                    print(name, scope.direction, meter, "displayed", len(answer.edges),
                          "truncated", answer.truncated)

    def test_isolation(self):
        resources = dict.fromkeys(range(1004), REL.subject_type)
        resources[1003] = "urn:other"
        hidden = [replace(edge(0, i), audience="private") for i in range(1, 1001)]
        visible = edge(0, 1001)
        projection = Projection.build(STAMP, resources, GRANTS, hidden + [
            visible, visible, edge(0, 1003), edge(1001, 1002), edge(1002, 0),
            replace(edge(0, 1), graph="urn:other"),
            replace(edge(0, 2), predicate="urn:other")])
        for scope, pair in ((OUT, (0, 1001)), (IN, (1002, 0))):
            meter = Meter()
            answer = projection.lookup("reader", scope, 0, STAMP, lambda: False, meter)
            self.assertEqual(answer.edges, (pair,))
            self.assertEqual(meter, Meter(1, 1, 16))

    def test_denied_before_seek(self):
        projection = fixture(1)
        meter = Meter()
        for principal, scope, selected in (
            ("reader", OUT, False), ("reader", IN, 0.0),
            ("unknown", OUT, 0), ("reader", PRIVATE, 0), ("editor", OUT, 0),
            ("editor", replace(PRIVATE, direction="in"), 0), ("reader", OUT, 99),
            ("reader", replace(OUT, direction="both"), 0),
            ("reader", replace(OUT, relation=replace(REL, graph="urn:other")), 0),
        ):
            with self.assertRaises(PermissionError):
                projection.lookup(principal, scope, selected, STAMP, lambda: False, meter)
        self.assertEqual(meter, Meter())

    def test_distinct_types(self):
        out = replace(OUT, relation=replace(REL, object_type="urn:target"))
        incoming = replace(out, direction="in")
        projection = Projection.build(STAMP, {0: REL.subject_type, 1: "urn:target"},
                                      {("reader", out), ("reader", incoming)},
                                      [edge(0, 1), edge(1, 0)])
        for scope, selected in ((out, 0), (incoming, 1)):
            meter = Meter()
            with self.assertRaises(PermissionError):
                projection.lookup("reader", scope, 1 - selected, STAMP, lambda: False, meter)
            self.assertEqual(meter, Meter())
            answer = projection.lookup("reader", scope, selected, STAMP, lambda: False, meter)
            self.assertEqual(answer.edges, ((0, 1),))

    def test_snapshot_and_identity(self):
        resources = {0: REL.subject_type}
        with self.assertRaises(PermissionError):
            Projection.build(STAMP, resources, GRANTS, [edge(0, 1)])
        for other in (replace(STAMP, generation=8),
                      replace(STAMP, observed_at="2025-01-02T00:00:00Z")):
            with self.assertRaises(ValueError):
                Projection.build(STAMP, resources, GRANTS,
                                 [edge(0, 0), replace(edge(0, 0), evidence=other)])
            meter = Meter()
            with self.assertRaises(ValueError):
                fixture(1).lookup("reader", IN, 0, other, lambda: False, meter)
            self.assertEqual(meter, Meter())

    def test_cancellation(self):
        projection = fixture(102)
        for scope in (OUT, IN):
            for stop in (0, 3, 101):
                meter = Meter()
                with self.assertRaises(Cancelled):
                    projection.lookup("reader", scope, 0, STAMP,
                                      lambda: meter.rows >= stop, meter)
                self.assertEqual(meter, Meter(int(stop > 0), stop, 16 * stop))


if __name__ == "__main__":
    unittest.main()
