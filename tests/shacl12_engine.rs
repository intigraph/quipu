//! Consumer controls for the pinned SHACL engine.

#![cfg(feature = "shacl")]

use quipu::{Store, validate_shapes};
use serde_json::json;

fn write(store: &mut Store, shapes: &str, data: &str) -> quipu::Result<serde_json::Value> {
    quipu::tool_knot(
        store,
        &json!({"shapes": shapes, "turtle": data,
        "timestamp": "2026-01-01T00:00:00Z"}),
    )
}

#[test]
fn graph_dependent_shapes_refuse_incremental_writes_and_preserve_the_store() {
    for constraint in [
        "sh:targetWhere [ sh:class ex:Person ] ; sh:class ex:Person",
        "sh:targetNode ex:n ; sh:expression true",
        "sh:targetNode ex:n ; sh:nodeByExpression ex:T",
    ] {
        let shapes = format!(
            "@prefix sh: <http://www.w3.org/ns/shacl#> .
            @prefix ex: <https://example.org/> . ex:S a sh:NodeShape ; {constraint} .
            ex:T a sh:NodeShape ; sh:class ex:Person ."
        );
        let mut store = Store::open_in_memory().unwrap();
        let first = "<https://example.org/n> a <https://example.org/Person> .";
        assert!(validate_shapes(&shapes, first).unwrap().conforms);
        assert_eq!(write(&mut store, &shapes, first).unwrap()["conforms"], true);
        let result = write(
            &mut store,
            &shapes,
            "<https://example.org/n> a <https://example.org/Person> ; <https://example.org/name> \"Ada\" .",
        );
        assert!(
            matches!(result, Err(quipu::Error::CannotVerify(ref message))
            if message.contains("require a complete graph")),
            "{result:?}"
        );
        let entity = store.lookup("https://example.org/n").unwrap().unwrap();
        assert_eq!(store.entity_facts(entity).unwrap().len(), 1);
    }
}

#[test]
fn direct_transactions_check_expression_constraints_on_a_fresh_graph() {
    let shapes = "@prefix sh: <http://www.w3.org/ns/shacl#> .
        <https://example.org/S> a sh:NodeShape ; sh:targetNode <https://example.org/n> ;
        sh:expression false .";
    let mut store = Store::open_in_memory().unwrap();
    let datum = quipu::Datum {
        entity: store.intern("https://example.org/n").unwrap(),
        attribute: store.intern("https://example.org/name").unwrap(),
        value: quipu::Value::Str("Ada".into()),
        valid_from: "2026-01-01T00:00:00Z".into(),
        valid_to: None,
        op: quipu::Op::Assert,
    };
    let result = store.with_write_shapes(Some(shapes), |store| {
        store.transact(&[datum], "2026-01-01T00:00:00Z", None, None)
    });
    assert!(
        matches!(result, Err(quipu::Error::ValidationFailed { .. })),
        "{result:?}"
    );
}

#[test]
fn target_where_selects_only_matching_nodes() {
    let shapes = r#"
        @prefix sh: <http://www.w3.org/ns/shacl#> .
        @prefix ex: <https://example.org/> .
        ex:Adult a sh:NodeShape ;
            sh:targetWhere [ sh:class ex:Person ; sh:property [
                sh:path ex:age ; sh:minCount 1 ; sh:minInclusive 18
            ] ] ;
            sh:property [ sh:path ex:name ; sh:minCount 1 ] .
    "#;
    let child = "<https://example.org/child> a <https://example.org/Person> ; <https://example.org/age> 17 .";
    assert!(validate_shapes(shapes, child).unwrap().conforms);
    let adult = "<https://example.org/adult> a <https://example.org/Person> ; <https://example.org/age> 18 .";
    let report = validate_shapes(shapes, adult).unwrap();
    assert!(!report.conforms);
    assert_eq!(report.violations, 1);
    assert_eq!(report.results[0].focus_node, "https://example.org/adult");
    let complete =
        format!("{adult} <https://example.org/adult> <https://example.org/name> \"Ada\" .");
    assert!(validate_shapes(shapes, &complete).unwrap().conforms);
}

#[test]
fn string_length_counts_characters_instead_of_utf8_bytes() {
    let shapes = r#"
        @prefix sh: <http://www.w3.org/ns/shacl#> .
        @prefix ex: <https://example.org/> .
        ex:S a sh:PropertyShape ; sh:targetNode ex:n ; sh:path ex:name ;
            sh:minLength 2 ; sh:maxLength 2 .
    "#;
    for (value, conforms) in [("é", false), ("é水", true), ("é水a", false)] {
        let data = format!("<https://example.org/n> <https://example.org/name> \"{value}\" .");
        assert_eq!(
            validate_shapes(shapes, &data).unwrap().conforms,
            conforms,
            "{value}"
        );
    }
}
