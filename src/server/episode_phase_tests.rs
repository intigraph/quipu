//! Exercise instrumentation at the real HTTP/middleware/blocking boundary.
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
    middleware,
    routing::post,
};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

struct InferenceBoundary {
    calls: std::sync::atomic::AtomicUsize,
}
#[test]
fn episode_preparation_pool_never_takes_writer_on_sync_failure() {
    use std::sync::mpsc;
    use std::time::Duration;
    for damaged_registry in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pool-boundary.db");
        let path = path.to_str().unwrap();
        let store = quipu::Store::open(path).unwrap();
        let readers = crate::ReadPool::open(path, &store, 1);
        let state = Arc::new(crate::StoreHandle::serving(
            store,
            readers,
            path,
            Default::default(),
        ));
        if damaged_registry {
            // Controlled read failure after startup, confined to this fixture.
            rusqlite::Connection::open(path)
                .unwrap()
                .execute_batch(
                    "DROP TABLE frozen_packs; CREATE TABLE frozen_packs(unexpected INTEGER);",
                )
                .unwrap();
        }
        let writer = state.writer.lock();
        let child_state = state.clone();
        let (sender, receiver) = mpsc::channel();
        let child = std::thread::spawn(move || {
            let mut reader = super::pooled_episode_reader(&child_state).unwrap();
            sender
                .send(reader.sync_frozen_attachments().is_err())
                .unwrap();
        });
        let result = receiver.recv_timeout(Duration::from_secs(5));
        // Also release on failure so a regressed fallback cannot strand a thread.
        drop(writer);
        child.join().unwrap();
        assert_eq!(result.unwrap(), damaged_registry);
    }
    let state = Arc::new(crate::StoreHandle::writer_only(
        quipu::Store::open_in_memory().unwrap(),
    ));
    let _writer = state.writer.lock();
    assert!(super::pooled_episode_reader(&state).is_none());
}

impl quipu::EmbeddingProvider for InferenceBoundary {
    fn embed_text(&self, _: &str) -> quipu::Result<Vec<f32>> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // The first inference is pooled-reader resolution. All later calls
        // are deferred embedding; the sample waits for the whole continuation.
        assert_eq!(metric("episode-phase-pool", "insert", "count"), 0.);
        Ok(vec![1., 0., 0.])
    }
    fn dimension(&self) -> usize {
        3
    }
}

#[tokio::test]
async fn episode_phase_reader_preparation_and_deferred_inference_are_outside_window() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("phase.db");
    let path = path.to_str().unwrap();
    let mut store = quipu::Store::open(path).unwrap();
    store.set_base_ns("https://example.org/");
    store.resolution_config_mut().enabled = true;
    store.embedding_config_mut().auto_embed = true;
    store.set_defer_auto_embed(true);
    let provider = Arc::new(InferenceBoundary {
        calls: Default::default(),
    });
    store.set_embedding_provider(provider.clone());
    let readers = crate::ReadPool::open(path, &store, 1);
    let state = Arc::new(crate::StoreHandle::serving(
        store,
        readers,
        path,
        Default::default(),
    ));
    assert!(state.resolves_off_writer());
    let app = Router::new()
        .route("/episode", post(super::episode))
        .with_state(state)
        .layer(middleware::from_fn(crate::request_middleware::log_request));
    assert_eq!(
        call(
            &app,
            "episode-phase-pool",
            json!({"name":"pooled-phase",
        "nodes":[{"name":"pooled-document", "type":"Document"}]})
        )
        .await,
        StatusCode::OK
    );
    assert!(provider.calls.load(std::sync::atomic::Ordering::SeqCst) > 1);
    assert_eq!(metric("episode-phase-pool", "insert", "count"), 1.);
    assert_eq!(metric("episode-phase-pool", "near_duplicate", "sum"), 0.);
    assert!(metric("episode-phase-pool", "embedding", "sum") > 0.);
    assert_partition("episode-phase-pool");
    for phase in [
        "embedding_text",
        "embedding_recheck",
        "embedding_apply",
        "request_read",
        "admission_wait",
        "reader_preparation",
        "reader_acquire",
        "reader_sync",
        "reader_label_index",
        "reader_vector_match",
        "reader_matching",
        "reader_shacl",
        "writer_lock_wait",
        "deferred_embedding",
        "response",
    ] {
        assert_eq!(metric("episode-phase-pool", phase, "count"), 1.);
        assert!(metric("episode-phase-pool", phase, "sum") > 0.);
    }
}

fn metric(client: &str, phase: &str, suffix: &str) -> f64 {
    let prefix =
        format!("quipu_episode_phase_seconds_{suffix}{{client=\"{client}\",phase=\"{phase}\"}} ");
    quipu::metrics::metrics()
        .render(0, 0, 0, None)
        .lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .map_or(0., |v| v.parse().unwrap())
}

