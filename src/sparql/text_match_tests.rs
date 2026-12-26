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
    // The quotes matter: a bare "orchard" is the exact label of `urn:a`, and
    // the endpoint places a node that the query names before ranked rows.
    let hits = store
        .keyword_search_hits_in_graphs("\"orchard\"", 100, None, None, &[graph])
        .unwrap();
    let result = run(
        &store,
        r#"SELECT ?s ?score ?label WHERE {
        GRAPH <urn:g1> { ?s quipu:textMatch "\"orchard\""; quipu:textScore ?score;
            <http://www.w3.org/2000/01/rdf-schema#label> ?label }
    } ORDER BY DESC(?score) ?s"#,
    );
    let endpoint = crate::mcp::tools::tool_search(
        &store,
        &serde_json::json!({
            "mode":"keyword", "query":"\"orchard\"", "graph":"urn:g1", "verbose":true, "limit":100
        }),
    )
    .unwrap();
    assert_eq!(result.rows().len(), 2);
    assert_eq!(result.rows().len(), hits.len());
    assert_eq!(
        result.rows().len(),
        endpoint["results"].as_array().unwrap().len()
    );
    for (row, hit) in result
        .rows()
        .iter()
        .zip(endpoint["results"].as_array().unwrap())
    {
        let Value::Ref(id) = row["s"] else {
            panic!("expected entity")
        };
        assert_eq!(store.resolve(id).unwrap(), hit["entity"].as_str().unwrap());
        assert_eq!(row["score"], Value::Float(hit["score"].as_f64().unwrap()));
    }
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
fn text_match_keeps_bm25_order_for_a_query_that_names_a_node() {
    let store = fixture();
    let result = run(
        &store,
        r#"SELECT ?s ?score WHERE {
        GRAPH <urn:g1> { ?s quipu:textMatch "orchard"; quipu:textScore ?score }
    } ORDER BY DESC(?score) ?s"#,
    );
    let ranked: Vec<_> = result
        .rows()
        .iter()
        .map(|row| {
            let Value::Ref(id) = row["s"] else {
                panic!("expected entity")
            };
            store.resolve(id).unwrap()
        })
        .collect();
    assert_eq!(ranked, ["urn:b", "urn:a"]);
    let endpoint = crate::mcp::tools::tool_search(
        &store,
        &serde_json::json!({
            "mode":"keyword", "query":"orchard", "graph":"urn:g1", "verbose":true, "limit":100
        }),
    )
    .unwrap();
    let rows = endpoint["results"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["entity"], "urn:a");
    assert_eq!(rows[0]["exact_name"], "query");
    assert_eq!(rows[1]["entity"], "urn:b");
    // Only the placed row's score differs from the BM25 relation.
    assert_eq!(
        result.rows()[0]["score"],
        Value::Float(rows[1]["score"].as_f64().unwrap())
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
    let all_graphs =
        format!(r#"{PREFIX}SELECT * {{ GRAPH ?g {{ ?s quipu:textMatch "orchard" }} }}"#);
    let cumulative = TemporalContext {
        materialization_cap: Some(3),
        ..Default::default()
    };
    assert!(matches!(
        query_temporal(&store, &all_graphs, &cumulative),
        Err(Error::QueryComplexity { .. })
    ));
    store.search_config_mut().keyword_rank_max_documents = 1;
    assert!(
        query(&store, &text)
            .unwrap_err()
            .to_string()
            .contains("incomplete")
    );
    store.search_config_mut().keyword = false;
    assert!(query(&store, &text).is_err());
}

#[test]
fn text_match_never_reads_a_different_graphs_text_or_limits_before_join() {
    let mut store = fixture();
    let gid = store.lookup("urn:g2").unwrap().unwrap();
    let datum = Datum {
        entity: store.lookup("urn:a").unwrap().unwrap(),
        attribute: store.intern("urn:detail").unwrap(),
        value: Value::Str("classified".into()),
        valid_from: "2026-01-01T00:00:00Z".into(),
        valid_to: None,
        op: Op::Assert,
    };
    store
        .transact_to_graph(&[datum], "2026-01-01T00:00:00Z", None, None, gid)
        .unwrap();
    assert!(
        run(
            &store,
            r#"SELECT * { GRAPH <urn:g1> { ?s quipu:textMatch "classified" } }"#
        )
        .rows()
        .is_empty()
    );
    assert_eq!(
        run(
            &store,
            r#"SELECT * { GRAPH <urn:g2> { ?s quipu:textMatch "classified" } }"#
        )
        .rows()
        .len(),
        1
    );
    let gid = store.lookup("urn:g1").unwrap().unwrap();
    let ranked = store
        .keyword_search_hits_in_graphs("orchard", 10, None, None, &[gid])
        .unwrap();
    let last = ranked.last().unwrap().matched.entity_id;
    let datum = Datum {
        entity: last,
        attribute: store.intern("urn:eligible").unwrap(),
        value: Value::Bool(true),
        valid_from: "2026-01-01T00:00:00Z".into(),
        valid_to: None,
        op: Op::Assert,
    };
    store
        .transact_to_graph(&[datum], "2026-01-01T00:00:00Z", None, None, gid)
        .unwrap();
    let result = run(
        &store,
        r#"SELECT ?s { GRAPH <urn:g1> {
        ?s quipu:textMatch "orchard"; <urn:eligible> true
    } } LIMIT 1"#,
    );
    assert_eq!(result.rows()[0]["s"], Value::Ref(last));
    let seeded = run(
        &store,
        r#"SELECT ?s { VALUES ?s { <urn:a> } GRAPH <urn:g1> {
        ?s quipu:textMatch "orchard"
    } }"#,
    );
    assert_eq!(seeded.rows().len(), 1);
    assert_eq!(
        run(
            &store,
            r#"SELECT ?s { GRAPH <urn:g1> {
        ?s <http://www.w3.org/2000/01/rdf-schema#label> ?label
        FILTER EXISTS { ?s quipu:textMatch "orchard" }
    } }"#
        )
        .rows()
        .len(),
        2
    );
}

