//! Default /query wire bytes must survive a later prefix alias.
use super::*;

async fn response_bytes(alias: bool, verbose: bool) -> Bytes {
    let mut store = Store::open_in_memory().unwrap();
    quipu::rdf::ingest_rdf(
        &mut store,
        b"<https://example.org/item> <https://example.org/ns#blockedOn> <https://example.org/dependency> .".as_slice(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-09-02T00:00:00Z",
        None,
        None,
    ).unwrap();
    store
        .load_shapes(
            "z-original",
            "@prefix established: <https://example.org/ns#> .",
            "2026-09-03T00:00:00Z",
        )
        .unwrap();
    if alias {
        store
            .load_shapes(
                "a-workflow",
                "@prefix shapes: <https://example.org/ns#> .",
                "2026-09-03T00:00:01Z",
            )
            .unwrap();
    }
    let shared = Arc::new(super::super::StoreHandle::writer_only(store));
    let response = query(
        State(shared),
        axum::http::HeaderMap::new(),
        axum::Json(json!({
            "query": "SELECT ?p WHERE { <https://example.org/item> ?p ?o }",
            "verbose": verbose
        })),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap()
}

#[tokio::test]
async fn query_prefix_alias_leaves_default_response_byte_identical() {
    let before = response_bytes(false, false).await;
    let after = response_bytes(true, false).await;
    assert!(
        std::str::from_utf8(&before)
            .unwrap()
            .contains("established:blockedOn"),
        "{}",
        std::str::from_utf8(&before).unwrap()
    );
    assert_eq!(before, after);
    let verbose = response_bytes(true, true).await;
    assert!(
        std::str::from_utf8(&verbose)
            .unwrap()
            .contains("https://example.org/ns#blockedOn")
    );
}
