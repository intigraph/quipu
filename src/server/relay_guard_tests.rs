//! A relay's route allowlist through the production authentication middleware.
use super::*;
use axum::{body::Body, http::Request};
use tower::ServiceExt;

fn app() -> axum::Router {
    let policy = quipu::http_auth::BearerPolicy::new(None, None, None, 1).unwrap();
    let routes = ["/search", "/query", "/version", "/watermark", "/mcp"]
        .into_iter()
        .fold(axum::Router::new(), |router, path| {
            router.route(
                path,
                axum::routing::get(|| async { "reached" }).post(|| async { "reached" }),
            )
        });
    layer(
        routes,
        Config {
            auth_policy: policy,
            session_keys: Default::default(),
            attest_store: std::sync::Arc::new(crate::StoreHandle::writer_only(
                quipu::Store::open_in_memory().unwrap(),
            )),
            replica_config: None,
            read_only: true,
            is_relay: true,
            scoped_enabled: false,
        },
    )
}

async fn call(method: &str, path: &str, body: &str) -> axum::http::StatusCode {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .body(Body::from(body.to_owned()))
        .unwrap();
    app().oneshot(request).await.unwrap().status()
}

#[tokio::test]
async fn a_relay_serves_its_version_but_not_its_local_watermark() {
    assert_eq!(call("GET", "/version", "").await, 200);
    assert_eq!(call("GET", "/query", "").await, 200);
    assert_eq!(call("POST", "/search", "{}").await, 200);
    // The watermark is relay-local numbering, not the source's.
    assert_eq!(call("GET", "/watermark", "").await, 403);
}

#[tokio::test]
async fn mcp_queries_never_reach_a_relay_so_its_fields_cannot_widen_scope() {
    for arguments in [
        serde_json::json!({"query":"SELECT * FROM <urn:graph:board> WHERE { ?s ?p ?o }"}),
        serde_json::json!({"query":"SELECT * WHERE { ?s ?p ?o }","graph":"urn:graph:board",
            "include_kinds":["context"]}),
        serde_json::json!({"query":"SELECT * WHERE { ?s ?p ?o }","graph":"urn:graph:board","tx":1}),
        serde_json::json!({"query":"SELECT * WHERE { ?s ?p ?o }","graph":"urn:graph:board",
            "entailment":"rdfs"}),
    ] {
        let body = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":"quipu_query","arguments":arguments}});
        let status = call("POST", "/mcp", &body.to_string()).await;
        assert_eq!(status, 403, "{arguments}");
    }
}