#[test]
fn text_match_refuses_reserved_paths_before_evaluation() {
    let store = fixture();
    for predicate in ["textMatch", "textScore"] {
        for path in [
            format!("quipu:{predicate}+"),
            format!("quipu:{predicate}*"),
            format!("quipu:{predicate}?"),
            format!("^quipu:{predicate}"),
            format!("!(quipu:{predicate})"),
            format!("!(^quipu:{predicate})"),
            format!("quipu:{predicate}/<urn:p>"),
            format!("<urn:p>/quipu:{predicate}"),
            format!("(<urn:p>|quipu:{predicate})"),
            format!("^(quipu:{predicate}/<urn:p>)"),
            format!("(<urn:p>/(quipu:{predicate}))"),
        ] {
            for body in [
                format!("?s {path} ?o"),
                format!("OPTIONAL {{ ?s {path} ?o }}"),
                format!("?s <urn:missing> ?o MINUS {{ ?s {path} ?o }}"),
                format!("FILTER EXISTS {{ ?s {path} ?o }}"),
                format!("FILTER NOT EXISTS {{ ?s {path} ?o }}"),
                format!("BIND(EXISTS {{ ?s {path} ?o }} AS ?found)"),
                format!("{{ SELECT ?s {{ ?s {path} ?o }} LIMIT 0 }}"),
            ] {
                let text = format!("{PREFIX}SELECT * {{ GRAPH <urn:missing> {{ {body} }} }}");
                assert!(
                    matches!(query(&store, &text), Err(Error::InvalidValue(ref message)) if message.contains("textMatch")),
                    "{text}"
                );
            }
        }
    }
    // Exact reported query, with an existing graph and a literal endpoint.
    let text = r#"SELECT * { GRAPH <urn:g1> { ?s <urn:quipu:textMatch>+ "orchard" } }"#;
    assert!(matches!(query(&store, text), Err(Error::InvalidValue(_))));
    for text in [
        r#"PREFIX q: <urn:quipu:> SELECT * { ?s ^q:textScore ?score }"#,
        r#"BASE <urn:quipu:textScore> SELECT * { ?s ^<> ?score }"#,
        r#"SELECT * { ?s ^<urn:quipu:textSc\u006Fre> ?score }"#,
    ] {
        assert!(
            matches!(query(&store, text), Err(Error::InvalidValue(_))),
            "{text}"
        );
    }
}

