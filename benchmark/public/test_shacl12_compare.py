"""Adversarial controls for complete RDF report and expression comparisons."""
import unittest
from shacl12_compare import compare_nodes, compare_rows, compare_reports, report_graph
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


if __name__ == "__main__":
    unittest.main()
