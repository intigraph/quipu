use super::*;
use std::sync::Arc;

fn config(primary: &str) -> QuipuConfig {
    let mut config = QuipuConfig::default();
    config.server.replica = Some(ReplicaConfig {
        primary_url: primary.into(),
        expected_store_id: None,
    });
    config
}

#[test]
fn replica_open_keeps_file_and_refuses_planted_write() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("follower.db");
    let path = path.to_str().unwrap();
    let mut primary = quipu::Store::open(path).unwrap();
    let seed = serde_json::json!({"turtle":"<urn:positive> <urn:predicate> \"present\" ."});
    quipu::tool_knot(&mut primary, &seed).unwrap();
    primary.checkpoint_wal_truncate().unwrap();
    drop(primary);
    let bytes = std::fs::read(path).unwrap();
    let modified = std::fs::metadata(path).unwrap().modified().unwrap();
    let (mut reader, _) = open_store(path, &config("http://primary.example")).unwrap();
    for _ in 0..100 {
        let result = quipu::tool_query(
            &reader,
            &serde_json::json!({"query":"ASK { <urn:positive> <urn:predicate> \"present\" }"}),
        )
        .unwrap();
        assert_eq!(result["result"], true);
    }
    let planted = serde_json::json!({"turtle":"<urn:planted> <urn:predicate> \"new\" ."});
    let mut control = quipu::Store::open_in_memory().unwrap();
    quipu::tool_knot(&mut control, &planted).unwrap();
    let error = quipu::tool_knot(&mut reader, &planted).unwrap_err();
    assert!(
        error.to_string().contains("readonly") || error.to_string().contains("read-only"),
        "wrong refusal: {error}"
    );
    drop(reader);
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    assert_eq!(
        std::fs::metadata(path).unwrap().modified().unwrap(),
        modified
    );
}

#[test]
fn replica_open_cannot_create_or_drop_configured_providers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing.db");
    assert!(open_store(path.to_str().unwrap(), &config("http://primary.example")).is_err());
    assert!(!path.exists());
    for url in [
        "not a url",
        "file:///tmp/primary",
        "http://user:secret@example.test",
        "http://example.test/?token=bad",
    ] {
        assert!(open_store(path.to_str().unwrap(), &config(url)).is_err());
        assert!(!path.exists());
    }
}

#[test]
fn lag_is_unknown_before_observation_and_after_staleness() {
    let status = ReplicaStatus::default();
    assert_eq!(status.lag(), None);
    assert!(
        status
            .metrics()
            .contains("quipu_replica_lag_transactions -1")
    );
    *status.observation.lock() = Some((Instant::now(), 3));
    assert_eq!(status.lag(), Some(3));
    *status.observation.lock() = Some((Instant::now() - Duration::from_secs(31), 0));
    assert_eq!(status.lag(), None, "stale zero is not fresh");
}

fn primary(body: String) -> (String, std::thread::JoinHandle<()>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let join = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut request = [0u8; 4096];
        let n = stream.read(&mut request).unwrap();
        let request = String::from_utf8_lossy(&request[..n]).to_lowercase();
        assert!(request.starts_with("get /watermark http/1.1"));
        assert!(request.contains("x-quipu-client: replica-metadata"));
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).unwrap();
    });
    (url, join)
}

#[test]
fn observation_checks_lineage_and_primary_position_not_mtime() {
    let store = quipu::Store::open_in_memory().unwrap();
    let id = store.store_id().unwrap();
    let local = store.latest_tx_id().unwrap();
    let handle = Arc::new(super::super::StoreHandle::writer_only(store));
    for (store_id, watermark_tx, expected) in [
        (id.as_str(), local + 7, Some(7)),
        (id.as_str(), local, Some(0)),
        ("unrelated", local + 7, None),
        (id.as_str(), -1, None),
    ] {
        let (url, join) = primary(
            serde_json::json!({"store_id":store_id,"watermark_tx":watermark_tx}).to_string(),
        );
        assert_eq!(observe(&handle, &url).1, expected);
        join.join().unwrap();
    }
    let (url, join) = primary("not JSON".into());
    assert_eq!(observe(&handle, &url).1, None);
    join.join().unwrap();
}

