//! Startup wiring: the published catalog alone decides what central search says.
use super::note_moved;
use crate::{ReadPool, StoreHandle};
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use quipu::{Datum, Op, QuipuConfig, Store, Value};
use serde_json::{Value as Json, json};
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use tower::ServiceExt as _;

#[path = "moved_post_tests.rs"]
mod posts;

const MOVED: &str = "https://example.test/project/p";
const STAYED: &str = "https://example.test/project/q";
const LABEL: &str = "http://www.w3.org/2000/01/rdf-schema#label";
const AT: &str = "2026-11-01T00:00:00Z";

fn config(root: &std::path::Path, enabled: bool) -> QuipuConfig {
    QuipuConfig {
        graph_sets: Some(quipu::config::GraphSetsConfig {
            enabled,
            catalog_file: root.join("graph-sets.json"),
            root: root.to_path_buf(),
            installed_policy: "policy-v1".into(),
            memory_mib: 64,
            inventory: root.join("missing.inventory"),
            legacy_witness_config: None,
            profile: "test-witness".into(),
            endpoint: "https://127.0.0.1:1".into(),
            bucket: "witness".into(),
            region: "us-east-1".into(),
            timeout_secs: 1,
            witness_ca_file: None,
            credentials_file: root.join("missing.credentials"),
            prefixes: Default::default(),
            reads: None,
            central_reads: false,
            episodes: false,
        }),
        current_projections: vec![quipu::config::ProjectionConfig {
            name: "labels".into(),
            key: LABEL.into(),
            columns: Vec::new(),
            validity: true,
        }],
        ..Default::default()
    }
}

struct Fx {
    dir: tempfile::TempDir,
    app: axum::Router,
    shared: crate::SharedStore,
    returned_catalog: bool,
}

/// Without `enabled` this is the same file before anything was told to it.
fn fx(enabled: bool) -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let db = root.join("legacy.db");
    let path = db.to_str().unwrap();
    let mut store = Store::open(path).unwrap();
    for (graph, name) in [(MOVED, "p"), (STAYED, "q")] {
        let g = store.graph_create(graph).unwrap();
        let datum = Datum {
            entity: store.intern(&format!("urn:item:{name}")).unwrap(),
            attribute: store
                .intern("http://www.w3.org/2000/01/rdf-schema#label")
                .unwrap(),
            value: Value::Str(format!("Harbor {name}")),
            valid_from: AT.into(),
            valid_to: None,
            op: Op::Assert,
        };
        store
            .transact_to_graph(&[datum], AT, None, Some("producer"), g)
            .unwrap();
    }
    let catalog = json!({
        "version":1, "revision":7, "legacy_store_id":store.store_id().unwrap(), "max_graphs":8,
        "budget":{"max_owners":1,"queued_per_owner":1,"readers_per_owner":1,
                  "max_queued":1,"max_connections":3},
        "sets":[{"owner":{"graph":MOVED,"file_id":"owner","store_id":"store-owner",
                          "log_epoch":"epoch","generation":3,"policy":"policy-v1"},
                 "graphs":[MOVED]}],
        "legacy":{"participant":{"graph":"urn:quipu:graph:root","file_id":"legacy",
                                 "store_id":store.store_id().unwrap(),
                                 "log_epoch":store.log_epoch().unwrap(),
                                 "generation":1,"policy":"legacy-policy"},
                  "graphs":["urn:quipu:graph:root"]}
    });
    let file = root.join("graph-sets.json");
    std::fs::write(&file, catalog.to_string()).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();

    if enabled {
        // What the cutover leaves in the central file.
        store.fence_routed_graph(MOVED, 7, 3).unwrap();
    }
    let config = config(&root, enabled);
    crate::base::apply_server_search(&mut store, &config);
    while !store.backfill_lexical_batch(100).unwrap().complete {}
    let returned_catalog = note_moved(&mut store, &config, None).is_some();
    crate::projections::install_at_startup(&mut store, &config, false);
    let readers = ReadPool::open(path, &store, 1);
    let shared = Arc::new(StoreHandle::serving(
        store,
        readers,
        path,
        Default::default(),
    ));
    Fx {
        dir,
        app: crate::api_routes().with_state(shared.clone()),
        shared,
        returned_catalog,
    }
}

