use super::*;
use crate::{Datum, Op};

const PREFIX: &str = "PREFIX quipu: <urn:quipu:> ";

fn fixture() -> Store {
    let mut store = Store::open_in_memory().unwrap();
    store.search_config_mut().keyword = true;
    store.search_config_mut().named_graphs = true;
    store.initialize_lexical_index().unwrap();
    for graph in ["urn:g1", "urn:g2"] {
        let gid = store.graph_create(graph).unwrap();
        for (entity, label) in [
            ("urn:a", "orchard"),
            ("urn:b", "orchard orchard apple"),
            ("urn:c", "pear"),
        ] {
            let e = store.intern(entity).unwrap();
            let a = store
                .intern("http://www.w3.org/2000/01/rdf-schema#label")
                .unwrap();
            let datum = Datum {
                entity: e,
                attribute: a,
                value: Value::Str(label.into()),
                valid_from: "2026-01-01T00:00:00Z".into(),
                valid_to: None,
                op: Op::Assert,
            };
            store
                .transact_to_graph(&[datum], "2026-01-01T00:00:00Z", None, None, gid)
                .unwrap();
        }
    }
    store
}

fn run(store: &Store, text: &str) -> QueryResult {
    query(store, &format!("{PREFIX}{text}")).unwrap()
}

#[test]
fn text_match_ranked_join_matches_keyword_search() {
    let store = fixture();
    let graph = store.lookup("urn:g1").unwrap().unwrap();
    let hits = store
        .keyword_search_hits_in_graphs("orchard", 100, None, None, &[graph])
        .unwrap();
    let result = run(
        &store,
        r#"SELECT ?s ?score ?label WHERE {
        GRAPH <urn:g1> { ?s quipu:textMatch "orchard"; quipu:textScore ?score;
            <http://www.w3.org/2000/01/rdf-schema#label> ?label }
    } ORDER BY DESC(?score) ?s"#,
    );
    assert_eq!(result.rows().len(), hits.len());
    for (row, hit) in result.rows().iter().zip(hits) {
        assert_eq!(row["s"], Value::Ref(hit.matched.entity_id));
        assert_eq!(row["score"], Value::Float(hit.matched.score));
        assert!(row.contains_key("label"));
    }
    let simple = run(
        &store,
        r#"SELECT ?s { GRAPH <urn:g1> { ?s quipu:textMatch "orchard" } }"#,
    );
    assert_eq!(simple.rows().len(), 2);
    assert!(
        run(&store, r#"SELECT ?s { ?s quipu:textMatch "orchard" }"#)
            .rows()
            .is_empty()
    );
}

#[test]
fn text_match_datasets_graph_variables_and_aggregates() {
    let store = fixture();
    for text in [
        r#"SELECT ?s FROM <urn:g1> { ?s quipu:textMatch "orchard" }"#,
        r#"SELECT ?s FROM NAMED <urn:g1> { GRAPH ?g { ?s quipu:textMatch "orchard" } }"#,
        r#"SELECT ?s { GRAPH <urn:g1> { ?s quipu:textMatch "orchard" } FILTER(?s = <urn:a>) }"#,
        r#"SELECT ?s { GRAPH <urn:g1> { ?s quipu:textMatch "orchard"; quipu:textScore ?score } FILTER(?score > 0) }"#,
    ] {
        let expected = if text.contains("urn:a") { 1 } else { 2 };
        assert_eq!(run(&store, text).rows().len(), expected, "{text}");
    }
    let variable = run(
        &store,
        r#"SELECT ?s ?g { GRAPH ?g { ?s quipu:textMatch "orchard" } }"#,
    );
    assert_eq!(variable.rows().len(), 4);
    assert!(variable.rows().iter().all(|r| r.contains_key("g")));
    assert_eq!(
        run(
            &store,
            r#"SELECT (COUNT(*) AS ?n) { GRAPH <urn:g1> { ?s quipu:textMatch "orchard" } }"#
        )
        .rows()[0]["n"],
        Value::Int(2)
    );
    for text in [
        r#"SELECT * FROM NAMED <urn:g2> { GRAPH <urn:g1> { ?s quipu:textMatch "orchard" } }"#,
        r#"SELECT * { GRAPH <urn:missing> { ?s quipu:textMatch "orchard" } }"#,
    ] {
        assert!(run(&store, text).rows().is_empty());
    }
}

#[test]
fn text_match_refuses_invalid_or_incomplete_execution() {
    let mut store = fixture();
    for text in [
        "SELECT * { ?s quipu:textMatch ?query }",
        "SELECT * { ?s quipu:textScore ?score }",
        "SELECT * { ?s quipu:textMatch 42 }",
        r#"SELECT * { ?s quipu:textMatch "orchard"; quipu:textScore ?s }"#,
    ] {
        assert!(query(&store, &format!("{PREFIX}{text}")).is_err(), "{text}");
    }
    let text =
        format!(r#"{PREFIX}SELECT * {{ GRAPH <urn:g1> {{ ?s quipu:textMatch "orchard" }} }}"#);
    let small = TemporalContext {
        materialization_cap: Some(1),
        ..Default::default()
    };
    assert!(matches!(
        query_temporal(&store, &text, &small),
        Err(Error::QueryComplexity { .. })
    ));
    let expired = TemporalContext {
        deadline: Some(crate::time::Deadline::after_millis(0)),
        ..Default::default()
    };
    assert!(matches!(
        query_temporal(&store, &text, &expired),
        Err(Error::QueryTimeout { .. })
    ));
    let historical = TemporalContext {
        as_of_tx: Some(1),
        ..Default::default()
    };
    assert!(query_temporal(&store, &text, &historical).is_err());
    store.search_config_mut().keyword = false;
    assert!(query(&store, &text).is_err());
}