/// A follower built by the applier from `n` source transactions.
fn applier_follower(n: usize) -> (quipu::Store, quipu::Store) {
    let mut source = quipu::Store::open_in_memory().unwrap();
    for i in 0..n {
        let turtle = format!("<urn:item:{i}> <urn:p:title> \"v{i}\" .");
        quipu::tool_knot(&mut source, &serde_json::json!({ "turtle": turtle })).unwrap();
    }
    let mut follower = quipu::Store::open_in_memory().unwrap();
    let mut applier = quipu::applier::Applier::open(&follower).unwrap();
    let page = source
        .changes_after(
            0,
            1_000,
            quipu::store::changes::Capture::OldAndNewValues,
            None,
        )
        .unwrap();
    applier
        .apply_frame(
            &mut follower,
            "quipu.changes",
            &page.to_json().to_string(),
            0,
        )
        .unwrap();
    (source, follower)
}

#[test]
fn an_applier_built_follower_measures_lag_against_its_source_lineage() {
    let (source, follower) = applier_follower(3);
    let held = source.latest_tx_id().unwrap();
    let position = quipu::follow::position(&follower).unwrap();
    assert_eq!(position.lineage, source.store_id().unwrap());
    assert_eq!(position.source_tx, held);
    assert!(position.source_time.is_some());
    let ahead = Watermark {
        store_id: source.store_id().unwrap(),
        watermark_tx: held + 4,
    };
    assert_eq!(lag_of(&ahead, &position), Some(4));
    // The follower's own store id is not its lineage: that is UNKNOWN, not 0.
    let own = Watermark {
        store_id: follower.store_id().unwrap(),
        watermark_tx: held,
    };
    assert_eq!(lag_of(&own, &position), None);
}

#[test]
fn staleness_is_stated_when_the_primary_is_unreachable() {
    let (_, follower) = applier_follower(2);
    let position = quipu::follow::position(&follower).unwrap();
    let status = ReplicaStatus::default();
    // Never confirmed: the follower says what it holds and that lag is unknown.
    status.record(Some(position.clone()), None);
    let headers: std::collections::HashMap<_, _> = status.header_values().into_iter().collect();
    assert_eq!(headers["x-quipu-replica-lag-tx"], "unknown");
    assert_eq!(
        headers["x-quipu-replica-source-tx"],
        position.source_tx.to_string()
    );
    assert_eq!(
        headers["x-quipu-replica-source-time"],
        position.source_time.clone().unwrap()
    );
    assert_eq!(headers["x-quipu-replica-confirmed-age-s"], "unknown");
    // Confirmed once, then the primary goes away: lag is unknown again, but
    // the age of the last confirmation is stated.
    status.record(Some(position.clone()), Some(0));
    status.record(None, None);
    let headers: std::collections::HashMap<_, _> = status.header_values().into_iter().collect();
    assert_eq!(headers["x-quipu-replica-lag-tx"], "unknown");
    assert_eq!(headers["x-quipu-replica-confirmed-age-s"], "0");
    assert_eq!(
        headers["x-quipu-replica-source-tx"],
        position.source_tx.to_string()
    );
    assert!(
        status
            .metrics()
            .contains("quipu_replica_confirmed_age_seconds 0")
    );
}

#[tokio::test]
async fn write_refusal_is_503_and_names_primary_without_redirecting() {
    let config = config("https://primary.example").server.replica.unwrap();
    for path in quipu::http_auth::WRITE_ENDPOINTS {
        let response = write_refusal(&config, path);
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(!response.headers().contains_key("location"));
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["primary"], "https://primary.example");
        assert_eq!(value["endpoint"], *path);
    }
}

