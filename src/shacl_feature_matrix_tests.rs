use super::*;

const PREFIX: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> .
    @prefix ex: <https://example.org/> .
    @prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .";

fn document(body: &str) -> String {
    format!("{PREFIX}\nex:S a sh:NodeShape; sh:targetNode ex:n .\n{body}")
}

fn annotation_fixtures() -> Vec<(String, String)> {
    [
        ("severity", "sh:Warning"),
        ("message", "\"advisory\""),
        ("deactivated", "true"),
    ]
    .into_iter()
    .map(|(term, value)| {
        (
            format!("sh:{term} constraint annotation"),
            document(&format!("<<( ex:S sh:minCount 1 )>> sh:{term} {value} .")),
        )
    })
    .collect()
}

fn assert_reason(error: &str, feature: &str) {
    assert!(
        error.contains(feature)
            || (feature.ends_with("constraint annotation")
                && (error.contains("SHACL parse error")
                    || error.contains("shape digest: Parser error"))),
        "{feature}: {error}"
    );
}

fn fixtures() -> Vec<(String, String)> {
    let mut fixtures = Vec::new();
    for (term, value) in [
        ("singleLine", "true"),
        ("someValue", "[ sh:class ex:C ]"),
        ("memberShape", "[ sh:class ex:C ]"),
        ("minListLength", "1"),
        ("maxListLength", "2"),
        ("uniqueMembers", "true"),
        ("rootClass", "ex:C"),
        ("uniqueValuesFor", "ex:key"),
        ("condition", "[ sh:class ex:C ]"),
        ("values", "[ sh:path ex:q ]"),
        ("shape", "ex:Other"),
        ("sparql", "ex:V"),
        ("select", "\"SELECT $this WHERE {}\""),
        ("ask", "\"ASK {}\""),
        ("validator", "ex:V"),
        ("nodeValidator", "ex:V"),
        ("propertyValidator", "ex:V"),
        ("sparqlExpr", "\"STR($this)\""),
        ("bodyExpression", "[ sh:path ex:q ]"),
        ("rule", "ex:Rule"),
        ("construct", "\"CONSTRUCT {} WHERE {}\""),
        ("dataGraph", "ex:Data"),
        ("shapesGraph", "ex:Shapes"),
        ("conformsToShapesGraph", "ex:Shapes"),
        ("entailment", "ex:Regime"),
    ] {
        fixtures.push((
            format!("sh:{term}"),
            document(&format!("ex:S sh:{term} {value} .")),
        ));
    }
    for class in [
        "ShapeClass",
        "SPARQLConstraint",
        "SPARQLSelectValidator",
        "SPARQLAskValidator",
        "ConstraintComponent",
        "SPARQLConstraintComponent",
        "SelectExpression",
        "SPARQLExprExpression",
        "SPARQLFunction",
        "ListParameterExpressionFunction",
        "SPARQLTarget",
        "SPARQLTargetType",
        "SPARQLRule",
    ] {
        fixtures.push((
            format!("sh:{class}"),
            document(&format!("ex:S a sh:{class} .")),
        ));
    }
    for (term, value, reason) in [
        ("closed", "sh:ByTypes", "ByTypes"),
        ("class", "(ex:C ex:D)", "list parameter"),
        ("datatype", "(ex:A ex:B)", "list parameter"),
        ("nodeKind", "(sh:IRI sh:Literal)", "list parameter"),
        ("nodeKind", "sh:TripleTerm", "TripleTerm"),
        ("equals", "[ sh:inversePath ex:q ]", "path parameter"),
        ("disjoint", "[ sh:inversePath ex:q ]", "path parameter"),
        ("lessThan", "[ sh:inversePath ex:q ]", "path parameter"),
        (
            "lessThanOrEquals",
            "[ sh:inversePath ex:q ]",
            "path parameter",
        ),
        ("defaultValue", "[ sh:path ex:q ]", "computed expression"),
    ] {
        fixtures.push((
            format!("sh:{term} {reason}"),
            document(&format!(
                "ex:S sh:property [ sh:path ex:p; sh:{term} {value} ] ."
            )),
        ));
    }
    fixtures
}

#[test]
fn feature_matrix_each_term_has_a_named_refusal() {
    for (feature, turtle) in fixtures() {
        let found = find_unsupported(&turtle).unwrap().expect(&feature);
        assert_eq!(found.feature, feature);
        assert!(
            found.node == "https://example.org/S"
                || found.shape.as_deref() == Some("https://example.org/S")
        );
        let error = refuse_unsupported_shapes(&turtle).unwrap_err().to_string();
        assert!(error.contains(&feature), "{error}");
    }
}

