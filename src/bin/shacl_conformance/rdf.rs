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