async fn ready_response(
    store: quipu::Store,
    replica: Option<Option<String>>,
) -> (StatusCode, serde_json::Value) {
    let mut handle = super::super::StoreHandle::writer_only(store);
    handle.replica = replica.map(|expected| Arc::new(ReplicaStatus::expecting(expected)));
    let response = ready(axum::extract::State(Arc::new(handle))).await;
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn replica_ready_answers_200_only_for_a_caught_up_expected_follower() {
    let (source, follower) = applier_follower(3);
    let expected = source.store_id().unwrap();
    // Applied, but its bootstrap never reached the watermark.
    let (status, body) = ready_response(follower, Some(Some(expected.clone()))).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(
        body["reason"].as_str().unwrap().contains("bootstrap"),
        "{body}"
    );

    let (source, follower) = applier_follower(3);
    let expected = source.store_id().unwrap();
    quipu::follow_ready::mark_caught_up(&follower).unwrap();
    let (status, body) = ready_response(follower, Some(Some(expected.clone()))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["lineage"], expected);
    assert_eq!(body["source_tx"], source.latest_tx_id().unwrap());

    let (_, follower) = applier_follower(3);
    quipu::follow_ready::mark_caught_up(&follower).unwrap();
    let (status, body) = ready_response(follower, Some(None)).await;
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "unset expected id: {body}"
    );

    let (_, follower) = applier_follower(3);
    let (status, body) = ready_response(follower, None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["reason"], "not a replica");
}

#[test]
fn replica_keyword_intent_does_not_mutate_an_old_unindexed_store() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.db");
    let primary = quipu::Store::open(path.to_str().unwrap()).unwrap();
    primary.checkpoint_wal_truncate().unwrap();
    drop(primary);
    let before = std::fs::read(&path).unwrap();
    let mut reader = quipu::Store::open_immutable(path.to_str().unwrap()).unwrap();
    apply_search(&mut reader, &quipu::SearchConfig::default()).unwrap();
    assert!(!reader.search_config().keyword);
    assert!(reader.lexical_progress().unwrap().is_none());
    let explicit = toml::from_str::<quipu::SearchConfig>("keyword = true").unwrap();
    assert!(
        apply_search(&mut reader, &explicit)
            .unwrap_err()
            .to_string()
            .contains("primary")
    );
    drop(reader);
    assert_eq!(std::fs::read(path).unwrap(), before);
}

/// Server startup wiring: a configured legacy witness routes the writer open
/// through enrolled admission, so a refusal there never falls back to a plain
/// writable open of the same file.
#[cfg(all(unix, feature = "ownership-witness-s3"))]
#[test]
fn configured_legacy_witness_routes_server_open_through_enrolled_admission() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("legacy.db");
    let path = db.to_str().unwrap();
    drop(quipu::Store::open(path).unwrap());
    let before = std::fs::read(&db).unwrap();
    let mut config = QuipuConfig {
        graph_sets: Some(quipu::config::GraphSetsConfig {
            enabled: true,
            catalog_file: dir.path().join("missing-catalog.json"),
            root: dir.path().to_path_buf(),
            installed_policy: "test-policy".into(),
            memory_mib: 64,
            inventory: dir.path().join("missing.inventory"),
            legacy_witness_config: Some(dir.path().join("missing-legacy.toml")),
            profile: "test-witness".into(),
            endpoint: "https://127.0.0.1:1".into(),
            bucket: "witness".into(),
            region: "us-east-1".into(),
            timeout_secs: 1,
            witness_ca_file: None,
            credentials_file: dir.path().join("missing.credentials"),
            prefixes: Default::default(),
            reads: None,
            central_reads: false,
            episodes: false,
        }),
        ..Default::default()
    };
    let error = open_store(path, &config)
        .err()
        .expect("enrolled admission refuses without a catalog or witness");
    // The refusal names the graph-set catalog: only enrolled admission reads it.
    assert!(
        matches!(&error, quipu::Error::PolicyDenied(m) if m.contains("missing-catalog.json")),
        "{error}"
    );
    assert_eq!(before, std::fs::read(&db).unwrap(), "refusal wrote nothing");
    // Control: without the witness, the same unenrolled file opens plainly
    // and no admitted catalog is handed to graph-set startup.
    config.graph_sets.as_mut().unwrap().legacy_witness_config = None;
    let (_store, catalog) = open_store(path, &config).unwrap();
    assert!(catalog.is_none());
}