#[test]
fn feature_matrix_identity_and_metadata_controls() {
    for body in [
        "ex:S sh:name \"sh:singleLine\"; sh:description \"sh:ShapeClass\"; sh:defaultValue sh:SPARQLFunction . # sh:rule",
        "ex:S ex:annotation sh:ShapeClass; sh:class ex:C; sh:datatype ex:T; sh:nodeKind sh:IRI; sh:closed true .",
        "ex:S sh:equals ex:p; sh:disjoint ex:q; sh:lessThan ex:r; sh:lessThanOrEquals ex:s; sh:defaultValue 1 .",
        "ex:S sh:severity sh:Trace; sh:message \"advisory\"; sh:deactivated true; sh:codeIdentifier \"x\"; sh:codeType ex:T; sh:unit ex:m; sh:intent \"intent\"; sh:agentInstruction \"note\" .",
        "ex:S sh:in (ex:A ex:B); sh:ignoredProperties (ex:p); sh:languageIn (\"en\"); sh:and (ex:A); sh:or (ex:B); sh:xone (ex:C) .",
        "ex:S sh:prefixes ex: . ex: sh:declare [ sh:prefix \"ex\"; sh:namespace \"https://example.org/\" ] .",
        "ex:S a \"http://www.w3.org/ns/shacl#ShapeClass\" .",
    ] {
        assert_eq!(find_unsupported(&document(body)).unwrap(), None, "{body}");
    }
    for (feature, turtle) in fixtures() {
        // Turtle spelling and activation do not affect RDF identity admission.
        let turtle = turtle
            .replace("@prefix sh:", "@prefix other:")
            .replace("sh:", "other:");
        assert_eq!(find_unsupported(&turtle).unwrap().unwrap().feature, feature);
        let turtle = format!("{turtle}\nex:S sh:deactivated true .")
            .replace("sh:deactivated", "other:deactivated");
        assert!(find_unsupported(&turtle).unwrap().is_some());
    }
}

#[test]
fn feature_matrix_list_identity_includes_named_empty_and_cyclic_heads() {
    for term in ["class", "datatype", "nodeKind"] {
        for body in [
            format!("ex:S sh:{term} rdf:nil ."),
            format!("ex:S sh:{term} ex:List . ex:List rdf:first ex:C; rdf:rest rdf:nil ."),
            format!("ex:List rdf:rest ex:List; rdf:first ex:C . ex:S sh:{term} ex:List ."),
        ] {
            assert_eq!(
                find_unsupported(&document(&body)).unwrap().unwrap().feature,
                format!("sh:{term} list parameter")
            );
        }
    }
    assert!(find_unsupported(&document("ex:S sh:singleLine true . [ broken")).is_err());
}

#[cfg(feature = "shacl")]
#[test]
fn feature_matrix_constraint_annotations_refuse() {
    for (term, value) in [
        ("severity", "sh:Warning"),
        ("message", "\"advisory\""),
        ("deactivated", "true"),
    ] {
        let turtle = document(&format!("<<( ex:S sh:minCount 1 )>> sh:{term} {value} ."));
        let error = refuse_unsupported_shapes(&turtle).unwrap_err().to_string();
        assert!(
            error.contains(&format!("sh:{term} constraint annotation"))
                || error.contains("SHACL parse error"),
            "{error}"
        );
    }
}

#[cfg(feature = "shacl")]
#[test]
fn feature_matrix_registry_replacement_and_request_are_atomic() {
    use crate::{Store, shacl::Validator};
    let mut store = Store::open_in_memory().unwrap();
    let original = document("ex:S sh:description \"keep exact bytes\" .");
    store
        .load_shapes("control", &original, "2026-12-01T00:00:00Z")
        .unwrap();
    let before = store.list_shapes().unwrap();
    let head = store.latest_tx_id().unwrap();
    for (feature, turtle) in fixtures().into_iter().chain(annotation_fixtures()) {
        let request_error = Validator::from_turtle(&turtle)
            .err()
            .expect(&feature)
            .to_string();
        for name in ["new", "control"] {
            let error = store
                .load_shapes(name, &turtle, "2026-12-02T00:00:00Z")
                .unwrap_err()
                .to_string();
            assert_reason(&error, &feature);
            assert_reason(&request_error, &feature);
            assert_eq!(error.contains(REFUSAL), request_error.contains(REFUSAL));
            assert_eq!(store.list_shapes().unwrap(), before);
            assert_eq!(store.latest_tx_id().unwrap(), head);
        }
    }
}

