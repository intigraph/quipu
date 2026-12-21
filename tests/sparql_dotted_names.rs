//! Regression tests for SPARQL prefixed names with multiple interior dots.
use oxrdfio::RdfFormat;
use quipu::{
    rdf::ingest_rdf, sparql::query, sparql_structure::parse_update, store::Store, types::Value,
};

const PREFIX: &str = "PREFIX a: <http://example.org/> PREFIX q: <http://example.org/ns#>";

fn fixture() -> Store {
    let mut store = Store::open_in_memory().unwrap();
    ingest_rdf(
        &mut store,
        b"<http://example.org/note> <http://example.org/ns#about> <http://example.org/item-abc.36.3> .".as_slice(),
        RdfFormat::Turtle,
        None,
        "2026-01-01T00:00:00Z",
        None,
        None,
    ).unwrap();
    store
}

#[test]
fn dotted_object_matches_the_full_iri() {
    let store = fixture();
    for object in [
        "a:item-abc.36.3 .",
        "a:item-abc.36.3.",
        "<http://example.org/item-abc.36.3> .",
    ] {
        let result = query(
            &store,
            &format!(
                "{PREFIX} SELECT ?s WHERE {{
            VALUES ?s {{ <http://example.org/note> }}
            a:note q:about {object}
        }} LIMIT 2"
            ),
        )
        .unwrap();
        assert_eq!(result.rows().len(), 1);
        let Value::Ref(id) = result.rows()[0]["s"] else {
            panic!("expected an IRI")
        };
        assert_eq!(store.resolve(id).unwrap(), "http://example.org/note");
    }
}

#[test]
fn values_does_not_split_a_decimal_suffix() {
    let store = fixture();
    let result = query(
        &store,
        &format!("{PREFIX} SELECT ?s WHERE {{ VALUES ?s {{ a:item-abc.36.3 }} }}"),
    )
    .unwrap();
    assert_eq!(result.rows().len(), 1);
    let Value::Ref(id) = result.rows()[0]["s"] else {
        panic!("expected an IRI")
    };
    assert_eq!(
        store.resolve(id).unwrap(),
        "http://example.org/item-abc.36.3"
    );
}

#[test]
fn update_preserves_other_dotted_tokens() {
    let update = format!(
        r#"{PREFIX} INSERT DATA {{
        _:node.1.2 q:about a:x.1..2.three. # a:comment.1.2
        <urn:a:x.1.2> q:about "a:x.1.2" .
    }}"#
    );
    let parsed = parse_update(spargebra::SparqlParser::new(), &update)
        .unwrap()
        .unwrap()
        .to_string();
    for expected in [
        "<http://example.org/x.1..2.three>",
        "<urn:a:x.1.2>",
        r#""a:x.1.2""#,
    ] {
        assert!(parsed.contains(expected), "{parsed}");
    }
}