async fn post(fx: &Fx, path: &str, body: Json) -> (StatusCode, Json) {
    let request = Request::post(path)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = fx.app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn an_enabled_catalog_reaches_every_search_reader() {
    let fx = fx(true);
    assert!(
        fx.returned_catalog,
        "startup admits the catalog it searched"
    );
    let (status, body) = post(
        &fx,
        "/search",
        json!({"query":"harbor","mode":"keyword","graph":MOVED,"require_complete":true}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "graph_moved");
    assert_eq!(body["graph"], MOVED);
    assert!(!body["reason"].as_str().unwrap().contains('\n'));

    for (path, input) in [
        ("/search", json!({"query":"harbor"})),
        (
            "/search",
            json!({"query":"harbor","mode":"keyword","all_graphs":true}),
        ),
        ("/hybrid_search", json!({"query":"harbor"})),
        ("/resolve", json!({"name":"Harbor p","threshold":0.99})),
    ] {
        let (status, body) = post(&fx, path, input).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        assert_eq!(body["complete"], false, "{path}: {body}");
        assert_eq!(body["search_scope"]["moved_graphs"], json!([MOVED]));
        assert!(!body.to_string().contains("urn:item:p"), "{path}: {body}");
    }
    let (_, body) = post(
        &fx,
        "/search",
        json!({"query":"harbor","mode":"keyword","graph":STAYED,"require_complete":true}),
    )
    .await;
    assert_eq!(body["complete"], true, "{body}");
    assert_eq!(body["count"], 1);
}

#[tokio::test]
async fn a_disabled_table_changes_no_search_answer() {
    let fx = fx(false);
    assert!(!fx.returned_catalog);
    // The table is inert: its catalog is not even read.
    std::fs::remove_file(fx.dir.path().join("graph-sets.json")).unwrap();
    let (status, body) = post(
        &fx,
        "/search",
        json!({"query":"harbor","mode":"keyword","require_complete":true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["complete"], true);
    assert_eq!(body["count"], 2);
    assert!(!body.to_string().contains("moved"));
    let (_, body) = post(&fx, "/resolve", json!({"name":"Harbor p"})).await;
    let keys: Vec<&String> = body.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["candidates", "count", "has_matches", "vector_scope"]);
}

/// One request as an authenticated caller; the body is raw bytes.
async fn send(fx: &Fx, method: &str, path: &str, body: &str) -> (StatusCode, String) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/n-triples")
        .header("accept", "application/n-triples, application/json")
        .extension(quipu::http_auth::AuthenticatedPrincipal::LEGACY_SHARED_BEARER)
        .body(Body::from(body.to_owned()))
        .unwrap();
    let response = fx.app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

fn encoded(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect()
}

/// Every GET outside the feed guard that takes a graph name, by that name.
/// `/changes*`, `/events*` and `/feed/ws` refuse in `protection`, before these
/// routes; its own tests cover them.
fn naming(graph: &str) -> Vec<String> {
    let g = encoded(graph);
    let query = encoded(&format!(
        "SELECT ?o WHERE {{ GRAPH <{graph}> {{ ?s ?p ?o }} }}"
    ));
    let from = encoded(&format!("SELECT ?o FROM <{graph}> WHERE {{ ?s ?p ?o }}"));
    vec![
        format!("/rdf-graph-store?graph={g}"),
        format!("/rdf-graph-store?graph={g}&transport=compact-v1"),
        format!("/diff?from=tx:0&to=main&graph={g}"),
        format!("/query?query={query}"),
        format!("/query?query={from}"),
        format!(
            "/query?query={}&named-graph-uri={g}",
            encoded("SELECT ?o WHERE { GRAPH ?g { ?s ?p ?o } }")
        ),
        format!("/graph/writer-instance?graph={g}"),
    ]
}

#[tokio::test]
async fn every_get_that_names_a_moved_graph_refuses_it() {
    let fx = fx(true);
    let fluent = format!("/fluent/current?graph={}&fluent=urn:f", encoded(MOVED));
    for path in naming(MOVED).into_iter().chain([fluent]) {
        let (status, body) = send(&fx, "GET", &path, "").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {body}");
        let body: Json = serde_json::from_str(&body).unwrap();
        assert_eq!(body["code"], "graph_moved", "{path}: {body}");
        assert_eq!(body["graph"], MOVED, "{path}: {body}");
        assert!(!body["reason"].as_str().unwrap().contains('\n'));
        let (status, body) = send(&fx, "HEAD", &path, "").await;
        assert_eq!((status, body.as_str()), (StatusCode::BAD_REQUEST, ""));
    }
    for path in naming(STAYED) {
        let (status, body) = send(&fx, "GET", &path, "").await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
    }
    // Two pinned sides ask for the history that only this file has.
    let pinned = format!("/diff?from=tx:0&to=tx:1&graph={}", encoded(MOVED));
    let (status, body) = send(&fx, "GET", &pinned, "").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("Harbor p"), "{body}");
    let (_, body) = send(&fx, "GET", &format!("/graphs?graph={}", encoded(MOVED)), "").await;
    let row: Json = serde_json::from_str(&body).unwrap();
    assert_eq!(row["graphs"][0]["moved"], true, "{body}");
}

#[tokio::test]
async fn gets_that_take_an_item_never_show_the_frozen_copy() {
    let fx = fx(true);
    for path in [
        "/entity?iri=urn:item:p",
        "/entity/urn:item:p",
        "/entity/urn:item:p/json",
        "/entity/urn:item:p/ttl",
        "/entity/urn:item:p/html",
        "/preview/urn:item:p",
        "/fragments",
        "/fragments?subject=urn:item:p",
        "/report",
    ] {
        let (_, body) = send(&fx, "GET", path, "").await;
        assert!(!body.contains("Harbor p"), "{path}: {body}");
    }
}

#[tokio::test]
async fn graph_store_writes_to_a_moved_graph_are_refused() {
    let fx = fx(true);
    let path = format!("/rdf-graph-store?graph={}", encoded(MOVED));
    let held = "<urn:item:p> <http://www.w3.org/2000/01/rdf-schema#label> \"Harbor p\" .";
    for (method, body) in [
        ("PUT", "<urn:n> <urn:p> \"n\" ."),
        ("PUT", held),
        ("PUT", ""),
        ("POST", "<urn:n> <urn:p> \"n\" ."),
        ("POST", held),
        ("DELETE", ""),
    ] {
        let (status, answer) = send(&fx, method, &path, body).await;
        assert!(!status.is_success(), "{method} {body}: {status} {answer}");
        assert!(
            answer.contains("legacy write refused"),
            "{method}: {answer}"
        );
    }
}

#[tokio::test]
async fn a_disabled_table_changes_no_read_that_names_a_graph() {
    let fx = fx(false);
    let label = "<http://www.w3.org/2000/01/rdf-schema#label>";
    let (status, body) = send(&fx, "GET", &naming(MOVED)[0], "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, format!("<urn:item:p> {label} \"Harbor p\" .\n"));
    for path in naming(MOVED) {
        let (status, body) = send(&fx, "GET", &path, "").await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        assert!(!body.contains("moved"), "{path}: {body}");
    }
    let (_, body) = send(&fx, "GET", "/graphs", "").await;
    assert!(!body.contains("moved"), "{body}");
}
