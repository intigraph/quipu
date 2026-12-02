use super::*;
use axum::routing::get;

fn fx(barrier: bool) -> Fx {
    super::fx_with_history(barrier, true)
}

async fn feed(state: SharedStore, params: &str, bearer: Option<&str>) -> (StatusCode, JsonValue) {
    let (status, bytes) = feed_bytes(state, params, bearer).await;
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn feed_bytes(
    state: SharedStore,
    params: &str,
    bearer: Option<&str>,
) -> (StatusCode, Vec<u8>) {
    let app = Router::new()
        .route("/transactions", get(crate::feed::transactions))
        .with_state(state);
    let mut request = Request::get(format!("/transactions{params}"));
    if let Some(bearer) = bearer {
        request = request.header("authorization", format!("Bearer {bearer}"));
    }
    let response = app
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, bytes.to_vec())
}

fn cursor_param(cursor: &JsonValue) -> String {
    format!(
        "?cursor={}",
        url::form_urlencoded::byte_serialize(cursor.to_string().as_bytes()).collect::<String>()
    )
}

#[tokio::test]
async fn qualified_pages_keep_two_owner_logs_and_a_vector_without_skips() {
    let f = fx(false);
    let (status, all) = feed(f.state.clone(), "?qualified=true", Some("test-reader")).await;
    assert_eq!(status, StatusCode::OK, "{all}");
    let entries = all["transactions"].as_array().unwrap();
    assert!(entries.len() >= 2, "{all}");
    let owners: BTreeSet<_> = entries
        .iter()
        .map(|t| t["store_id"].as_str().unwrap())
        .collect();
    assert_eq!(owners.len(), 2, "both routed owners");
    assert_eq!(
        all["next_cursor"].as_array().unwrap().len(),
        3,
        "legacy included once"
    );
    for t in entries {
        assert!(t.get("id").is_none());
        assert!(t["local_tx"].as_i64().unwrap() > 0);
        assert!(!t["log_epoch"].as_str().unwrap().is_empty());
    }
    let mut seen = Vec::new();
    let mut params = "?qualified=true&limit=1".to_owned();
    for _ in 0..=entries.len() {
        let (status, page) = feed(f.state.clone(), &params, Some("test-reader")).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        seen.extend(page["transactions"].as_array().unwrap().iter().cloned());
        params = format!("{}&limit=1", cursor_param(&page["next_cursor"]));
    }
    assert_eq!(&seen, entries, "one-entry pages reproduce the complete log");
    let (status, page) = feed(
        f.state,
        &format!("{}&qualified=false", cursor_param(&all["next_cursor"])),
        Some("test-reader"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["count"], 0);
    assert_eq!(page["next_cursor"], all["next_cursor"]);
}

#[tokio::test]
async fn pins_read_only_the_selected_owner_at_its_local_transaction() {
    let f = fx(false);
    let (_, body) = feed(f.state.clone(), "?qualified=true", Some("test-reader")).await;
    let serving = f.state.central_reads.get().unwrap();
    let owner = serving
        .dataset
        .catalog()
        .physical()
        .routes()
        .find(|r| r.graph == GRAPH)
        .unwrap();
    let tx = body["transactions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["store_id"] == owner.store_id)
        .unwrap();
    let pin =
        json!({"store_id":tx["store_id"],"log_epoch":tx["log_epoch"],"local_tx":tx["local_tx"]});
    let legacy = body["next_cursor"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["store_id"] == serving.dataset.catalog().physical().legacy_store_id())
        .unwrap();
    assert_eq!(
        send(
            f.state.clone(),
            json!({"query":"ASK {?s ?p ?o}","tx":legacy}),
            "",
            None,
            Some("test-reader")
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        send(
            f.legacy.clone(),
            json!({"query":"ASK {?s ?p ?o}","tx":pin}),
            "",
            None,
            Some("test-reader")
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let query = format!("SELECT ?o FROM <{GRAPH}> WHERE {{ <urn:s> <urn:p> ?o }}");
    let (status, bytes) = send(
        f.state.clone(),
        json!({"query":query,"tx":pin}),
        "",
        None,
        Some("test-reader"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    assert_eq!(
        serde_json::from_slice::<JsonValue>(&bytes).unwrap()["count"],
        1
    );
    let mut later = pin.clone();
    // The shared fixture also writes comments and items between these values.
    later["local_tx"] = json!(
        body["transactions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["store_id"] == owner.store_id)
            .map(|t| t["local_tx"].as_i64().unwrap())
            .max()
            .unwrap()
    );
    assert!(later["local_tx"].as_i64().unwrap() > pin["local_tx"].as_i64().unwrap());
    let (status, bytes) = send(
        f.state.clone(),
        json!({"query":query,"tx":later}),
        "",
        None,
        Some("test-reader"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    assert_eq!(
        serde_json::from_slice::<JsonValue>(&bytes).unwrap()["count"],
        2
    );
    for query in [
        "ASK FROM <urn:app> FROM <urn:other> { ?s ?p ?o }",
        "ASK FROM <urn:other> { ?s ?p ?o }",
        "ASK { GRAPH <urn:app> { ?s ?p ?o } }",
    ] {
        let (status, _) = send(
            f.state.clone(),
            json!({"query":query,"tx":pin}),
            "",
            None,
            Some("test-reader"),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
    }
    for (field, value) in [
        ("log_epoch", json!("stale")),
        ("store_id", json!("unknown")),
        ("local_tx", json!(i64::MAX)),
        ("local_tx", json!(-1)),
    ] {
        let mut bad = pin.clone();
        bad[field] = value;
        let (status, bytes) = send(
            f.state.clone(),
            json!({"query":query,"tx":bad}),
            "",
            None,
            Some("test-reader"),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{}",
            String::from_utf8_lossy(&bytes)
        );
    }
}

#[tokio::test]
async fn malformed_and_stale_cursors_refuse_instead_of_empty_success() {
    let f = fx(false);
    let (_, body) = feed(f.state.clone(), "?qualified=true", Some("test-reader")).await;
    let good = body["next_cursor"].clone();
    let mut stale = good.clone();
    stale[0]["log_epoch"] = json!("stale");
    let mut unknown = good.clone();
    unknown[0]["store_id"] = json!("unknown");
    let mut future = good.clone();
    future[0]["local_tx"] = json!(i64::MAX);
    let mut duplicate = good.clone();
    duplicate[1] = duplicate[0].clone();
    for cursor in [json!([]), stale, unknown, future, duplicate] {
        let (status, body) =
            feed(f.state.clone(), &cursor_param(&cursor), Some("test-reader")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body["error"]
                .as_str()
                .unwrap()
                .contains("owner history refused")
        );
    }
    assert_eq!(
        feed(
            f.state.clone(),
            "?qualified=true&since=0",
            Some("test-reader")
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        feed(f.state, "?qualified=true", None).await.0,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn revoked_credentials_cannot_publish_history_or_logs() {
    let f = fx(true);
    assert_eq!(
        feed(f.state.clone(), "?qualified=true", Some("test-reader"))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    std::fs::write(&f.registry, registry()).unwrap();
    let owner = f
        .state
        .central_reads
        .get()
        .unwrap()
        .dataset
        .catalog()
        .physical()
        .routes()
        .find(|r| r.graph == GRAPH)
        .unwrap();
    let input = json!({"query":"ASK FROM <urn:app> {?s ?p ?o}", "tx":{"store_id":owner.store_id,"log_epoch":owner.log_epoch,"local_tx":1}});
    assert_eq!(
        send(f.state, input, "", None, Some("test-reader")).await.0,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn legacy_feed_and_scalar_history_keep_their_shapes() {
    let f = fx(false);
    let (status, body) = feed(f.legacy.clone(), "", None).await;
    assert_eq!(status, StatusCode::OK);
    let expected: Vec<_> = {
        let store = f.legacy.read();
        store.list_transactions().unwrap().into_iter().map(|t| json!({
        "id":t.id,"timestamp":t.timestamp,"actor":t.actor,"source":t.source,
        "authenticated":null,"declared":null,"provenance":store.transaction_provenance(t.id).unwrap()
        })).collect()
    };
    assert_eq!(
        body,
        json!({"count":expected.len(),"transactions":expected})
    );
    let (status, bytes) = send(
        f.legacy,
        json!({"query":"SELECT ?o FROM <urn:app> {?s ?p ?o}","tx":1}),
        "",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_slice::<JsonValue>(&bytes).unwrap()["count"],
        1
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn single_owner_history_does_not_capture_the_legacy_file() {
    let f = fx(false);
    let owner = f
        .state
        .central_reads
        .get()
        .unwrap()
        .dataset
        .catalog()
        .physical()
        .routes()
        .find(|r| r.graph == GRAPH)
        .unwrap();
    let input = json!({"query":"ASK FROM <urn:app> {?s ?p ?o}",
        "tx":{"store_id":owner.store_id,"log_epoch":owner.log_epoch,"local_tx":1}});
    let _held = f.state.writer.lock();
    let (status, bytes) = send(f.state.clone(), input, "", None, Some("test-reader")).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let (status, body) = feed(f.state.clone(), "?qualified=true", Some("test-reader")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(body.get("transactions").is_none(), "no partial log: {body}");
}

#[tokio::test]
async fn routed_legacy_transaction_requests_preserve_response_bytes() {
    let f = fx(false);
    write(&mut f.state.lock(), "urn:legacy-test");
    let path = f._dir.path().join("legacy.db");
    let plain = Arc::new(StoreHandle::writer_only(
        Store::open(path.to_str().unwrap()).unwrap(),
    ));
    for params in [
        "",
        "?since=0",
        "?since=0&limit=1",
        "?limit=1",
        "?qualified=false",
    ] {
        let expected = feed_bytes(plain.clone(), params, None).await;
        assert_eq!(expected.0, StatusCode::OK);
        let body: JsonValue = serde_json::from_slice(&expected.1).unwrap();
        assert!(body["count"].as_u64().unwrap() > 0);
        assert_eq!(
            feed_bytes(f.state.clone(), params, None).await,
            expected,
            "{params}"
        );
    }
}
