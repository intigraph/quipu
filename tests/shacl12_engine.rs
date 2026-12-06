//! Consumer controls for the pinned SHACL engine.

#![cfg(feature = "shacl")]

use quipu::validate_shapes;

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
