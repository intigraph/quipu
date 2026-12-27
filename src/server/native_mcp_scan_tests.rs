//! The native MCP route refuses an all-graph subject scan before it runs;
//! HTTP callers and every other native MCP query are unchanged.
use super::*;
use axum::body::Body;
use axum::http::Request;
use tower::ServiceExt as _;

const PER_GRAPH: usize = 40;
const GRAPHS: usize = 5;
const BUDGET: usize = 100;

/// A sparse synthetic store on disk: one of 200 subjects holds "rare".
fn sparse() -> (tempfile::TempDir, super::super::SharedStore) {
    let (dir, handle) = pooled_handle(2);
    {
        let mut store = handle.lock();
        for g in 0..GRAPHS {
            let graph = store.graph_create(&format!("urn:graph:{g}")).unwrap();
            let predicate = store.intern("urn:p:note").unwrap();
            let datums: Vec<_> = (0..PER_GRAPH)
                .map(|i| {
                    let name = if (g, i) == (3, 12) { "rare" } else { "common" };
                    quipu::store::Datum {
                        entity: store.intern(&format!("urn:{name}:{g}:{i}")).unwrap(),
                        attribute: predicate,
                        value: quipu::Value::Str("text".into()),
                        valid_from: "2026-01-01T00:00:00Z".into(),
                        valid_to: None,
                        op: quipu::Op::Assert,
                    }
                })
                .collect();
            store
                .transact_to_graph(&datums, "2026-01-01T00:00:00Z", None, None, graph)
                .unwrap();
        }
    }
    for reader in &handle.readers.conns {
        reader.lock().search_config_mut().max_join_rows = BUDGET;
    }
    (dir, Arc::new(handle))
}

fn scan(needle: &str) -> String {
    format!(
        "SELECT ?g ?s ?p ?o WHERE {{ GRAPH ?g {{ ?s ?p ?o }} \
         FILTER(CONTAINS(STR(?s), \"{needle}\")) }} LIMIT 20"
    )
}

/// One `quipu_query` call through the real MCP transport and `/query` route.
async fn mcp(shared: &super::super::SharedStore, query: &str) -> (bool, String) {
    let app = super::super::query_endpoint::routes().with_state(shared.clone());
    let router = quipu::mcp_transport::http_router(app, vec![]);
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "quipu_query", "arguments": {"query": query}}});
    let request = Request::post("/mcp")
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        // A caller cannot opt out by declaring another client.
        .header("x-quipu-client", "somebody-else")
        .body(Body::from(call.to_string()))
        .unwrap();
    let response = router.oneshot(request).await.unwrap();
    assert_eq!(response.status(), 200);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    let message = text
        .lines()
        .find_map(|line| {
            let data = line.strip_prefix("data:").unwrap_or(line).trim();
            serde_json::from_str::<serde_json::Value>(data).ok()
        })
        .unwrap_or_else(|| panic!("no JSON-RPC message in {text}"));
    let result = &message["result"];
    (
        result["isError"].as_bool().unwrap_or(false),
        result["content"][0]["text"].as_str().unwrap().to_owned(),
    )
}

async fn http(
    shared: &super::super::SharedStore,
    client: &str,
    query: &str,
) -> (axum::http::StatusCode, String) {
    let app = super::super::query_endpoint::routes().with_state(shared.clone());
    let request = Request::post("/query")
        .header("content-type", "application/json")
        .header("x-quipu-client", client)
        .body(Body::from(json!({"query": query}).to_string()))
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sparse_and_empty_scans_are_refused_on_the_native_mcp_route_only() {
    let (_dir, shared) = sparse();
    for (needle, matches) in [("rare", 1), ("absent", 0)] {
        let query = scan(needle);
        let (status, body) = http(&shared, "example-client", &query).await;
        assert_eq!(status, axum::http::StatusCode::OK, "{body}");
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["count"], matches);

        let (failed, text) = mcp(&shared, &query).await;
        assert!(failed, "{text}");
        assert!(text.contains("refused before execution"), "{text}");
        assert!(!text.contains("\"rows\""), "no partial answer: {text}");
    }
    // A read worker process sees the forwarded header, not the transport.
    let (status, _) = http(&shared, "native-mcp", &scan("rare")).await;
    assert_eq!(status, axum::http::StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_mcp_keeps_anchored_scoped_and_ordinary_answers() {
    let (_dir, shared) = sparse();
    let test = "FILTER(CONTAINS(STR(?s), \"rare\"))";
    for (query, rows) in [
        (
            "SELECT ?p ?o WHERE { GRAPH ?g { <urn:rare:3:12> ?p ?o } }".to_owned(),
            1,
        ),
        (
            format!("SELECT ?s WHERE {{ GRAPH <urn:graph:3> {{ ?s ?p ?o }} {test} }} LIMIT 20"),
            1,
        ),
        (
            format!(
                "SELECT ?s FROM NAMED <urn:graph:3> WHERE {{ GRAPH ?g {{ ?s ?p ?o }} {test} }}"
            ),
            1,
        ),
        (
            "SELECT * WHERE { GRAPH ?g { ?s ?p ?o } } LIMIT 20".to_owned(),
            20,
        ),
        (format!("SELECT ?s WHERE {{ ?s ?p ?o {test} }} LIMIT 20"), 0),
    ] {
        let (failed, text) = mcp(&shared, &query).await;
        assert!(!failed, "{query}: {text}");
        let body: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(body["count"], rows, "{query}");
        assert_eq!(body["truncated"], false, "{query}");
    }
}
