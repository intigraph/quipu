//! Explicitly admitted four-call disposable fixture; never runs in ordinary CI.
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use quipu::{Store, resolve_trace::Trace};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tower::ServiceExt;

#[tokio::test(flavor = "current_thread")]
#[ignore = "private bounded measurement; requires explicit fixture directory admission"]
async fn private_routed_resolve_four_call_trace() {
    let output = std::path::PathBuf::from(
        std::env::var("QUIPU_PRIVATE_RESOLVE_TRACE_DIR")
            .expect("explicit private fixture directory"),
    );
    assert!(output.is_absolute(), "fixture directory must be absolute");
    let directory = tempfile::Builder::new()
        .prefix("disposable-fixture-")
        .tempdir_in(&output)
        .unwrap();
    let db = directory.path().join("fixture.db");
    let path = db.to_str().unwrap();
    let mut store = Store::open(path).unwrap();
    store.embedding_config_mut().auto_embed = false;
    store.resolution_config_mut().cache_labels = true;
    let label = store
        .intern("http://www.w3.org/2000/01/rdf-schema#label")
        .unwrap();
    let datums: Vec<_> = (0..1024)
        .map(|i| quipu::Datum {
            entity: store.intern(&format!("urn:synthetic:device:{i}")).unwrap(),
            attribute: label,
            value: quipu::Value::Str(format!("Synthetic Device {i:04}")),
            valid_from: "2026-01-01T00:00:00Z".into(),
            valid_to: None,
            op: quipu::Op::Assert,
        })
        .collect();
    store
        .transact(&datums, "2026-01-01T00:00:00Z", None, None)
        .unwrap();
    let input = json!({"name":"Synthetic Device 0512","threshold":0.85,"top_k":3});
    let reference = quipu::tool_resolve_entity(&store, &input).unwrap();
    assert_eq!(reference["count"], 3);
    let readers = crate::ReadPool::open(path, &store, 1);
    assert_eq!(readers.len(), 1);
    let shared = Arc::new(crate::StoreHandle::serving(
        store,
        readers,
        path,
        Default::default(),
    ));
    let policy = quipu::http_auth::BearerPolicy::new(
        Some("private-synthetic-fixture".into()),
        None,
        None,
        0,
    )
    .unwrap();
    let app = crate::protected_app(
        crate::api_routes(),
        &crate::process_pool::in_process(),
        None,
        shared.clone(),
        crate::auth_guard::Config {
            auth_policy: policy,
            session_keys: Default::default(),
            attest_store: shared.clone(),
            replica_config: None,
            read_only: true,
            is_relay: false,
            scoped_enabled: false,
        },
    )
    .with_state(shared.clone());
    let before = std::fs::read(&db).unwrap();
    let total = Instant::now();
    let mut reports = Vec::new();
    for call in 0..4 {
        assert!(total.elapsed() < Duration::from_secs(300));
        let trace = Trace::default();
        let request = Request::builder()
            .method("POST")
            .uri("/resolve")
            .header("content-type", "application/json")
            .header("authorization", "Bearer private-synthetic-fixture")
            .body(Body::from(input.to_string()))
            .unwrap();
        let started = Instant::now();
        let response = tokio::time::timeout(
            Duration::from_secs(60),
            crate::tools::PRIVATE_RESOLVE_TRACE.scope(trace.clone(), app.clone().oneshot(request)),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), 1_000_000).await.unwrap();
        let actual: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            bytes.as_ref(),
            serde_json::to_vec(&reference).unwrap().as_slice(),
            "observed routed wire bytes differ from unobserved tool serialization"
        );
        let mut report = trace.report(started.elapsed());
        report["call"] = json!(call);
        report["result_sha256"] = json!(format!("{:x}", Sha256::digest(&bytes)));
        report["status"] = json!(200);
        report["candidate_count"] = actual["count"].clone();
        report["fixture_labels"] = json!(1024);
        assert_eq!(report["provider_present"], false);
        assert_eq!(report["accounting_overlap"], false);
        for phase in [
            "permit_wait",
            "blocking_queue",
            "reader_wait",
            "attachment_sync",
            "label_acquisition",
            "embedding",
            "vector_search",
            "lexical_candidates",
            "selection",
            "response_construction",
            "annotation",
        ] {
            assert!(report["phase_ns"][phase].is_u64(), "missing phase {phase}");
        }
        reports.push(report);
    }
    assert!(total.elapsed() < Duration::from_secs(300));
    assert_eq!(
        std::fs::read(&db).unwrap(),
        before,
        "read route changed database bytes"
    );
    std::fs::write(
        output.join("trace.json"),
        serde_json::to_vec_pretty(&reports).unwrap(),
    )
    .unwrap();
    drop(shared);
    drop(directory);
}
