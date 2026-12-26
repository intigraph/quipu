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

const MOVED: &str = "https://example.test/project/p";
const STAYED: &str = "https://example.test/project/q";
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
        ..Default::default()
    }
}

struct Fx {
    dir: tempfile::TempDir,
    app: axum::Router,
    returned_catalog: bool,
}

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

    let config = config(&root, enabled);
    crate::base::apply_server_search(&mut store, &config);
    while !store.backfill_lexical_batch(100).unwrap().complete {}
    let returned_catalog = note_moved(&mut store, &config, None).is_some();
    let readers = ReadPool::open(path, &store, 1);
    let shared = Arc::new(StoreHandle::serving(
        store,
        readers,
        path,
        Default::default(),
    ));
    Fx {
        dir,
        app: crate::api_routes().with_state(shared),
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
