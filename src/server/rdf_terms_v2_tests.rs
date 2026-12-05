//! Opt-in HTTP behavior and byte identity of every pre-existing representation.
use super::*;
use axum::{Json, body::to_bytes, extract::State, http::HeaderMap, response::IntoResponse};
use serde_json::{Value, json};
use std::sync::Arc;

async fn request(shared: SharedStore, accept: &str, text: &str) -> (HeaderMap, Vec<u8>) {
    let mut headers = HeaderMap::new();
    if !accept.is_empty() {
        headers.insert("accept", accept.parse().unwrap());
    }
    let response = query_endpoint::query(
        State(shared),
        headers,
        Json(json!({"query":text,"verbose":true})),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (headers, bytes)
}

#[tokio::test]
async fn opt_in_is_additive_legacy_bytes_identical_before_and_after() {
    let store = quipu::Store::open_in_memory().unwrap();
    store.intern("urn:same").unwrap();
    let shared = Arc::new(StoreHandle::writer_only(store));
    let select = "SELECT ?iri ?literal ?unbound WHERE { VALUES (?iri ?literal) { (<urn:same> \"urn:same\") } }";
    let graph = "CONSTRUCT { <urn:s> <urn:p> \"literal\" } WHERE {}";
    // Include absent/wildcard/default JSON plus every old W3C media type.
    let cases = [
        ("", select),
        ("*/*", select),
        ("application/json", select),
        ("application/sparql-results+json", select),
        ("application/sparql-results+xml", select),
        ("text/csv", select),
        ("text/tab-separated-values", select),
        ("text/turtle", graph),
        ("application/n-triples", graph),
    ];
    let mut before = Vec::new();
    for (accept, query) in cases {
        before.push(request(shared.clone(), accept, query).await);
    }
    let (headers, bytes) = request(shared.clone(), quipu::rdf_terms_v2::MEDIA_TYPE, select).await;
    assert_eq!(headers["content-type"], quipu::rdf_terms_v2::MEDIA_TYPE);
    assert_eq!(headers["x-quipu-truncated"], "false");
    let output: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(output["contract"], quipu::rdf_terms_v2::CONTRACT);
    assert_eq!(output["rows"][0]["iri"]["type"], "uri");
    assert_eq!(output["rows"][0]["literal"]["type"], "literal");
    assert!(output["rows"][0]["unbound"].is_null());
    for ((accept, query), (headers_before, bytes_before)) in cases.into_iter().zip(before) {
        let (headers_after, bytes_after) = request(shared.clone(), accept, query).await;
        assert_eq!(bytes_before, bytes_after, "legacy bytes changed: {accept}");
        assert_eq!(
            headers_before, headers_after,
            "legacy headers changed: {accept}"
        );
    }
}

#[tokio::test]
async fn uninterned_iri_values_must_not_masquerade_as_a_literal() {
    let shared = Arc::new(StoreHandle::writer_only(
        quipu::Store::open_in_memory().unwrap(),
    ));
    let text = "SELECT ?iri ?literal WHERE { VALUES (?iri ?literal) { (<urn:uninterned> \"urn:uninterned\") } }";
    let before = request(shared.clone(), "application/json", text).await;
    let (_, bytes) = request(shared.clone(), quipu::rdf_terms_v2::MEDIA_TYPE, text).await;
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(value["rows"][0]["iri"]["type"], "uri");
    assert_eq!(value["rows"][0]["literal"]["type"], "literal");
    assert_eq!(
        before,
        request(shared.clone(), "application/json", text).await
    );
    assert!(shared.lock().lookup("urn:uninterned").unwrap().is_none());
}

#[tokio::test]
async fn rdf_terms_v2_generated_iris_are_read_only_and_lossless() {
    let shared = Arc::new(StoreHandle::writer_only(
        quipu::Store::open_in_memory().unwrap(),
    ));
    let (_, bytes) = request(
        shared.clone(),
        quipu::rdf_terms_v2::MEDIA_TYPE,
        "SELECT (IRI(\"urn:generated\") AS ?iri) (UUID() AS ?uuid) WHERE {}",
    )
    .await;
    let output: Value = serde_json::from_slice(&bytes).unwrap();
    let row = &output["rows"][0];
    for name in ["iri", "uuid"] {
        assert_eq!(row[name]["type"], "uri");
        assert!(
            shared
                .lock()
                .lookup(row[name]["value"].as_str().unwrap())
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(row["iri"]["value"], "urn:generated");
}

#[tokio::test]
async fn rdf_terms_v2_unsupported_native_conversions_refuse_whole_response() {
    for text in [
        "SELECT (BNODE() AS ?b) WHERE {}",
        "SELECT * WHERE { SERVICE SILENT <urn:remote> { ?s ?p ?o } }",
    ] {
        let shared = Arc::new(StoreHandle::writer_only(
            quipu::Store::open_in_memory().unwrap(),
        ));
        let mut headers = HeaderMap::new();
        headers.insert("accept", quipu::rdf_terms_v2::MEDIA_TYPE.parse().unwrap());
        let response =
            query_endpoint::query(State(shared.clone()), headers, Json(json!({"query":text})))
                .await
                .unwrap_err()
                .into_response();
        assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
        let bytes = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        assert!(String::from_utf8_lossy(&bytes).contains("unsupported-kind"));
        // A refused strict expression must not contaminate the next legacy call.
        request(shared, "application/json", "ASK {}").await;
    }
}

#[tokio::test]
async fn version_advertises_exact_read_contract() {
    let response = base::version().await.into_response();
    let bytes = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
    let version: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(
        version["read_contracts"]
            .as_array()
            .unwrap()
            .contains(&json!(quipu::rdf_terms_v2::CONTRACT))
    );
}

#[tokio::test]
async fn strict_graph_refuses_instead_of_falling_back_to_bespoke() {
    let shared = Arc::new(StoreHandle::writer_only(
        quipu::Store::open_in_memory().unwrap(),
    ));
    let mut headers = HeaderMap::new();
    headers.insert("accept", quipu::rdf_terms_v2::MEDIA_TYPE.parse().unwrap());
    let error = query_endpoint::query(
        State(shared),
        headers,
        Json(json!({"query":"CONSTRUCT { <urn:s> <urn:p> 1 } WHERE {}"})),
    )
    .await
    .unwrap_err()
    .into_response();
    assert_eq!(error.status(), axum::http::StatusCode::BAD_REQUEST);
    let bytes = to_bytes(error.into_body(), 64 * 1024).await.unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("unsupported-kind"));
    assert!(!String::from_utf8_lossy(&bytes).contains("\"rows\""));
}
