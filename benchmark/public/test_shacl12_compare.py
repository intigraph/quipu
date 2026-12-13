"""Adversarial controls for complete RDF report and expression comparisons."""
import unittest
from shacl12_compare import UnanchoredReference, compare_nodes, compare_rows, compare_reports, report_graph
from shacl12 import SH, RDF


def iri(value):
    return {"kind": "iri", "value": value}


def blank(value):
    return {"kind": "blank", "value": value}


def literal(value, datatype="urn:type", language=None):
    return {"kind": "literal", "value": value, "datatype": datatype, "language": language}


class CompareTests(unittest.TestCase):
    def test_terms_keep_kind_datatype_language_and_cardinality(self):
        for other in (iri("1"), literal("1", "urn:other"), literal("1", language="en")):
            self.assertFalse(compare_nodes([literal("1")], [other]))
        self.assertFalse(compare_nodes([iri("a"), iri("a")], [iri("a")], True))
        self.assertTrue(compare_nodes([iri("a"), iri("b")], [iri("b"), iri("a")], True))
        self.assertFalse(compare_nodes([iri("a"), iri("b")], [iri("b"), iri("a")]))

    def test_blank_mapping_is_shared_bijective_and_backtracks(self):
        self.assertTrue(compare_nodes([blank("a"), blank("a")], [blank("b"), blank("b")]))
        self.assertFalse(compare_nodes([blank("a"), blank("b")], [blank("c"), blank("c")]))
        expected = [(blank("a"), iri("p"), blank("b")), (blank("b"), iri("p"), iri("end"))]
        actual = [(blank("y"), iri("p"), iri("end")), (blank("x"), iri("p"), blank("y"))]
        self.assertTrue(compare_rows(expected, actual))

    def report(self):
        return [[blank("report"), RDF + "type", iri(SH + "ValidationReport")],
                [blank("report"), SH + "conforms", literal("false")],
                [blank("report"), SH + "result", blank("result")],
                [blank("result"), SH + "value", literal("42")],
                [blank("result"), SH + "detail", blank("detail")],
                [blank("detail"), SH + "sourceShape", iri("urn:shape")]]

    def test_full_reports_detect_extra_missing_and_changed_nested_terms(self):
        actual = self.report()
        expected = report_graph(actual, blank("report"), SH)
        self.assertTrue(compare_reports(expected, actual, SH))
        self.assertFalse(compare_reports(expected, actual[:-1], SH))
        self.assertFalse(compare_reports(expected, actual + [[blank("result"), SH + "value", iri("42")]], SH))
        changed = self.report()
        changed[-1][-1] = iri("urn:wrong-shape")
        self.assertFalse(compare_reports(expected, changed, SH))

    def test_report_root_must_be_unique(self):
        actual = self.report()
        expected = report_graph(actual, blank("report"), SH)
        self.assertFalse(compare_reports(expected, actual + [[blank("other"), RDF + "type", iri(SH + "ValidationReport")]], SH))


class FixtureIdentityTests(unittest.TestCase):
    """For every reference family, the right fixture node passes and a wrong one fails."""

    def fixture(self, prefix):
        # Two blank nodes that differ only by a grounded neighbour, a triple
        # term that contains one of them, and a blank shape.
        return [[blank(prefix + "alice"), "urn:name", literal("Alice")],
                [blank(prefix + "bob"), "urn:name", literal("Bob")],
                [blank(prefix + "alice"), "urn:knows", blank(prefix + "bob")],
                [blank(prefix + "shape"), SH + "path", iri("urn:name")]]

    def report(self, prefix, focus, value=None, shape="shape"):
        rows = [[blank("r"), RDF + "type", iri(SH + "ValidationReport")],
                [blank("r"), SH + "conforms", literal("false")],
                [blank("r"), SH + "result", blank("res")],
                [blank("res"), SH + "focusNode", blank(prefix + focus)],
                [blank("res"), SH + "sourceShape", blank(prefix + shape)]]
        if value is not None:
            rows.append([blank("res"), SH + "value", value])
        return rows

    def judge(self, expected_rows, actual_rows):
        expected = report_graph(expected_rows, blank("r"), SH)
        return compare_reports(expected, actual_rows, SH, self.fixture("e-"), self.fixture("a-"))

    def test_anonymous_blank_from_another_parse_is_unknown_not_a_pass(self):
        # A [] focus node gets a fresh random id on every parse, so neither
        # report label is in its fixture. Free report isomorphism would call
        # this a pass; it must be UNKNOWN, on either side.
        with self.assertRaises(UnanchoredReference):
            self.judge(self.report("e-", "anon-7f3a"), self.report("a-", "anon-c91d"))
        with self.assertRaises(UnanchoredReference):
            self.judge(self.report("e-", "alice"), self.report("a-", "anon-c91d"))
        with self.assertRaises(UnanchoredReference):
            self.judge(self.report("e-", "alice", shape="anon-1"), self.report("a-", "alice"))

    def test_focus_node_must_be_the_same_fixture_blank_node(self):
        self.assertTrue(self.judge(self.report("e-", "alice"), self.report("a-", "alice")))
        self.assertFalse(self.judge(self.report("e-", "alice"), self.report("a-", "bob")))

    def test_source_shape_must_be_the_same_fixture_blank_node(self):
        self.assertTrue(self.judge(self.report("e-", "bob"), self.report("a-", "bob")))
        self.assertFalse(self.judge(self.report("e-", "bob"), self.report("a-", "bob", shape="alice")))

    def test_triple_term_value_keeps_its_nested_blank_identity(self):
        def edge(prefix, subject):
            return {"kind": "triple", "value": "", "subject": blank(prefix + subject),
                    "predicate": iri("urn:knows"), "object": blank(prefix + "bob")}
        right = self.report("a-", "alice", edge("a-", "alice"))
        wrong = self.report("a-", "alice", edge("a-", "bob"))
        expected = self.report("e-", "alice", edge("e-", "alice"))
        self.assertTrue(self.judge(expected, right))
        self.assertFalse(self.judge(expected, wrong))

    def test_identity_without_its_neighbourhood_is_not_a_pass(self):
        expected = report_graph(self.report("e-", "alice"), blank("r"), SH)
        stripped = [row for row in self.fixture("a-") if row[0] != blank("a-alice")]
        with self.assertRaises(UnanchoredReference):
            compare_reports(expected, self.report("a-", "alice"), SH, self.fixture("e-"), stripped)

    def test_one_sided_fixture_is_refused(self):
        expected = report_graph(self.report("e-", "alice"), blank("r"), SH)
        with self.assertRaises(ValueError):
            compare_reports(expected, self.report("a-", "alice"), SH, self.fixture("e-"), None)


if __name__ == "__main__":
    unittest.main()