#[test]
fn text_match_refuses_indirect_reserved_predicates() {
    let store = fixture();
    for body in [
        "OPTIONAL { ?s quipu:textScore ?score }",
        "?s <urn:missing> ?o MINUS { ?s quipu:textMatch ?query }",
        "FILTER EXISTS { ?s quipu:textScore ?score }",
        "SERVICE SILENT <urn:remote> { FILTER EXISTS { ?s quipu:textMatch \"orchard\" } }",
        "VALUES ?p { quipu:textMatch } ?s ?p ?o",
        "VALUES (?p ?x) { (quipu:textScore 1) } ?s ?p ?o",
        "BIND(quipu:textMatch AS ?p) ?s ?p ?o",
        "?s ?p ?o FILTER(?p = quipu:textScore)",
        "OPTIONAL { VALUES ?p { quipu:textMatch } ?s ?p ?o }",
        "FILTER EXISTS { VALUES ?p { quipu:textMatch } ?s ?p ?o }",
        "SERVICE SILENT <urn:remote> { ?s quipu:textMatch \"orchard\" }",
    ] {
        let text = format!("{PREFIX}SELECT * {{ GRAPH <urn:missing> {{ {body} }} }}");
        assert!(
            matches!(query(&store, &text), Err(Error::InvalidValue(_))),
            "{text}"
        );
    }
}

#[test]
fn text_match_refuses_reserved_construct_templates() {
    let store = fixture();
    for predicate in ["textMatch", "textScore"] {
        let text = format!(
            "{PREFIX}CONSTRUCT {{ ?s quipu:{predicate} ?o }} WHERE {{ ?s <urn:missing> ?o }}"
        );
        assert!(matches!(query(&store, &text), Err(Error::InvalidValue(_))));
    }
}

#[test]
fn text_match_optional_minus_and_nested_exists_are_supported() {
    let store = fixture();
    for body in [
        r#"VALUES ?s { <urn:a> <urn:c> } OPTIONAL { ?s quipu:textMatch "orchard"; quipu:textScore ?score } FILTER(BOUND(?score))"#,
        r#"VALUES ?s { <urn:a> <urn:c> } MINUS { ?s quipu:textMatch "orchard" }"#,
        r#"VALUES ?s { <urn:a> <urn:c> } FILTER(EXISTS { ?s quipu:textMatch "orchard" } && true)"#,
        r#"VALUES ?s { <urn:a> <urn:c> } FILTER NOT EXISTS { ?s quipu:textMatch "orchard" }"#,
    ] {
        assert_eq!(
            run(
                &store,
                &format!("SELECT ?s {{ GRAPH <urn:g1> {{ {body} }} }}")
            )
            .rows()
            .len(),
            1,
            "{body}"
        );
    }
    // Path-looking text and unrelated ordinary paths remain ordinary data/query syntax.
    let text = r#"SELECT * { GRAPH <urn:g1> { ?s quipu:textMatch "orchard"; quipu:textScore ?score . ?s <urn:p>* ?s } }"#;
    assert_eq!(run(&store, text).rows().len(), 2);
    assert!(
        query(
            &store,
            &format!(r#"{PREFIX}SELECT * {{ ?s quipu:textMatch "^quipu:textMatch+" }}"#)
        )
        .is_ok()
    );
}
