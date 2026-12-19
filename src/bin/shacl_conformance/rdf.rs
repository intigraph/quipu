//! RDF 1.2 fixture inspection for the conformance runner.

use oxrdf::{NamedOrBlankNode, Term};
use serde_json::{Value, json};

pub(super) fn term(term: &Term) -> Value {
    match term {
        Term::NamedNode(node) => json!({"kind": "iri", "value": node.as_str()}),
        Term::BlankNode(node) => json!({"kind": "blank", "value": node.as_str()}),
        Term::Literal(literal) => json!({
            "kind": "literal", "value": literal.value(),
            "datatype": literal.datatype().as_str(), "language": literal.language(),
            "display": literal.to_string(),
        }),
        Term::Triple(triple) => {
            let subject: Term = triple.subject.clone().into();
            json!({"kind": "triple", "value": term.to_string(),
                "subject": self::term(&subject),
                "predicate": self::term(&Term::NamedNode(triple.predicate.clone())),
                "object": self::term(&triple.object)})
        }
    }
}

pub(super) fn inspect(data: &str, base: &str) -> Value {
    let triples = super::triples(data, base);
    let rows: Vec<_> = triples
        .iter()
        .map(|triple| {
            let subject = match &triple.subject {
                NamedOrBlankNode::NamedNode(node) => Term::NamedNode(node.clone()),
                NamedOrBlankNode::BlankNode(node) => Term::BlankNode(node.clone()),
            };
            json!([
                term(&subject),
                triple.predicate.as_str(),
                term(&triple.object)
            ])
        })
        .collect();
    json!({"triples": rows})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspection_keeps_relative_iris_and_literal_identity() {
        let out = inspect(
            "<s> <p> \"42\"^^<http://www.w3.org/2001/XMLSchema#integer> .",
            "https://example.org/fixture.ttl",
        );
        assert_eq!(out["triples"][0][0]["value"], "https://example.org/s");
        assert_eq!(out["triples"][0][2]["value"], "42");
        assert_eq!(
            out["triples"][0][2]["datatype"],
            "http://www.w3.org/2001/XMLSchema#integer"
        );
    }

    /// The harness judges which fixture blank node a report names by matching
    /// the report against the validated data in ONE label space. That only
    /// works if the engine's report keeps the data graph's blank labels.
    #[test]
    fn report_blank_focus_node_keeps_the_data_graph_label() {
        let shapes = "@prefix sh: <http://www.w3.org/ns/shacl#> . <urn:S> a sh:NodeShape ; sh:targetSubjectsOf <urn:p> ; sh:property [ sh:path <urn:p> ; sh:maxInclusive 1 ] .";
        let base = "https://example.org/test";
        let data = "_:alice <urn:p> 42 .\n_:bob <urn:p> 1 .\n";
        let report = quipu::Validator::from_turtle(shapes)
            .unwrap()
            .validate_report_turtle(data.as_bytes())
            .unwrap();
        let report = inspect(&report, base);
        let focus: Vec<_> = report["triples"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row[1] == "http://www.w3.org/ns/shacl#focusNode")
            .map(|row| row[2].clone())
            .collect();
        assert_eq!(focus.len(), 1, "one violation: {report}");
        let data = inspect(data, base);
        let alice = data["triples"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row[2]["value"] == "42")
            .map(|row| row[0].clone())
            .unwrap();
        assert_eq!(focus[0]["kind"], "blank");
        assert_eq!(
            focus[0], alice,
            "report names the data node by its own label"
        );
    }

    #[test]
    fn anonymous_focus_node_cannot_be_joined_to_a_second_parse() {
        // `[]` gets a fresh id on every parse, so the report's focus label is
        // absent from a re-parse of the same data. The harness must treat
        // that reference as UNKNOWN (unanchored), never as a pass.
        let base = "https://example.org/anon.ttl";
        let shapes = "@prefix sh: <http://www.w3.org/ns/shacl#> . <urn:S> a sh:NodeShape ; sh:targetSubjectsOf <urn:p> ; sh:property [ sh:path <urn:p> ; sh:maxInclusive 1 ] .";
        let data = "[ <urn:p> 42 ] .";
        let report = quipu::Validator::from_turtle(shapes)
            .unwrap()
            .validate_report_turtle(data.as_bytes())
            .unwrap();
        let report = inspect(&report, base);
        let focus = report["triples"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row[1] == "http://www.w3.org/ns/shacl#focusNode")
            .map(|row| row[2].clone())
            .unwrap();
        assert_eq!(focus["kind"], "blank");
        let reparsed = inspect(data, base);
        assert!(
            !reparsed["triples"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row[0] == focus || row[2] == focus),
            "an anonymous focus node must not appear joinable across parses"
        );
    }

    #[test]
    fn complete_report_preserves_typed_values() {
        let shapes = "@prefix sh: <http://www.w3.org/ns/shacl#> . <urn:S> a sh:NodeShape ; sh:targetNode <urn:n> ; sh:property [ sh:path <urn:p> ; sh:maxInclusive 1 ] .";
        let validator = quipu::Validator::from_turtle(shapes).unwrap();
        let report = validator
            .validate_report_turtle(b"<urn:n> <urn:p> 42 .")
            .unwrap();
        let graph = inspect(&report, "https://example.org/test");
        assert!(
            graph["triples"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row[1] == "http://www.w3.org/ns/shacl#value"
                    && row[2]["value"] == "42"
                    && row[2]["datatype"] == "http://www.w3.org/2001/XMLSchema#integer")
        );
    }

    #[test]
    fn inspection_accepts_rdf12_triple_terms() {
        let out = inspect(
            "<s> <p> <<( <s> <p> <o> )>> .",
            "https://example.org/fixture.ttl",
        );
        assert_eq!(out["triples"][0][2]["kind"], "triple");
    }
}
