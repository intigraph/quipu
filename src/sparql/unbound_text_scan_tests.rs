//! What the guard refuses, what it leaves alone, and what the refusal says.

use super::*;
use crate::mcp::tool_query;

fn refused(text: &str) -> bool {
    is_unbound_text_scan(&super::super::sparql_parser().parse_query(text).unwrap())
}

#[test]
fn refuses_a_text_scan_with_nothing_bound() {
    for body in [
        // The shape that ran for 30 seconds.
        r#"SELECT ?g ?s ?p ?o WHERE { GRAPH ?g { ?s ?p ?o . FILTER(CONTAINS(STR(?s), "word")) } } LIMIT 40"#,
        r#"SELECT * WHERE { GRAPH ?g { ?s ?p ?o } FILTER(CONTAINS(STR(?o), "word")) }"#,
        r#"SELECT DISTINCT ?s WHERE { GRAPH ?g { ?s ?p ?o FILTER(REGEX(STR(?o), "w", "i") || STRSTARTS(STR(?s), "w")) } } ORDER BY ?s"#,
        r#"SELECT * WHERE { GRAPH ?g { ?s ?p ?o . ?s ?q ?r FILTER(isLiteral(?o) && !STRENDS(LCASE(STR(?r)), "w")) } }"#,
        r#"SELECT (COUNT(*) AS ?n) WHERE { GRAPH ?g { ?s ?p ?o FILTER(CONTAINS(STR(?s), "w")) } }"#,
        r#"SELECT * WHERE { GRAPH ?g { ?s ?p ?o } BIND(STR(?o) AS ?t) FILTER(CONTAINS(?t, "w") && ?p != <urn:p>) }"#,
        r#"ASK { GRAPH ?g { ?s ?p ?o FILTER(CONTAINS(STR(?s), "w")) } }"#,
        r#"SELECT * WHERE { GRAPH ?g { ?s ?p [] FILTER(CONTAINS(STR(?s), "w")) } }"#,
    ] {
        assert!(refused(body), "{body}");
    }
}

#[test]
fn leaves_every_bound_or_text_free_query_alone() {
    for body in [
        // One position bound.
        r#"SELECT * WHERE { GRAPH ?g { <urn:s> ?p ?o FILTER(CONTAINS(STR(?o), "w")) } }"#,
        r#"SELECT * WHERE { GRAPH ?g { ?s <urn:p> ?o FILTER(CONTAINS(STR(?o), "w")) } }"#,
        r#"SELECT * WHERE { GRAPH ?g { ?s ?p <urn:o> FILTER(CONTAINS(STR(?s), "w")) } }"#,
        r#"SELECT * WHERE { GRAPH ?g { ?s ?p ?o . ?s a <urn:T> FILTER(CONTAINS(STR(?o), "w")) } }"#,
        // The graphs bounded.
        r#"SELECT * WHERE { GRAPH <urn:g> { ?s ?p ?o FILTER(CONTAINS(STR(?s), "w")) } }"#,
        r#"SELECT * FROM NAMED <urn:g> WHERE { GRAPH ?g { ?s ?p ?o FILTER(CONTAINS(STR(?s), "w")) } }"#,
        r#"SELECT * WHERE { GRAPH ?g { ?s ?p ?o } FILTER(CONTAINS(STR(?g), "w")) }"#,
        r#"SELECT * WHERE { VALUES ?g { <urn:g> } GRAPH ?g { ?s ?p ?o FILTER(CONTAINS(STR(?s), "w")) } }"#,
        r#"SELECT * WHERE { ?s ?p ?o FILTER(CONTAINS(STR(?s), "w")) }"#,
        // A variable bound elsewhere, or by the filter itself.
        r#"SELECT * WHERE { VALUES ?s { <urn:s> } GRAPH ?g { ?s ?p ?o FILTER(CONTAINS(STR(?o), "w")) } }"#,
        r#"SELECT * WHERE { ?s a <urn:T> GRAPH ?g { ?s ?p ?o FILTER(CONTAINS(STR(?o), "w")) } }"#,
        r#"SELECT * WHERE { GRAPH ?g { ?s ?p ?o FILTER(?p = <urn:p> && CONTAINS(STR(?o), "w")) } }"#,
        r#"SELECT * WHERE { GRAPH ?g { ?s ?p ?o FILTER(?p IN (<urn:p>, <urn:q>) && CONTAINS(STR(?o), "w")) } }"#,
        // No string test, or one that reads a bounded number of rows.
        r#"SELECT * WHERE { GRAPH ?g { ?s ?p ?o } } LIMIT 10"#,
        r#"SELECT * WHERE { GRAPH ?g { ?s ?p ?o FILTER(isIRI(?o)) } }"#,
        r#"SELECT * WHERE { { SELECT * WHERE { GRAPH ?g { ?s ?p ?o } } LIMIT 10 } FILTER(CONTAINS(STR(?s), "w")) }"#,
    ] {
        assert!(!refused(body), "{body}");
    }
}

#[test]
fn the_service_refuses_at_once_only_when_configured() {
    let mut store = Store::open_in_memory().unwrap();
    let input = serde_json::json!({
        "query": r#"SELECT ?g ?s ?p ?o WHERE { GRAPH ?g { ?s ?p ?o . FILTER(CONTAINS(STR(?s), "word")) } } LIMIT 40"#
    });
    assert_eq!(tool_query(&store, &input).unwrap()["count"], 0);

    store.search_config_mut().refuse_unbound_text_scans = true;
    let error = tool_query(&store, &input).unwrap_err().to_string();
    assert!(error.contains("refused before it ran"), "{error}");
    // The advice the timeout gives, word for word.
    let timeout = Error::QueryTimeout {
        elapsed_ms: 1,
        limit_ms: 1,
    }
    .to_string();
    assert!(error.contains(NARROW_TEXT_SCAN) && timeout.contains(NARROW_TEXT_SCAN));

    // A bound query and a syntax error behave as before.
    let bound = serde_json::json!({
        "query": r#"SELECT * WHERE { GRAPH ?g { ?s <urn:p> ?o FILTER(CONTAINS(STR(?o), "w")) } }"#
    });
    assert_eq!(tool_query(&store, &bound).unwrap()["count"], 0);
    let broken = serde_json::json!({ "query": "SELECT * WHERE { GRAPH ?g { ?s ?p } }" });
    let error = tool_query(&store, &broken).unwrap_err().to_string();
    assert!(error.contains("SPARQL parse error"), "{error}");
}