#[test]
fn feature_matrix_unpack_preflights_all_sets_before_any_receiver_change() {
    use crate::{
        Store,
        pack::{self, PackOptions},
    };
    let dir = tempfile::tempdir().unwrap();
    let artifact = dir.path().join("source.db");
    let artifact = artifact.to_str().unwrap();
    let receiver = dir.path().join("receiver.db");
    let receiver = receiver.to_str().unwrap();
    let mut source = Store::open_in_memory().unwrap();
    crate::share_scrub::seed_test_catalogue(&mut source);
    source.overlay_create("urn:example:graph", 0).unwrap();
    for name in ["a-supported", "z-unsupported"] {
        source
            .load_shapes(name, "# supported", "2026-12-01T00:00:00Z")
            .unwrap();
    }
    pack::pack(
        &source,
        "urn:example:graph",
        artifact,
        &PackOptions {
            shapes: vec!["a-supported".into(), "z-unsupported".into()],
            ..Default::default()
        },
        "2026-12-01T00:00:00Z",
    )
    .unwrap();
    let mut dest = Store::open(receiver).unwrap();
    dest.load_shapes("a-supported", "# receiver bytes", "2026-12-01T00:00:00Z")
        .unwrap();
    let head = dest.latest_tx_id().unwrap();
    let before = dest.list_shapes().unwrap();
    drop(dest);
    for (feature, turtle) in fixtures().into_iter().chain(annotation_fixtures()) {
        // Model a valid historical artifact whose unsupported definitions
        // predate the current producer admission gate.
        let conn = rusqlite::Connection::open(artifact).unwrap();
        conn.execute(
            "UPDATE shapes SET turtle=?1 WHERE name='z-unsupported'",
            [&turtle],
        )
        .unwrap();
        drop(conn);
        let (_, hash, _) = pack::verify(artifact).unwrap();
        let conn = rusqlite::Connection::open(artifact).unwrap();
        conn.execute(
            "UPDATE pack_manifest SET content_hash=?1 WHERE id=1",
            [hash],
        )
        .unwrap();
        drop(conn);
        assert!(pack::verify(artifact).unwrap().2);
        let error = pack::unpack(artifact, receiver, None, "2026-12-02T00:00:00Z")
            .unwrap_err()
            .to_string();
        assert_reason(&error, &feature);
        let dest = Store::open(receiver).unwrap();
        assert_eq!(dest.list_shapes().unwrap(), before);
        assert_eq!(dest.latest_tx_id().unwrap(), head);
        assert!(dest.lookup("urn:example:graph").unwrap().is_none());
    }
}

#[test]
fn feature_matrix_full_iris_nested_and_unreachable_terms() {
    for body in [
        "ex:S <http://www.w3.org/ns/shacl#singleLine> true .",
        "ex:S a <http://www.w3.org/ns/shacl#ShapeClass> .",
        "ex:Untargeted sh:singleLine true .",
        "ex:S sh:property [ sh:path ex:p; sh:singleLine true ] .",
        "ex:S sh:or ( [ sh:singleLine true ] ) .",
    ] {
        assert!(find_unsupported(&document(body)).unwrap().is_some());
    }
}

#[test]
fn feature_matrix_registry_cannot_split_list_parameters_across_sets() {
    use crate::Store;
    let parameter = document("ex:S sh:class ex:List .");
    let list = document("ex:List rdf:first ex:C; rdf:rest rdf:nil .");
    for (first, second) in [(&parameter, &list), (&list, &parameter)] {
        let mut store = Store::open_in_memory().unwrap();
        store
            .load_shapes("first", first, "2026-12-01T00:00:00Z")
            .unwrap();
        let head = store.latest_tx_id().unwrap();
        let before = store.list_shapes().unwrap();
        let error = store
            .load_shapes("second", second, "2026-12-02T00:00:00Z")
            .unwrap_err()
            .to_string();
        assert!(error.contains("sh:class list parameter"), "{error}");
        assert_eq!(store.latest_tx_id().unwrap(), head);
        assert_eq!(store.list_shapes().unwrap(), before);
    }
}

#[test]
fn feature_matrix_unpack_checks_list_heads_in_receiver_shapes() {
    use crate::{
        Store,
        pack::{self, PackOptions},
    };
    let parameter = document("ex:S sh:class ex:List .");
    let list = document("ex:List rdf:first ex:C; rdf:rest rdf:nil .");
    for (local, incoming) in [(&parameter, &list), (&list, &parameter)] {
        let dir = tempfile::tempdir().unwrap();
        let artifact = dir.path().join("source.db");
        let receiver = dir.path().join("receiver.db");
        let mut source = Store::open_in_memory().unwrap();
        crate::share_scrub::seed_test_catalogue(&mut source);
        source.overlay_create("urn:example:graph", 0).unwrap();
        source
            .load_shapes("incoming", incoming, "2026-12-01T00:00:00Z")
            .unwrap();
        pack::pack(
            &source,
            "urn:example:graph",
            artifact.to_str().unwrap(),
            &PackOptions {
                shapes: vec!["incoming".into()],
                ..Default::default()
            },
            "2026-12-01T00:00:00Z",
        )
        .unwrap();
        let mut dest = Store::open(receiver.to_str().unwrap()).unwrap();
        dest.load_shapes("local", local, "2026-12-01T00:00:00Z")
            .unwrap();
        let before = dest.list_shapes().unwrap();
        let head = dest.latest_tx_id().unwrap();
        drop(dest);
        let error = pack::unpack(
            artifact.to_str().unwrap(),
            receiver.to_str().unwrap(),
            None,
            "2026-12-02T00:00:00Z",
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("sh:class list parameter"), "{error}");
        let dest = Store::open(receiver.to_str().unwrap()).unwrap();
        assert_eq!(dest.list_shapes().unwrap(), before);
        assert_eq!(dest.latest_tx_id().unwrap(), head);
        assert!(dest.lookup("urn:example:graph").unwrap().is_none());
    }
}
