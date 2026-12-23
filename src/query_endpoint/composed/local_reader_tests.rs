use super::*;

const QUERY: &str = "SELECT ?o WHERE { GRAPH <urn:app> { <urn:s> <urn:p> ?o } }";

pub(super) fn app(state: &SharedStore, split: bool) -> Router {
    crate::protected_app(
        crate::api_routes(),
        &crate::process_pool::in_process(),
        split,
        None,
        state.clone(),
        crate::auth_guard::Config {
            auth_policy: crate::auth::bearer_policy(
                &state
                    .central_reads
                    .get()
                    .map(|s| s.auth.clone())
                    .unwrap_or_default(),
            ),
            session_keys: Default::default(),
            attest_store: state.clone(),
            replica_config: None,
            read_only: false,
            is_relay: false,
            scoped_enabled: false,
        },
    )
    .with_state(state.clone())
}

async fn call(app: &Router, path: &str, input: JsonValue) -> (StatusCode, JsonValue) {
    let req = if input.is_null() {
        Request::get(path).body(Body::empty())
    } else {
        Request::post(path)
            .header("content-type", "application/json")
            .body(Body::from(input.to_string()))
    };
    let response = app.clone().oneshot(req.unwrap()).await.unwrap();
    let status = response.status();
    if response
        .headers()
        .get("content-type")
        .is_some_and(|v| v.as_bytes().starts_with(b"text/event-stream"))
    {
        return (status, JsonValue::Null);
    }
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap_or_default())
}

#[tokio::test]
async fn local_reader_split_ask_has_populated_owner_alternative() {
    let f = fx(false);
    let query = quipu::store::queries::StoredQuery {
        name: "values_by_graph".into(),
        description: "Read one graph".into(),
        template: QUERY.into(),
        dataset: None,
        params: Vec::new(),
    };
    for state in [&f.legacy, &f.state] {
        state
            .writer
            .lock()
            .query_load(&query, "2026-01-01T00:00:00Z")
            .unwrap();
    }
    let input = json!({"name":query.name});
    let (status, before) = call(&app(&f.legacy, false), "/ask", input.clone()).await;
    assert_eq!(status, StatusCode::OK, "{before}");
    assert_eq!(before["rows"], json!([{"o":"answer"}]));
    let (status, bytes) = request(
        f.state.clone(),
        json!({"query":QUERY}),
        "",
        Some("named_bearer"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_slice::<JsonValue>(&bytes).unwrap()["rows"],
        before["rows"]
    );
    let (status, denied) = call(&app(&f.state, true), "/ask", input).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    assert!(denied.get("rows").is_none());
}

async fn refused(app: &Router, path: &str, input: JsonValue) {
    let (status, body) = call(app, path, input).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{path}: {body}");
    assert_eq!(body["outcome"], "incomplete-read");
    assert!(body["error"].as_str().unwrap().contains("owner"));
    assert!(body.get("rows").is_none());
}

#[tokio::test]
async fn local_reader_split_projections_refuse_before_publication() {
    let f = fx(false);
    quipu::tool_knot(
        &mut f.legacy.writer.lock(),
        &json!({"turtle": "<urn:local> <urn:p> \"answer\" ."}),
    )
    .unwrap();
    let def = quipu::config::ProjectionConfig {
        validity: false,
        name: "facts".into(),
        key: "urn:p".into(),
        columns: vec![quipu::config::ProjectionColumnConfig {
            name: "text".into(),
            predicate: "urn:text".into(),
            time: false,
            equals: None,
        }],
    };
    for state in [&f.legacy, &f.state] {
        let mut store = state.writer.lock();
        store.set_projection_defs(vec![def.clone()]);
        store
            .install_projections(std::slice::from_ref(&def))
            .unwrap();
    }
    let legacy = app(&f.legacy, false);
    let split = app(&f.state, true);
    let aggregate = json!({"action":"aggregate", "name":"facts", "group_by":"key"});
    let (status, body) = call(&legacy, "/projections", aggregate.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["total"], 1, "{body}");
    refused(&split, "/projections", aggregate).await;
    for action in ["list", "rows", "summary", "validity"] {
        refused(&split, "/projections", json!({"action":action})).await;
    }
}

#[tokio::test]
async fn local_reader_split_feeds_refuse_before_publication() {
    let f = fx(false);
    let legacy = app(&f.legacy, false);
    let split = app(&f.state, true);
    for path in [
        "/changes?graph=urn:app",
        "/changes",
        "/changes/stream?graph=urn:app&since=0",
        "/events/graph?graph=urn:app",
        "/events/stream?graph=urn:app&since=0",
    ] {
        let (status, body) = call(&legacy, path, JsonValue::Null).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        if path.starts_with("/changes") && !path.contains("stream") {
            assert!(!body["records"].as_array().unwrap().is_empty());
        }
        refused(&split, path, JsonValue::Null).await;
    }
    refused(&split, "/feed/ws", JsonValue::Null).await;
}

#[tokio::test]
async fn local_reader_split_without_central_reads_still_refuses() {
    let state = Arc::new(StoreHandle::writer_only(Store::open_in_memory().unwrap()));
    assert!(state.central_reads.get().is_none());
    let split = app(&state, true);
    refused(&split, "/ask", json!({"name":"list"})).await;
    refused(&split, "/changes", JsonValue::Null).await;
    refused(&split, "/projections", json!({"action":"list"})).await;
    refused(&split, "/events/stream?%67raph=urn:app", JsonValue::Null).await;
    for path in ["/events", "/events/stream?since=0"] {
        assert_eq!(call(&split, path, JsonValue::Null).await.0, StatusCode::OK);
    }
}
