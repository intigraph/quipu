use super::*;
use quipu::store::attested_write::TypedValue;

async fn lookup(app: &Router, body: String) -> (StatusCode, String) {
    let response = app
        .clone()
        .oneshot(
            Request::post("/attest/grant")
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    if status.is_success() {
        assert_eq!(response.headers()["cache-control"], "no-store");
    }
    let bytes = axum::body::to_bytes(response.into_body(), 16384)
        .await
        .unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

fn binding(grant: &Grant) -> Value {
    let pin = &grant.pattern.as_ref().unwrap().request;
    let Some(TypedValue::Str(raw)) = &pin.manifest.o else {
        panic!()
    };
    json!({"requestGraph":CONTEXT,"requestId":"urn:test:request/proof","requestRevision":1,
        "manifestSha256":format!("{:x}",Sha256::digest(raw.as_bytes())),
        "answerGraph":ANSWER,"audience":grant.answer.store_id,"signer":"dGVzdA"})
}

async fn check(app: &Router, grant: &Grant) {
    let query = binding(grant);
    let (status, body) = lookup(app, query.to_string()).await;
    assert_eq!(status, StatusCode::OK);
    // Expose only disposable test vectors for cross-client contract checks.
    println!("grant fixture {query} {body}");
    let mut expected = query;
    expected["validFrom"] = json!(grant.valid_from);
    expected["validUntil"] = json!(grant.valid_until);
    expected["revoked"] = json!(grant.revoked);
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), expected);
}

#[tokio::test]
async fn grant_exact_projection_and_every_miss() {
    let (app, store, ..) = fixture_with_pattern(true, false);
    let grant = store
        .read()
        .attest_gateway_grant_status("http-proof")
        .unwrap()
        .unwrap();
    check(&app, &grant).await;
    let query = binding(&grant);
    for key in query.as_object().unwrap().keys() {
        let mut wrong = query.clone();
        wrong[key] = match key.as_str() {
            "requestRevision" => json!(2),
            "manifestSha256" => json!("0".repeat(64)),
            "signer" => json!("b3RoZXI"),
            _ => json!("urn:test:other"),
        };
        assert_eq!(
            lookup(&app, wrong.to_string()).await,
            (StatusCode::OK, "null".into()),
            "{key}"
        );
        wrong.as_object_mut().unwrap().remove(key);
        assert_eq!(
            lookup(&app, wrong.to_string()).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    for bad in [
        format!(r#"{{"extra":0,{}"#, &query.to_string()[1..]),
        format!(r#"{{"signer":"dGVzdA",{}"#, &query.to_string()[1..]),
        "[]".into(),
    ] {
        assert_eq!(lookup(&app, bad).await.0, StatusCode::BAD_REQUEST);
    }
    assert_eq!(
        lookup(&app, " ".repeat(16385)).await.0,
        StatusCode::PAYLOAD_TOO_LARGE
    );
}

#[tokio::test]
async fn grant_ended_revoked_malformed_and_unreadable() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.db");
    let (app, store, ..) = fixture_in(Store::open(path.to_str().unwrap()).unwrap(), true, false);
    let mut grant = store
        .read()
        .attest_gateway_grant_status("http-proof")
        .unwrap()
        .unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    grant.valid_from = 1;
    grant.valid_until = 2;
    db.execute(
        "UPDATE attest_gateway_grants SET valid_from=1, valid_until=2, payload=?1",
        [serde_json::to_string(&grant).unwrap()],
    )
    .unwrap();
    check(&app, &grant).await;
    grant.revoked = true;
    grant.revision += 1;
    store
        .read()
        .attest_gateway_grant_apply(&grant, None)
        .unwrap();
    check(&app, &grant).await;
    let mut other = grant.clone();
    other.id = "another".into();
    store
        .read()
        .attest_gateway_grant_apply(&other, None)
        .unwrap();
    let query = binding(&grant).to_string();
    let unavailable = (StatusCode::SERVICE_UNAVAILABLE, String::new());
    assert_eq!(lookup(&app, query.clone()).await, unavailable);
    db.execute_batch("UPDATE attest_gateway_grants SET payload='{}' WHERE id='another'")
        .unwrap();
    assert_eq!(lookup(&app, query.clone()).await, unavailable);
    let mut miss = binding(&grant);
    miss["requestRevision"] = json!(2);
    assert_eq!(lookup(&app, miss.to_string()).await, unavailable);
    db.execute_batch("DROP TABLE attest_gateway_grants")
        .unwrap();
    assert_eq!(lookup(&app, query).await, unavailable);
}

#[tokio::test]
async fn grant_disabled_by_default_and_requires_both_switches() {
    assert!(!quipu::config::ServerConfig::default().attest_grant_http);
    for (general, grant) in [(true, false), (false, true)] {
        let mut handle = crate::StoreHandle::writer_only(Store::open_in_memory().unwrap());
        handle.attest_http = general;
        handle.attest_grant_http = grant;
        let app = crate::attest::routes().with_state(Arc::new(handle));
        assert_eq!(lookup(&app, "{}".into()).await.0, StatusCode::FORBIDDEN);
    }
}

#[tokio::test]
async fn grant_over_budget_is_not_a_miss() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.db");
    let (app, store, ..) = fixture_in(Store::open(path.to_str().unwrap()).unwrap(), false, false);
    let db = rusqlite::Connection::open(&path).unwrap();
    let mut grant = store
        .read()
        .attest_gateway_grant_status("http-proof")
        .unwrap()
        .unwrap();
    let query = json!({"requestGraph":CONTEXT,"requestId":"urn:test:request/proof",
        "requestRevision":1,"manifestSha256":"0".repeat(64),"answerGraph":ANSWER,
        "audience":grant.answer.store_id,"signer":grant.signer})
    .to_string();
    db.execute_batch("BEGIN").unwrap();
    for i in 1..=256 {
        grant.id = format!("extra-{i}");
        db.execute(
            "INSERT INTO attest_gateway_grants SELECT ?1, revision, principal,
            credential_id, proposal_sha256, valid_from, valid_until, revoked, ?2
            FROM attest_gateway_grants WHERE id='http-proof'",
            [&grant.id, &serde_json::to_string(&grant).unwrap()],
        )
        .unwrap();
    }
    db.execute_batch("COMMIT").unwrap();
    assert_eq!(
        lookup(&app, query.clone()).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    db.execute_batch("DELETE FROM attest_gateway_grants WHERE id='extra-256'")
        .unwrap();
    assert_eq!(lookup(&app, query).await, (StatusCode::OK, "null".into()));
}