async fn call(app: &Router, client: &str, payload: Value) -> StatusCode {
    app.clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/episode")
                .header("content-type", "application/json")
                .header("x-quipu-client", client)
                .body(Body::from(payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn episode_phase_http_success_noop_refusal_and_unrelated_write() {
    let client = "episode-phase-http";
    let mut store = quipu::Store::open_in_memory().unwrap();
    store.set_base_ns("https://example.org/");
    store.resolution_config_mut().enabled = true;
    store
        .load_shapes(
            "fixture",
            r#"
        @prefix sh: <http://www.w3.org/ns/shacl#> .
        @prefix ex: <https://example.org/> .
        ex:Shape a sh:NodeShape ; sh:targetClass ex:Document ;
          sh:property [ sh:path ex:status ; sh:in ("good") ] .
    "#,
            "2026-01-01T00:00:00Z",
        )
        .unwrap();
    store.shacl_config_mut().validate_on_write = true;
    let state = Arc::new(crate::StoreHandle::writer_only(store));
    let app = Router::new()
        .route("/episode", post(super::episode))
        .with_state(state.clone())
        .layer(middleware::from_fn(crate::request_middleware::log_request));
    let payload = json!({"name":"phase-fixture", "graph":"urn:test:phase-graph",
        "nodes":[{"name":"phase-document", "type":"Document", "properties":{"status":"good"}}]});
    assert_eq!(metric(client, "insert", "count"), 0.);
    assert_eq!(call(&app, client, payload.clone()).await, StatusCode::OK);
    for phase in [
        "resolution",
        "near_duplicate",
        "shacl_validation",
        "insert",
        "index_maintenance",
        "provenance_and_graph",
        "commit",
        "guards",
        "bookkeeping",
    ] {
        assert_eq!(metric(client, phase, "count"), 1., "{phase}");
        assert!(metric(client, phase, "sum") > 0., "{phase}");
    }
    // Single-phase writer resolution never charges the pooled-reader split.
    for phase in [
        "reader_label_index",
        "reader_vector_match",
        "reader_matching",
        "reader_shacl",
    ] {
        assert_eq!(metric(client, phase, "count"), 1., "{phase}");
        assert_eq!(metric(client, phase, "sum"), 0., "{phase}");
    }
    let inserted = metric(client, "insert", "sum");
    assert_eq!(call(&app, client, payload.clone()).await, StatusCode::OK);
    assert_eq!(metric(client, "insert", "count"), 2.);
    assert_eq!(metric(client, "insert", "sum"), inserted);
    let mut invalid = payload;
    invalid["name"] = json!("phase-refusal");
    invalid["nodes"][0]["properties"]["status"] = json!("bad");
    assert_eq!(call(&app, client, invalid).await, StatusCode::BAD_REQUEST);
    assert_eq!(metric(client, "shacl_validation", "count"), 3.);
    assert_partition(client);
    let before = metric(client, "insert", "sum");
    quipu::tool_knot(
        &mut state.lock(),
        &json!({"turtle":"<urn:unrelated> <urn:p> 1 ."}),
    )
    .unwrap();
    assert_eq!(metric(client, "insert", "count"), 3.);
    assert_eq!(metric(client, "insert", "sum"), before);
}

#[tokio::test]
async fn episode_wait_partitions_pooled_and_writer_only_requests() {
    use crate::request_middleware::episode_timing::{CURRENT, Timeline};
    use std::time::Instant;

    for pooled in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("timing.db");
        let path = db.to_str().unwrap();
        let mut store = quipu::Store::open(path).unwrap();
        store.set_base_ns("https://example.org/");
        store.resolution_config_mut().enabled = true;
        let state = if pooled {
            let readers = crate::ReadPool::open(path, &store, 1);
            crate::StoreHandle::serving(store, readers, path, Default::default())
        } else {
            crate::StoreHandle::writer_only(store)
        };
        let app = Router::new()
            .route("/episode", post(super::episode))
            .with_state(Arc::new(state));
        let started = Instant::now();
        let timing = Timeline::new("POST", "/episode", started);
        let payload = json!({"name":"wait-test","nodes":[{"name":"sample","type":"Document"}]});
        let status = CURRENT
            .scope(timing.clone(), call(&app, "episode-timing-test", payload))
            .await;
        assert_eq!(status, StatusCode::OK);
        let end = Instant::now();
        let snapshot = timing.finish_at(end).unwrap();
        let mut log = json!({});
        snapshot.annotate(&mut log, false);
        assert!(log.get("episode_cancelled_in").is_none());
        let spans = log["episode_spans_us"].as_object().unwrap();
        for stage in [
            "request",
            "write_permit",
            "write_dispatch",
            "lock_wait",
            "write",
            "response",
        ] {
            assert!(spans.contains_key(stage), "{stage}: {spans:?}");
        }
        for stage in [
            "read_gate",
            "read_permit",
            "read_dispatch",
            "pool_wait",
            "prepare",
        ] {
            assert_eq!(spans.contains_key(stage), pooled, "{stage}: {spans:?}");
        }
        let total: u64 = spans.values().map(|v| v.as_u64().unwrap()).sum();
        assert_eq!(u128::from(total), end.duration_since(started).as_micros());
    }
}

fn assert_partition(client: &str) {
    let rendered = quipu::metrics::metrics().render(0, 0, 0, None);
    let sum = |prefix: String| -> f64 {
        rendered
            .lines()
            .filter(|line| line.starts_with(&prefix))
            .map(|line| {
                line.split_whitespace()
                    .nth(1)
                    .unwrap()
                    .parse::<f64>()
                    .unwrap()
            })
            .sum()
    };
    let phases = sum(format!(
        r#"quipu_episode_phase_seconds_sum{{client="{client}","#
    ));
    let http = sum(format!(
        r#"quipu_http_client_request_duration_seconds_sum{{client="{client}",endpoint="/episode"}}"#
    ));
    assert!(
        http > 0. && (phases - http).abs() < 1e-9,
        "{phases} vs {http}"
    );
}

#[tokio::test]
async fn episode_phase_extraction_failure_is_counted_before_admission() {
    let client = "episode-invalid-json";
    let app = Router::new()
        .route("/episode", post(super::episode))
        .with_state(Arc::new(crate::StoreHandle::writer_only(
            quipu::Store::open_in_memory().unwrap(),
        )))
        .layer(middleware::from_fn(crate::request_middleware::log_request));
    let response = app
        .oneshot(
            Request::post("/episode")
                .header("content-type", "application/json")
                .header("x-quipu-client", client)
                .body(Body::from("{"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_partition(client);
    assert!(metric(client, "request_read", "sum") > 0.);
    assert_eq!(metric(client, "writer_lock_wait", "sum"), 0.);
}

/// Pause the first resolution inference inside a real HTTP request. Neither
/// a pooled reader nor a reader that needs the writer should queue behind it.
#[tokio::test]
async fn episode_ingress_reader_progress_during_preparation() {
    use std::sync::{Mutex, mpsc};
    use std::time::Duration;

    type Gate = (tokio::sync::oneshot::Sender<()>, mpsc::Receiver<()>);
    struct PauseOnce(Mutex<Option<Gate>>);
    impl quipu::EmbeddingProvider for PauseOnce {
        fn embed_text(&self, _: &str) -> quipu::Result<Vec<f32>> {
            if let Some((entered, resume)) = self.0.lock().unwrap().take() {
                entered.send(()).unwrap();
                resume.recv_timeout(Duration::from_secs(10)).unwrap();
            }
            Ok(vec![1., 0., 0.])
        }
        fn dimension(&self) -> usize {
            3
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ingress.db");
    let path = path.to_str().unwrap();
    let mut store = quipu::Store::open(path).unwrap();
    store.set_base_ns("https://example.org/");
    store.resolution_config_mut().enabled = true;
    let (entered, waiting) = tokio::sync::oneshot::channel();
    let (resume, paused) = mpsc::channel();
    store.set_embedding_provider(Arc::new(PauseOnce(Mutex::new(Some((entered, paused))))));
    let readers = crate::ReadPool::open(path, &store, 2);
    let state = Arc::new(crate::StoreHandle::serving(
        store,
        readers,
        path,
        Default::default(),
    ));
    let app = Router::new()
        .route("/episode", post(super::episode))
        .with_state(state.clone())
        .layer(middleware::from_fn(crate::request_middleware::log_request));
    let tx = state.read().latest_tx_id().unwrap();
    let request = tokio::spawn(async move {
        call(
            &app,
            "episode-ingress",
            json!({
                "name":"workflow-delivery", "graph":"urn:test:github",
                "nodes":[{"name":"activity","type":"GitHubActivity"},
                         {"name":"run","type":"GitHubWorkflowRun"}],
                "edges":[{"source":"activity","target":"run","relation":"aboutGitHubEntity"}]
            }),
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(10), waiting)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(state.writer.try_lock().unwrap().latest_tx_id().unwrap(), tx);
    assert_eq!(state.read().latest_tx_id().unwrap(), tx);
    resume.send(()).unwrap();
    assert_eq!(request.await.unwrap(), StatusCode::OK);
    assert!(state.read().latest_tx_id().unwrap() > tx);
}
