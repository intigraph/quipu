//! `POST /ask` binds an explicit `graph` or refuses it, through the real handler.
use axum::extract::State;
use serde_json::{Value, json};
use std::sync::Arc;

const A: &str = "urn:test:graph-a";
const B: &str = "urn:test:graph-b";

fn shared() -> super::SharedStore {
    let mut store = quipu::Store::open_in_memory().unwrap();
    for (graph, value) in [(None, "root"), (Some(A), "a"), (Some(B), "b")] {
        let g = graph.map_or(0, |iri| store.graph_create(iri).unwrap());
        let ttl = format!("<urn:test:item> <urn:test:value> \"{value}\" .");
        quipu::rdf::ingest_rdf_to_graph(
            &mut store,
            ttl.as_bytes(),
            oxrdfio::RdfFormat::Turtle,
            None,
            "2026-12-19T00:00:00Z",
            None,
            None,
            g,
        )
        .unwrap();
    }
    store
        .dataset_create(
            "urn:test:dataset-a",
            &[quipu::store::datasets::DatasetMember::new(A)],
            "2026-12-19T00:00:01Z",
            None,
        )
        .unwrap();
    let query = quipu::store::queries::StoredQuery {
        name: "scoped_values".into(),
        description: "values of the test item".into(),
        template: "SELECT ?v WHERE { <urn:test:item> <urn:test:value> ?v }".into(),
        dataset: Some("urn:test:dataset-a".into()),
        params: Vec::new(),
    };
    store.query_load(&query, "2026-12-19T00:00:02Z").unwrap();
    Arc::new(super::StoreHandle::writer_only(store))
}

async fn ask(shared: &super::SharedStore, body: Value) -> Result<Vec<String>, String> {
    let response = super::tools::ask(State(shared.clone()), Default::default(), axum::Json(body))
        .await
        .map_err(|e| {
            use axum::response::IntoResponse;
            e.into_response().status().to_string()
        })?;
    let body = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let response: Value = serde_json::from_slice(&body).unwrap();
    Ok(response["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["v"].as_str().unwrap().to_string())
        .collect())
}

#[tokio::test]
async fn ask_endpoint_binds_an_explicit_graph_or_refuses_it() {
    let shared = shared();
    let name = "scoped_values";
    assert_eq!(ask(&shared, json!({"name": name})).await.unwrap(), ["a"]);
    assert_eq!(
        ask(&shared, json!({"name": name, "graph": B}))
            .await
            .unwrap(),
        ["b"]
    );
    let unknown = ask(&shared, json!({"name": name, "graph": "urn:test:missing"})).await;
    assert!(unknown.unwrap_err().starts_with("400"));
    let graphs = ask(&shared, json!({"name": name, "graphs": [A, B]})).await;
    assert!(graphs.unwrap_err().starts_with("400"));
}

/// A text parameter between double quotes: the caller's value reaches the query
/// unchanged and cannot add a pattern that reads another graph.
#[tokio::test]
async fn ask_endpoint_keeps_a_text_param_inside_its_string() {
    let shared = shared();
    for (name, template) in [
        (
            "echo",
            "SELECT ?v WHERE { <urn:test:item> <urn:test:value> ?any BIND(\"{t}\" AS ?v) }",
        ),
        (
            "find",
            "SELECT ?v ?w WHERE { ?item <urn:test:value> ?w . FILTER(?w = \"{t}\") BIND(?w AS ?v) }",
        ),
    ] {
        let query = json!({"action": "load", "name": name, "template": template,
            "params": [{"name": "t", "type": "text", "required": true}]});
        quipu::tool_queries(&shared.read(), &query).unwrap();
    }
    for value in [
        "it's",
        "say \"hi\"",
        "trailing\\",
        "line\nbreak\r\n",
        "naïve 日本語 🦙",
    ] {
        let body = json!({"name": "echo", "graph": A, "params": {"t": value}});
        assert_eq!(ask(&shared, body).await.unwrap(), [value]);
    }
    let leak = format!("a\") GRAPH <{B}> {{ ?item <urn:test:value> ?v }} }} #");
    for (value, rows) in [("a", vec!["a"]), (leak.as_str(), vec![])] {
        let body = json!({"name": "find", "graph": A, "params": {"t": value}});
        assert_eq!(ask(&shared, body).await.unwrap(), rows, "{value}");
    }
}
